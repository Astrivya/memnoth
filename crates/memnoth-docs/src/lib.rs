//! A read-only docs server: markdown files from one directory, answered over
//! stdio MCP (newline-delimited JSON-RPC 2.0).
//!
//! The surface is deliberately small and read-only by construction — there is
//! no write tool to disable, because there is no write path at all:
//!
//! * `docs_list` — the relative paths of every markdown file under the root.
//! * `docs_search` — case-insensitive substring search, ranked by occurrence
//!   count, returning file, line number and snippet per hit.
//! * `docs_read` — the content of one file, confined to the docs root:
//!   `../` escapes, absolute paths and symlink escapes are rejected.
//!
//! The protocol handling mirrors the workspace MCP server's shape:
//! `initialize` negotiates a protocol version, notifications get no reply,
//! `tools/list` advertises the three tools above, and `tools/call` answers
//! with a text content block. [`handle_message`] is pure (message in, reply
//! out) so the whole surface is testable without spawning a process;
//! [`serve`] is the thin stdio loop over it.

use std::fmt;
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

/// The server's machine name in `serverInfo`.
pub const SERVER_NAME: &str = "memnoth-docs";

/// Protocol revisions this server can speak. `initialize` echoes the client's
/// request when it is in this list and falls back to the first entry otherwise.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 4] =
    ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// Where the docs live when neither `--dir` nor the environment says otherwise.
pub const DEFAULT_DOCS_DIR: &str = "content/docs";

/// The environment variable that overrides the default docs directory.
pub const DOCS_DIR_ENV: &str = "MEMNOTH_DOCS_DIR";

/// Default hit count for `docs_search` when the caller does not say.
pub const DEFAULT_SEARCH_LIMIT: usize = 20;

/// Hard ceiling for `docs_search`, so one call cannot return a whole tree.
pub const MAX_SEARCH_LIMIT: usize = 100;

/// The file extensions served as documentation.
const MARKDOWN_EXTENSIONS: [&str; 3] = ["md", "markdown", "mdx"];

/// Everything that can go wrong while answering from the docs tree.
#[derive(Debug)]
pub enum DocsError {
    /// The requested path would leave the docs root.
    Escape(String),
    /// No such file (or the path names a directory).
    NotFound(String),
    /// Reading the tree failed.
    Io(std::io::Error),
}

impl fmt::Display for DocsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocsError::Escape(path) => {
                write!(f, "path escapes the docs directory: {path}")
            }
            DocsError::NotFound(path) => write!(f, "not found in the docs directory: {path}"),
            DocsError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for DocsError {}

impl From<std::io::Error> for DocsError {
    fn from(error: std::io::Error) -> Self {
        DocsError::Io(error)
    }
}

pub type Result<T> = std::result::Result<T, DocsError>;

/// One search hit: where the match is, and the line it matched on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    /// Path relative to the docs root, with forward slashes.
    pub path: String,
    /// 1-based line number.
    pub line: usize,
    /// The matched line, trimmed.
    pub snippet: String,
    /// Occurrence count of the query terms on this line.
    pub score: usize,
}

/// One file handed back by `docs_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DocsFile {
    /// Path relative to the docs root, with forward slashes.
    pub path: String,
    /// The file's full text.
    pub content: String,
}

/// The docs tree a server instance answers from.
#[derive(Debug, Clone)]
pub struct DocsServer {
    root: PathBuf,
}

