use super::*;
use serde_json::json;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;

/// A docs tree with a secret sitting next to it, outside the root:
/// `base/docs/guide.md`, `base/docs/sub/notes.md`, `base/secret.md`.
struct Fixture {
    _base: tempfile::TempDir,
    docs: PathBuf,
}

fn fixture() -> Fixture {
    let base = tempfile::tempdir().unwrap();
    let docs = base.path().join("docs");
    fs::create_dir_all(docs.join("sub")).unwrap();
    fs::write(
        docs.join("guide.md"),
        "# Guide\nInstall the tool, then run serve.\nThe serve command reads one docs tree.\n",
    )
    .unwrap();
    fs::write(
        docs.join("sub").join("notes.md"),
        "# Notes\nserve serve serve, said the note.\nA single serve here.\n",
    )
    .unwrap();
    fs::write(
        base.path().join("secret.md"),
        "# Secret\noutside the tree\n",
    )
    .unwrap();
    Fixture { _base: base, docs }
}

fn server() -> (Fixture, DocsServer) {
    let fixture = fixture();
    let server = DocsServer::new(fixture.docs.clone());
    (fixture, server)
}

#[test]
fn list_returns_relative_markdown_paths() {
    let (_fixture, server) = server();
    assert_eq!(
        server.list_files().unwrap(),
        vec!["guide.md".to_string(), "sub/notes.md".to_string()]
    );
}

#[test]
fn search_finds_and_ranks_by_occurrence_count() {
    let (_fixture, server) = server();
    let hits = server.search("serve", 20).unwrap();
    // notes.md line 2 has three occurrences, so it outranks every other hit.
    assert_eq!(hits[0].path, "sub/notes.md");
    assert_eq!(hits[0].line, 2);
    assert_eq!(hits[0].score, 3);
    assert!(hits[0].snippet.contains("serve serve serve"));
    assert!(
        hits.iter()
            .any(|hit| hit.path == "guide.md" && hit.line == 2)
    );
    // Ranked means non-increasing scores from here on.
    assert!(hits.windows(2).all(|pair| pair[0].score >= pair[1].score));
}

#[test]
fn search_is_case_insensitive_and_multi_term() {
    let (_fixture, server) = server();
    let hits = server.search("SERVE Command", 20).unwrap();
    assert!(
        hits.iter()
            .any(|hit| hit.path == "guide.md" && hit.line == 3)
    );
    assert!(server.search("no-such-term", 20).unwrap().is_empty());
    assert!(server.search("  ", 20).unwrap().is_empty());
}

#[test]
fn make_snippet_windows_around_a_middle_match_with_both_ellipses() {
    // "brown" sits at chars 10..15 of the text; a radius of 3 keeps
    // 7..18, truncating both ends.
    assert_eq!(
        make_snippet("the quick brown fox jumps", "brown", 3).as_deref(),
        Some("…ck brown fo…")
    );
    // A zero radius returns the match alone, still marked as cut.
    assert_eq!(
        make_snippet("the quick brown fox jumps", "brown", 0).as_deref(),
        Some("…brown…")
    );
}

#[test]
fn make_snippet_at_the_start_and_end_marks_only_the_cut_end() {
    assert_eq!(
        make_snippet("the quick brown fox jumps", "the", 3).as_deref(),
        Some("the qu…")
    );
    assert_eq!(
        make_snippet("the quick brown fox jumps", "jumps", 3).as_deref(),
        Some("…ox jumps")
    );
    // A window covering the whole text carries no markers at all.
    assert_eq!(
        make_snippet("hello world", "world", 100).as_deref(),
        Some("hello world")
    );
}

#[test]
fn make_snippet_is_case_insensitive_and_keeps_the_original_case() {
    assert_eq!(
        make_snippet("the quick brown fox jumps", "BROWN", 0).as_deref(),
        Some("…brown…")
    );
    assert_eq!(
        make_snippet("The Quick Brown", "quick", 0).as_deref(),
        Some("…Quick…")
    );
}

