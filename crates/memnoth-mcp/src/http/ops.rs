/// Run the MCP server over HTTP on loopback for the active profile.
///
/// Auth is composed from the `MEMNOTH_MCP_*` env vars (static bearer,
/// HS256 user JWT, ZITADEL RS256 session JWTs). Agent profile
/// requires at least one auth mode; any profile refuses a non-loopback
/// bind when zero modes are configured (never serves open).
pub async fn run_http_server(db_path: PathBuf) -> Result<()> {
    let profile = Profile::from_env()?;
    crate::kg_tools::configure_trusted_workspace(Some(&db_path))?;
    let bind = std::env::var("MEMNOTH_MCP_HTTP_BIND")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BIND.to_string());

    // Read every auth mode from the environment once. Zero configured
    // modes means the server runs open — allowed on loopback only, and
    // never in agent mode.
    let config = AuthConfig::from_env();
    let has_user_principal_auth = config.hs256_secret.is_some()
        || config.zitadel_jwks_url.is_some()
        || config.zitadel_audience.is_some()
        || config.zitadel_issuer.is_some();
    let enabled = config.enabled_modes();
    let open = enabled.is_empty();
    let auth: SharedAuthenticator = config.build(true).context("failed to build auth")?;

    // Agent mode is HTTP-only and auth-gated: other agents drive memnoth
    // over this endpoint, so serving it open on loopback would let any local
    // process run prompts. Require at least one auth mode when the bridge
    // is attached.
    if profile == Profile::Agent && open {
        anyhow::bail!(
            "agent mode requires an auth mode (MEMNOTH_MCP_HTTP_TOKEN, \
             MEMNOTH_MCP_USER_TOKEN_SECRET, or MEMNOTH_MCP_ZITADEL_*): the agent_* \
             tools can submit prompts, so they must never be served unauthenticated"
        );
    }
    let engine = memnoth_engine::open_vault(&db_path)?;
    let coord = Coord::open(&db_path)?;

    let listener = TcpListener::bind(&bind)
        .await
        .with_context(|| format!("failed to bind MCP HTTP server on {bind}"))?;
    let is_loopback = listener.local_addr()?.ip().is_loopback();
    if !is_loopback {
        let public_url = std::env::var(crate::oauth::PUBLIC_URL_ENV).unwrap_or_default();
        if !crate::oauth::valid_remote_public_url(&public_url) {
            anyhow::bail!(
                "remote MCP HTTP requires MEMNOTH_MCP_PUBLIC_URL to be an absolute HTTPS origin (for example https://mcp.example.com); OAuth discovery cannot safely use the request Host header"
            );
        }
        if let Some(reason) = remote_mode_error(
            profile,
            has_user_principal_auth,
            TenantVaults::from_env(Some(&db_path)).enabled(),
        ) {
            anyhow::bail!("{reason}");
        }
    }
    if open && !is_loopback {
        anyhow::bail!(
            "refusing to serve MCP HTTP without any auth mode on non-loopback address {bind}"
        );
    }
    let agent = match profile {
        Profile::Agent => {
            let mut bridge = crate::AgentBridge::from_env();
            if !is_loopback {
                let root = crate::kg_tools::trusted_workspace_root()
                    .or_else(|| crate::workspace_root_for_vault(Some(&db_path)))
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "remote agent mode requires a trusted MCP workspace root"
                        )
                    })?;
                bridge = bridge.with_workspace_root(root);
            }
            let bridge = std::sync::Arc::new(bridge);
            bridge.spawn_reaper();
            Some(bridge)
        }
        _ => None,
    };
    let auth_label = if open {
        "loopback-only (no auth mode)".to_string()
    } else {
        let labels: Vec<&str> = enabled.iter().map(|m| m.as_str()).collect();
        format!("modes: {}", labels.join("+"))
    };
    eprintln!(
        "memnoth-mcp: HTTP transport listening on {bind} (auth {auth_label}, profile '{}'; set \
         MEMNOTH_MCP_HTTP_BIND / MEMNOTH_MCP_HTTP_TOKEN / MEMNOTH_MCP_USER_TOKEN_SECRET / \
         MEMNOTH_MCP_ZITADEL_AUDIENCE / MEMNOTH_MCP_PROFILE to change)",
        crate::profile_name(profile),
    );

    serve_http(
        engine,
        coord,
        profile,
        Some(&db_path),
        listener,
        auth,
        open,
        agent,
        HttpTiming::from_env(),
    )
    .await
}
fn cloud_ingest_headers(
    authorization: &str,
) -> Result<reqwest::header::HeaderMap, reqwest::header::InvalidHeaderValue> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::AUTHORIZATION,
        reqwest::header::HeaderValue::from_str(authorization)?,
    );
    headers.insert(
        reqwest::header::HeaderName::from_static("x-memnoth-csrf"),
        reqwest::header::HeaderValue::from_static("1"),
    );
    Ok(headers)
}
/// Split the `MEMNOTH_MCP_ALLOWED_ORIGINS` comma list. Entries are full
/// origins (`https://app.example`) or bare authorities (`app.example:8443`).
fn parse_allowed_origins(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.trim_end_matches('/').to_string())
        .collect()
}
/// Read one request head and body, or refuse it.
///
/// The order is what keeps the memory bound honest: the head is read first under
/// its own cap, the declared body length is checked, and only then is the body
/// charged to the shared budget and read. A body that cannot be charged is
/// refused rather than buffered, so the sum of in-flight bodies cannot exceed
/// [`MAX_HTTP_INFLIGHT_BYTES`] however many connections are open.
async fn read_request<R>(
    reader: &mut R,
    budget: &Arc<tokio::sync::Semaphore>,
) -> Result<ReadOutcome>
where
    R: AsyncReadExt + Unpin,
{
    let mut raw: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_subslice(&raw, b"\r\n\r\n") {
            break pos + 4;
        }
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            return Ok(ReadOutcome::Closed);
        }
        raw.extend_from_slice(&chunk[..read]);
        if raw.len() > MAX_REQUEST_HEADER_BYTES {
            return Ok(ReadOutcome::Rejected {
                status: 431,
                reason: "Request Header Fields Too Large",
                message: format!(
                    "request headers exceed {} KiB",
                    MAX_REQUEST_HEADER_BYTES / 1024
                ),
            });
        }
    };

    let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let path = parts.next().unwrap_or_default().to_string();

    let mut host = None;
    let mut authorization = None;
    let mut protocol_version = None;
    let mut mcp_method = None;
    let mut mcp_name = None;
    let mut session_id = None;
    let mut origin = None;
    let mut csrf = None;
    let mut accept: Option<String> = None;
    let mut content_length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        match name.as_str() {
            "host" => host = Some(value.to_string()),
            "authorization" => authorization = Some(value.to_string()),
            "mcp-protocol-version" => protocol_version = Some(value.to_string()),
            "mcp-method" => mcp_method = Some(value.to_string()),
            "mcp-name" => mcp_name = Some(value.to_string()),
            "mcp-session-id" => session_id = Some(value.to_string()),
            "origin" => origin = Some(value.to_string()),
            "x-memnoth-csrf" => csrf = Some(value.to_string()),
            "accept" => {
                // Repeated `Accept` headers are folded the way the grammar says
                // they combine, so a client that splits its list across two
                // lines is read the same as one that sends a single line.
                match accept.as_mut() {
                    Some(existing) => {
                        existing.push(',');
                        existing.push_str(value);
                    }
                    None => accept = Some(value.to_string()),
                }
            }
            "content-length" => {
                content_length = value.parse().unwrap_or(usize::MAX);
                if content_length > MAX_REQUEST_BODY_BYTES {
                    return Ok(ReadOutcome::Rejected {
                        status: 413,
                        reason: "Content Too Large",
                        message: format!(
                            "request body exceeds {} MiB",
                            MAX_REQUEST_BODY_BYTES / (1024 * 1024)
                        ),
                    });
                }
            }
            _ => {}
        }
    }

    // Charge the body to the shared budget before reading it. The permit lives
    // in the request, so it is returned exactly when the request is dropped.
    let units = (content_length / HTTP_BUDGET_UNIT + 1) as u32;
    let permit = match Arc::clone(budget).try_acquire_many_owned(units) {
        Ok(permit) => permit,
        Err(_) => {
            return Ok(ReadOutcome::Rejected {
                status: 503,
                reason: "Service Unavailable",
                message: "server busy: the in-flight request memory budget is exhausted, retry later"
                    .to_string(),
            });
        }
    };

    let mut body = raw[header_end..].to_vec();
    while body.len() < content_length {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(content_length.min(body.len()));

    Ok(ReadOutcome::Request(Box::new(HttpRequest {
        method,
        path,
        host,
        authorization,
        protocol_version,
        mcp_method,
        mcp_name,
        session_id,
        origin,
        csrf,
        accept,
        body,
        _body_budget: Some(permit),
    })))
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}
