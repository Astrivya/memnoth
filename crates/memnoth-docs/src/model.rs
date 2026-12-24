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
/// Largest request header block accepted over HTTP. Tool calls carry small
/// JSON bodies and a handful of headers; anything past this is not a docs
/// request and gets a `431` instead of an unbounded read.
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
/// Largest `POST /mcp` body accepted over HTTP. A `tools/call` is a few
/// hundred bytes; the cap only stops a peer from making the server buffer
/// an unbounded body before it can answer anything.
const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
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