#[test]
fn make_snippet_returns_none_for_no_match_and_blank_needle() {
    assert_eq!(make_snippet("hello world", "mars", 5), None);
    assert_eq!(make_snippet("hello world", "", 5), None);
    assert_eq!(make_snippet("hello world", "   ", 5), None);
    assert_eq!(make_snippet("", "hello", 5), None);
    // A needle longer than the text cannot match, and must not panic.
    assert_eq!(make_snippet("hi", "hello there", 5), None);
}

#[test]
fn make_snippet_counts_chars_not_bytes_on_multibyte_text() {
    // Each CJK char is 3 bytes; a radius of 1 char around the match at
    // chars 4..6 keeps exactly chars 3..7.
    assert_eq!(
        make_snippet("你好世界测试文本", "测试", 1).as_deref(),
        Some("…界测试文…")
    );
    // Case-insensitive matching across a multibyte prefix: the accented
    // uppercase needle matches the lowercased text, and the radius is
    // measured from the match in chars.
    assert_eq!(
        make_snippet("üüü café teil", "CAFÉ", 1).as_deref(),
        Some("… café …")
    );
    assert_eq!(
        make_snippet("café au lait", "CAFÉ", 0).as_deref(),
        Some("café…")
    );
}

#[test]
fn make_snippet_never_panics_on_emoji_at_any_radius() {
    let text = "a😀b😀needle😀c";
    for radius in 0..=12 {
        let snippet = make_snippet(text, "NEEDLE", radius)
            .unwrap_or_else(|| panic!("no snippet at radius {radius}"));
        assert!(snippet.contains("needle"), "radius {radius}: {snippet}");
        // Every char survives whole: stripping the markers leaves a
        // substring of the original text.
        let core = snippet.trim_start_matches('…').trim_end_matches('…');
        assert!(text.contains(core), "radius {radius}: {snippet}");
    }
    assert_eq!(
        make_snippet(text, "NEEDLE", 2).as_deref(),
        Some("…b😀needle😀c")
    );
}

#[test]
fn snippet_window_returns_the_snippet_unchanged_when_it_fits() {
    // "hello world" is 11 chars with neither end marked; a cap at or
    // above that length leaves the composed snippet exactly as-is.
    assert_eq!(
        snippet_window("hello world", "world", 100, 20).as_deref(),
        Some("hello world")
    );
    assert_eq!(
        snippet_window("hello world", "world", 100, 11).as_deref(),
        Some("hello world")
    );
}

#[test]
fn snippet_window_truncates_over_limit_with_a_trailing_ellipsis() {
    // 11-char snippet against a 5-char cap: keep five chars, mark the cut.
    assert_eq!(
        snippet_window("hello world", "world", 100, 5).as_deref(),
        Some("hello…")
    );
    // A zero cap keeps no content, just the marker.
    assert_eq!(
        snippet_window("hello world", "world", 100, 0).as_deref(),
        Some("…")
    );
}

#[test]
fn snippet_window_never_splits_a_multibyte_character() {
    // "…界测试文…" is 6 chars but 16 bytes; a 4-char cap keeps whole
    // CJK chars rather than cutting mid-character.
    assert_eq!(
        snippet_window("你好世界测试文本", "测试", 1, 4).as_deref(),
        Some("…界测试…")
    );
    // The emoji is 4 bytes; a 3-char cap must keep it intact.
    assert_eq!(
        snippet_window("a😀b😀needle😀c", "NEEDLE", 2, 3).as_deref(),
        Some("…b😀…")
    );
}

#[test]
fn snippet_window_returns_none_when_there_is_no_match() {
    assert_eq!(snippet_window("hello world", "mars", 5, 20), None);
    assert_eq!(snippet_window("hello world", "", 5, 20), None);
    assert_eq!(snippet_window("hello world", "   ", 5, 20), None);
    assert_eq!(snippet_window("", "hello", 5, 20), None);
}

#[test]
fn read_returns_the_file_content() {
    let (_fixture, server) = server();
    let file = server.read("sub/notes.md").unwrap();
    assert_eq!(file.path, "sub/notes.md");
    assert!(file.content.contains("said the note"));
    assert!(server.read("missing.md").is_err());
}

