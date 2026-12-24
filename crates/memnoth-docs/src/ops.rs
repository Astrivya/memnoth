/// Lexically confine `relative` to `root` (see [`DocsServer::resolve`]).
pub fn resolve_inside(root: &Path, relative: &str) -> Result<PathBuf> {
    // `Path::components` only treats `\` as a separator on Windows; on other
    // platforms `..\secret.md` is one literal name and slips past the `..`
    // check below. Normalise both separators up front so a Windows-style
    // escape is refused everywhere, then keep the original spelling in the
    // error so callers see exactly what they supplied.
    let normalized = relative.replace('\\', "/");
    if Path::new(&normalized).is_absolute() {
        return Err(DocsError::Escape(relative.to_string()));
    }
    let mut resolved = root.to_path_buf();
    let mut depth = 0usize;
    for component in Path::new(&normalized).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if depth == 0 {
                    return Err(DocsError::Escape(relative.to_string()));
                }
                resolved.pop();
                depth -= 1;
            }
            Component::Normal(name) => {
                resolved.push(name);
                depth += 1;
            }
            // A root or prefix component means the argument was absolute in
            // platform terms even where `is_absolute` said otherwise.
            Component::RootDir | Component::Prefix(_) => {
                return Err(DocsError::Escape(relative.to_string()));
            }
        }
    }
    // Lexical confinement does not see symlinks: if both the root and the
    // target exist, their canonical forms settle whether the target is
    // really inside the tree it was resolved under.
    if let (Ok(root), Ok(target)) = (root.canonicalize(), resolved.canonicalize())
        && !target.starts_with(&root)
    {
        return Err(DocsError::Escape(relative.to_string()));
    }
    Ok(resolved)
}
/// The `tools/list` result: the whole surface, which is read-only.
pub fn tool_definitions() -> Value {
    json!({
        "tools": [
            {
                "name": "docs_list",
                "description": "List every markdown file in the documentation tree, as paths relative to the docs root.",
                "inputSchema": {
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false,
                },
            },
            {
                "name": "docs_search",
                "description": "Search the documentation for a query, returning ranked hits with file, line number and snippet. Matching is case-insensitive substring matching; a hit's score is the number of term occurrences on its line.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Terms to search for, separated by whitespace.",
                        },
                        "limit": {
                            "type": "integer",
                            "description": "Maximum number of hits to return.",
                            "minimum": 1,
                        },
                    },
                    "required": ["query"],
                    "additionalProperties": false,
                },
            },
            {
                "name": "docs_read",
                "description": "Read one markdown file from the documentation tree by its path relative to the docs root. Paths outside the docs root are rejected.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Path relative to the docs root, for example guide/getting-started.md.",
                        },
                    },
                    "required": ["path"],
                    "additionalProperties": false,
                },
            },
        ],
    })
}
/// Write one complete HTTP response. `Connection: close` is unconditional:
/// the loop answers one request per connection and then drops the socket,
/// so promising keep-alive would only invite a second request onto a
/// connection that is about to vanish.
fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}
/// Run the in-process checks behind `--selftest` and report each one.
///
/// The deterministic checks (`initialize`, `tools/list`, and the
/// `docs_list`/`docs_search`/`docs_read` tools, plus an escape rejection)
/// always run through [`handle_message`] against a server over a hermetic
/// fixture this call creates under [`std::env::temp_dir`] in a unique
/// subdir and removes afterwards, so the verdict does not depend on what
/// the machine happens to hold and no network is touched. When
/// `configured_dir` names a directory (the `--dir`/`MEMNOTH_DOCS_DIR`
/// value, when one was actually configured), one further check confirms a
/// server over that directory answers `docs_list` without error; a
/// configured path that is not a directory fails that check instead of
/// being silently skipped.
///
/// A failure to create the fixture is reported as a single failed
/// `fixture` check rather than panicking, so the caller can always print
/// a verdict and exit nonzero.
pub fn run_selftest(configured_dir: Option<&Path>) -> Vec<SelfTestCheck> {
    let root = match create_selftest_root() {
        Ok(root) => root,
        Err(error) => {
            return vec![SelfTestCheck {
                name: "fixture",
                passed: false,
                detail: format!("cannot create a temp fixture directory: {error}"),
            }];
        }
    };
    if let Err(error) = create_selftest_fixture(&root) {
        let _ = fs::remove_dir_all(&root);
        return vec![SelfTestCheck {
            name: "fixture",
            passed: false,
            detail: format!("cannot write the temp fixture: {error}"),
        }];
    }
    let server = DocsServer::new(root.clone());
    let mut checks = selftest_checks(&server);
    let _ = fs::remove_dir_all(&root);
    if let Some(dir) = configured_dir {
        checks.push(configured_dir_check(dir));
    }
    checks
}
/// Run one check closure and fold its outcome into a [`SelfTestCheck`], so
/// a failed expectation is data, not a panic that loses the other checks.
fn selftest_check<F>(name: &'static str, run: F) -> SelfTestCheck
where
    F: FnOnce() -> std::result::Result<String, String>,
{
    match run() {
        Ok(detail) => SelfTestCheck {
            name,
            passed: true,
            detail,
        },
        Err(detail) => SelfTestCheck {
            name,
            passed: false,
            detail,
        },
    }
}
/// The six deterministic checks against a server over the temp fixture.
/// Every one goes through [`handle_message`], the same path both
/// transports serve, so a pass here is a pass on the wire.
fn selftest_checks(server: &DocsServer) -> Vec<SelfTestCheck> {
    vec![
        selftest_check("initialize", || {
            let reply = expect_reply(
                handle_message(
                    server,
                    &selftest_rpc(
                        1,
                        "initialize",
                        json!({
                            "protocolVersion": "2025-06-18",
                            "capabilities": {},
                            "clientInfo": {"name": "selftest", "version": VERSION},
                        }),
                    ),
                ),
                1,
            )?;
            let result = reply
                .get("result")
                .ok_or_else(|| "initialize reply has no result".to_string())?;
            let protocol = result
                .get("protocolVersion")
                .and_then(Value::as_str)
                .ok_or_else(|| "initialize reply has no protocolVersion".to_string())?;
            if protocol != "2025-06-18" {
                return Err(format!(
                    "initialize negotiated {protocol}, expected 2025-06-18"
                ));
            }
            let name = result
                .pointer("/serverInfo/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = result
                .pointer("/serverInfo/version")
                .and_then(Value::as_str)
                .unwrap_or("");
            if name != SERVER_NAME || version != VERSION {
                return Err(format!(
                    "serverInfo is {name} {version}, expected {SERVER_NAME} {VERSION}"
                ));
            }
            Ok(format!(
                "protocolVersion {protocol}, serverInfo {name} {version}"
            ))
        }),
        selftest_check("tools/list", || {
            let reply = expect_reply(
                handle_message(server, &selftest_rpc(2, "tools/list", json!({}))),
                2,
            )?;
            let tools = reply
                .pointer("/result/tools")
                .and_then(Value::as_array)
                .ok_or_else(|| "tools/list reply has no tools array".to_string())?;
            let names: Vec<&str> = tools
                .iter()
                .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                .collect();
            if names != vec!["docs_list", "docs_search", "docs_read"] {
                return Err(format!(
                    "tools/list names {names:?}, expected [docs_list, docs_search, docs_read]"
                ));
            }
            Ok(format!(
                "advertises {} tools: {}",
                names.len(),
                names.join(", ")
            ))
        }),
        selftest_check("docs_list", || {
            let listed = selftest_tool_text(server, 3, "docs_list", json!({}))?;
            let files: Vec<&str> = listed
                .get("files")
                .and_then(Value::as_array)
                .ok_or_else(|| "docs_list reply has no files array".to_string())?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            if files != vec!["guide.md", "sub/notes.md"] {
                return Err(format!(
                    "docs_list returned {files:?}, expected [guide.md, sub/notes.md]"
                ));
            }
            Ok(format!("lists {} files: {}", files.len(), files.join(", ")))
        }),
        selftest_check("docs_search", || {
            let searched = selftest_tool_text(
                server,
                4,
                "docs_search",
                json!({ "query": "selftestneedle" }),
            )?;
            let hits = searched
                .get("hits")
                .and_then(Value::as_array)
                .ok_or_else(|| "docs_search reply has no hits array".to_string())?;
            let top = hits
                .first()
                .ok_or_else(|| "docs_search returned no hits for selftestneedle".to_string())?;
            let found = (
                top.get("path").and_then(Value::as_str),
                top.get("score").and_then(Value::as_u64),
            );
            if found != (Some("sub/notes.md"), Some(3)) {
                return Err(format!(
                    "docs_search top hit is {found:?}, expected sub/notes.md with score 3"
                ));
            }
            Ok(format!("{} hits, top sub/notes.md score 3", hits.len()))
        }),
        selftest_check("docs_read", || {
            let read = selftest_tool_text(server, 5, "docs_read", json!({ "path": "guide.md" }))?;
            if read.get("path").and_then(Value::as_str) != Some("guide.md") {
                return Err(format!(
                    "docs_read path is {:?}, expected guide.md",
                    read.get("path")
                ));
            }
            let content = read
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| "docs_read reply has no content".to_string())?;
            if !content.contains("selftestneedle") {
                return Err(format!(
                    "guide.md content does not contain selftestneedle: {content:?}"
                ));
            }
            Ok(format!("guide.md, {} bytes", content.len()))
        }),
        selftest_check("docs_read escape", || {
            let reply = expect_reply(
                handle_message(
                    server,
                    &selftest_rpc(
                        6,
                        "tools/call",
                        json!({
                            "name": "docs_read",
                            "arguments": { "path": "../outside.md" },
                        }),
                    ),
                ),
                6,
            )?;
            if reply.pointer("/result/isError").and_then(Value::as_bool) == Some(true) {
                Ok("docs_read ../outside.md rejected as a tool error".to_string())
            } else {
                Err(format!(
                    "docs_read ../outside.md was not rejected: {}",
                    reply.get("result").cloned().unwrap_or(Value::Null)
                ))
            }
        }),
    ]
}
/// The one extra check owed when a docs directory was configured: a server
/// over that directory answers `docs_list` without error. Deliberately
/// weaker than the fixture checks — a real tree's contents are the
/// operator's, not the selftest's to assert on.
fn configured_dir_check(dir: &Path) -> SelfTestCheck {
    selftest_check("configured-dir", || {
        if !dir.is_dir() {
            return Err(format!(
                "configured docs directory is not a directory: {}",
                dir.display()
            ));
        }
        let server = DocsServer::new(dir);
        let listed = selftest_tool_text(&server, 41, "docs_list", json!({}))?;
        let count = listed
            .get("files")
            .and_then(Value::as_array)
            .map(Vec::len)
            .ok_or_else(|| "docs_list reply has no files array".to_string())?;
        Ok(format!("{} lists {count} file(s)", dir.display()))
    })
}
/// A unique empty directory under the system temp dir for the selftest
/// fixture: process id plus a nanosecond timestamp, retried on the
/// (near-impossible) collision. No new dependency for a tempdir: the
/// fixture is two files the caller writes and removes itself.
fn create_selftest_root() -> std::io::Result<PathBuf> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for attempt in 0u32..100 {
        let candidate = std::env::temp_dir().join(format!(
            "memnoth-docs-selftest-{}-{nanos}-{attempt}",
            std::process::id()
        ));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create a unique selftest temp directory",
    ))
}
/// The fixture the deterministic checks assert on: a guide holding the
/// search token once and a note holding it three times, so ranking has a
/// known winner. `sub/notes.md` sorts after `guide.md`, which is the
/// `docs_list` order the check expects.
fn create_selftest_fixture(root: &Path) -> std::io::Result<()> {
    fs::create_dir_all(root.join("sub"))?;
    fs::write(
        root.join("guide.md"),
        "# Guide\nThe selftestneedle token marks this guide.\n",
    )?;
    fs::write(
        root.join("sub").join("notes.md"),
        "# Notes\nselftestneedle selftestneedle selftestneedle, said the note.\n",
    )?;
    Ok(())
}
