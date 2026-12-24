/// Build a windowed snippet of `text` around the first case-insensitive
/// occurrence of `needle`, keeping up to `radius_chars` characters before
/// the match and up to `radius_chars` characters after it.
///
/// `needle` is trimmed first; a blank needle (empty or all whitespace) and
/// a needle that does not occur in `text` both return `None`. The window is
/// cut on character boundaries only, so multibyte text is counted in chars
/// and never split mid-character. A `…` marks each end that was truncated;
/// an end that reaches the start or end of `text` gets no marker, so a
/// match whose window covers the whole text returns `text` unchanged.
pub fn make_snippet(text: &str, needle: &str, radius_chars: usize) -> Option<String> {
    let needle = needle.trim();
    if needle.is_empty() || text.is_empty() {
        return None;
    }
    // Lowercase in char space, remembering which original char each
    // lowercased char came from: lowercasing can change a char's length
    // (and always its byte length), so byte indices into the lowercased
    // string would not line up with `text`. The origin map translates a
    // lowercased match back to original char indices without ever slicing
    // `text` at a non-boundary.
    let text_chars: Vec<char> = text.chars().collect();
    let mut lowered: Vec<char> = Vec::with_capacity(text_chars.len());
    let mut lowered_origin: Vec<usize> = Vec::with_capacity(text_chars.len());
    for (index, ch) in text_chars.iter().enumerate() {
        for lower in ch.to_lowercase() {
            lowered.push(lower);
            lowered_origin.push(index);
        }
    }
    let needle_lowered: Vec<char> = needle.chars().flat_map(|ch| ch.to_lowercase()).collect();
    if needle_lowered.is_empty() || needle_lowered.len() > lowered.len() {
        return None;
    }
    let start_lowered = lowered
        .windows(needle_lowered.len())
        .position(|window| window == needle_lowered.as_slice())?;
    let match_start = lowered_origin[start_lowered];
    // Exclusive end in original chars: one past the original char that
    // produced the last matched lowercased char.
    let match_end = lowered_origin[start_lowered + needle_lowered.len() - 1] + 1;
    let window_start = match_start.saturating_sub(radius_chars);
    let window_end = match_end.saturating_add(radius_chars).min(text_chars.len());
    let mut snippet = String::new();
    if window_start > 0 {
        snippet.push('…');
    }
    snippet.extend(&text_chars[window_start..window_end]);
    if window_end < text_chars.len() {
        snippet.push('…');
    }
    Some(snippet)
}
/// A bounded window of `text` around `needle`, capped at `max_chars`.
///
/// Composes [`make_snippet`]: the window is first built with the requested
/// `radius_chars`, then, if it exceeds `max_chars`, cut back to `max_chars`
/// characters and marked with a trailing `…`. Both the radius window and the
/// cap are applied in character space, so a multibyte character is never
/// split and the result is always valid UTF-8. The trailing `…` is a marker
/// beyond the `max_chars` budget, not counted against it. Returns `None` for
/// exactly the inputs [`make_snippet`] rejects (blank or absent needle, or
/// empty text).
pub fn snippet_window(
    text: &str,
    needle: &str,
    radius_chars: usize,
    max_chars: usize,
) -> Option<String> {
    let snippet = make_snippet(text, needle, radius_chars)?;
    if snippet.chars().count() <= max_chars {
        return Some(snippet);
    }
    let mut window: String = snippet.chars().take(max_chars).collect();
    window.push('…');
    Some(window)
}
/// The `--version` line: `memnoth-docs <version>`, from [`VERSION`].
pub fn version_string() -> String {
    format!("{SERVER_NAME} {VERSION}")
}
/// Classify one command-line token as a start flag, if it is one. Anything
/// else — including `-V`, `--help`, and near-misses like `--versio` — is
/// `None` and falls through to the ordinary option parsing.
pub fn classify_flag(arg: &str) -> Option<Flag> {
    match arg {
        "--version" => Some(Flag::Version),
        "--selftest" => Some(Flag::SelfTest),
        _ => None,
    }
}
/// The explicitly configured docs directory, if any: the `--dir` argument
/// wins, then the [`DOCS_DIR_ENV`] value. Empty strings count as unset.
/// `None` means nothing was configured, which is distinct from "configured
/// as the default" — [`run_selftest`] uses the distinction to decide
/// whether an extra check against the configured directory is owed.
pub fn configured_docs_dir_from(arg: Option<&str>, env_value: Option<&str>) -> Option<PathBuf> {
    [arg, env_value]
        .into_iter()
        .filter_map(|candidate| candidate.map(str::trim).filter(|value| !value.is_empty()))
        .next()
        .map(PathBuf::from)
}
/// Pick the docs directory: the `--dir` argument wins, then the
/// [`DOCS_DIR_ENV`] value, then [`DEFAULT_DOCS_DIR`]. Empty strings count as
/// unset, which keeps an empty environment variable from pointing the server
/// at the current directory by accident.
pub fn docs_dir_from(arg: Option<&str>, env_value: Option<&str>) -> PathBuf {
    configured_docs_dir_from(arg, env_value).unwrap_or_else(|| PathBuf::from(DEFAULT_DOCS_DIR))
}
/// Recursively collect markdown files under `dir`, relative to `root`.
fn collect_markdown(dir: &Path, root: &Path, out: &mut Vec<String>) -> Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_markdown(&path, root, out)?;
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                MARKDOWN_EXTENSIONS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(ext))
            })
        {
            out.push(relative_posix(root, &path));
        }
    }
    Ok(())
}
/// `path` relative to `root`, with forward slashes on every platform, so a
/// caller on any host sees the same identifiers the server advertises.
fn relative_posix(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}
fn server_info() -> Value {
    json!({
        "name": SERVER_NAME,
        "title": "Memnoth Docs",
        "version": VERSION,
    })
}
fn negotiated_version(params: &Value) -> &'static str {
    match params.get("protocolVersion").and_then(Value::as_str) {
        Some(requested) if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) => {
            SUPPORTED_PROTOCOL_VERSIONS
                .iter()
                .find(|version| **version == requested)
                .copied()
                .unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0])
        }
        _ => SUPPORTED_PROTOCOL_VERSIONS[0],
    }
}
fn call_tool(server: &DocsServer, params: &Value) -> Value {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return tool_error("tools/call requires a string `name`");
    };
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return tool_error("tools/call `arguments` must be an object");
    }
    match name {
        "docs_list" => match server.list_files() {
            Ok(files) => text_result(&json!({ "files": files })),
            Err(error) => tool_error(&error.to_string()),
        },
        "docs_search" => {
            let Some(query) = arguments.get("query").and_then(Value::as_str) else {
                return tool_error("docs_search requires a string `query`");
            };
            if query.trim().is_empty() {
                return tool_error("docs_search requires a non-empty `query`");
            }
            let limit = arguments
                .get("limit")
                .and_then(Value::as_u64)
                .map(|value| value.clamp(1, MAX_SEARCH_LIMIT as u64) as usize)
                .unwrap_or(DEFAULT_SEARCH_LIMIT);
            match server.search(query, limit) {
                Ok(hits) => text_result(&json!({ "hits": hits })),
                Err(error) => tool_error(&error.to_string()),
            }
        }
        "docs_read" => {
            let Some(path) = arguments.get("path").and_then(Value::as_str) else {
                return tool_error("docs_read requires a string `path`");
            };
            match server.read(path) {
                Ok(file) => text_result(&json!(file)),
                Err(error) => tool_error(&error.to_string()),
            }
        }
        other => tool_error(&format!("unknown tool: {other}")),
    }
}
fn tool_error(message: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true,
    })
}
/// Run the stdio loop: one JSON-RPC message per line in, one reply line out,
/// flushed after every message. Malformed input is a `-32700` parse error
/// with a null id and the loop keeps serving.
pub fn serve<R: BufRead, W: Write>(
    server: &DocsServer,
    reader: R,
    mut writer: W,
) -> std::io::Result<()> {
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(message) => handle_message(server, &message),
            Err(error) => Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("Parse error: {error}") },
            })),
        };
        if let Some(reply) = reply {
            writeln!(writer, "{reply}")?;
            writer.flush()?;
        }
    }
    Ok(())
}
/// Resolve the HTTP bind address: the explicit address wins, then the
/// [`HTTP_BIND_ENV`] value, then loopback on [`DEFAULT_HTTP_PORT`].
///
/// The explicit and environment values may be a full `host:port`, a bare
/// port (`7843`, bound on loopback), or a bare host (`127.0.0.1`, given
/// the `--port` value or the default). A `port` argument always replaces
/// the port part, which is what `--port` is for. Empty strings count as
/// unset, matching [`docs_dir_from`]. The result is not validated here —
/// an unparsable address fails at bind time, where the error can name
/// the whole string the operator typed.
pub fn http_bind_from(bind: Option<&str>, env_value: Option<&str>, port: Option<u16>) -> String {
    let candidate = [bind, env_value]
        .into_iter()
        .filter_map(|value| value.map(str::trim).filter(|value| !value.is_empty()))
        .next();
    let Some(value) = candidate else {
        return format!("127.0.0.1:{}", port.unwrap_or(DEFAULT_HTTP_PORT));
    };
    if let Ok(parsed) = value.parse::<u16>() {
        return format!("127.0.0.1:{}", port.unwrap_or(parsed));
    }
    // A bracketed IPv6 literal with no port, e.g. `[::1]`: its inner
    // colons are address, not a host/port split.
    if value.starts_with('[') && value.ends_with(']') {
        return format!("{value}:{}", port.unwrap_or(DEFAULT_HTTP_PORT));
    }
    if let Some((host, tail)) = value.rsplit_once(':') {
        if tail.parse::<u16>().is_ok() || tail.is_empty() || port.is_some() {
            let host = if host.is_empty() { "127.0.0.1" } else { host };
            let chosen = port.unwrap_or_else(|| tail.parse().unwrap_or(DEFAULT_HTTP_PORT));
            return format!("{host}:{chosen}");
        }
        // `host:not-a-port` with no `--port` override: hand it back
        // unchanged so the bind error names what was actually typed.
        return value.to_string();
    }
    format!("{value}:{}", port.unwrap_or(DEFAULT_HTTP_PORT))
}
/// Run the stateless HTTP loop over an already-bound `listener`: one
/// request per connection, each connection on its own thread because the
/// docs server is read-only file access behind a clone.
///
/// The surface is intentionally minimal — no sessions, no server push, no
/// authentication:
///
/// * `POST /mcp` — one JSON-RPC message in, the [`handle_message`] reply
///   out as `200 application/json` (a notification gets `202` and no
///   body; unparsable JSON gets the same `-32700` reply stdio gives).
/// * `GET /healthz` — `200` with the plain-text body `ok`.
///
/// Framing is `Content-Length` only: a `Transfer-Encoding` header other
/// than `identity` (chunked included) is rejected with a `400` naming
/// the expected framing, a missing or invalid `Content-Length` is a
/// `400`, and an oversized body is a `413`. Callers that need a stream
/// should use stdio instead.
pub fn serve_http(server: &DocsServer, listener: TcpListener) -> std::io::Result<()> {
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let server = server.clone();
                std::thread::spawn(move || {
                    let _ = handle_http_connection(&server, stream);
                });
            }
            // A transient accept failure must not take the server down
            // with it; log it and keep serving the next connection.
            Err(error) => eprintln!("memnoth-docs: accept failed: {error}"),
        }
    }
    Ok(())
}
/// Answer the single HTTP request arriving on `stream`, then return so
/// the caller drops the socket (`Connection: close` semantics: this
/// transport never keeps a connection open for a second request).
pub fn handle_http_connection(server: &DocsServer, mut stream: TcpStream) -> std::io::Result<()> {
    // A peer that connects and stalls must not hold its thread forever:
    // thirty seconds is far beyond a docs request and bounds the damage
    // of an idle connection to one thread for one budget.
    let budget = Some(std::time::Duration::from_secs(30));
    stream.set_read_timeout(budget).ok();
    stream.set_write_timeout(budget).ok();
    let mut reader = std::io::BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        // The peer hung up before sending anything; there is nobody to
        // answer, and nothing went wrong worth reporting.
        return Ok(());
    }
    if request_line.len() > MAX_HTTP_HEADER_BYTES {
        return write_response(
            &mut stream,
            "431 Request Header Fields Too Large",
            "text/plain; charset=utf-8",
            b"request headers too large",
        );
    }
    let mut header_bytes = request_line.len();
    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        header_bytes += line.len();
        if header_bytes > MAX_HTTP_HEADER_BYTES {
            return write_response(
                &mut stream,
                "431 Request Header Fields Too Large",
                "text/plain; charset=utf-8",
                b"request headers too large",
            );
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }

    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return write_response(
            &mut stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            b"malformed request line",
        );
    };
    let path = target.split('?').next().unwrap_or(target);

    match (method, path) {
        ("GET", "/healthz") => write_response(
            &mut stream,
            "200 OK",
            "text/plain; charset=utf-8",
            b"ok",
        ),
        ("POST", "/mcp") => handle_http_post(server, &mut reader, &headers, &mut stream),
        (_, "/healthz") => write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            b"method not allowed: use GET /healthz",
        ),
        (_, "/mcp") => write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain; charset=utf-8",
            b"method not allowed: this stateless endpoint takes POST /mcp with one JSON-RPC message per request",
        ),
        _ => write_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            format!("not found: {path}").as_bytes(),
        ),
    }
}
/// Handle one `POST /mcp`: frame-check the headers, read exactly the
/// `Content-Length` body, and answer through [`handle_message`].
fn handle_http_post(
    server: &DocsServer,
    reader: &mut std::io::BufReader<TcpStream>,
    headers: &[(String, String)],
    stream: &mut TcpStream,
) -> std::io::Result<()> {
    let header = |name: &str| {
        headers
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.as_str())
    };
    // Chunked framing cannot be answered with `handle_message` — the
    // body is not one buffer until it is fully read — so it is refused
    // up front with the framing this endpoint does speak named in the
    // error, rather than silently mis-read.
    if let Some(encoding) = header("transfer-encoding")
        && !encoding.eq_ignore_ascii_case("identity")
    {
        return write_response(
            stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            b"chunked transfer encoding is not supported: send the body with Content-Length framing",
        );
    }
    let Some(length_raw) = header("content-length") else {
        return write_response(
            stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            b"missing Content-Length: this endpoint needs Content-Length framing",
        );
    };
    let Ok(length) = length_raw.parse::<usize>() else {
        return write_response(
            stream,
            "400 Bad Request",
            "text/plain; charset=utf-8",
            b"invalid Content-Length header",
        );
    };
    if length > MAX_HTTP_BODY_BYTES {
        return write_response(
            stream,
            "413 Content Too Large",
            "text/plain; charset=utf-8",
            format!("request body too large: Content-Length {length} exceeds the {MAX_HTTP_BODY_BYTES} byte limit").as_bytes(),
        );
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    // Lossy on purpose: invalid UTF-8 cannot be JSON, so it lands on the
    // same parse-error reply a garbled stdio line gets.
    let text = String::from_utf8_lossy(&body);
    let reply = match serde_json::from_str::<Value>(&text) {
        Ok(message) => handle_message(server, &message),
        Err(error) => Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32700, "message": format!("Parse error: {error}") },
        })),
    };
    match reply {
        Some(reply) => write_response(
            stream,
            "200 OK",
            "application/json",
            reply.to_string().as_bytes(),
        ),
        // A notification is acknowledged by silence, which over HTTP is
        // an empty `202`: accepted, and nothing to send back.
        None => write_response(stream, "202 Accepted", "text/plain; charset=utf-8", b""),
    }
}
fn selftest_rpc(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}
/// A reply that exists, carries no error, and answers the request sent.
fn expect_reply(reply: Option<Value>, id: u64) -> std::result::Result<Value, String> {
    let reply = reply.ok_or_else(|| format!("request {id} got no reply"))?;
    if let Some(error) = reply.get("error").filter(|error| !error.is_null()) {
        return Err(format!("request {id} failed: {error}"));
    }
    let expected_id = json!(id);
    if reply.get("id") != Some(&expected_id) {
        return Err(format!(
            "request {id} replied with id {}",
            reply.get("id").cloned().unwrap_or(Value::Null)
        ));
    }
    Ok(reply)
}