#[test]
fn read_rejects_escapes_from_the_root() {
    let (_fixture, server) = server();
    for escape in [
        "../secret.md",
        "sub/../../secret.md",
        "..\\secret.md",
        "/etc/passwd",
    ] {
        let error = server.read(escape).unwrap_err().to_string();
        assert!(error.contains("escapes"), "{escape}: {error}");
    }
}

#[test]
fn docs_dir_resolution_prefers_arg_then_env_then_default() {
    assert_eq!(
        docs_dir_from(Some("arg-dir"), Some("env-dir")),
        PathBuf::from("arg-dir")
    );
    assert_eq!(
        docs_dir_from(Some("  "), Some("env-dir")),
        PathBuf::from("env-dir")
    );
    assert_eq!(
        docs_dir_from(None, Some("")),
        PathBuf::from(DEFAULT_DOCS_DIR)
    );
    assert_eq!(docs_dir_from(None, None), PathBuf::from(DEFAULT_DOCS_DIR));
}

#[test]
fn version_string_is_the_server_name_and_the_crate_version() {
    assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
    assert_eq!(version_string(), format!("{SERVER_NAME} {VERSION}"));
    assert!(version_string().starts_with("memnoth-docs "));
}

#[test]
fn classify_flag_recognises_only_version_and_selftest() {
    assert_eq!(classify_flag("--version"), Some(Flag::Version));
    assert_eq!(classify_flag("--selftest"), Some(Flag::SelfTest));
    for other in [
        "-V",
        "--help",
        "-h",
        "--versio",
        "--selftests",
        "version",
        "",
    ] {
        assert_eq!(classify_flag(other), None, "{other}");
    }
}

#[test]
fn configured_docs_dir_is_none_unless_explicitly_named() {
    assert_eq!(
        configured_docs_dir_from(Some("arg-dir"), Some("env-dir")),
        Some(PathBuf::from("arg-dir"))
    );
    assert_eq!(
        configured_docs_dir_from(Some("  "), Some("env-dir")),
        Some(PathBuf::from("env-dir"))
    );
    assert_eq!(configured_docs_dir_from(None, Some("")), None);
    assert_eq!(configured_docs_dir_from(None, None), None);
}

#[test]
fn selftest_passes_against_its_hermetic_fixture() {
    let checks = run_selftest(None);
    let lines: Vec<String> = checks.iter().map(SelfTestCheck::line).collect();
    assert!(
        checks.iter().all(|check| check.passed),
        "{}",
        lines.join("\n")
    );
    let names: Vec<&str> = checks.iter().map(|check| check.name).collect();
    assert_eq!(
        names,
        vec![
            "initialize",
            "tools/list",
            "docs_list",
            "docs_search",
            "docs_read",
            "docs_read escape",
        ]
    );
    // The printed form is one PASS line per check.
    assert!(
        lines.iter().all(|line| line.starts_with("PASS ")),
        "{lines:?}"
    );
    let failed = SelfTestCheck {
        name: "example",
        passed: false,
        detail: "nope".to_string(),
    };
    assert_eq!(failed.line(), "FAIL example: nope");
}

#[test]
fn selftest_accepts_an_existing_configured_dir() {
    let fixture = fixture();
    let checks = run_selftest(Some(&fixture.docs));
    let lines: Vec<String> = checks.iter().map(SelfTestCheck::line).collect();
    assert!(
        checks.iter().all(|check| check.passed),
        "{}",
        lines.join("\n")
    );
    assert_eq!(
        checks.last().map(|check| check.name),
        Some("configured-dir")
    );
}

