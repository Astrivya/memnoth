fn is_workspace_profile(profile: Profile) -> bool {
    matches!(
        profile,
        Profile::Code | Profile::Full | Profile::Agent | Profile::Memory
    )
}
/// Remote HTTP mode is a multi-user boundary. Workspace-bearing profiles may
/// run there only when per-tenant state is enabled and the token can carry a
/// verified project scope (a user-principal JWT mode, never a shared static
/// bearer). The per-request gate still refuses any call whose token lacks a
/// non-empty `project_id` claim.
fn remote_mode_error(
    profile: Profile,
    has_user_principal_auth: bool,
    tenant_vaults_enabled: bool,
) -> Option<&'static str> {
    if is_workspace_profile(profile) && !(has_user_principal_auth && tenant_vaults_enabled) {
        return Some(
            "remote MCP cannot use the code, memory, full, or agent profile: workspace graph, filesystem, and agent tools require MEMNOTH_MCP_TENANTS=on and a project-scoped token",
        );
    }
    if has_user_principal_auth && !tenant_vaults_enabled {
        return Some(
            "remote MCP with per-user HS256 or RS256 tokens requires MEMNOTH_MCP_TENANTS=on and a file-backed vault",
        );
    }
    None
}
/// Per-request authorization for workspace-bearing profiles on a remote
/// listener. Fails closed unless the request was authenticated with a verified
/// project claim and per-tenant state was actually opened for the caller.
fn remote_workspace_scope_refusal(
    remote: bool,
    profile: Profile,
    tenant_state: bool,
    project_id: Option<&str>,
) -> Option<&'static str> {
    if !remote || !is_workspace_profile(profile) {
        return None;
    }
    if !tenant_state {
        return Some(
            "remote MCP cannot use the code, memory, full, or agent profile without MEMNOTH_MCP_TENANTS=on and per-tenant state",
        );
    }
    if project_id
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .is_none()
    {
        return Some(
            "remote MCP cannot use the code, memory, full, or agent profile: workspace graph, filesystem, and agent tools require a caller-owned project scope (project-scoped token)",
        );
    }
    None
}
/// Restrict tenant vault files on Unix before SQLite opens them. The private
/// parent directory also protects SQLite WAL/SHM sidecars. Non-Unix platforms
/// retain their platform ACLs and rely on the deployment's data-directory ACL.
#[cfg(unix)]
fn secure_tenant_vault_path(path: &Path) -> Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let parent = path
        .parent()
        .context("tenant vault path has no parent directory")?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("restrict tenant directory {}", parent.display()))?;

    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("create private tenant vault {}", path.display()))?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("restrict tenant vault {}", path.display()))?;
    Ok(())
}
#[cfg(not(unix))]
fn secure_tenant_vault_path(_path: &Path) -> Result<()> {
    Ok(())
}
fn mint_legacy_session_id() -> String {
    use std::io::Read;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let mut input = Vec::with_capacity(48);
    if let Ok(mut file) = std::fs::File::open("/dev/urandom") {
        let mut bytes = [0u8; 16];
        if file.read_exact(&mut bytes).is_ok() {
            input.extend_from_slice(&bytes);
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    input.extend_from_slice(&now.as_nanos().to_le_bytes());
    input.extend_from_slice(&std::process::id().to_le_bytes());
    input.extend_from_slice(&sequence.to_le_bytes());
    input.extend_from_slice(&(&SEQUENCE as *const AtomicU64 as usize).to_le_bytes());
    let digest = sha2::Sha256::digest(&input);
    digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
/// The server's whole context is passed once, at startup: every value is a handle the listener
/// needs for its lifetime, and bundling them would only move the list.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn serve_http(
    engine: MemoryEngine,
    coord: Coord,
    profile: Profile,
    vault: Option<&Path>,
    listener: TcpListener,
    auth: SharedAuthenticator,
    open: bool,
    agent: Option<std::sync::Arc<crate::AgentBridge>>,
    timing: HttpTiming,
) -> Result<()> {
    serve_http_with(
        engine, coord, profile, vault, listener, auth, open, agent, timing, None, None,
    )
    .await
}
/// [`serve_http`] with test-only overrides for the tenant configuration and the
/// loopback/remote classification. Production callers pass `None` for both so
/// tenancy comes from `MEMNOTH_MCP_TENANTS` and remoteness from the bound
/// listener address.
#[allow(clippy::too_many_arguments)]
async fn serve_http_with(
    engine: MemoryEngine,
    coord: Coord,
    profile: Profile,
    vault: Option<&Path>,
    listener: TcpListener,
    auth: SharedAuthenticator,
    open: bool,
    agent: Option<std::sync::Arc<crate::AgentBridge>>,
    timing: HttpTiming,
    tenants_override: Option<TenantVaults>,
    remote_override: Option<bool>,
) -> Result<()> {
    let tenants = tenants_override.unwrap_or_else(|| TenantVaults::from_env(vault));
    let remote = remote_override.unwrap_or_else(|| {
        !listener
            .local_addr()
            .map(|addr| addr.ip().is_loopback())
            .unwrap_or(false)
    });
    if tenants.enabled() {
        eprintln!(
            "memnoth-mcp: per-tenant vaults enabled (MEMNOTH_MCP_TENANTS) — vault dir {}",
            tenants.dir.display()
        );
    }
    // The shared vault is owned by one thread (see `EngineQueue`), so this task
    // holds no store and no lock: it only accepts, and hands each request over.
    let vault = vault.map(Path::to_path_buf);
    let context = std::sync::Arc::new(ServerContext {
        profile,
        auth,
        open,
        remote,
        agent,
        tenants,
        legacy_sessions: LegacySessions::new(),
        http_elicitations: std::sync::Arc::new(HttpElicitations::new()),
        registry: std::sync::Arc::new(RequestRegistry::with_capacity(MAX_HTTP_IN_FLIGHT)),
        engines: EngineQueue::start(engine, coord, profile, vault)?,
        timing,
        connections: std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_HTTP_CONNECTIONS)),
        body_budget: std::sync::Arc::new(tokio::sync::Semaphore::new(
            MAX_HTTP_INFLIGHT_BYTES / HTTP_BUDGET_UNIT,
        )),
    });
    loop {
        // Taken **before** the accept, so reaching the limit stops this loop
        // rather than spawning a task: the surplus waits in the listening
        // socket's backlog, which the kernel bounds, instead of in this process.
        let permit = match std::sync::Arc::clone(&context.connections)
            .acquire_owned()
            .await
        {
            Ok(permit) => permit,
            // Only reachable when the semaphore is closed, which nothing does.
            Err(_) => anyhow::bail!("the HTTP connection semaphore was closed"),
        };
        let (stream, _peer) = match listener.accept().await {
            Ok(conn) => conn,
            // A transient accept failure (EMFILE from a burst, ECONNABORTED
            // from a peer that vanished during the handshake) used to `?` out
            // of this loop and take the whole server down with it. Back off
            // briefly and keep serving; a persistently broken listener still
            // fails every iteration and is visible in the log.
            Err(e) => {
                drop(permit);
                eprintln!("memnoth-mcp: accept failed: {e}; retrying");
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                continue;
            }
        };
        let context = std::sync::Arc::clone(&context);
        // One task per connection, so accepting and reading overlap: a client
        // that opens a socket and stalls no longer blocks everyone behind it.
        // Errors are logged from the task because there is no caller left to
        // return them to. The permit is held for the whole connection.
        // The hard cap on one connection is the request budget **plus** the
        // whole read and the one terminal write, so the request's own deadline
        // always fires first and can still send its error answer. A backstop
        // that preempted the deadline would make the deadline invisible to the
        // client, which is the defect this budget used to hide.
        let connection_cap = tokio::time::Instant::now()
            + context.timing.read_deadline
            + context.timing.request_budget
            + context.timing.write_budget;
        tokio::spawn(async move {
            let _permit = permit;
            let served =
                tokio::time::timeout_at(connection_cap, handle_connection(&context, stream)).await;
            match served {
                Ok(Ok(())) => {}
                Ok(Err(e)) => eprintln!("memnoth-mcp: HTTP connection error: {e:#}"),
                Err(_) => eprintln!(
                    "memnoth-mcp: HTTP connection exceeded its backstop budget ({} ms read + {} ms request + {} ms write) and was dropped",
                    context.timing.read_deadline.as_millis(),
                    context.timing.request_budget.as_millis(),
                    context.timing.write_budget.as_millis(),
                ),
            }
        });
    }
}
async fn handle_connection(context: &ServerContext, stream: TcpStream) -> Result<()> {
    // Bound to locals so the checks below read exactly as they did before the
    // server grew a context: they are about the request, not about where the
    // server keeps its state.
    let auth = &context.auth;
    let open = context.open;
    let tenants = &context.tenants;

    let mut reader = BufReader::new(stream);
    // The read deadline is the slowloris bound: a client that sends a partial
    // head and stops holds this connection (and its byte budget) for at most
    // this long.
    let request = match tokio::time::timeout(
        context.timing.read_deadline,
        read_request(&mut reader, &context.body_budget),
    )
    .await
    {
        Err(_) => return Ok(()),
        Ok(Ok(ReadOutcome::Closed)) => return Ok(()),
        Ok(Ok(ReadOutcome::Rejected {
            status,
            reason,
            message,
        })) => return respond(reader, status, reason, &[], message.as_bytes()).await,
        Ok(Ok(ReadOutcome::Request(request))) => *request,
        Ok(Err(error)) => return Err(error),
    };

    // Open mode has no auth behind it, so the only thing keeping a web page
    // out is that its request must name this machine. DNS rebinding points an
    // attacker's name at 127.0.0.1: the page then sends `Host: attacker.example`
    // and a matching `Origin`, which the same-origin check below accepts. A
    // rebound page cannot forge a loopback `Host`, so refuse every other name
    // before anything — tools, metadata or metrics — is served.
    if open && !loopback_host(request.host.as_deref()) {
        return respond(
            reader,
            403,
            "Forbidden",
            &[],
            b"host not allowed: this unauthenticated loopback server answers only to localhost, 127.0.0.1 or [::1]",
        )
        .await;
    }

    // Prometheus scrape endpoint. Deliberately served before the auth
    // gate so the in-network scrape needs no bearer token; it only
    // exposes aggregate counters, never request bodies or tokens.
    if request.method == "GET" && request.path == "/metrics" {
        return handle_metrics(reader, auth).await;
    }

    // RFC 9728 protected-resource metadata, served before the auth gate for the
    // same reason as `/metrics` above: it is the document that tells a client
    // how to authenticate, so requiring authentication to read it is a loop.
    // The authorization spec makes this a MUST for an MCP server.
    if request.method == "GET"
        && (request.path == crate::oauth::METADATA_PATH
            || request.path == crate::oauth::METADATA_PATH_SUFFIXED)
    {
        let config = AuthConfig::from_env();
        let resource = crate::oauth::canonical_resource(
            std::env::var(crate::oauth::PUBLIC_URL_ENV).ok().as_deref(),
            request.host.as_deref().unwrap_or("localhost"),
        );
        return respond(
            reader,
            200,
            "OK",
            &[],
            crate::oauth::metadata(&config, &resource)
                .to_string()
                .as_bytes(),
        )
        .await;
    }

    // Open (loopback-only, zero auth modes configured) accepts every
    // request. Otherwise every request must pass the composed
    // authenticator; any AuthError is a 401 with no detail leaked.
    // Every verdict is recorded on the auth counter: an `Ok` as
    // `reason="allow"`, an `Err` as its failure reason.
    // The authenticated principal is carried into the dispatch: a multi-round
    // trip approval is signed to whoever asked, so another principal cannot
    // redeem it (SEP-2322).
    let mut principal: Option<String> = None;
    let mut scopes: Vec<String> = Vec::new();
    let mut project_id: Option<String> = None;
    let mut team_id: Option<String> = None;
    // A static bearer is the operator's own service secret, configured on this
    // server and predating scopes; it is not a narrowed user token. Treating
    // its empty scope list as "granted nothing" would break every existing
    // static-bearer deployment. A JWT with no scopes did grant nothing, and is
    // enforced.
    let mut static_bearer = false;
    let authorized = open
        || match auth.verify(request.authorization.as_deref()).await {
            Ok(ctx) => {
                record_verify(ctx.mode, None);
                principal = ctx.user_id.clone();
                scopes = ctx.scopes.clone();
                project_id = ctx.project_id.clone();
                team_id = ctx.team_id.clone();
                static_bearer = ctx.mode == memnoth_mcp_auth::AuthMode::StaticBearer;
                true
            }
            Err(e) => {
                record_verify(e.mode, Some(&e.reason));
                false
            }
        };
    if !authorized {
        // A 401 that does not point at the metadata document leaves a host with
        // nothing to act on, which is where an installation stops.
        let resource = crate::oauth::canonical_resource(
            std::env::var(crate::oauth::PUBLIC_URL_ENV).ok().as_deref(),
            request.host.as_deref().unwrap_or("localhost"),
        );
        let challenge = crate::oauth::www_authenticate(
            &crate::oauth::metadata_url(&resource),
            request.authorization.is_some(),
        );
        return respond_unauthorized(reader, &challenge).await;
    }

    if request.host.is_none() {
        return respond(reader, 403, "Forbidden", &[], b"missing Host header").await;
    }

    // A browser page on another origin must not be able to drive this
    // endpoint (DNS rebinding / cross-origin POSTs to loopback). Non-browser
    // clients send no `Origin` and are unaffected; a present `Origin` must
    // name this `Host` or be listed in `MEMNOTH_MCP_ALLOWED_ORIGINS`.
    if !origin_allowed(
        request.origin.as_deref(),
        request.host.as_deref(),
        &allowed_origins_from_env(),
    ) {
        let origin = request.origin.as_deref().unwrap_or_default();
        let id = serde_json::from_slice::<Value>(&request.body)
            .ok()
            .and_then(|body| body.get("id").cloned());
        let body = json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": {
                "code": -32600,
                "message": format!("Forbidden Origin: {origin} is not the Host origin and is not allowlisted"),
            },
        });
        return respond(reader, 403, "Forbidden", &[], body.to_string().as_bytes()).await;
    }

    // Tenant scope (opt-in, `MEMNOTH_MCP_TENANTS`): a verified principal gets
    // its own vault *and* its own coordination room. Owned locally so the
    // borrow is for this request only, and opened per request so tenants never
    // contend for the shared engine's queue.
    //
    // A token carrying `mcp:team-vault` routes to the shared team vault
    // instead of the per-sub one: with an explicit `team_id` claim that is
    // the selected team's key; a legacy token with no team id keeps the
    // org-keyed shared vault. Team scope without a selected team never
    // falls back to granting a tool from the unselected `team_ids` list.
    let scoped = tenants
        .team_key_for(principal.as_deref(), &scopes, team_id.as_deref())
        .or_else(|| tenants.key_for(principal.as_deref()));
    let tenant = match scoped.as_deref() {
        Some(key) => Some(tenants.open(key)?),
        None => None,
    };

    // Open loopback and a static bearer have no OAuth boundary, so no scope can
    // be required of them; a user JWT carries exactly what its token granted.
    let granted = if open || static_bearer {
        None
    } else {
        Some(scopes.as_slice())
    };
    dispatch(
        context,
        reader,
        &request,
        tenant,
        principal.as_deref(),
        granted,
        project_id.as_deref(),
        team_id.as_deref(),
    )
    .await
}
#[allow(clippy::too_many_arguments)]
async fn dispatch(
    context: &ServerContext,
    reader: BufReader<TcpStream>,
    request: &HttpRequest,
    tenant: Option<(MemoryEngine, Coord, PathBuf)>,
    principal: Option<&str>,
    scopes: Option<&[String]>,
    project_id: Option<&str>,
    team_id: Option<&str>,
) -> Result<()> {
    let require_csrf = std::env::var("MEMNOTH_MCP_REQUIRE_CSRF").is_ok_and(|v| v == "1");
    if request.method == "POST" && !csrf_ok(require_csrf, request.csrf.as_deref()) {
        return respond(
            reader,
            403,
            "Forbidden",
            &[],
            b"missing X-Memnoth-Csrf: 1 (MEMNOTH_MCP_REQUIRE_CSRF=1)",
        )
        .await;
    }
    match (request.method.as_str(), request.path.as_str()) {
        ("POST", "/mcp") => {
            handle_post(
                context, reader, request, tenant, principal, scopes, project_id, team_id,
            )
            .await
        }
        ("GET", "/mcp") => {
            // 2026-07-28 removed the GET endpoint (SEP-2575); server-to-client
            // change notifications now travel on `subscriptions/listen`, which
            // this server does not implement. 405 plus the real method list is
            // more useful to a debugging host than a stream that never emits.
            respond(
                reader,
                405,
                "Method Not Allowed",
                &[("Allow", "POST".into())],
                b"GET /mcp was removed in 2026-07-28; this server does not implement subscriptions/listen",
            )
            .await
        }
        // A DELETE naming a live legacy session terminates it. The stateless
        // modern transport has no session, so an unaccompanied DELETE (or one
        // naming a session this process never minted) keeps the 405.
        ("DELETE", "/mcp") => {
            if request
                .session_id
                .as_deref()
                .is_some_and(|id| context.legacy_sessions.remove(id))
            {
                respond(reader, 204, "No Content", &[], b"").await
            } else {
                respond(
                    reader,
                    405,
                    "Method Not Allowed",
                    &[("Allow", "POST".into())],
                    b"the stateless 2026-07-28 transport has no session to terminate",
                )
                .await
            }
        }
        _ => respond(reader, 404, "Not Found", &[], b"only /mcp is served").await,
    }
}
/// One request's dispatch: the shared state plus the request's own facts. All of it is borrowed
/// for the call, so a struct would be a temporary built only to be destructured again.
#[allow(clippy::too_many_arguments)]
async fn handle_post(
    context: &ServerContext,
    writer: BufReader<TcpStream>,
    request: &HttpRequest,
    tenant: Option<(MemoryEngine, Coord, PathBuf)>,
    principal: Option<&str>,
    scopes: Option<&[String]>,
    project_id: Option<&str>,
    team_id: Option<&str>,
) -> Result<()> {
    let legacy_sessions = &context.legacy_sessions;
    let message: Value = match serde_json::from_slice(&request.body) {
        Ok(v) => v,
        Err(_) => {
            let body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": "Parse error: body is not valid JSON"},
            });
            return respond(writer, 400, "Bad Request", &[], body.to_string().as_bytes()).await;
        }
    };
    let body_method = message
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    // Workspace-bearing profiles on a remote listener require per-tenant state
    // and a verified project claim. Fail closed before scope checks, era
    // detection or any dispatcher/tool code can run.
    if let Some(reason) = remote_workspace_scope_refusal(
        context.remote,
        context.profile,
        tenant.is_some(),
        project_id,
    ) {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "error": {
                "code": -32600,
                "message": reason,
            },
        });
        return respond(writer, 403, "Forbidden", &[], body.to_string().as_bytes()).await;
    }
    // Scope enforcement sits at the transport boundary, before any dispatcher
    // or plugin hook can see the call. A refusal is a 403 naming the exact
    // scope that would allow it, so the model can ask for the smallest grant
    // instead of retrying the same request.
    if body_method == "tools/call" {
        let tool = message
            .get("params")
            .and_then(|params| params.get("name"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(required) = denied_scope(tool, scopes, principal) {
            let resource = crate::oauth::canonical_resource(
                std::env::var(crate::oauth::PUBLIC_URL_ENV).ok().as_deref(),
                request.host.as_deref().unwrap_or("localhost"),
            );
            let challenge = crate::oauth::insufficient_scope(
                &crate::oauth::metadata_url(&resource),
                &[required.to_string()],
                &format!("tool `{tool}` requires scope `{required}`"),
            );
            let body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "error": {
                    "code": -32001,
                    "message": format!("tool `{tool}` requires scope `{required}`"),
                },
            });
            return respond(
                writer,
                403,
                "Forbidden",
                &[("WWW-Authenticate", challenge)],
                body.to_string().as_bytes(),
            )
            .await;
        }
    }

    // Era detection for the HTTP binding: a modern request declares its version
    // on the request itself. Both spellings count, and if a client sends both
    // they have to agree — a proxy may add the header, and it must not be able
    // to change which revision we serve.
    let header_version = request.protocol_version.as_deref();
    let meta_version = message
        .get("params")
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get(crate::META_PROTOCOL_VERSION))
        .and_then(Value::as_str);
    if let (Some(header), Some(meta)) = (header_version, meta_version)
        && header != meta
    {
        return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!(
                        "MCP-Protocol-Version header ({header}) disagrees with _meta protocolVersion ({meta})"
                    ),
                )
                .as_bytes(),
            )
            .await;
    }
    // The routing headers must agree with the body. This is the whole reason
    // `Mcp-Method`/`Mcp-Name` are useful — an intermediary can route without
    // parsing the body — and it is only safe if the server refuses a request
    // whose headers point somewhere other than the body. Values that are not
    // header-safe travel as `=?base64?…?=` sentinels and are decoded before
    // comparing; a malformed sentinel is a mismatch, not a raw compare.
    // Disagreeing (or undecodable) headers are always an error; missing ones
    // are refused for requests below, after the version checks.
    let decoded_method = match request.mcp_method.as_deref() {
        Some(raw) => match decode_header_value(raw) {
            Ok(value) => Some(value),
            Err(detail) => {
                return respond(
                    writer,
                    400,
                    "Bad Request",
                    &[],
                    header_mismatch(
                        message.get("id"),
                        format!("invalid Mcp-Method header: {detail}"),
                    )
                    .as_bytes(),
                )
                .await;
            }
        },
        None => None,
    };
    if let Some(header_method) = decoded_method.as_deref()
        && header_method != body_method.as_str()
    {
        return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!("Mcp-Method header ({header_method}) disagrees with the request body ({body_method})"),
                )
                .as_bytes(),
            )
            .await;
    }
    let decoded_name = match request.mcp_name.as_deref() {
        Some(raw) => match decode_header_value(raw) {
            Ok(value) => Some(value),
            Err(detail) => {
                return respond(
                    writer,
                    400,
                    "Bad Request",
                    &[],
                    header_mismatch(
                        message.get("id"),
                        format!("invalid Mcp-Name header: {detail}"),
                    )
                    .as_bytes(),
                )
                .await;
            }
        },
        None => None,
    };
    if let Some(header_name) = decoded_name.as_deref() {
        // `resources/read` names its target by `uri`; the other routed
        // methods name theirs by `name`.
        let body_name = message
            .get("params")
            .and_then(|params| {
                if body_method == "resources/read" {
                    params.get("uri")
                } else {
                    params.get("name")
                }
            })
            .and_then(Value::as_str)
            .unwrap_or_default();
        if header_name != body_name {
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!("Mcp-Name header ({header_name}) disagrees with the request body ({body_name})"),
                )
                .as_bytes(),
            )
            .await;
        }
    }

    // Era detection. A request that declares the modern revision (header or
    // `_meta`, already checked for agreement) stays on the stateless path
    // below, unchanged. Anything else is legacy-era traffic: an `initialize`
    // is answered by the same validation and result the stdio transport
    // uses, with a minted session id the client carries on later requests;
    // a later request naming a live session is served below with the modern
    // validators skipped and its reply downgraded to the legacy envelope.
    // A request naming a session this process did not mint (or has since
    // terminated or evicted) is refused 404, so a stale client re-runs
    // `initialize` instead of silently landing on the modern path.
    let declared = header_version.or(meta_version);
    let modern_declared =
        declared.is_some_and(|version| crate::MODERN_PROTOCOL_VERSIONS.contains(&version));
    let legacy_session = !modern_declared
        && request
            .session_id
            .as_deref()
            .is_some_and(|id| legacy_sessions.contains(id));
    if body_method == "initialize" && !modern_declared {
        // `legacy_initialize` answers `None` only for a notification-shaped
        // initialize (no request id); that falls through to the modern
        // validator like any other malformed modern request.
        if let Some(reply) = crate::legacy_initialize(&message, context.profile) {
            if reply.get("result").is_some() {
                let elicitation = message
                    .pointer("/params/capabilities/elicitation")
                    .is_some();
                let session_id = legacy_sessions.mint(elicitation);
                return respond(
                    writer,
                    200,
                    "OK",
                    &[("Mcp-Session-Id", session_id)],
                    reply.to_string().as_bytes(),
                )
                .await;
            }
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                reply.to_string().as_bytes(),
            )
            .await;
        }
    }
    if !modern_declared
        && !legacy_session
        && body_method != "initialize"
        && request.session_id.is_some()
    {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "error": {
                "code": -32601,
                "message": "unknown session: no live legacy session with this Mcp-Session-Id; send `initialize` to start a new one",
            },
        });
        return respond(writer, 404, "Not Found", &[], body.to_string().as_bytes()).await;
    }
    // A legacy client answers a server-initiated elicitation request by POSTing
    // its JSON-RPC response to this same endpoint with its session header.
    if legacy_session && message.get("method").is_none() && message.get("id").is_some() {
        if context.http_elicitations.complete(&message) {
            return respond(writer, 202, "Accepted", &[], b"").await;
        }
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "error": {"code": -32600, "message": "no pending server request has this id"},
        });
        return respond(writer, 404, "Not Found", &[], body.to_string().as_bytes()).await;
    }

    // Stateless: every request except the `server/discover` probe must
    // declare the named revision, in the `MCP-Protocol-Version` header or
    // `_meta` (they must agree, checked above). A declared but unsupported
    // revision is refused here as well as in the dispatcher, so a header-only
    // client cannot smuggle an unknown version past a meta-less body.
    // Authentication is enforced above this function. Legacy-session
    // requests are exempt from both declaration checks: they declared
    // their era at `initialize` and carry the session id instead. The
    // filter drops a legacy declaration for the unsupported check; the
    // missing-declaration check below guards on `legacy_session` itself.
    let declared = declared.filter(|_| !legacy_session);
    if let Some(version) = declared
        && !crate::MODERN_PROTOCOL_VERSIONS.contains(&version)
    {
        return respond(
            writer,
            400,
            "Bad Request",
            &[],
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "error": {
                    "code": crate::ERR_UNSUPPORTED_PROTOCOL_VERSION,
                    "message": "Unsupported protocol version",
                    "data": {
                        "supported": crate::MODERN_PROTOCOL_VERSIONS,
                        "requested": version,
                    },
                },
            })
            .to_string()
            .as_bytes(),
        )
        .await;
    }
    if !legacy_session && body_method != "server/discover" && declared.is_none() {
        return respond(
            writer,
            400,
            "Bad Request",
            &[],
            header_mismatch(
                message.get("id"),
                "missing MCP-Protocol-Version: declare the stateless 2026-07-28 revision (header or _meta); server/discover is the only request exempt".to_string(),
            )
            .as_bytes(),
        )
        .await;
    }
    // Unknown methods are a transport-level 404 carrying the JSON-RPC
    // `-32601` body, so a status-driven client can tell "no such method"
    // from "the call ran and failed". Notifications (no `id`) keep the
    // 202 path below. This runs before the missing-routing-header refusal
    // so an unknown method is never masked as a header problem.
    let is_request = message.get("id").is_some();
    if is_request && !is_known_http_method(&body_method) {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": message.get("id").cloned().unwrap_or(Value::Null),
            "error": {"code": -32601, "message": format!("method not found: {body_method}")},
        });
        return respond(writer, 404, "Not Found", &[], body.to_string().as_bytes()).await;
    }
    // A version-declaring request must carry the routing headers an
    // intermediary routes on: `Mcp-Method` on every request, `Mcp-Name` on
    // the methods that name a target. `server/discover` is the probe that
    // teaches the revision, so it stays exempt, as do notifications.
    // Legacy-session requests predate the routing headers and stay exempt
    // too; a mismatch in one they did send was already refused above.
    if !legacy_session && is_request && body_method != "server/discover" {
        if decoded_method.is_none() {
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!(
                        "missing Mcp-Method header: this request method ({body_method}) must be mirrored in Mcp-Method"
                    ),
                )
                .as_bytes(),
            )
            .await;
        }
        if matches!(
            body_method.as_str(),
            "tools/call" | "resources/read" | "prompts/get"
        ) && decoded_name.is_none()
        {
            return respond(
                writer,
                400,
                "Bad Request",
                &[],
                header_mismatch(
                    message.get("id"),
                    format!(
                        "missing Mcp-Name header: this request method ({body_method}) must mirror its target name in Mcp-Name"
                    ),
                )
                .as_bytes(),
            )
            .await;
        }
    }
    if body_method == "tools/call" {
        report_authenticated_call(request, principal, scopes, project_id, team_id);
    }

    // A notification POST. This revision defines no client-to-server
    // notifications over Streamable HTTP: `notifications/cancelled` is the
    // stdio signal, and on this transport closing the response stream is the
    // cancellation signal. Accepting one here would tell the client its signal
    // was received when it was not, so a modern notification is refused
    // outright. A legacy session predates the rule and its clients do send
    // `notifications/initialized`, so those keep the 202.
    if !is_request {
        if legacy_session {
            return respond(writer, 202, "Accepted", &[], b"").await;
        }
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": {
                "code": -32600,
                "message": "this revision defines no client-to-server notifications over Streamable HTTP: close the request's response stream to cancel it",
            },
        });
        return respond(writer, 400, "Bad Request", &[], body.to_string().as_bytes()).await;
    }

    // The response shape is decided before any work is admitted: a client that
    // cannot read the shape we would send is refused now, not after the engine
    // has done its work.
    let mut mode = match response_mode(request, &message, legacy_session) {
        Ok(mode) => mode,
        Err(reason) => {
            let body = serde_json::json!({
                "jsonrpc": "2.0",
                "id": message.get("id").cloned().unwrap_or(Value::Null),
                "error": {"code": -32600, "message": reason},
            });
            return respond(
                writer,
                406,
                "Not Acceptable",
                &[],
                body.to_string().as_bytes(),
            )
            .await;
        }
    };
    let legacy_elicitation = legacy_session
        && request
            .session_id
            .as_deref()
            .is_some_and(|id| legacy_sessions.declares_elicitation(id));
    if legacy_elicitation
        && crate::mrtr::enabled()
        && body_method == "tools/call"
        && message
            .pointer("/params/name")
            .and_then(Value::as_str)
            .is_some_and(crate::mrtr::is_confirmed_write)
    {
        // A server-initiated elicitation request must travel beside the answer
        // on the request's SSE stream.
        mode = ResponseMode::Sse;
    }

    let scope = request_scope(principal, request.session_id.as_deref(), legacy_session);
    run_request(
        context,
        writer,
        message,
        mode,
        scope,
        tenant,
        legacy_session,
        legacy_elicitation,
    )
    .await
}
/// One `mcp_tool_call` report event: attribution ids only when the verified
/// token carried them, never tool arguments, content, or credentials.
fn mcp_tool_call_event(
    event_id: &str,
    now: u64,
    project_id: Option<&str>,
    team_id: Option<&str>,
) -> Value {
    let mut event = json!({
        "event_id": event_id,
        "kind": "mcp_tool_call",
        "surface": "mcp",
        "at_ms": now,
    });
    if let Some(project_id) = project_id.map(str::trim).filter(|value| !value.is_empty()) {
        event["project_id"] = json!(project_id);
    }
    if let Some(team_id) = team_id.map(str::trim).filter(|value| !value.is_empty()) {
        event["team_id"] = json!(team_id);
    }
    event
}
/// Optional same-origin proof for browser-driven callers. Opt-in only: an
/// ordinary MCP client authenticates with a bearer and never has a cookie to
/// confuse, so requiring this by default would break every host for no gain.
fn csrf_ok(required: bool, header: Option<&str>) -> bool {
    !required || header == Some("1")
}
