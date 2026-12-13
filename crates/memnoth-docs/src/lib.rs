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
//! [`serve`] is the thin stdio loop over it. [`serve_http`] runs the same
//! handler over a socket instead: one stateless HTTP request per
//! connection, `POST /mcp` for JSON-RPC and `GET /healthz` for a liveness
//! probe, with no authentication (see [`serve_http`] for the framing).
//! [`run_selftest`] backs the binary's `--selftest` flag: the same handler
//! exercised in-process over a hermetic temp fixture, with no transport.

use std::fmt;
use std::fs;
use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{Value, json};

/// The server's machine name in `serverInfo`.
pub const SERVER_NAME: &str = "memnoth-docs";

/// The crate version, from the package manifest. This is the version
/// `--version` prints and `serverInfo.version` advertises, stated once so
/// the two cannot drift.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Protocol revisions this server can speak. `initialize` echoes the client's
/// request when it is in this list and falls back to the first entry otherwise.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 4] =
    ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

/// Where the docs live when neither `--dir` nor the environment says otherwise.
pub const DEFAULT_DOCS_DIR: &str = "content/docs";

/// The environment variable that overrides the default docs directory.
pub const DOCS_DIR_ENV: &str = "MEMNOTH_DOCS_DIR";

/// Default port for HTTP mode when neither the bind address nor `--port`
/// names one.
pub const DEFAULT_HTTP_PORT: u16 = 7843;

/// Default bind address for HTTP mode: loopback on [`DEFAULT_HTTP_PORT`].
///
/// The port sits next to the main MCP server's `127.0.0.1:7842`, so the
/// docs server can run beside it on the same machine without either side
/// having to be re-ported first.
pub const DEFAULT_HTTP_BIND: &str = "127.0.0.1:7843";

/// The environment variable that names the HTTP bind address when neither
/// `--http <addr>` nor `--bind` does. The name mirrors the main MCP
/// server's `MEMNOTH_MCP_HTTP_BIND`.
pub const HTTP_BIND_ENV: &str = "MEMNOTH_DOCS_HTTP_BIND";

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

/// The `--version` line: `memnoth-docs <version>`, from [`VERSION`].
pub fn version_string() -> String {
    format!("{SERVER_NAME} {VERSION}")
}

/// A start flag: one that changes how the process begins rather than naming
/// a server option. Kept in the library so the classification is testable
/// without spawning the binary; the binary acts on it as soon as it appears
/// (`--version`) or after parsing the rest (`--selftest`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    /// Print [`version_string`] and exit successfully.
    Version,
    /// Run [`run_selftest`] and exit with its verdict instead of serving.
    SelfTest,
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

/// Largest request header block accepted over HTTP. Tool calls carry small
/// JSON bodies and a handful of headers; anything past this is not a docs
/// request and gets a `431` instead of an unbounded read.
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;

/// Largest `POST /mcp` body accepted over HTTP. A `tools/call` is a few
/// hundred bytes; the cap only stops a peer from making the server buffer
/// an unbounded body before it can answer anything.
const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;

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

/// One `--selftest` check: what was exercised, whether it held, and the
/// evidence either way. [`SelfTestCheck::line`] is the printed form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelfTestCheck {
    /// The check's name, as printed before the detail.
    pub name: &'static str,
    /// Whether the check passed.
    pub passed: bool,
    /// What the check found (on success) or why it failed.
    pub detail: String,
}

impl SelfTestCheck {
    /// The one-line verdict the binary prints: `PASS <name>: <detail>` or
    /// `FAIL <name>: <detail>`.
    pub fn line(&self) -> String {
        let verdict = if self.passed { "PASS" } else { "FAIL" };
        format!("{verdict} {}: {}", self.name, self.detail)
    }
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

/// One `tools/call` round trip, returning the tool's text content parsed
/// as JSON: a tool-level error, a missing text block, and unparsable text
/// are all check failures, not panics.
fn selftest_tool_text(
    server: &DocsServer,
    id: u64,
    name: &str,
    arguments: Value,
) -> std::result::Result<Value, String> {
    let reply = expect_reply(
        handle_message(
            server,
            &selftest_rpc(
                id,
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            ),
        ),
        id,
    )?;
    let result = reply
        .get("result")
        .cloned()
        .ok_or_else(|| format!("tools/call {name} reply has no result"))?;
    let text = result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .unwrap_or("");
    if result.get("isError").and_then(Value::as_bool) == Some(true) {
        return Err(format!("tools/call {name} reported an error: {text}"));
    }
    if text.is_empty() {
        return Err(format!("tools/call {name} reply has no text content"));
    }
    serde_json::from_str(text)
        .map_err(|error| format!("tools/call {name} text is not JSON: {error}"))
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

#[cfg(test)]
mod tests {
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
}