#[test]
fn selftest_reports_a_missing_configured_dir_as_a_failure() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let missing = std::env::temp_dir().join(format!(
        "memnoth-docs-selftest-missing-{}-{nanos}",
        std::process::id()
    ));
    assert!(!missing.exists());
    let checks = run_selftest(Some(&missing));
    // The fixture checks still pass; only the configured-dir check fails,
    // which is what makes the binary exit nonzero.
    assert!(
        checks[..checks.len() - 1].iter().all(|check| check.passed),
        "{checks:?}"
    );
    let last = checks.last().unwrap();
    assert_eq!(last.name, "configured-dir");
    assert!(!last.passed);
    assert!(
        last.line().starts_with("FAIL configured-dir: "),
        "{}",
        last.line()
    );
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

#[test]
fn initialize_negotiates_and_names_the_server() {
    let (_fixture, server) = server();
    let reply = handle_message(
        &server,
        &rpc(
            1,
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "tester", "version": "1" },
            }),
        ),
    )
    .unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(reply["result"]["serverInfo"]["name"], SERVER_NAME);
    // An unsupported request falls back to a version the server speaks.
    let reply = handle_message(
        &server,
        &rpc(2, "initialize", json!({ "protocolVersion": "2999-01-01" })),
    )
    .unwrap();
    assert_eq!(
        reply["result"]["protocolVersion"],
        SUPPORTED_PROTOCOL_VERSIONS[0]
    );
}

#[test]
fn tools_list_advertises_exactly_the_read_only_surface() {
    let (_fixture, server) = server();
    let reply = handle_message(&server, &rpc(1, "tools/list", json!({}))).unwrap();
    let names: Vec<&str> = reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(names, vec!["docs_list", "docs_search", "docs_read"]);
}

#[test]
fn tools_call_dispatches_and_reports_tool_errors_as_results() {
    let (_fixture, server) = server();
    let call = |name: &str, arguments: Value| {
        handle_message(
            &server,
            &rpc(
                7,
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            ),
        )
        .unwrap()["result"]
            .clone()
    };

    let listed = call("docs_list", json!({}));
    assert_eq!(listed["isError"], false);
    let text = listed["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("guide.md"), "{text}");
    assert!(text.contains("sub/notes.md"), "{text}");

    let searched = call("docs_search", json!({ "query": "serve" }));
    assert_eq!(searched["isError"], false);
    let text = searched["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("sub/notes.md"), "{text}");

    let read = call("docs_read", json!({ "path": "guide.md" }));
    assert_eq!(read["isError"], false);
    let text = read["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("run serve"), "{text}");

    // Escapes and unknown tools are tool-level errors, not protocol errors.
    for (name, arguments) in [
        ("docs_read", json!({ "path": "../secret.md" })),
        ("docs_search", json!({})),
        ("docs_write", json!({ "path": "guide.md" })),
    ] {
        let result = call(name, arguments);
        assert_eq!(result["isError"], true, "{name}");
    }
}

#[test]
fn notifications_get_no_reply_and_unknown_methods_get_an_error() {
    let (_fixture, server) = server();
    let notification = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized",
        "params": {},
    });
    assert!(handle_message(&server, &notification).is_none());
    let reply = handle_message(&server, &rpc(3, "bogus/method", json!({}))).unwrap();
    assert_eq!(reply["error"]["code"], -32601);
    assert_eq!(reply["id"], 3);
}

#[test]
fn serve_answers_newline_delimited_messages_and_survives_garbage() {
    let (_fixture, server) = server();
    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\",\"params\":{}}\n",
        "not json at all\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":{}}\n",
    );
    let mut output: Vec<u8> = Vec::new();
    serve(&server, input.as_bytes(), &mut output).unwrap();
    let replies: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    // initialize, the parse error, tools/list — the notification is silent.
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[1]["error"]["code"], -32700);
    assert_eq!(replies[2]["id"], 2);
    assert_eq!(replies[2]["result"]["tools"].as_array().unwrap().len(), 3);
}

