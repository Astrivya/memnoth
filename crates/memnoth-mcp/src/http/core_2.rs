fn allowed_origins_from_env() -> Vec<String> {
    match std::env::var("MEMNOTH_MCP_ALLOWED_ORIGINS") {
        Ok(value) => parse_allowed_origins(&value),
        Err(_) => Vec::new(),
    }
}
/// The authority of an origin or `Host` value, lowercased, with any
/// userinfo and a default port removed. `None` when there is no authority
/// (for example the opaque origin `null`, which never matches).
fn normalized_authority(value: &str, scheme: Option<&str>) -> Option<String> {
    let authority = match value.split_once("://") {
        Some((_, rest)) => rest.split('/').next().unwrap_or_default(),
        None => value.split('/').next().unwrap_or_default(),
    };
    let authority = authority.rsplit('@').next().unwrap_or_default().trim();
    if authority.is_empty() {
        return None;
    }
    let mut authority = authority.to_ascii_lowercase();
    if let Some(stripped) = authority.strip_suffix('.') {
        authority = stripped.to_string();
    }
    let default_ports: &[&str] = match scheme {
        Some("http") => &[":80"],
        Some("https") => &[":443"],
        // A bare `Host` carries no scheme; either default port is noise.
        _ => &[":80", ":443"],
    };
    for default_port in default_ports {
        if let Some(stripped) = authority.strip_suffix(default_port) {
            // Only strip a default port when something precedes it.
            if !stripped.is_empty() {
                authority = stripped.to_string();
            }
        }
    }
    Some(authority)
}
/// Whether a `Host` header names this machine by a loopback name:
/// `localhost`, an IPv4 address in `127.0.0.0/8`, or `[::1]`, each with or
/// without a port. A missing `Host` is refused: HTTP/1.0 may omit it, a
/// rebinding attack cannot, so refusing costs nothing. Mirrors the guard
/// `mn serve` applies (`src/serve.rs`).
fn loopback_host(host: Option<&str>) -> bool {
    let Some(host) = host.map(str::trim).filter(|h| !h.is_empty()) else {
        return false;
    };
    let name = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, port)) if port.is_empty() || port.starts_with(':') => inner,
            _ => return false,
        }
    } else {
        match host.rsplit_once(':') {
            Some((head, port)) if port.chars().all(|c| c.is_ascii_digit()) => head,
            _ => host,
        }
    };
    name.eq_ignore_ascii_case("localhost")
        || name == "::1"
        || name.eq_ignore_ascii_case("0:0:0:0:0:0:0:1")
        || name.strip_prefix("127.").is_some_and(|rest| {
            let parts: Vec<&str> = rest.split('.').collect();
            parts.len() == 3 && parts.iter().all(|part| part.parse::<u8>().is_ok())
        })
}
/// Whether a request's `Origin` may drive this endpoint.
///
/// Absent `Origin` means a non-browser client and is always allowed. A
/// present `Origin` must either be listed in `allowed` (full origin or
/// bare authority) or its authority must equal the `Host` authority, which
/// is the same-origin case (`http://localhost:7842` against
/// `Host: localhost:7842`). Anything else — cross-origin pages, opaque
/// `null` origins, unparseable values, a missing `Host` — is refused.
fn origin_allowed(origin: Option<&str>, host: Option<&str>, allowed: &[String]) -> bool {
    let Some(origin) = origin.map(str::trim).filter(|o| !o.is_empty()) else {
        return true;
    };
    let origin = origin.trim_end_matches('/');
    let (scheme, _) = origin
        .split_once("://")
        .map(|(scheme, rest)| (scheme.to_ascii_lowercase(), rest))
        .unwrap_or_default();
    let scheme = if scheme.is_empty() {
        None
    } else {
        Some(scheme.as_str())
    };
    let Some(authority) = normalized_authority(origin, scheme) else {
        return false;
    };
    for entry in allowed {
        let entry = entry.trim().trim_end_matches('/');
        if entry.is_empty() {
            continue;
        }
        let (entry_scheme, _) = entry
            .split_once("://")
            .map(|(scheme, rest)| (scheme.to_ascii_lowercase(), rest))
            .unwrap_or_default();
        let entry_scheme = if entry_scheme.is_empty() {
            None
        } else {
            Some(entry_scheme.as_str())
        };
        if let Some(entry_authority) = normalized_authority(entry, entry_scheme)
            && entry_authority == authority
            && (entry_scheme.is_none() || entry_scheme == scheme)
        {
            return true;
        }
    }
    match host.and_then(|host| normalized_authority(host.trim(), None)) {
        Some(host_authority) => host_authority == authority,
        None => false,
    }
}
/// The scope that would allow this call, when the presented token lacks it.
///
/// `None` means there is nothing to refuse: an unknown tool (the dispatcher
/// reports it), or a transport with no OAuth boundary (`scopes == None`,
/// which is stdio, open loopback and the static bearer). On an authenticated
/// transport a known read tool still needs a read grant — `mcp:read` or
/// `mcp:write` — and a mutating tool needs its exact scope. `Some(scope)` is
/// a refusal that names the smallest grant that fixes it.
fn denied_scope(
    tool: &str,
    scopes: Option<&[String]>,
    principal: Option<&str>,
) -> Option<&'static str> {
    // Team tools read a shared vault. A static bearer has no per-user identity,
    // so "which teammate did this?" would be unanswerable; refuse fail-closed
    // even when a long-lived token carries the scope. This gate is stricter
    // than the read grant below, and the mint pairs the team scope with
    // `mcp:read`, so it stays the only check these two tools need.
    if matches!(tool, "mem_search_team" | "vault_asof_team") {
        let granted = scopes?;
        return (principal.is_none() || !granted.iter().any(|scope| scope == TEAM_VAULT_SCOPE))
            .then_some(TEAM_VAULT_SCOPE);
    }
    let granted = scopes?;
    if let Some(required) = crate::required_scope(tool) {
        return (!granted.iter().any(|scope| scope == required)).then_some(required);
    }
    // No mutating scope: a registered read-only tool, the `kg_more` hatch
    // that reaches read tools by name, or a name nothing owns. Only the
    // first two are this gate's business — an unknown tool is the
    // dispatcher's error to report, not a scope refusal.
    let is_known_read = crate::is_registered_tool(tool) || tool == "kg_more";
    if is_known_read
        && !granted
            .iter()
            .any(|scope| matches!(scope.as_str(), "mcp:read" | "mcp:write"))
    {
        return Some("mcp:read");
    }
    None
}
/// Methods the dispatcher (`handle_message_for_profile`) implements.
/// Mirrors its match arms; the `-32601` mapping in `handle_post` is the
/// safety net if this list and the dispatcher ever drift apart.
fn is_known_http_method(method: &str) -> bool {
    matches!(
        method,
        "ping"
            | "server/discover"
            | "tools/list"
            | "tools/call"
            | "prompts/list"
            | "prompts/get"
            | "completion/complete"
            | "resources/list"
            | "resources/templates/list"
            | "resources/read"
            | "tasks/get"
            | "tasks/update"
            | "tasks/cancel"
    )
}
/// Decode a routing-header value. Values that are not header-safe travel
/// as `=?base64?…?=` sentinels; everything else is used verbatim. A
/// malformed or undecodable sentinel is an error the caller reports as a
/// header mismatch — never a raw comparison that quietly disagrees.
fn decode_header_value(value: &str) -> std::result::Result<String, String> {
    let value = value.trim();
    if value.len() < 11 || !value.to_ascii_lowercase().starts_with("=?base64?") {
        return Ok(value.to_string());
    }
    if !value.ends_with("?=") {
        return Err("malformed =?base64?…?= sentinel (missing closing ?=)".to_string());
    }
    let payload = &value[9..value.len() - 2];
    let bytes = base64_decode(payload)?;
    String::from_utf8(bytes).map_err(|_| "sentinel payload is not valid UTF-8".to_string())
}
/// Standard-alphabet Base64, padding optional on input (conforming senders
/// pad; a short final group without padding is unambiguous). Implemented
/// here because this crate carries no Base64 dependency for one header.
fn base64_decode(input: &str) -> std::result::Result<Vec<u8>, String> {
    if input.is_empty() {
        return Err("empty base64 payload".to_string());
    }
    let bytes = input.as_bytes();
    let mut end = bytes.len();
    let mut padding = 0usize;
    while end > 0 && bytes[end - 1] == b'=' {
        padding += 1;
        end -= 1;
    }
    if padding > 2 {
        return Err("too much base64 padding".to_string());
    }
    if bytes[..end].contains(&b'=') {
        return Err("misplaced base64 padding".to_string());
    }
    if padding > 0 && !bytes.len().is_multiple_of(4) {
        return Err("padded base64 length is not a multiple of 4".to_string());
    }
    let data = &bytes[..end];
    if data.len() % 4 == 1 {
        return Err("invalid base64 length".to_string());
    }
    // Canonical padding: one `=` completes a 3-char group, two complete a
    // 2-char group; unpadded input may end in either short group.
    let rem = data.len() % 4;
    if (padding == 1 && rem != 3) || (padding == 2 && rem != 2) {
        return Err("base64 padding does not match the payload length".to_string());
    }
    fn val(byte: u8) -> std::result::Result<u32, String> {
        match byte {
            b'A'..=b'Z' => Ok(u32::from(byte - b'A')),
            b'a'..=b'z' => Ok(u32::from(byte - b'a') + 26),
            b'0'..=b'9' => Ok(u32::from(byte - b'0') + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            other => Err(format!("invalid base64 character {:?}", other as char)),
        }
    }
    let mut out = Vec::with_capacity(data.len() * 3 / 4 + 3);
    let (groups, remainder) = data.as_chunks::<4>();
    for group in groups {
        let n = (val(group[0])? << 18)
            | (val(group[1])? << 12)
            | (val(group[2])? << 6)
            | val(group[3])?;
        out.push((n >> 16) as u8);
        out.push((n >> 8) as u8);
        out.push(n as u8);
    }
    match remainder {
        [] => {}
        [a, b] => {
            let n = (val(*a)? << 18) | (val(*b)? << 12);
            out.push((n >> 16) as u8);
        }
        [a, b, c] => {
            let n = (val(*a)? << 18) | (val(*b)? << 12) | (val(*c)? << 6);
            out.push((n >> 16) as u8);
            out.push((n >> 8) as u8);
        }
        _ => return Err("invalid base64 length".to_string()),
    }
    Ok(out)
}
/// A JSON-RPC error for a request whose headers disagree with its body.
///
/// `HeaderMismatch` is reserved at `-32020` by the 2026-07-28 error-code
/// allocation (the MCP half of the server-error range, `-32020..-32099`).
/// It travels with HTTP `400` — the status-keyed era detection modern
/// clients run depends on a mismatch never looking like transport success.
fn header_mismatch(id: Option<&Value>, detail: String) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id.cloned().unwrap_or(Value::Null),
        "error": {
            "code": crate::ERR_HEADER_MISMATCH,
            "message": "Header mismatch",
            "data": {"detail": detail},
        },
    })
    .to_string()
}
/// 401 with an RFC 6750 / RFC 9728 challenge. The challenge is built by the
/// caller because it needs the request's host to name the metadata document,
/// and a bare `Bearer` would be a dead end for a client that has no token yet.
async fn respond_unauthorized<W>(writer: W, challenge: &str) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    respond(
        writer,
        401,
        "Unauthorized",
        &[("WWW-Authenticate", challenge.to_string())],
        b"missing or invalid bearer token",
    )
    .await
}
async fn respond<W>(
    mut writer: W,
    status: u16,
    reason: &str,
    headers: &[(&str, String)],
    body: &[u8],
) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut response = format!("HTTP/1.1 {status} {reason}\r\n");
    // Default to JSON; callers may pass their own Content-Type (the
    // /metrics endpoint serves text/plain exposition).
    if !headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("content-type"))
    {
        response.push_str("Content-Type: application/json\r\n");
    }
    response.push_str("Connection: close\r\n");
    for (name, value) in headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
    writer.write_all(response.as_bytes()).await?;
    writer.write_all(body).await?;
    writer.flush().await?;
    Ok(())
}
/// `GET /metrics` — Prometheus text exposition. Refreshes the JWKS
/// cache-size gauge from the live verifier (only RS256 modes report a
/// cache), then renders the auth counters. 204 when the metric registry
/// is empty (prometheus feature disabled in the binary).
async fn handle_metrics<W>(writer: W, auth: &SharedAuthenticator) -> Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    if let Some(entries) = auth.jwks_cache_entries() {
        set_jwks_cache_entries(entries);
    }
    let body = render_metrics();
    if body.is_empty() {
        return respond(writer, 204, "No Content", &[], b"").await;
    }
    respond(
        writer,
        200,
        "OK",
        &[(
            "Content-Type",
            "text/plain; version=0.0.4; charset=utf-8".into(),
        )],
        body.as_bytes(),
    )
    .await
}