impl DocsServer {
    /// Answer from `root`. The directory need not exist yet: a missing tree
    /// lists as empty and reads as not-found rather than failing to start.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        DocsServer { root: root.into() }
    }

    /// The directory this server answers from.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve `relative` inside the docs root, rejecting anything that
    /// would land outside it: `../` escapes, absolute paths, and (when the
    /// target exists) symlink escapes past the root.
    pub fn resolve(&self, relative: &str) -> Result<PathBuf> {
        resolve_inside(&self.root, relative)
    }

    /// Every markdown file under the root, as paths relative to it with
    /// forward slashes, sorted. A missing root lists as empty.
    pub fn list_files(&self) -> Result<Vec<String>> {
        let mut files = Vec::new();
        if self.root.is_dir() {
            collect_markdown(&self.root, &self.root, &mut files)?;
        }
        files.sort();
        Ok(files)
    }

    /// The content of one markdown file, confined to the root.
    pub fn read(&self, relative: &str) -> Result<DocsFile> {
        let full = self.resolve(relative)?;
        if !full.is_file() {
            return Err(DocsError::NotFound(relative.to_string()));
        }
        let content = fs::read_to_string(&full)?;
        Ok(DocsFile {
            path: relative_posix(&self.root, &full),
            content,
        })
    }

    /// Ranked substring search over every markdown file in the tree.
    ///
    /// The query is split on whitespace; a line's score is the total number
    /// of (case-insensitive) occurrences of its terms on that line. Hits sort
    /// by score descending, then path, then line, and are capped at `limit`.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let terms: Vec<String> = query
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        if terms.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let mut hits = Vec::new();
        for relative in self.list_files()? {
            let full = self.resolve(&relative)?;
            // A file that is not valid UTF-8 is skipped, not fatal: one bad
            // file must not take the whole tree's search down with it.
            let Ok(content) = fs::read_to_string(&full) else {
                continue;
            };
            for (index, line) in content.lines().enumerate() {
                let lowered = line.to_lowercase();
                let score: usize = terms
                    .iter()
                    .map(|term| lowered.matches(term.as_str()).count())
                    .sum();
                if score > 0 {
                    hits.push(SearchHit {
                        path: relative.clone(),
                        line: index + 1,
                        snippet: line.trim().to_string(),
                        score,
                    });
                }
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.line.cmp(&b.line))
        });
        hits.truncate(limit);
        Ok(hits)
    }
}

/// Pick the docs directory: the `--dir` argument wins, then the
/// [`DOCS_DIR_ENV`] value, then [`DEFAULT_DOCS_DIR`]. Empty strings count as
/// unset, which keeps an empty environment variable from pointing the server
/// at the current directory by accident.
pub fn docs_dir_from(arg: Option<&str>, env_value: Option<&str>) -> PathBuf {
    for candidate in [arg, env_value] {
        if let Some(value) = candidate.map(str::trim).filter(|value| !value.is_empty()) {
            return PathBuf::from(value);
        }
    }
    PathBuf::from(DEFAULT_DOCS_DIR)
}

/// Lexically confine `relative` to `root` (see [`DocsServer::resolve`]).
pub fn resolve_inside(root: &Path, relative: &str) -> Result<PathBuf> {
    if Path::new(relative).is_absolute() {
        return Err(DocsError::Escape(relative.to_string()));
    }
    let mut resolved = root.to_path_buf();
    let mut depth = 0usize;
    for component in Path::new(relative).components() {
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

fn server_info() -> Value {
    json!({
        "name": SERVER_NAME,
        "title": "Memnoth Docs",
        "version": env!("CARGO_PKG_VERSION"),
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

/// Answer one JSON-RPC message. Returns `None` for notifications, which are
/// acknowledged by silence. Tool failures come back as an `isError` tool
/// result, not a JSON-RPC error: the call itself succeeded, the tool is
/// reporting that it could not do what was asked.
pub fn handle_message(server: &DocsServer, message: &Value) -> Option<Value> {
    let method = message.get("method").and_then(Value::as_str)?;
    if method.starts_with("notifications/") {
        return None;
    }
    let id = message.get("id")?.clone();
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    let reply = |result: Value| json!({ "jsonrpc": "2.0", "id": id.clone(), "result": result });
    let failure = |code: i64, text: String| json!({ "jsonrpc": "2.0", "id": id.clone(), "error": { "code": code, "message": text } });
    match method {
        "initialize" => Some(reply(json!({
            "protocolVersion": negotiated_version(&params),
            "capabilities": { "tools": {} },
            "serverInfo": server_info(),
            "instructions": "Read-only access to a markdown documentation tree. Use docs_list to see what exists, docs_search to find passages, and docs_read to read a file.",
        }))),
        // The stateless discovery probe some hosts send instead of the legacy
        // handshake; answering it costs one arm and keeps both client eras working.
        "server/discover" => Some(reply(json!({
            "protocolVersions": SUPPORTED_PROTOCOL_VERSIONS,
            "capabilities": { "tools": {} },
            "serverInfo": server_info(),
        }))),
        "ping" => Some(reply(json!({}))),
        "tools/list" => Some(reply(tool_definitions())),
        "tools/call" => Some(reply(call_tool(server, &params))),
        other => Some(failure(-32601, format!("method not found: {other}"))),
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

fn text_result(value: &Value) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false,
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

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
}