#[test]
fn http_bind_resolution_defaults_to_loopback_and_honours_overrides() {
    // The named default and the derived default are one fact stated
    // twice; pinning them together keeps the port from drifting.
    assert_eq!(DEFAULT_HTTP_BIND, format!("127.0.0.1:{DEFAULT_HTTP_PORT}"));
    assert_eq!(http_bind_from(None, None, None), "127.0.0.1:7843");
    assert_eq!(http_bind_from(None, None, Some(7844)), "127.0.0.1:7844");
    // Full addresses pass through; `--port` replaces only the port part.
    assert_eq!(
        http_bind_from(Some("127.0.0.1:9000"), None, None),
        "127.0.0.1:9000"
    );
    assert_eq!(
        http_bind_from(Some("127.0.0.1:9000"), None, Some(9001)),
        "127.0.0.1:9001"
    );
    // Bare ports land on loopback; bare hosts take `--port`/the default.
    assert_eq!(http_bind_from(Some("9003"), None, None), "127.0.0.1:9003");
    assert_eq!(
        http_bind_from(Some("0.0.0.0"), None, Some(9002)),
        "0.0.0.0:9002"
    );
    // The environment sits between the flag and the default, and an
    // empty value anywhere counts as unset rather than as an address.
    assert_eq!(
        http_bind_from(None, Some("127.0.0.1:9100"), None),
        "127.0.0.1:9100"
    );
    assert_eq!(
        http_bind_from(Some("127.0.0.1:9200"), Some("127.0.0.1:9100"), None),
        "127.0.0.1:9200"
    );
    assert_eq!(http_bind_from(Some("  "), Some(""), None), "127.0.0.1:7843");
}

/// Start `serve_http` on an ephemeral loopback port and hand back the
/// port. The listener is bound before the thread spawns, so there is
/// no startup race for the first client to lose.
fn http_port(server: DocsServer) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let _ = serve_http(&server, listener);
    });
    port
}

/// Send one raw HTTP request and read the whole response. The server
/// answers one request per connection and then closes, so reading to
/// EOF is the framing.
fn raw_http(port: u16, request: &str) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    response
}

fn http_parts(response: &str) -> (String, String) {
    let (head, body) = response
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("response has no header/body split: {response:?}"));
    (head.lines().next().unwrap().to_string(), body.to_string())
}

/// One JSON-RPC round trip over a real socket: `POST /mcp` in, the
/// parsed reply out, asserting the `200` on the way through.
fn post_mcp(port: u16, id: u64, method: &str, params: Value) -> Value {
    let payload = rpc(id, method, params).to_string();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let response = raw_http(port, &request);
    let (status, body) = http_parts(&response);
    assert!(status.contains("200"), "{response}");
    serde_json::from_str(&body)
        .unwrap_or_else(|error| panic!("reply body is not JSON ({error}): {body}"))
}

#[test]
fn http_endpoint_answers_initialize_tools_and_search_over_a_socket() {
    let (_fixture, server) = server();
    let port = http_port(server);

    let initialize = post_mcp(
        port,
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "tester", "version": "1" },
        }),
    );
    assert_eq!(initialize["id"], 1);
    assert_eq!(initialize["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(initialize["result"]["serverInfo"]["name"], SERVER_NAME);

    let listed = post_mcp(port, 2, "tools/list", json!({}));
    assert_eq!(listed["id"], 2);
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(names, vec!["docs_list", "docs_search", "docs_read"]);

    let searched = post_mcp(
        port,
        3,
        "tools/call",
        json!({ "name": "docs_search", "arguments": { "query": "serve" } }),
    );
    assert_eq!(searched["id"], 3);
    assert_eq!(searched["result"]["isError"], false);
    let text = searched["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("sub/notes.md"), "{text}");

    let response = raw_http(
        port,
        "GET /healthz HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    let (status, body) = http_parts(&response);
    assert!(status.contains("200"), "{response}");
    assert_eq!(body, "ok");
}

#[test]
fn http_rejects_chunked_bodies_naming_content_length_framing() {
    let (_fixture, server) = server();
    let port = http_port(server);
    let response = raw_http(
        port,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n5\r\nhello\r\n0\r\n\r\n",
    );
    let (status, body) = http_parts(&response);
    assert!(status.contains("400"), "{response}");
    assert!(body.contains("chunked"), "{body}");
    assert!(body.contains("Content-Length"), "{body}");
}
