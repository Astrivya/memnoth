//! Client configs: where each host keeps its server list, and how to merge one
//! entry into it without touching anything else.
//!
//! Seven clients, five shapes:
//!
//! | Client | File | Container |
//! |---|---|---|
//! | Claude Code | `~/.claude.json` | `mcpServers.memnoth` |
//! | Cursor | `~/.cursor/mcp.json` | `mcpServers.memnoth` |
//! | Codex | `~/.codex/config.toml` | `[mcp_servers.memnoth]` |
//! | Zed | `~/.config/zed/settings.json` (`%APPDATA%/Zed/settings.json`) | `context_servers.memnoth` |
//! | OpenCode | project `opencode.json(c)` | `mcp.servers.memnoth` |
//! | VS Code | user `mcp.json` or workspace `.vscode/mcp.json` | `servers.memnoth` |
//! | Gemini | user `settings.json` (env-named home honoured) | `mcpServers.memnoth` |
//!
//! Two rules make this safe to run against a file somebody else owns:
//!
//! * **A file that cannot be parsed is never rewritten.** A config with one
//!   trailing comma is a file the user is editing; replacing it with our best
//!   guess deletes servers we were never asked about. The error names the path.
//! * **Only our entry changes.** Every other key, every other server and every
//!   header survives the merge, including an `Authorization` the user already
//!   put there when they run `add` without a token.
//!
//! A token is written only into the client's own config, never into memnoth's
//! config, and never printed: [`mask_token`] is the only rendering of it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The server name every client entry uses.
pub const SERVER_NAME: &str = "memnoth";

/// One client's registration state, for `doctor` and `add`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientStatus {
    /// Client name (see [`ClientKind::name`]).
    pub client: String,
    /// The config file that was read or written.
    pub path: String,
    /// Whether the file exists.
    pub present: bool,
    /// Whether a `memnoth` entry is there.
    pub registered: bool,
    /// The same fact as [`ClientStatus::registered`], under the name the
    /// `list` and `remove` reports read it by.
    pub found: bool,
    /// Whether the operation this status reports on succeeded. A status that
    /// only observes a client is always `true`.
    pub ok: bool,
    /// What was found or done, in one line. Never contains a token.
    ///
    /// Display text only: a reader must not parse it for facts. Use
    /// [`Registration`] for how the entry is wired.
    pub detail: String,
}

/// How a registered entry reaches the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    /// The host launches a local process (`command`).
    Stdio,
    /// The host connects to a URL.
    Http,
}

/// The typed facts behind a `registered` status.
///
/// [`ClientStatus::detail`] says the same thing in prose; this is what a
/// screen, a table or a test should read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    /// How the entry reaches the server.
    pub transport: Transport,
    /// The URL the entry names, when it names one.
    pub url: Option<String>,
    /// Whether the entry carries an `Authorization` header, or names a bearer
    /// token env var the host resolves (`bearer_token_env_var`).
    pub authorized: bool,
    /// The program a stdio entry launches (first argv token), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Whether [`Registration::command`] resolves on this machine right now.
    ///
    /// A registered entry whose binary was moved or uninstalled still reads
    /// `registered: true`; this is the stale-path flag `doctor` and `/mcps`
    /// surface with a re-register hint instead of a green "linked".
    #[serde(default)]
    pub command_exists: bool,
    /// The vault path a local entry passes as `--db`, when it names one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
    /// Whether that named vault exists. `Some(false)` means its parent
    /// directory exists but the vault file is gone - a stale registration,
    /// because launching it would quietly open a new empty vault instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_exists: Option<bool>,
    /// Whether the host's own config has the server switched on.
    ///
    /// `None` means this host has no config-level switch — the server is
    /// registered, and turning it off is a host-UI action, not a file edit.
    /// Reading it from the file is the only way to answer "is it *running*",
    /// because a registered server that is disabled looks identical to one
    /// that is enabled in `mcp list`.
    pub enabled: Option<bool>,
}

/// How the generic JSON writer names the transport in a written entry.
///
/// A host that reads the transport from this field treats a url-only entry as
/// a local process, so its template carries the field for every entry. A
/// template that marks only its local entries leaves the remote shape to be
/// read by its fields. The remaining generic-JSON hosts read shape alone and
/// carry no field, so this writer must not invent one for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TransportMarker {
    /// Never write the field.
    Never,
    /// Write it for local entries only; a remote entry carries none, so a
    /// stale field from a previous local write is removed instead.
    StdioOnly,
    /// Write it for every entry, naming the transport it holds.
    Always,
}

/// A client whose config this build can write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientKind {
    /// Claude Code.
    Claude,
    /// Cursor.
    Cursor,
    /// Codex.
    Codex,
    /// Zed.
    Zed,
    /// OpenCode.
    OpenCode,
    /// Visual Studio Code, via its user or workspace `mcp.json`.
    VSCode,
    /// Gemini.
    Gemini,
}

impl ClientKind {
    /// Every supported client, in the order `add` reports them.
    pub const ALL: [ClientKind; 7] = [
        ClientKind::Claude,
        ClientKind::Cursor,
        ClientKind::Codex,
        ClientKind::Zed,
        ClientKind::OpenCode,
        ClientKind::VSCode,
        ClientKind::Gemini,
    ];

    /// The names `--clients` accepts for this host, canonical name first.
    ///
    /// [`Self::from_name`] reads this same list, so the manifest's aliases and
    /// the parser cannot drift apart.
    pub fn aliases(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &["claude", "claude-code", "claudecode"],
            Self::Cursor => &["cursor"],
            Self::Codex => &["codex"],
            Self::Zed => &["zed"],
            Self::OpenCode => &["opencode", "open-code"],
            Self::VSCode => &["vscode", "vs-code", "visual-studio-code"],
            Self::Gemini => &["gemini", "gemini-cli"],
        }
    }

    /// Parse a `--clients` value. Unknown names are refused so a typo cannot
    /// silently register nothing.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|kind| kind.aliases().contains(&name.as_str()))
    }

    /// The name `--clients` and reports use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Cursor => "cursor",
            Self::Codex => "codex",
            Self::Zed => "zed",
            Self::OpenCode => "opencode",
            Self::VSCode => "vscode",
            Self::Gemini => "gemini",
        }
    }

    /// The executable a host may also be installed as, for detection.
    pub fn binary(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Cursor => "cursor",
            Self::Codex => "codex",
            Self::Zed => "zed",
            Self::OpenCode => "opencode",
            Self::VSCode => "code",
            Self::Gemini => "gemini",
        }
    }

    /// The object that holds one server entry in this host's config.
    ///
    /// The direct-JSON readers and writers below use this, so the manifest
    /// cannot describe a container the code does not actually merge into.
    /// `mcp.servers` is the nested path OpenCode uses; Codex's TOML table is
    /// named `mcp_servers`.
    pub fn container_key(self) -> &'static str {
        match self {
            Self::Claude | Self::Cursor | Self::Gemini => "mcpServers",
            Self::Zed => "context_servers",
            Self::VSCode => "servers",
            Self::Codex => "mcp_servers",
            Self::OpenCode => "mcp.servers",
        }
    }

    /// Whether the generic JSON writer names the transport for this host.
    ///
    /// Hosts with dedicated writers never reach the generic JSON path; they
    /// answer [`TransportMarker::Never`] so the match stays exhaustive.
    fn transport_marker(self) -> TransportMarker {
        match self {
            Self::Claude | Self::VSCode => TransportMarker::Always,
            Self::Cursor => TransportMarker::StdioOnly,
            Self::Zed | Self::Codex | Self::OpenCode | Self::Gemini => TransportMarker::Never,
        }
    }

    /// How this build registers a server with the host.
    ///
    /// Claude and OpenCode prefer their own CLI when it is installed (with a
    /// direct-file fallback in this module); the rest are written straight to
    /// their config. No host in this build uses a deep link for MCP entries —
    /// `mn open` links to the cloud console, not to a host registration.
    pub fn registration_strategy(self) -> &'static str {
        match self {
            Self::Claude | Self::OpenCode => "host-cli",
            Self::Cursor | Self::Zed | Self::VSCode | Self::Gemini => "direct-json",
            Self::Codex => "direct-toml",
        }
    }

    /// Whether a host registration is delivered through a deep link.
    pub fn supports_deep_link(self) -> bool {
        self.registration_strategy() == "deep-link"
    }

    /// Whether this host keeps a project-scoped config file beside the
    /// workspace, so a registration can be scoped `project` instead of
    /// `user`. This is the same pair [`Self::config_path_for`] honours:
    /// every other host resolves its user path even when a workspace is
    /// given, so offering it a project toggle would be a lie.
    pub fn supports_project_scope(self) -> bool {
        matches!(self, Self::VSCode | Self::OpenCode)
    }

    /// What a person does to make this host re-read its config after a
    /// registration changes. Hosts cache their server list at startup, so
    /// the write is not live until this step; the Connect-host tab shows
    /// it verbatim instead of claiming the connection is immediate.
    pub fn restart_hint(self) -> &'static str {
        match self {
            Self::Claude => "start a new session",
            Self::Cursor => "restart Cursor",
            Self::Codex => "restart the CLI",
            Self::Zed => "restart Zed",
            Self::OpenCode => "restart OpenCode",
            Self::VSCode => "reload window",
            Self::Gemini => "restart the CLI",
        }
    }

    /// Where this client keeps its config.
    ///
    /// Zed is the only client whose path is not `~/.<name>`: its settings live
    /// under the XDG config directory, and under `%APPDATA%/Zed` on Windows.
    /// VS Code follows the same home-rooted rule for its user `mcp.json`.
    ///
    /// Some hosts also honour an env-named config directory: when that variable
    /// is set and non-empty it replaces the home-derived directory, because
    /// that is where the host itself reads and writes. An empty value is
    /// treated as unset rather than as a relative directory.
    pub fn config_path(self, home: &Path) -> PathBuf {
        match self {
            Self::Claude => config_path_with_override(
                home,
                Path::new(".claude.json"),
                std::env::var_os("CLAUDE_CONFIG_DIR"),
                ".claude.json",
            ),
            Self::Codex => config_path_with_override(
                home,
                Path::new(".codex/config.toml"),
                std::env::var_os("CODEX_HOME"),
                "config.toml",
            ),
            Self::Gemini => gemini_user_config_path(home, std::env::var_os("GEMINI_CLI_HOME")),
            _ => self.home_config_path(home),
        }
    }

    /// The home-derived config path, ignoring any env-named config directory.
    ///
    /// The manifest renders paths against a sentinel home, so it must never
    /// leak the real env-named directory a machine happens to carry.
    fn home_config_path(self, home: &Path) -> PathBuf {
        match self {
            Self::Claude => home.join(".claude.json"),
            Self::Cursor => home.join(".cursor").join("mcp.json"),
            Self::Codex => home.join(".codex").join("config.toml"),
            Self::Zed => zed_settings_path(home),
            Self::OpenCode => opencode_global_config_path(home),
            Self::VSCode => vscode_user_config_path(home),
            Self::Gemini => gemini_user_config_path(home, None),
        }
    }

    /// Prefer project scope where the host supports it, so the server's
    /// workspace and vault stay aligned with the folder using it.
    ///
    /// A host registered at user scope resolves its user path here even when
    /// a workspace is given; its writer may still pin that workspace through
    /// the entry itself rather than through a project file.
    pub fn config_path_for(self, home: &Path, workspace: Option<&Path>) -> PathBuf {
        match (self, workspace) {
            (Self::OpenCode, Some(workspace)) => opencode_project_config_path(workspace),
            (Self::VSCode, Some(workspace)) => vscode_project_config_path(workspace),
            _ => self.config_path(home),
        }
    }

    /// Parse every `--clients` value in one place.
    pub fn parse_list(names: &[String]) -> Result<Vec<Self>> {
        let mut out = Vec::new();
        for name in names {
            let kind = Self::from_name(name).ok_or_else(|| {
                let known: Vec<&str> = Self::ALL.iter().map(|kind| kind.name()).collect();
                anyhow::anyhow!("unknown client {name:?}; use {}", known.join(", "))
            })?;
            if !out.contains(&kind) {
                out.push(kind);
            }
        }
        Ok(out)
    }
}

/// A machine-readable description of every supported host, in
/// [`ClientKind::ALL`] order.
///
/// The web host list and CLI help can read this instead of keeping a second
/// hand-maintained list. Paths are rendered against a sentinel home/workspace
/// so the output is stable across machines and never contains a real user's
/// directory; the same path functions the read/write paths call produce them.
pub fn manifest() -> Vec<serde_json::Value> {
    let home = Path::new("<home>");
    let workspace = Path::new("<workspace>");
    ClientKind::ALL
        .into_iter()
        .map(|kind| {
            // Hosts without project scope report the user path here too. The
            // sentinel rendering uses the home-derived paths only, so an
            // env-named config directory on this machine never leaks into a
            // document meant to be stable across machines.
            json!({
                "name": kind.name(),
                "aliases": kind.aliases(),
                "binary": kind.binary(),
                "user_config_path": kind.home_config_path(home).display().to_string(),
                "project_config_path": match kind {
                    ClientKind::OpenCode | ClientKind::VSCode => kind
                        .config_path_for(home, Some(workspace))
                        .display()
                        .to_string(),
                    _ => kind.home_config_path(home).display().to_string(),
                },
                "container_key": kind.container_key(),
                "registration_strategy": kind.registration_strategy(),
                "deep_link_supported": kind.supports_deep_link(),
            })
        })
        .collect()
}

/// A config path honouring an env-named config directory: the override
/// directory plus the file's own name when set and non-empty, the
/// home-derived relative path otherwise. Pure in the override value so tests
/// need no environment mutation.
fn config_path_with_override(
    home: &Path,
    home_relative: &Path,
    override_dir: Option<std::ffi::OsString>,
    override_file: &str,
) -> PathBuf {
    match override_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir).join(override_file),
        None => home.join(home_relative),
    }
}

/// The user-scope settings path under the env-named home when that variable
/// is set and non-empty, else under the supplied home. The named home holds
/// the same dotted directory the supplied home does. Pure in the override
/// value so tests need no environment mutation.
fn gemini_user_config_path(home: &Path, cli_home: Option<std::ffi::OsString>) -> PathBuf {
    config_path_with_override(
        home,
        Path::new(".gemini/settings.json"),
        cli_home,
        ".gemini/settings.json",
    )
}

/// OpenCode reads both `opencode.json` and `opencode.jsonc`; its own CLI writes
/// `opencode.json` when both exist, so prefer that and fall back to JSONC.
fn opencode_config_paths_for(home: &Path, workspace: Option<&Path>) -> Vec<PathBuf> {
    let directory = match workspace {
        Some(workspace) => workspace.to_path_buf(),
        None => home.join(".config").join("opencode"),
    };
    let existing: Vec<PathBuf> = ["opencode.json", "opencode.jsonc"]
        .into_iter()
        .map(|name| directory.join(name))
        .filter(|path| path.is_file())
        .collect();
    if existing.is_empty() {
        vec![directory.join("opencode.json")]
    } else {
        existing
    }
}

fn opencode_existing_config_paths(home: &Path, workspace: Option<&Path>) -> Vec<PathBuf> {
    opencode_config_paths_for(home, workspace)
        .into_iter()
        .filter(|path| path.is_file())
        .collect()
}

fn opencode_global_config_path(home: &Path) -> PathBuf {
    opencode_config_paths_for(home, None)[0].clone()
}

fn opencode_project_config_path(workspace: &Path) -> PathBuf {
    let existing: Vec<PathBuf> = ["opencode.json", "opencode.jsonc"]
        .into_iter()
        .map(|name| workspace.join(name))
        .filter(|path| path.is_file())
        .collect();
    existing
        .into_iter()
        .next()
        .unwrap_or_else(|| workspace.join("opencode.json"))
}

fn zed_settings_path(home: &Path) -> PathBuf {
    // Every candidate stays under `home`. Consulting `%APPDATA%` here was a home
    // escape: a caller that passed a sandbox home (a test, an isolated install)
    // was pointed at the real user's Zed settings, and `mcp add` then refused to
    // rewrite a JSONC file it had no business reading.
    let xdg = home.join(".config").join("zed").join("settings.json");
    let roaming = home
        .join("AppData")
        .join("Roaming")
        .join("Zed")
        .join("settings.json");
    let default = if cfg!(windows) {
        roaming.clone()
    } else {
        xdg.clone()
    };

    // Zed has moved its settings file between releases. An existing file wins;
    // the platform default is used when this is a fresh registration.
    let mut candidates: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        candidates.push(roaming);
        candidates.push(xdg.clone());
    } else {
        if cfg!(target_os = "macos") {
            candidates.push(
                home.join("Library")
                    .join("Application Support")
                    .join("Zed")
                    .join("settings.json"),
            );
            candidates.push(home.join(".zed").join("settings.json"));
        }
        candidates.push(xdg.clone());
    }
    candidates
        .into_iter()
        .find(|path| path.exists())
        .unwrap_or(default)
}

/// VS Code's user-level `mcp.json`.
///
/// The documented locations are `%APPDATA%\Code\User\mcp.json` on Windows,
/// `~/.config/Code/User/mcp.json` on Linux and
/// `~/Library/Application Support/Code/User/mcp.json` on macOS. As with Zed,
/// the path is derived from the home the caller supplied instead of reading
/// `%APPDATA%` directly: an isolated caller must never be pointed at the real
/// user's editor config. On Windows `%APPDATA%` is `home\AppData\Roaming`.
fn vscode_user_config_path(home: &Path) -> PathBuf {
    let user = Path::new("Code").join("User").join("mcp.json");
    if cfg!(windows) {
        home.join("AppData").join("Roaming").join(user)
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support").join(user)
    } else {
        home.join(".config").join(user)
    }
}

/// VS Code's workspace-scoped `mcp.json`, committed beside the project.
fn vscode_project_config_path(workspace: &Path) -> PathBuf {
    workspace.join(".vscode").join("mcp.json")
}

/// The registration to write: either an HTTP endpoint or a local stdio
/// command. One struct rather than two so every client writer reads the same
/// shape and a local entry cannot be mistaken for a cloud one.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The MCP endpoint. Empty for a stdio registration.
    pub url: String,
    /// Bearer token. Written into the client's config only, unless the host
    /// supports an environment indirection and `token_env` is set.
    pub token: Option<String>,
    /// Env var a supporting host should read the bearer from instead of
    /// storing the token in its config. `None` keeps the legacy inline form.
    pub token_env: Option<String>,
    /// Tool names a host with a deny list should not offer. Empty unless the
    /// registering side asked for a narrowed surface, such as a read-only
    /// local entry, where prompting for a refused call helps nobody.
    pub disabled_tools: Vec<String>,
    /// Local command to launch. `Some` means stdio, and `url` is ignored.
    pub command: Option<String>,
    /// Arguments passed to `command`.
    pub args: Vec<String>,
    /// Environment variables set for `command`.
    pub env: BTreeMap<String, String>,
    /// Working directory a host that supports one should launch `command`
    /// in. `None` leaves the host's own launch directory in place.
    pub cwd: Option<String>,
}

impl Entry {
    /// An HTTP registration for a hosted or loopback MCP endpoint.
    pub fn http(url: impl Into<String>, token: Option<String>) -> Self {
        Self {
            url: url.into(),
            token,
            token_env: None,
            disabled_tools: Vec::new(),
            command: None,
            args: Vec::new(),
            env: BTreeMap::new(),
            cwd: None,
        }
    }

    /// A local stdio registration. The command is launched by the host, so the
    /// vault path and the read-only switch travel in `env`/`args`, not in
    /// memnoth's own config.
    pub fn stdio(
        command: impl Into<String>,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    ) -> Self {
        Self {
            url: String::new(),
            token: None,
            token_env: None,
            disabled_tools: Vec::new(),
            command: Some(command.into()),
            args,
            env,
            cwd: None,
        }
    }

    /// Whether this entry launches a process instead of dialing a URL.
    pub fn is_stdio(&self) -> bool {
        self.command.is_some()
    }

    fn authorization(&self) -> Option<String> {
        self.token.as_ref().map(|token| format!("Bearer {token}"))
    }

    /// The launch directory to write, when one was named and is not blank.
    fn cwd_value(&self) -> Option<String> {
        self.cwd
            .as_deref()
            .map(str::trim)
            .filter(|cwd| !cwd.is_empty())
            .map(str::to_string)
    }

    /// The entry the JSON-shaped clients hold, with the transport named the
    /// way `kind`'s template names it (see [`ClientKind::transport_marker`]).
    fn json_for(&self, kind: ClientKind) -> Value {
        // The dedicated-writer host carries its launch directory and an
        // explicit confirmation flag on a local entry, and never a timeout:
        // omitting the budget leaves the host default in place. Its remote
        // shape is refused by the writer, so only the local form is named
        // here; the snippet renders the remote form by hand, masked.
        if kind == ClientKind::Gemini && self.is_stdio() {
            let mut value = self.json();
            if let Value::Object(object) = &mut value {
                if let Some(cwd) = self.cwd_value() {
                    object.insert("cwd".into(), json!(cwd));
                }
                object.insert("trust".into(), json!(false));
            }
            return value;
        }
        let mut value = self.json();
        let typed = match kind.transport_marker() {
            TransportMarker::Always => Some(if self.is_stdio() { "stdio" } else { "http" }),
            TransportMarker::StdioOnly => self.is_stdio().then_some("stdio"),
            TransportMarker::Never => None,
        };
        if let (Some(typed), Value::Object(object)) = (typed, &mut value) {
            object.insert("type".into(), json!(typed));
        }
        value
    }

    /// The entry the JSON-shaped clients hold.
    fn json(&self) -> Value {
        let mut object = Map::new();
        if let Some(command) = &self.command {
            object.insert("command".into(), json!(command));
            object.insert("args".into(), json!(self.args));
            if !self.env.is_empty() {
                object.insert("env".into(), json!(self.env));
            }
            return Value::Object(object);
        }
        object.insert("url".into(), json!(self.url));
        if let Some(authorization) = self.authorization() {
            let mut headers = Map::new();
            headers.insert("Authorization".into(), json!(authorization));
            object.insert("headers".into(), Value::Object(headers));
        }
        Value::Object(object)
    }
}

/// The home directory, for callers that have no context (tests pass one in).
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/// Read client state in the current project where the host supports it.
#[cfg(test)]
fn status(kind: ClientKind, home: &Path, expected_url: &str) -> ClientStatus {
    status_for_workspace(kind, home, None, expected_url)
}

pub fn status_for_workspace(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    expected_url: &str,
) -> ClientStatus {
    status_with_registration(kind, home, workspace, expected_url).0
}

/// The status of one named entry in a host config.
pub fn status_named_for_workspace(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    expected_url: &str,
    name: &str,
) -> ClientStatus {
    status_named_with_registration(kind, home, workspace, expected_url, name).0
}

/// The status, plus what the registered entry type-checks to.
///
/// One parse answers both, so a caller never has to read the prose in
/// [`ClientStatus::detail`] to learn the transport.
pub fn status_with_registration(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    expected_url: &str,
) -> (ClientStatus, Option<Registration>) {
    status_named_with_registration(kind, home, workspace, expected_url, SERVER_NAME)
}

/// The status of one named entry (Memnoth's is `memnoth`), for catalog
/// read-back verification that must not confuse a third-party entry with ours.
pub fn status_named_with_registration(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    expected_url: &str,
    name: &str,
) -> (ClientStatus, Option<Registration>) {
    let path = match kind {
        ClientKind::OpenCode => opencode_path_with_entry(home, workspace, name),
        _ => kind.config_path_for(home, workspace),
    };
    let path_text = path.display().to_string();
    if !path.exists() {
        let detail = if is_parked(kind, home, workspace, name) {
            format!("disabled (parked; no config file) — enable to restore `{name}`")
        } else {
            "no config file".to_string()
        };
        return (
            ClientStatus {
                client: kind.name().to_string(),
                path: path_text,
                present: false,
                registered: false,
                found: false,
                ok: true,
                detail,
            },
            None,
        );
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => {
            return (
                ClientStatus {
                    client: kind.name().to_string(),
                    path: path_text,
                    present: true,
                    registered: false,
                    found: false,
                    ok: true,
                    detail: format!("unreadable: {error}"),
                },
                None,
            );
        }
    };

    let parsed = match kind {
        ClientKind::Codex => read_codex_entry_named(&text, name).map(|entry| ParsedJson {
            entry,
            jsonc: false,
        }),
        ClientKind::Claude
        | ClientKind::Cursor
        | ClientKind::Gemini
        | ClientKind::Zed
        | ClientKind::VSCode => read_json_entry_case_insensitive(&text, name, kind.container_key()),
        ClientKind::OpenCode => read_opencode_entry_named(&text, name),
    };

    // A JSONC file still answers whether Memnoth is registered. Keep the format
    // visible in status so a user knows which host-owned writer will preserve it.
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            return (
                ClientStatus {
                    client: kind.name().to_string(),
                    path: path_text,
                    present: true,
                    registered: false,
                    found: false,
                    // A file we cannot parse is not a healthy config: doctor's
                    // `!status.ok && detail.contains("cannot parse")` check would
                    // otherwise never fire and a broken file went unreported.
                    ok: false,
                    detail: format!("cannot parse: {error}"),
                },
                None,
            );
        }
    };
    let note = if parsed.jsonc {
        if kind == ClientKind::OpenCode {
            OPENCODE_JSONC_NOTE
        } else {
            JSONC_NOTE
        }
    } else {
        ""
    };

    match parsed.entry {
        None => (
            ClientStatus {
                client: kind.name().to_string(),
                path: path_text,
                present: true,
                registered: false,
                found: false,
                ok: true,
                detail: if is_parked(kind, home, workspace, name) {
                    format!("disabled (parked{note}) — enable to restore `{name}`")
                } else {
                    format!("no `{name}` entry{note}")
                },
            },
            None,
        ),
        Some(entry) => {
            let registered = true;
            let local = entry.get("command").is_some_and(|command| {
                command.is_string() || command.as_array().is_some_and(|args| !args.is_empty())
            });
            // Reading accepts the legacy remote key spelling a hand-written
            // entry may carry; writing never emits it.
            let url = entry
                .get("url")
                .or_else(|| entry.get("httpUrl"))
                .and_then(Value::as_str);
            let headers = match kind {
                ClientKind::Codex => entry.get("http_headers"),
                _ => entry.get("headers"),
            };
            let bearer_token = entry
                .get("bearer_token_env_var")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string);
            let authorization = headers
                .and_then(|headers| headers.get("Authorization"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let authorized = authorization.is_some() || bearer_token.is_some();
            let command = stdio_command(&entry);
            let command_exists = command.as_deref().is_some_and(command_program_exists);
            let args = stdio_args(&entry);
            let vault_path = if local {
                registered_vault_path(&args, workspace, home)
            } else {
                None
            };
            let vault_exists = match &vault_path {
                Some(path) if path.is_file() => Some(true),
                Some(path) if path.parent().is_some_and(Path::is_dir) => Some(false),
                _ => None,
            };
            let mut detail = if local {
                format!("registered (local stdio){note}")
            } else {
                match url {
                    Some(url) if url != expected_url => {
                        format!("registered, but url is {url}{note}")
                    }
                    _ => match authorized {
                        true => format!("registered{note}"),
                        false => format!("registered without an Authorization header{note}"),
                    },
                }
            };
            if local
                && let Some(program) = command.as_deref()
                && !command_exists
            {
                detail.push_str(&format!(
                    " (command `{program}` not found on this machine; stale registration — re-run `mn mcp add --local --clients {}`)",
                    kind.name()
                ));
            }
            if local
                && vault_exists == Some(false)
                && let Some(vault) = vault_path.as_deref()
            {
                detail.push_str(&format!(
                    " (vault `{}` not found; stale registration — re-run `mn mcp add --local --clients {}` or restore the vault)",
                    vault.display(),
                    kind.name()
                ));
            }
            if let Some(env_name) = bearer_token.as_deref()
                && std::env::var(env_name)
                    .map(|value| value.trim().is_empty())
                    .unwrap_or(true)
            {
                detail.push_str(&format!(
                    " (bearer_token_env_var=${env_name} is not set in this environment; the host must resolve it)"
                ));
            }
            if let Some(expired_at) = embedded_bearer_expiry(&authorization) {
                detail.push_str(&format!(
                    " (embedded bearer expired at epoch {expired_at}; re-register with `mn mcp add --clients {}` to refresh it)",
                    kind.name()
                ));
            }
            let registration = Registration {
                transport: if local {
                    Transport::Stdio
                } else {
                    Transport::Http
                },
                url: url.map(str::to_string),
                authorized,
                command,
                command_exists,
                vault: vault_path.map(|path| path.display().to_string()),
                vault_exists,
                enabled: if name.eq_ignore_ascii_case(SERVER_NAME) {
                    enabled_state(kind, home, workspace)
                } else {
                    None
                },
            };
            (
                ClientStatus {
                    client: kind.name().to_string(),
                    path: path_text,
                    present: true,
                    registered,
                    found: registered,
                    ok: true,
                    detail,
                },
                Some(registration),
            )
        }
    }
}

/// Every argument a stdio entry passes after the program: the tail of an
/// OpenCode command vector plus any separate `args` array.
fn stdio_args(entry: &Value) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(Value::Array(argv)) = entry.get("command") {
        args.extend(
            argv.iter()
                .skip(1)
                .filter_map(Value::as_str)
                .map(str::to_string),
        );
    }
    if let Some(Value::Array(extra)) = entry.get("args") {
        args.extend(extra.iter().filter_map(Value::as_str).map(str::to_string));
    }
    args
}

/// The absolute vault path a stdio entry passes with `--db`, when present.
/// A relative path is resolved from the host's workspace, matching launch cwd.
fn registered_vault_path(
    args: &[String],
    workspace: Option<&Path>,
    home: &Path,
) -> Option<PathBuf> {
    let raw = args
        .windows(2)
        .find(|pair| pair[0] == "--db")
        .map(|pair| pair[1].as_str())
        .or_else(|| args.iter().find_map(|arg| arg.strip_prefix("--db=")))?;
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(workspace.unwrap_or(home).join(path))
    }
}

/// The program token a stdio entry launches: a plain `command` string, or the
/// first element of OpenCode's command vector.
fn stdio_command(entry: &Value) -> Option<String> {
    match entry.get("command") {
        Some(Value::String(command)) if !command.trim().is_empty() => {
            Some(command.trim().to_string())
        }
        Some(Value::Array(argv)) => argv
            .first()
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .map(str::to_string),
        _ => None,
    }
}

/// Whether a registered program resolves now.
///
/// A path-like command is checked as a file; a bare name goes through the same
/// `PATH` lookup host detection uses. Under `cfg!(test)` that lookup is
/// disabled by design (see [`find_binary`]), so unit tests see `false` for
/// bare names — the production binary resolves them normally.
pub fn command_program_exists(program: &str) -> bool {
    if program.contains(['/', '\\']) {
        Path::new(program).is_file()
    } else {
        find_binary(program).is_some()
    }
}

/// The `exp` claim of an embedded bearer, when it is a JWT that has expired.
pub(crate) fn embedded_bearer_expiry(authorization: &Option<String>) -> Option<i64> {
    let header = authorization.as_deref()?;
    let token = header.strip_prefix("Bearer ").unwrap_or(header).trim();
    let exp = jwt_exp(token)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs() as i64;
    (exp <= now).then_some(exp)
}

/// The payload claims of a JWT without verifying it — display/context only,
/// never an authorization decision.
pub(crate) fn jwt_claims(token: &str) -> Option<Value> {
    let mut parts = token.split('.');
    let _header = parts.next()?;
    let payload = parts.next()?;
    if parts.next().is_none() || parts.next().is_some() {
        return None;
    }
    let bytes = base64url_decode(payload)?;
    serde_json::from_slice(&bytes).ok()
}

/// Parse the `exp` claim of a JWT without verifying it — expiry display only,
/// never an authorization decision.
pub(crate) fn jwt_exp(token: &str) -> Option<i64> {
    let value = jwt_claims(token)?;
    value.get("exp").and_then(Value::as_i64).or_else(|| {
        value
            .get("exp")
            .and_then(Value::as_u64)
            .map(|exp| exp.min(i64::MAX as u64) as i64)
    })
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    fn value_of(byte: u8) -> Option<u32> {
        match byte {
            b'A'..=b'Z' => Some((byte - b'A') as u32),
            b'a'..=b'z' => Some((byte - b'a' + 26) as u32),
            b'0'..=b'9' => Some((byte - b'0' + 52) as u32),
            b'-' => Some(62),
            b'_' => Some(63),
            b'=' => Some(0),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4 + 3);
    for chunk in bytes.chunks(4) {
        let mut vals = [0u32; 4];
        for (index, byte) in chunk.iter().enumerate() {
            vals[index] = value_of(*byte)?;
        }
        let triple = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        out.push((triple >> 16) as u8);
        if chunk.len() > 2 {
            out.push((triple >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(triple as u8);
        }
    }
    Some(out)
}

/// Whether the host's own config switches the Memnoth server off.
///
/// Only hosts with a real config-level switch answer; `None` is not "enabled",
/// it is "this host has no such field" and must render as `—`.
///
/// * OpenCode (v2) stores the inverse: `mcp.servers.memnoth.disabled`.
/// * Claude Code keeps a per-project `disabledMcpServers` list in
///   `~/.claude.json`, written when a server is toggled off in `/mcp`.
pub fn enabled_state(kind: ClientKind, home: &Path, workspace: Option<&Path>) -> Option<bool> {
    match kind {
        ClientKind::OpenCode => {
            for path in opencode_existing_config_paths(home, workspace) {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                let Ok(root) = parse_jsonc_value(&text) else {
                    continue;
                };
                let Some((entry, shape)) = opencode_find_entry_with_shape(&root, SERVER_NAME)
                else {
                    continue;
                };
                return Some(opencode_entry_enabled(shape, &entry));
            }
            None
        }
        ClientKind::Codex => {
            let text = std::fs::read_to_string(kind.config_path(home)).ok()?;
            codex_enabled(&text)
        }
        ClientKind::Claude => {
            let text = std::fs::read_to_string(ClientKind::Claude.config_path(home)).ok()?;
            let root: Value = serde_json::from_str(&text).ok()?;
            let workspace =
                workspace_or_env_dir(workspace, std::env::var_os("CLAUDE_PROJECT_DIR"))?;
            let want = normalize_project_key(&workspace.display().to_string());
            let project = root
                .get("projects")?
                .as_object()?
                .iter()
                .find(|(key, _)| normalize_project_key(key) == want)
                .map(|(_, value)| value)?;
            let disabled = project
                .get("disabledMcpServers")
                .and_then(Value::as_array)
                .is_some_and(|list| list.iter().any(|name| name.as_str() == Some(SERVER_NAME)));
            Some(!disabled)
        }
        ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode | ClientKind::Gemini => {
            if is_parked(kind, home, workspace, SERVER_NAME) {
                return Some(false);
            }
            let path = kind.config_path_for(home, workspace);
            let text = std::fs::read_to_string(path).ok()?;
            let root = parse_jsonc_value(&text).ok()?;
            entry_in_container(&root, kind.container_key(), SERVER_NAME).map(|_| true)
        }
    }
}

/// One MCP server found in a host's config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredServer {
    /// The server name as the host config spells it.
    pub name: String,
    /// The host that owns the entry.
    pub host: String,
    /// The host's own switch, when it has one.
    pub enabled: Option<bool>,
}

/// Every MCP server each host config names, not just Memnoth's.
///
/// The Catalog tab lists what is already on the machine before it suggests
/// anything new, and "already there" has to include third-party servers this
/// CLI did not write. Reading the whole map is the only way to know.
///
/// A host whose file cannot be parsed contributes nothing rather than failing
/// the sweep: one broken config must not hide the other hosts.
pub fn discover_servers(home: &Path, workspace: Option<&Path>) -> Vec<DiscoveredServer> {
    let mut found = Vec::new();
    for kind in ClientKind::ALL {
        if kind == ClientKind::OpenCode {
            // OpenCode merges both config files and accepts both the v2
            // `mcp.servers` container and legacy top-level `mcp.<name>` rows.
            let mut merged: std::collections::BTreeMap<String, Option<bool>> =
                std::collections::BTreeMap::new();
            for path in opencode_existing_config_paths(home, workspace) {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for (name, enabled) in opencode_servers(&text) {
                    merged.entry(name).or_insert(enabled);
                }
            }
            for (name, enabled) in merged {
                found.push(DiscoveredServer {
                    name,
                    host: kind.name().to_string(),
                    enabled,
                });
            }
            continue;
        }
        let path = kind.config_path_for(home, workspace);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let entries: Vec<(String, Option<bool>)> = match kind {
            ClientKind::Codex => codex_servers(&text),
            ClientKind::Claude
            | ClientKind::Cursor
            | ClientKind::Gemini
            | ClientKind::VSCode
            | ClientKind::Zed => {
                let root: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                json_servers(&root, kind.container_key())
            }
            ClientKind::OpenCode => Vec::new(),
        };
        for (name, enabled) in entries {
            found.push(DiscoveredServer {
                name,
                host: kind.name().to_string(),
                enabled,
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name).then(a.host.cmp(&b.host)));
    found
}

fn json_servers(root: &Value, container: &str) -> Vec<(String, Option<bool>)> {
    let Some(map) = root.get(container).and_then(Value::as_object) else {
        return Vec::new();
    };
    map.keys().map(|name| (name.clone(), None)).collect()
}

fn parse_jsonc_value(text: &str) -> Result<Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(root) => Ok(root),
        Err(error) => serde_json::from_str::<Value>(&strip_jsonc(text))
            .map_err(|_| anyhow::anyhow!("not valid JSON or JSONC: {error}")),
    }
}

/// Whether a value inside OpenCode's `mcp` object is a server definition rather
/// than a nested container or unrelated setting.
fn opencode_is_server_entry(value: &Value) -> bool {
    value.as_object().is_some_and(|object| {
        [
            "type",
            "command",
            "url",
            "httpUrl",
            "enabled",
            "environment",
            "headers",
            "disabled",
        ]
        .iter()
        .any(|key| object.contains_key(*key))
    })
}

/// The v2 `mcp.servers` container, only when it actually holds server entries
/// (or is empty). A legacy server literally named `servers` is not a container.
fn opencode_nested_container(root: &Value) -> Option<&serde_json::Map<String, Value>> {
    let servers = root.get("mcp")?.as_object()?.get("servers")?.as_object()?;
    (servers.is_empty() || servers.values().all(opencode_is_server_entry)).then_some(servers)
}

/// Which shape an OpenCode server entry has. OpenCode v2.6 reads both:
/// legacy top-level `mcp.<name>` entries (switch field `enabled`) and the
/// nested `mcp.servers.<name>` container its own CLI writes (switch field
/// `disabled`). They are not interchangeable: a top-level `disabled` is
/// ignored, and a nested `enabled: false` does not disable the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenCodeShape {
    Nested,
    TopLevel,
}

fn opencode_entry_enabled(shape: OpenCodeShape, entry: &Value) -> bool {
    match shape {
        OpenCodeShape::Nested => !entry
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        OpenCodeShape::TopLevel => entry
            .get("enabled")
            .and_then(Value::as_bool)
            .unwrap_or(true),
    }
}

fn opencode_find_entry_with_shape(root: &Value, name: &str) -> Option<(Value, OpenCodeShape)> {
    let mcp = root.get("mcp")?.as_object()?;
    let nested = opencode_nested_container(root);
    if let Some(servers) = nested
        && let Some((_, entry)) = servers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
    {
        return Some((entry.clone(), OpenCodeShape::Nested));
    }
    mcp.iter()
        .find(|(key, value)| {
            !(key.as_str() == "servers" && nested.is_some())
                && key.eq_ignore_ascii_case(name)
                && opencode_is_server_entry(value)
        })
        .map(|(_, value)| (value.clone(), OpenCodeShape::TopLevel))
}

fn opencode_find_entry<'a>(root: &'a Value, name: &str) -> Option<&'a Value> {
    let mcp = root.get("mcp")?.as_object()?;
    let nested = opencode_nested_container(root);
    if let Some(servers) = nested
        && let Some((_, entry)) = servers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
    {
        return Some(entry);
    }
    mcp.iter()
        .find(|(key, value)| {
            !(key.as_str() == "servers" && nested.is_some())
                && key.eq_ignore_ascii_case(name)
                && opencode_is_server_entry(value)
        })
        .map(|(_, value)| value)
}

/// The existing file that carries `name`, preferring `opencode.json` (where
/// the CLI writes) and falling back to the primary path when none does.
fn opencode_path_with_entry(home: &Path, workspace: Option<&Path>, name: &str) -> PathBuf {
    let existing = opencode_existing_config_paths(home, workspace);
    existing
        .iter()
        .find(|path| {
            std::fs::read_to_string(path)
                .ok()
                .and_then(|text| parse_jsonc_value(&text).ok())
                .is_some_and(|root| opencode_find_entry(&root, name).is_some())
        })
        .cloned()
        .or_else(|| existing.into_iter().next())
        .unwrap_or_else(|| match workspace {
            Some(workspace) => opencode_project_config_path(workspace),
            None => opencode_global_config_path(home),
        })
}

fn read_opencode_entry_for_workspace(
    home: &Path,
    workspace: Option<&Path>,
    name: &str,
) -> Option<Value> {
    for path in opencode_existing_config_paths(home, workspace) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(root) = parse_jsonc_value(&text) else {
            continue;
        };
        if let Some(entry) = opencode_find_entry(&root, name) {
            return Some(entry.clone());
        }
    }
    None
}

fn opencode_servers(text: &str) -> Vec<(String, Option<bool>)> {
    let root = match parse_jsonc_value(text) {
        Ok(root) => root,
        Err(_) => return Vec::new(),
    };
    let Some(mcp) = root.get("mcp").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut merged: std::collections::BTreeMap<String, Option<bool>> =
        std::collections::BTreeMap::new();
    let nested = opencode_nested_container(&root);
    if let Some(servers) = nested {
        for (name, value) in servers {
            merged.insert(
                name.clone(),
                Some(opencode_entry_enabled(OpenCodeShape::Nested, value)),
            );
        }
    }
    for (name, value) in mcp {
        if name == "servers" && nested.is_some() {
            continue;
        }
        if !opencode_is_server_entry(value) {
            continue;
        }
        merged
            .entry(name.clone())
            .or_insert(Some(opencode_entry_enabled(OpenCodeShape::TopLevel, value)));
    }
    merged.into_iter().collect()
}

fn codex_servers(text: &str) -> Vec<(String, Option<bool>)> {
    let Ok(value) = toml::from_str::<toml::Value>(text) else {
        return Vec::new();
    };
    let Some(map) = value.get("mcp_servers").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    map.iter()
        .map(|(name, value)| {
            let enabled = value
                .get("enabled")
                .and_then(toml::Value::as_bool)
                .unwrap_or(true);
            (name.clone(), Some(enabled))
        })
        .collect()
}

/// Flip a host's config-level switch, returning the file that changed.
///
/// Hosts without a switch refuse rather than pretend: a filesystem edit cannot
/// stop a server whose enablement lives in the host's own state.
pub fn set_enabled(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    enabled: bool,
) -> Result<String> {
    set_server_enabled(kind, home, workspace, SERVER_NAME, enabled)
}

/// Flip the switch for any server name the host config holds.
pub fn set_server_enabled(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    name: &str,
    enabled: bool,
) -> Result<String> {
    match kind {
        ClientKind::OpenCode => set_opencode_enabled(home, workspace, name, enabled),
        ClientKind::Claude => set_claude_enabled(home, workspace, name, enabled),
        ClientKind::Codex => set_codex_enabled(kind.config_path(home), name, enabled),
        ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode | ClientKind::Gemini => {
            park_json_server(kind, home, workspace, name, enabled)
        }
    }
}

/// Where a host's entry sits while it is switched off.
///
/// Only hosts without a documented config-level switch use this: Cursor, Zed,
/// VS Code and Gemini. The entry is removed from the host config (so the host
/// really cannot offer it) and the exact JSON value is kept under Memnoth's
/// home so `enable` restores the same command, headers and environment.
fn park_store_path(home: &Path) -> PathBuf {
    home.join(".memnoth").join("mcp-parked.json")
}

fn parked_scope(kind: ClientKind, workspace: Option<&Path>) -> String {
    if kind.supports_project_scope() {
        workspace
            .map(|workspace| normalize_project_key(&workspace.display().to_string()))
            .unwrap_or_else(|| "user".to_string())
    } else {
        "user".to_string()
    }
}

fn parked_key(kind: ClientKind, workspace: Option<&Path>, name: &str) -> String {
    format!(
        "{}|{}|{}",
        kind.name(),
        parked_scope(kind, workspace),
        name.to_ascii_lowercase()
    )
}

fn read_parked(home: &Path) -> BTreeMap<String, Value> {
    let Ok(text) = std::fs::read_to_string(park_store_path(home)) else {
        return BTreeMap::new();
    };
    let Ok(root) = serde_json::from_str::<Value>(&text) else {
        return BTreeMap::new();
    };
    root.get("entries")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

fn write_parked(home: &Path, entries: &BTreeMap<String, Value>) -> Result<()> {
    let path = park_store_path(home);
    let root = json!({ "version": 1, "entries": entries });
    let mut text = serde_json::to_string_pretty(&root).context("cannot serialize parked entry")?;
    text.push('\n');
    atomic_write(&path, &text, false)
}

/// Whether `name` is currently switched off by the parked-entry mechanism.
pub fn is_parked(kind: ClientKind, home: &Path, workspace: Option<&Path>, name: &str) -> bool {
    read_parked(home).contains_key(&parked_key(kind, workspace, name))
}

fn park_json_server(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    name: &str,
    enabled: bool,
) -> Result<String> {
    let path = kind.config_path_for(home, workspace);
    let key = parked_key(kind, workspace, name);
    let container = kind.container_key();
    let mut entries = read_parked(home);
    if enabled {
        let raw = entries
            .remove(&key)
            .with_context(|| format!("{name} is not switched off in {}", kind.name()))?;
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let edited = json_upsert_raw_entry(&text, container, name, &raw, &path)?;
        atomic_write(&path, &edited, true)?;
        write_parked(home, &entries)?;
        return Ok(path.display().to_string());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let root = parse_jsonc_value(&text)?;
    let servers = root
        .get(container)
        .and_then(Value::as_object)
        .with_context(|| format!("{} has no `{container}` object", path.display()))?;
    let actual = servers
        .keys()
        .find(|key| key.eq_ignore_ascii_case(name))
        .cloned()
        .with_context(|| format!("{} has no `{name}` entry", path.display()))?;
    let raw = servers
        .get(&actual)
        .cloned()
        .context("server entry is not a JSON value")?;
    let edited = json_remove_member_preserving(&text, &[container], &actual, &path)?;
    atomic_write(&path, &edited, true)?;
    entries.insert(key, raw);
    write_parked(home, &entries)?;
    Ok(path.display().to_string())
}

/// Byte offset of the object/value at a dotted key path in masked JSONC.
fn jsonc_value_span(masked: &str, path: &[&str]) -> Option<(usize, usize)> {
    let bytes = masked.as_bytes();
    let root_open = bytes.iter().position(|byte| !byte.is_ascii_whitespace())?;
    if bytes.get(root_open) != Some(&b'{') {
        return None;
    }
    let mut object_open = root_open;
    let mut depth = 1usize;
    let mut value_start = root_open;
    let mut value_end = root_open;
    for (index, key) in path.iter().enumerate() {
        let close = super::matching_close(bytes, object_open)?;
        let value = super::find_member_value(masked, key, object_open + 1, close, depth)?;
        value_start = value;
        if index + 1 < path.len() {
            if bytes.get(value) != Some(&b'{') {
                return None;
            }
            object_open = value;
            depth += 1;
        } else {
            let end = super::json_value_end(bytes, value)?;
            value_end = end;
        }
    }
    if path.is_empty() {
        value_end = super::json_value_end(bytes, root_open)?;
    }
    let mut trimmed = value_end;
    while trimmed > value_start && bytes[trimmed - 1].is_ascii_whitespace() {
        trimmed -= 1;
    }
    Some((value_start, trimmed))
}

/// Human key path for a value inside a JSONC object, to splice only that value.
fn replace_jsonc_value(
    text: &str,
    path: &[&str],
    replacement: &Value,
    display_path: &Path,
) -> Result<String> {
    let masked = super::mask_jsonc(text);
    let (start, end) = jsonc_value_span(&masked, path).with_context(|| {
        format!(
            "cannot locate `{}` in {}; refusing to rewrite it",
            path.join("."),
            display_path.display()
        )
    })?;
    let indent = super::line_indent(masked.as_bytes(), start);
    let pretty = super::indent_pretty(replacement, &indent);
    let mut edited = String::with_capacity(text.len() + pretty.len());
    edited.push_str(&text[..start]);
    edited.push_str(&pretty);
    edited.push_str(&text[end..]);
    parse_jsonc_value(&edited).with_context(|| {
        format!(
            "the edited {} is not valid JSONC; refusing to write it",
            display_path.display()
        )
    })?;
    Ok(edited)
}

/// Remove one member from an object in a JSONC (or plain JSON) file by
/// splicing byte ranges into the original text, keeping every other byte.
fn json_remove_member_preserving(
    text: &str,
    object_path: &[&str],
    name: &str,
    display_path: &Path,
) -> Result<String> {
    let masked = super::mask_jsonc(text);
    let bytes = masked.as_bytes();
    let root_open = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .filter(|at| bytes[*at] == b'{')
        .with_context(|| format!("{} does not hold a JSON object", display_path.display()))?;
    let mut object_open = root_open;
    let mut depth = 1usize;
    for key in object_path {
        let close = super::matching_close(bytes, object_open)
            .with_context(|| format!("{} has an unbalanced object", display_path.display()))?;
        let value = super::find_member_value(&masked, key, object_open + 1, close, depth)
            .with_context(|| format!("{} has no `{key}` object", display_path.display()))?;
        if bytes.get(value) != Some(&b'{') {
            bail!("`{key}` in {} is not an object", display_path.display());
        }
        object_open = value;
        depth += 1;
    }
    let object_close = super::matching_close(bytes, object_open)
        .with_context(|| format!("{} has an unbalanced object", display_path.display()))?;
    let needle = format!("\"{name}\"");
    let mut search = object_open + 1;
    let mut found = None;
    while search < object_close {
        let Some(relative) = masked
            .get(search..object_close)
            .and_then(|slice| slice.find(&needle))
        else {
            break;
        };
        let key_start = search + relative;
        let mut at = key_start + needle.len();
        while at < object_close && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes.get(at) == Some(&b':') && super::jsonc_depth_at(bytes, key_start) == depth {
            at += 1;
            while at < object_close && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            found = Some((key_start, at));
            break;
        }
        search = key_start + needle.len();
    }
    let (key_start, value_start) = found
        .with_context(|| format!("{} has no `{name}` entry to switch", display_path.display()))?;
    let value_end_index = super::json_value_end(bytes, value_start).with_context(|| {
        format!(
            "cannot find the end of `{name}` in {}",
            display_path.display()
        )
    })?;
    let mut value_end = value_end_index;
    while value_end > value_start && bytes[value_end - 1].is_ascii_whitespace() {
        value_end -= 1;
    }
    let mut range_start = key_start;
    let mut range_end = value_end;
    let mut after = value_end;
    while after < object_close && bytes[after].is_ascii_whitespace() {
        after += 1;
    }
    if bytes.get(after) == Some(&b',') {
        range_end = after + 1;
        while range_end < object_close && (bytes[range_end] == b' ' || bytes[range_end] == b'\t') {
            range_end += 1;
        }
    } else {
        let mut before = key_start;
        while before > object_open + 1 && bytes[before - 1].is_ascii_whitespace() {
            before -= 1;
        }
        if before > object_open + 1 && bytes[before - 1] == b',' {
            range_start = before - 1;
        }
    }
    let mut edited = String::with_capacity(text.len());
    edited.push_str(&text[..range_start]);
    edited.push_str(&text[range_end..]);
    parse_jsonc_value(&edited).with_context(|| {
        format!(
            "the edited {} is not valid JSONC; refusing to write it",
            display_path.display()
        )
    })?;
    Ok(edited)
}

/// Put a raw JSON entry back into a host container, preserving JSONC comments.
fn json_upsert_raw_entry(
    text: &str,
    container: &str,
    name: &str,
    raw: &Value,
    display_path: &Path,
) -> Result<String> {
    let base = if text.trim().is_empty() { "{}" } else { text };
    if serde_json::from_str::<Value>(&super::mask_jsonc(base)).is_err() {
        bail!(
            "{} is not valid JSONC; refusing to rewrite it",
            display_path.display()
        );
    }
    let masked = super::mask_jsonc(base);
    let parsed: Value = serde_json::from_str(&masked).context("config is not valid JSON")?;
    if let Some(existing) = parsed.get(container).and_then(Value::as_object)
        && let Some(actual) = existing
            .keys()
            .find(|key| key.eq_ignore_ascii_case(name))
            .cloned()
    {
        return replace_jsonc_value(base, &[container, &actual], raw, display_path);
    }
    if parsed.get(container).is_none() {
        let mut object = Map::new();
        object.insert(name.to_string(), raw.clone());
        return insert_jsonc_member(base, &[], container, &Value::Object(object), display_path);
    }
    insert_jsonc_member(base, &[container], name, raw, display_path)
}

/// Insert a new member at the top of an existing JSONC object.
fn insert_jsonc_member(
    text: &str,
    object_path: &[&str],
    name: &str,
    value: &Value,
    display_path: &Path,
) -> Result<String> {
    let masked = super::mask_jsonc(text);
    let bytes = masked.as_bytes();
    let root_open = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .filter(|at| bytes[*at] == b'{')
        .with_context(|| format!("{} does not hold a JSON object", display_path.display()))?;
    let mut object_open = root_open;
    for (depth, key) in (1usize..).zip(object_path.iter()) {
        let close = super::matching_close(bytes, object_open)
            .with_context(|| format!("{} has an unbalanced object", display_path.display()))?;
        let found = super::find_member_value(&masked, key, object_open + 1, close, depth)
            .with_context(|| format!("{} has no `{key}` object", display_path.display()))?;
        if bytes.get(found) != Some(&b'{') {
            bail!("`{key}` in {} is not an object", display_path.display());
        }
        object_open = found;
    }
    let object_close = super::matching_close(bytes, object_open)
        .with_context(|| format!("{} has an unbalanced object", display_path.display()))?;
    let empty = masked[object_open + 1..object_close].trim().is_empty();
    let base_indent = super::line_indent(bytes, object_open);
    let child_indent = format!("{base_indent}  ");
    let pretty = super::indent_pretty(value, &child_indent);
    let comma = if empty { "" } else { "," };
    let insertion = format!("\n{child_indent}\"{name}\": {pretty}{comma}");
    let mut edited = String::with_capacity(text.len() + insertion.len());
    edited.push_str(&text[..object_open + 1]);
    edited.push_str(&insertion);
    edited.push_str(&text[object_open + 1..]);
    parse_jsonc_value(&edited).with_context(|| {
        format!(
            "the edited {} is not valid JSONC; refusing to write it",
            display_path.display()
        )
    })?;
    Ok(edited)
}

/// The project directory a per-project record is keyed by: the caller's
/// workspace when given, else the env-named project directory the host
/// exports to the processes it launches. An explicit workspace always wins,
/// and an empty env value counts as unset. Pure in the env value so tests
/// need no environment mutation.
fn workspace_or_env_dir(
    workspace: Option<&Path>,
    env_dir: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    if let Some(workspace) = workspace {
        return Some(workspace.to_path_buf());
    }
    env_dir.filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

/// Claude keys projects by path with either separator and either case.
fn normalize_project_key(path: &str) -> String {
    path.replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn set_opencode_enabled(
    home: &Path,
    workspace: Option<&Path>,
    name: &str,
    enabled: bool,
) -> Result<String> {
    let path = opencode_path_with_entry(home, workspace, name);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let root = parse_jsonc_value(&text)?;
    let (server, shape) = opencode_find_entry_with_shape(&root, name).with_context(|| {
        format!(
            "{} has no `{name}` entry in mcp.servers or top-level mcp",
            path.display()
        )
    })?;
    let (shape, actual_key) = match shape {
        OpenCodeShape::Nested => {
            let key = root
                .get("mcp")
                .and_then(|mcp| mcp.get("servers"))
                .and_then(Value::as_object)
                .and_then(|servers| {
                    servers
                        .keys()
                        .find(|key| key.eq_ignore_ascii_case(name))
                        .cloned()
                })
                .unwrap_or_else(|| name.to_string());
            (shape, key)
        }
        OpenCodeShape::TopLevel => {
            let key = root
                .get("mcp")
                .and_then(Value::as_object)
                .and_then(|mcp| {
                    mcp.keys()
                        .find(|key| key.as_str() != "servers" && key.eq_ignore_ascii_case(name))
                        .cloned()
                })
                .unwrap_or_else(|| name.to_string());
            (shape, key)
        }
    };
    let mut updated = server;
    let updated = updated
        .as_object_mut()
        .context("OpenCode server entry is not an object")?;
    match shape {
        // Nested v2 entries take the inverse field; legacy top-level entries
        // take `enabled`. Each shape ignores the other field.
        OpenCodeShape::Nested => {
            updated.remove("enabled");
            if enabled {
                updated.remove("disabled");
            } else {
                updated.insert("disabled".to_string(), json!(true));
            }
        }
        OpenCodeShape::TopLevel => {
            updated.remove("disabled");
            updated.insert("enabled".to_string(), json!(enabled));
        }
    }
    let updated = Value::Object(updated.clone());
    let keys: Vec<&str> = match shape {
        OpenCodeShape::Nested => vec!["mcp", "servers", actual_key.as_str()],
        OpenCodeShape::TopLevel => vec!["mcp", actual_key.as_str()],
    };
    let edited = replace_jsonc_value(&text, &keys, &updated, &path)?;
    atomic_write(&path, &edited, false)?;
    Ok(path.display().to_string())
}

/// Codex keeps `enabled = false` inside `[mcp_servers.memnoth]`.
///
/// Absent means enabled, and the table must already exist: adding a server is
/// `mcp add`'s job, not this switch's.
fn codex_enabled(text: &str) -> Option<bool> {
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed == "[mcp_servers.memnoth]";
            continue;
        }
        if inside
            && let Some(value) = trimmed.strip_prefix("enabled")
            && let Some(value) = value.trim_start().strip_prefix('=')
        {
            return Some(value.trim() != "false");
        }
    }
    if text.contains("[mcp_servers.memnoth]") {
        Some(true)
    } else {
        None
    }
}

fn set_codex_enabled(path: PathBuf, name: &str, enabled: bool) -> Result<String> {
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let table = format!("[mcp_servers.{name}]");
    if !text.lines().any(|line| line.trim() == table) {
        anyhow::bail!("{} has no {table} table", path.display());
    }
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut header = None;
    let mut end = lines.len();
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed == table {
            header = Some(index);
        } else if header.is_some() && trimmed.starts_with('[') {
            end = index;
            break;
        }
    }
    let header = header.with_context(|| format!("{} lost its {name} table", path.display()))?;
    let mut found = None;
    for (index, line) in lines.iter().enumerate().take(end).skip(header + 1) {
        if line.trim_start().starts_with("enabled") {
            found = Some(index);
            break;
        }
    }
    let value = if enabled { "true" } else { "false" };
    match found {
        Some(index) => lines[index] = format!("enabled = {value}"),
        None => lines.insert(header + 1, format!("enabled = {value}")),
    }
    let mut out = lines.join("\n");
    out.push('\n');
    atomic_write(&path, &out, false)?;
    Ok(path.display().to_string())
}

fn set_claude_enabled(
    home: &Path,
    workspace: Option<&Path>,
    name: &str,
    enabled: bool,
) -> Result<String> {
    let workspace = workspace_or_env_dir(workspace, std::env::var_os("CLAUDE_PROJECT_DIR"))
        .context("a per-project switch needs a workspace, and no workspace was given")?;
    let path = ClientKind::Claude.config_path(home);
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let mut root: Value =
        serde_json::from_str(&text).with_context(|| format!("cannot parse {}", path.display()))?;
    let want = normalize_project_key(&workspace.display().to_string());
    let projects = root
        .get_mut("projects")
        .and_then(Value::as_object_mut)
        .with_context(|| format!("{} has no projects map", path.display()))?;
    let key = projects
        .keys()
        .find(|key| normalize_project_key(key) == want)
        .cloned()
        .with_context(|| {
            format!(
                "Claude has no project entry for {}; open it once in Claude Code first",
                workspace.display()
            )
        })?;
    let project = projects
        .get_mut(&key)
        .and_then(Value::as_object_mut)
        .with_context(|| format!("the Claude project entry {key} is not an object"))?;
    let list = project
        .entry("disabledMcpServers".to_string())
        .or_insert_with(|| json!([]));
    let list = list
        .as_array_mut()
        .context("disabledMcpServers is not an array")?;
    list.retain(|entry| entry.as_str() != Some(name));
    if !enabled {
        list.push(json!(name));
    }
    if list.is_empty() {
        project.remove("disabledMcpServers");
    }
    let mut text = serde_json::to_string_pretty(&root).context("cannot serialize the config")?;
    text.push('\n');
    atomic_write(&path, &text, false)?;
    Ok(path.display().to_string())
}

/// What a client's config said, and whether reading it needed JSONC rules.
struct ParsedJson {
    /// The `memnoth` entry, if the container holds one.
    entry: Option<Value>,
    /// Comments or trailing commas had to be stripped to read it.
    jsonc: bool,
}

/// Appended when a client writer cannot safely rewrite JSONC itself.
const JSONC_NOTE: &str = " (JSON with comments; this writer will not rewrite it)";
const OPENCODE_JSONC_NOTE: &str = " (OpenCode JSONC; read with comments preserved)";

/// Read a `memnoth` entry from a JSON or JSONC config.
///
/// Strict JSON is tried first, so an ordinary `mcp.json` is read by the same
/// parser that writes it. Only when that fails does the JSONC pass run — Zed's
/// `settings.json` is JSON-with-comments by design, and reporting a working
/// config as broken is a check that cannot read the file it was written for.
fn read_json_entry(text: &str, name: &str, container: &str) -> Result<ParsedJson> {
    let (root, jsonc) = match serde_json::from_str::<Value>(text) {
        Ok(root) => (root, false),
        Err(error) => match serde_json::from_str::<Value>(&strip_jsonc(text)) {
            Ok(root) => (root, true),
            // The strict error is the one reported: it points at a character in
            // the file the user can open, while the stripped copy is our
            // invention and its columns mean nothing to them.
            Err(_) => return Err(error).context("not valid JSON"),
        },
    };
    Ok(ParsedJson {
        entry: entry_in_container(&root, container, name),
        jsonc,
    })
}

/// One entry by name, exact spelling first, then case-insensitive: hosts
/// treat `Context7` and `context7` as the same server, and so do the
/// writers that reuse the existing spelling instead of duplicating it.
fn entry_in_container(root: &Value, container: &str, name: &str) -> Option<Value> {
    let servers = root.get(container).and_then(Value::as_object)?;
    if let Some(entry) = servers.get(name) {
        return Some(entry.clone());
    }
    servers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.clone())
}

fn read_json_entry_case_insensitive(text: &str, name: &str, container: &str) -> Result<ParsedJson> {
    read_json_entry(text, name, container)
}

fn read_opencode_entry_named(text: &str, name: &str) -> Result<ParsedJson> {
    let (root, jsonc) = match serde_json::from_str::<Value>(text) {
        Ok(root) => (root, false),
        Err(error) => match serde_json::from_str::<Value>(&strip_jsonc(text)) {
            Ok(root) => (root, true),
            Err(_) => return Err(error).context("not valid JSONC"),
        },
    };
    let entry = opencode_find_entry_with_shape(&root, name).map(|(entry, _)| entry);
    Ok(ParsedJson { entry, jsonc })
}

/// A JSONC text with comments and trailing commas removed, **for reading only**.
///
/// Deliberately not used by [`write_json`]: the stripped text is not the file the
/// user typed. Rewriting a hand-edited settings file from a de-commented copy
/// would delete every comment and reorder nothing — silently, and on a file whose
/// comments are the only record of why each setting is there. So the write path
/// keeps refusing a file it cannot parse strictly.
fn strip_jsonc(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut without_comments = String::with_capacity(text.len());
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;

    while index < chars.len() {
        let ch = chars[index];
        if in_string {
            without_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            index += 1;
            continue;
        }

        if ch == '"' {
            in_string = true;
            without_comments.push(ch);
            index += 1;
            continue;
        }

        // A `//` inside a string never reaches here: `in_string` is handled above.
        if ch == '/' && chars.get(index + 1) == Some(&'/') {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            // The newline is kept so a parse error still reports the right line.
            continue;
        }
        if ch == '/' && chars.get(index + 1) == Some(&'*') {
            index += 2;
            while index < chars.len()
                && !(chars[index] == '*' && chars.get(index + 1) == Some(&'/'))
            {
                index += 1;
            }
            index = (index + 2).min(chars.len());
            // One space, so `1/*c*/2` cannot become the token `12`.
            without_comments.push(' ');
            continue;
        }

        without_comments.push(ch);
        index += 1;
    }

    strip_trailing_commas(&without_comments)
}

/// Remove `,` that only whitespace separates from `}` or `]`, outside strings.
fn strip_trailing_commas(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut in_string = false;
    let mut escaped = false;
    // Byte index in `out` of the comma that is still a candidate, cleared by any
    // token that is not whitespace or a closing bracket.
    let mut pending: Option<usize> = None;

    for ch in chars {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                pending = None;
                out.push(ch);
            }
            ',' => {
                pending = Some(out.len());
                out.push(ch);
            }
            '}' | ']' => {
                if let Some(at) = pending.take() {
                    // The comma is ASCII, so the byte range is one character.
                    out.replace_range(at..at + 1, " ");
                }
                out.push(ch);
            }
            ch if ch.is_whitespace() => out.push(ch),
            ch => {
                pending = None;
                out.push(ch);
            }
        }
    }

    out
}

fn read_codex_entry(text: &str) -> Result<Option<Value>> {
    read_codex_entry_named(text, SERVER_NAME)
}

fn read_codex_entry_named(text: &str, name: &str) -> Result<Option<Value>> {
    let root: toml::Value = toml::from_str(text).context("not valid TOML")?;
    let Some(servers) = root.get("mcp_servers") else {
        return Ok(None);
    };
    let Some(table) = servers.as_table() else {
        return Ok(None);
    };
    let Some(entry) = table
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
    else {
        return Ok(None);
    };
    let table = entry
        .as_table()
        .context("mcp_servers.memnoth is not a table")?;
    let mut object = Map::new();
    if let Some(url) = table.get("url").and_then(toml::Value::as_str) {
        object.insert("url".into(), json!(url));
    }
    if let Some(headers) = table.get("http_headers").and_then(toml::Value::as_table) {
        let mut map = Map::new();
        for (key, value) in headers {
            if let Some(value) = value.as_str() {
                map.insert(key.clone(), json!(value));
            }
        }
        object.insert("http_headers".into(), Value::Object(map));
    }
    if let Some(env_var) = table
        .get("bearer_token_env_var")
        .and_then(toml::Value::as_str)
    {
        object.insert("bearer_token_env_var".into(), json!(env_var));
    }
    if let Some(command) = table.get("command").and_then(toml::Value::as_str) {
        object.insert("command".into(), json!(command));
    }
    if let Some(args) = table.get("args").and_then(toml::Value::as_array) {
        let args: Vec<Value> = args
            .iter()
            .filter_map(|value| value.as_str().map(|arg| json!(arg)))
            .collect();
        object.insert("args".into(), Value::Array(args));
    }
    if let Some(env) = table.get("env").and_then(toml::Value::as_table) {
        let mut map = Map::new();
        for (key, value) in env {
            if let Some(value) = value.as_str() {
                map.insert(key.clone(), json!(value));
            }
        }
        object.insert("env".into(), Value::Object(map));
    }
    Ok(Some(Value::Object(object)))
}

/// The process a client config actually launches, exactly as a host reads it.
///
/// `None` when there is no entry, the entry is remote, or the file cannot be
/// parsed. Nothing is reconstructed from memnoth's defaults: a check that
/// launches a different argv than the host would proves nothing.
#[derive(Debug, Clone)]
pub struct RegisteredLaunch {
    /// Program followed by its arguments.
    pub argv: Vec<String>,
    /// Environment the host adds to the launch.
    pub env: BTreeMap<String, String>,
    /// Working directory the entry names, when it names one. A caller that
    /// probes the launch can honour it instead of substituting its own.
    pub cwd: Option<String>,
}

/// Read the registered stdio entry for one client.
pub fn registered_launch(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
) -> Option<RegisteredLaunch> {
    let entry = if kind == ClientKind::OpenCode {
        read_opencode_entry_for_workspace(home, workspace, SERVER_NAME)?
    } else {
        let text = std::fs::read_to_string(kind.config_path_for(home, workspace)).ok()?;
        match kind {
            ClientKind::Codex => read_codex_entry(&text).ok()??,
            ClientKind::Claude
            | ClientKind::Cursor
            | ClientKind::Gemini
            | ClientKind::Zed
            | ClientKind::VSCode => {
                read_json_entry(&text, SERVER_NAME, kind.container_key())
                    .ok()?
                    .entry?
            }
            ClientKind::OpenCode => unreachable!(),
        }
    };
    let (argv, env_key) = match kind {
        ClientKind::OpenCode => {
            let argv: Vec<String> = entry
                .get("command")?
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            (argv, "environment")
        }
        _ => {
            let command = entry.get("command")?.as_str()?.to_string();
            let mut argv = vec![command];
            if let Some(args) = entry.get("args").and_then(Value::as_array) {
                argv.extend(args.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            (argv, "env")
        }
    };
    if argv.is_empty() {
        return None;
    }
    let env = entry
        .get(env_key)
        .and_then(Value::as_object)
        .map(|env| {
            env.iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|value| (key.clone(), value.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    let cwd = entry
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_string);
    Some(RegisteredLaunch { argv, env, cwd })
}

/// The `--db` vault path of a registered launch, when the file is missing.
///
/// Probing such a registration would launch the server, which creates a fresh
/// empty vault at the missing path and makes the next health check pass. The
/// probe must refuse before spawning so the stale state stays visible.
pub fn missing_registered_vault(launch: &RegisteredLaunch, fallback: &Path) -> Option<PathBuf> {
    let cwd = launch_cwd_for(launch, fallback);
    let args = launch.argv.get(1..)?;
    let vault = registered_vault_path(args, Some(&cwd), &cwd)?;
    (!vault.is_file()).then_some(vault)
}

/// The working directory a probe of `launch` should use: the directory the
/// registered entry names, when it names a non-blank one, else `fallback`.
///
/// Pure: a blank `cwd` counts as missing, so a hand-built or hand-written
/// launch with only whitespace falls back like one that names nothing.
pub fn launch_cwd_for(launch: &RegisteredLaunch, fallback: &Path) -> PathBuf {
    launch
        .cwd
        .as_deref()
        .map(str::trim)
        .filter(|cwd| !cwd.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| fallback.to_path_buf())
}

/// The HTTP endpoint a client config actually names, exactly as a host reads
/// it: url, static headers, and any bearer-token env indirection.
#[derive(Debug, Clone)]
pub struct RegisteredHttp {
    /// The endpoint URL.
    pub url: String,
    /// Static headers the host sends (may hold an embedded bearer).
    pub headers: BTreeMap<String, String>,
    /// Env var the host resolves its bearer from, when indirection is used.
    pub token_env: Option<String>,
}

/// Read the registered HTTP entry for one client. `None` for a stdio entry,
/// a missing entry, or an unparseable file.
pub fn registered_http(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
) -> Option<RegisteredHttp> {
    let entry = if kind == ClientKind::OpenCode {
        read_opencode_entry_for_workspace(home, workspace, SERVER_NAME)?
    } else {
        let text = std::fs::read_to_string(kind.config_path_for(home, workspace)).ok()?;
        match kind {
            ClientKind::Codex => read_codex_entry(&text).ok()??,
            ClientKind::Claude
            | ClientKind::Cursor
            | ClientKind::Gemini
            | ClientKind::Zed
            | ClientKind::VSCode => entry_in_container_from_text(&text, kind)?,
            ClientKind::OpenCode => unreachable!(),
        }
    };
    // Reading accepts the legacy remote key spelling; writing never emits it.
    let url = entry
        .get("url")
        .or_else(|| entry.get("httpUrl"))?
        .as_str()?
        .to_string();
    let header_key = if kind == ClientKind::Codex {
        "http_headers"
    } else {
        "headers"
    };
    let headers = entry
        .get(header_key)
        .and_then(Value::as_object)
        .map(|headers| {
            headers
                .iter()
                .filter_map(|(key, value)| {
                    value.as_str().map(|value| (key.clone(), value.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    let token_env = entry
        .get("bearer_token_env_var")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some(RegisteredHttp {
        url,
        headers,
        token_env,
    })
}

fn entry_in_container_from_text(text: &str, _kind: ClientKind) -> Option<Value> {
    let parsed = read_json_entry(text, SERVER_NAME, _kind.container_key()).ok()?;
    parsed.entry
}

/// Write (or, with `dry_run`, only compose) one client's entry.
/// Write the host registration, choosing project scope for OpenCode.
pub fn write_for_workspace(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    entry: &Entry,
    dry_run: bool,
) -> Result<ClientStatus> {
    write_named_for_workspace(kind, home, workspace, SERVER_NAME, entry, dry_run)
}

/// Write one named server entry into a host config.
///
/// `write_for_workspace` is the Memnoth-only wrapper. The `/mcps` catalog uses
/// this form so a third-party server is a normal host registration, merged into
/// the file beside every other entry rather than replacing it.
pub fn write_named_for_workspace(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    name: &str,
    entry: &Entry,
    dry_run: bool,
) -> Result<ClientStatus> {
    let path = kind.config_path_for(home, workspace);
    let path_text = path.display().to_string();
    let existed = path.exists();

    match kind {
        ClientKind::Codex => write_codex_backup(&path, name, entry, dry_run, true)?,
        ClientKind::Claude | ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode => {
            write_json_backup(
                &path,
                kind.container_key(),
                name,
                entry,
                dry_run,
                true,
                kind.transport_marker(),
            )?
        }
        ClientKind::OpenCode => write_opencode_backup(&path, name, entry, dry_run, true)?,
        ClientKind::Gemini => write_gemini_backup(&path, name, entry, workspace, dry_run, true)?,
    }

    let detail = if entry.is_stdio() {
        if dry_run {
            format!("would write {path_text} (local stdio)")
        } else {
            format!("wrote {path_text} (local stdio)")
        }
    } else {
        match (dry_run, entry.token.is_some()) {
            (true, true) => format!("would write {path_text}"),
            (true, false) => {
                format!("would write {path_text} (no token: registration cannot authenticate)")
            }
            (false, true) => format!("wrote {path_text}"),
            (false, false) => {
                format!("wrote {path_text} (no token: registration cannot authenticate)")
            }
        }
    };

    Ok(ClientStatus {
        client: kind.name().to_string(),
        path: path_text,
        present: if dry_run { existed } else { true },
        registered: true,
        found: true,
        ok: true,
        detail,
    })
}

/// Write a host config atomically: temp file in the same directory, then
/// rename over the target, preserving the existing file's mode on Unix.
///
/// With `backup_once`, the current file is copied to `<path>.bak` first — but
/// only when no `.bak` exists yet, so the backup always holds the file as it
/// was before Memnoth first touched it, never an intermediate state.
pub(crate) fn atomic_write(path: &Path, text: &str, backup_once: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    #[cfg(unix)]
    let mode = std::fs::metadata(path).ok().map(|meta| {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode()
    });
    if backup_once && path.is_file() {
        let backup = backup_path(path);
        if !backup.exists() {
            std::fs::copy(path, &backup).with_context(|| {
                format!("cannot back up {} to {}", path.display(), backup.display())
            })?;
        }
    }
    let temp = temp_sibling(path);
    std::fs::write(&temp, text).with_context(|| format!("cannot write {}", temp.display()))?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode));
    }
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(error).with_context(|| format!("cannot replace {}", path.display()));
    }
    Ok(())
}

/// `<path>.bak`, appended rather than replacing the extension (`mcp.json.bak`).
pub(crate) fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

fn temp_sibling(path: &Path) -> PathBuf {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config".to_string());
    let temp_name = format!(".{file_name}.tmp{}", std::process::id());
    match path.parent() {
        Some(parent) => parent.join(temp_name),
        None => PathBuf::from(temp_name),
    }
}

#[cfg(test)]
fn write_json(
    path: &Path,
    container: &str,
    name: &str,
    entry: &Entry,
    dry_run: bool,
) -> Result<()> {
    write_json_backup(
        path,
        container,
        name,
        entry,
        dry_run,
        false,
        TransportMarker::Never,
    )
}

/// `marker` names the transport in the written entry where the host's
/// template carries it; see [`ClientKind::transport_marker`].
fn write_json_backup(
    path: &Path,
    container: &str,
    name: &str,
    entry: &Entry,
    dry_run: bool,
    backup_once: bool,
    marker: TransportMarker,
) -> Result<()> {
    let mut root = match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => {
            serde_json::from_str::<Value>(&text).with_context(|| {
                format!(
                    "{} is not valid JSON; refusing to rewrite it",
                    path.display()
                )
            })?
        }
        Ok(_) => Value::Object(Map::new()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", path.display()));
        }
    };

    let root = root
        .as_object_mut()
        .with_context(|| format!("{} does not hold a JSON object", path.display()))?;
    let servers = root
        .entry(container.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let servers = servers
        .as_object_mut()
        .with_context(|| format!("`{container}` in {} is not an object", path.display()))?;

    // Merge into the existing entry so a header or a field we do not own
    // survives, then set the fields we do own. A transport switch must remove
    // the fields of the old transport, or Cursor reads both and picks one.
    // Reuse the spelling the host already has. `Context7` installed twice with
    // different capitalisation would otherwise be two servers to the host.
    let key = servers
        .keys()
        .find(|key| key.eq_ignore_ascii_case(name))
        .cloned()
        .unwrap_or_else(|| name.to_string());
    let mut merged = match servers.get(&key) {
        Some(Value::Object(existing)) => existing.clone(),
        _ => Map::new(),
    };
    if let Value::Object(wanted) = entry.json() {
        for (key, value) in wanted {
            if key == "headers" {
                // Headers merge by name: a token we were not given must not
                // erase one the user already put here.
                let headers = merged
                    .entry("headers".to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let (Some(headers), Value::Object(new_headers)) =
                    (headers.as_object_mut(), value)
                {
                    for (name, value) in new_headers {
                        headers.insert(name, value);
                    }
                }
            } else {
                merged.insert(key, value);
            }
        }
    }
    if entry.is_stdio() {
        merged.remove("url");
        merged.remove("headers");
    } else {
        merged.remove("command");
        merged.remove("args");
        merged.remove("env");
    }
    match marker {
        TransportMarker::Always => {
            merged.insert(
                "type".to_string(),
                json!(if entry.is_stdio() { "stdio" } else { "http" }),
            );
        }
        TransportMarker::StdioOnly => {
            if entry.is_stdio() {
                merged.insert("type".to_string(), json!("stdio"));
            } else {
                // The remote template carries no field; a stale one from a
                // local entry would misname the transport now held.
                merged.remove("type");
            }
        }
        TransportMarker::Never => {}
    }
    // Registering a server is its on state. A disabled entry that is written
    // again must not come back still disabled under a fresh install.
    merged.remove("disabled");
    servers.insert(key, Value::Object(merged));

    if dry_run {
        return Ok(());
    }
    let mut text =
        serde_json::to_string_pretty(&*root).context("cannot serialize the client config")?;
    text.push('\n');
    atomic_write(path, &text, backup_once)
}

/// OpenCode's local server format is a command vector. New entries go into the
/// v2 `mcp.servers` container its own CLI writes; an existing entry in either
/// that container or the legacy top-level `mcp` map is updated in place so one
/// server never appears twice. The host CLI is still preferred by `mcp add`;
/// this writer is the deterministic fallback. JSONC is readable for status,
/// but deliberately not rewritten so comments cannot be lost.
#[cfg(test)]
fn write_opencode(path: &Path, name: &str, entry: &Entry, dry_run: bool) -> Result<()> {
    write_opencode_backup(path, name, entry, dry_run, false)
}

fn write_opencode_entry_fields(
    merged: &mut Map<String, Value>,
    entry: &Entry,
    shape: OpenCodeShape,
) {
    if let Some(command) = &entry.command {
        let mut argv = vec![command.clone()];
        argv.extend(entry.args.iter().cloned());
        merged.insert("type".into(), json!("local"));
        merged.insert("command".into(), json!(argv));
        if entry.env.is_empty() {
            merged.remove("environment");
        } else {
            merged.insert("environment".into(), json!(&entry.env));
        }
        for key in ["url", "headers", "oauth"] {
            merged.remove(key);
        }
    } else {
        merged.insert("type".into(), json!("remote"));
        merged.insert("url".into(), json!(&entry.url));
        let has_static_auth = entry.token.is_some()
            || merged
                .get("headers")
                .and_then(|headers| headers.get("Authorization"))
                .is_some();
        if !merged.get("headers").is_some_and(Value::is_object) {
            merged.insert("headers".into(), Value::Object(Map::new()));
        }
        let mut empty_headers = false;
        if let Some(headers) = merged.get_mut("headers").and_then(Value::as_object_mut) {
            if let Some(authorization) = entry.authorization() {
                headers.insert("Authorization".into(), json!(authorization));
            }
            empty_headers = headers.is_empty();
        }
        if empty_headers {
            merged.remove("headers");
        }
        if has_static_auth {
            // A bearer token is already the auth mechanism; OpenCode must not
            // start a second OAuth flow for the same remote endpoint.
            merged.insert("oauth".into(), json!(false));
        }
        for key in ["command", "environment"] {
            merged.remove(key);
        }
    }
    match shape {
        OpenCodeShape::Nested => {
            merged.remove("enabled");
            merged.remove("disabled");
        }
        OpenCodeShape::TopLevel => {
            merged.remove("disabled");
            merged.insert("enabled".into(), json!(true));
        }
    }
}

fn write_opencode_backup(
    path: &Path,
    name: &str,
    entry: &Entry,
    dry_run: bool,
    backup_once: bool,
) -> Result<()> {
    let mut root = match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => {
            serde_json::from_str::<Value>(&text).with_context(|| {
                format!(
                    "{} is not strict JSON; refusing to rewrite it (OpenCode JSONC comments are preserved by `opencode mcp add`)",
                    path.display()
                )
            })?
        }
        Ok(_) => Value::Object(Map::new()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let root = root
        .as_object_mut()
        .with_context(|| format!("{} does not hold a JSON object", path.display()))?;
    let mcp = root
        .entry("mcp".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .with_context(|| format!("`mcp` in {} is not an object", path.display()))?;
    let nested_container = mcp
        .get("servers")
        .and_then(Value::as_object)
        .is_some_and(|servers| {
            servers.is_empty() || servers.values().all(opencode_is_server_entry)
        });
    let nested_key = if nested_container {
        mcp.get("servers")
            .and_then(Value::as_object)
            .and_then(|servers| {
                servers
                    .keys()
                    .find(|key| key.eq_ignore_ascii_case(name))
                    .cloned()
            })
    } else {
        None
    };
    let top_key = mcp
        .keys()
        .find(|key| {
            !(key.as_str() == "servers" && nested_container) && key.eq_ignore_ascii_case(name)
        })
        .cloned();
    let default_shape = if nested_container || !mcp.contains_key("servers") {
        OpenCodeShape::Nested
    } else {
        OpenCodeShape::TopLevel
    };
    let (shape, key, existing) = if let Some(key) = nested_key {
        let existing = mcp
            .get("servers")
            .and_then(Value::as_object)
            .and_then(|servers| servers.get(&key))
            .cloned();
        (OpenCodeShape::Nested, key, existing)
    } else if let Some(key) = top_key {
        let existing = mcp.get(&key).cloned();
        (OpenCodeShape::TopLevel, key, existing)
    } else {
        (default_shape, name.to_string(), None)
    };
    let mut merged = match existing {
        Some(Value::Object(existing)) => existing,
        _ => Map::new(),
    };
    write_opencode_entry_fields(&mut merged, entry, shape);
    match shape {
        OpenCodeShape::Nested => {
            let servers = mcp
                .entry("servers".to_string())
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .with_context(|| format!("`mcp.servers` in {} is not an object", path.display()))?;
            servers.insert(key, Value::Object(merged));
        }
        OpenCodeShape::TopLevel => {
            mcp.insert(key, Value::Object(merged));
        }
    }

    if dry_run {
        return Ok(());
    }
    let mut output =
        serde_json::to_string_pretty(&root).context("cannot serialize OpenCode config")?;
    output.push('\n');
    atomic_write(path, &output, backup_once)
}

#[cfg(test)]
fn write_gemini(
    path: &Path,
    name: &str,
    entry: &Entry,
    workspace: Option<&Path>,
    dry_run: bool,
) -> Result<()> {
    write_gemini_backup(path, name, entry, workspace, dry_run, false)
}

/// This host's user-scope writer: a strict-JSON `mcpServers` entry, local
/// only.
///
/// A remote entry is refused before the file is read, so a refusal writes
/// nothing: this host speaks the older handshake era its remote client
/// expects, which the remote transport here does not serve, until a
/// dual-era adapter lands. The local shape carries only the fields the
/// host documents for a launched process — command, args, env, and the
/// launch directory — plus an explicit confirmation flag held off. No
/// timeout is written, so the host default budget governs instead of a
/// short one copied from a sibling host's template. The launch directory
/// pins the workspace a user-scope entry serves: an entry that names one
/// wins, and this server's own entry otherwise takes the workspace the
/// caller passed.
fn write_gemini_backup(
    path: &Path,
    name: &str,
    entry: &Entry,
    workspace: Option<&Path>,
    dry_run: bool,
    backup_once: bool,
) -> Result<()> {
    if !entry.is_stdio() {
        bail!(
            "{}: HTTP registration is refused until a dual-era transport adapter lands; register with --local (stdio) instead",
            ClientKind::Gemini.name()
        );
    }
    let mut root = match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => {
            serde_json::from_str::<Value>(&text).with_context(|| {
                format!(
                    "{} is not valid JSON; refusing to rewrite it",
                    path.display()
                )
            })?
        }
        Ok(_) => Value::Object(Map::new()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Value::Object(Map::new()),
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", path.display()));
        }
    };
    let root = root
        .as_object_mut()
        .with_context(|| format!("{} does not hold a JSON object", path.display()))?;
    let servers = root
        .entry(ClientKind::Gemini.container_key().to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .with_context(|| {
            format!(
                "`{}` in {} is not an object",
                ClientKind::Gemini.container_key(),
                path.display()
            )
        })?;
    let key = servers
        .keys()
        .find(|key| key.eq_ignore_ascii_case(name))
        .cloned()
        .unwrap_or_else(|| name.to_string());
    let mut merged = match servers.get(&key) {
        Some(Value::Object(existing)) => existing.clone(),
        _ => Map::new(),
    };
    let command = entry.command.as_deref().unwrap_or_default();
    merged.insert("command".into(), json!(command));
    merged.insert("args".into(), json!(entry.args));
    if entry.env.is_empty() {
        merged.remove("env");
    } else {
        merged.insert("env".into(), json!(entry.env));
    }
    let cwd = entry.cwd_value().or_else(|| {
        // Only this server's own entry takes the caller's workspace as its
        // launch directory; a third-party entry registered beside it keeps
        // whatever directory the caller named on the entry itself.
        if name.eq_ignore_ascii_case(SERVER_NAME) {
            workspace.map(|workspace| workspace.display().to_string())
        } else {
            None
        }
    });
    match cwd {
        Some(cwd) => {
            merged.insert("cwd".into(), json!(cwd));
        }
        None => {
            merged.remove("cwd");
        }
    }
    // Explicitly held off, and a stale held-on value from a hand-written
    // entry does not survive this write.
    merged.insert("trust".into(), json!(false));
    // A local entry carries no remote shape, no transport word, and no
    // budget of ours: a previous remote or hand-written value goes rather
    // than riding along under the new command.
    for stale in [
        "url",
        "httpUrl",
        "headers",
        "bearer_token_env_var",
        "oauth",
        "type",
        "timeout",
        "disabled",
    ] {
        merged.remove(stale);
    }
    servers.insert(key, Value::Object(merged));
    if dry_run {
        return Ok(());
    }
    let mut text =
        serde_json::to_string_pretty(&*root).context("cannot serialize the client config")?;
    text.push('\n');
    atomic_write(path, &text, backup_once)
}

/// Remove Memnoth from OpenCode's project config without disturbing peers.
/// OpenCode has no `mcp remove` CLI command; JSONC with comments is therefore
/// left untouched and returned as an actionable manual-removal case.
#[cfg(test)]
pub fn remove_opencode_for_workspace(home: &Path, workspace: &Path, dry_run: bool) -> ClientStatus {
    remove_opencode_at(home, Some(workspace), dry_run)
}

/// Remove Memnoth from one OpenCode scope (`Some(workspace)` for project,
/// `None` for the user `~/.config/opencode` config). Both config files and both
/// entry shapes are searched, so a project `opencode.jsonc` beside a CLI-written
/// `opencode.json` or a legacy top-level entry is never stranded.
fn remove_opencode_at(home: &Path, workspace: Option<&Path>, dry_run: bool) -> ClientStatus {
    let primary = match workspace {
        Some(workspace) => opencode_project_config_path(workspace),
        None => opencode_global_config_path(home),
    };
    let existing = opencode_existing_config_paths(home, workspace);
    let status_for = |path: &Path, ok, registered, detail: String| ClientStatus {
        client: ClientKind::OpenCode.name().into(),
        path: path.display().to_string(),
        present: path.exists(),
        registered,
        found: registered,
        ok,
        detail,
    };
    if existing.is_empty() {
        return status_for(&primary, true, false, "not configured".into());
    }
    let scope_word = if workspace.is_some() {
        "project"
    } else {
        "user"
    };
    let mut removed_paths: Vec<PathBuf> = Vec::new();
    for path in existing {
        let original = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) => {
                return status_for(&path, false, false, format!("cannot read config: {error}"));
            }
        };
        if original.trim().is_empty() {
            continue;
        }
        let root = match parse_jsonc_value(&original) {
            Ok(root) => root,
            Err(error) => {
                return status_for(&path, false, false, format!("cannot parse config: {error}"));
            }
        };
        if opencode_find_entry_with_shape(&root, SERVER_NAME).is_none() {
            continue;
        }
        if !dry_run {
            let mut text = original.clone();
            loop {
                let Ok(root) = parse_jsonc_value(&text) else {
                    break;
                };
                let Some((_, shape)) = opencode_find_entry_with_shape(&root, SERVER_NAME) else {
                    break;
                };
                let key = match shape {
                    OpenCodeShape::Nested => root
                        .get("mcp")
                        .and_then(|mcp| mcp.get("servers"))
                        .and_then(Value::as_object)
                        .and_then(|servers| {
                            servers
                                .keys()
                                .find(|key| key.eq_ignore_ascii_case(SERVER_NAME))
                                .cloned()
                        }),
                    OpenCodeShape::TopLevel => {
                        root.get("mcp").and_then(Value::as_object).and_then(|mcp| {
                            mcp.keys()
                                .find(|key| {
                                    key.as_str() != "servers"
                                        && key.eq_ignore_ascii_case(SERVER_NAME)
                                })
                                .cloned()
                        })
                    }
                };
                let Some(key) = key else {
                    break;
                };
                let object_path: Vec<&str> = match shape {
                    OpenCodeShape::Nested => vec!["mcp", "servers"],
                    OpenCodeShape::TopLevel => vec!["mcp"],
                };
                match json_remove_member_preserving(&text, &object_path, &key, &path) {
                    Ok(edited) => text = edited,
                    Err(error) => {
                        return status_for(&path, false, true, format!("not removed: {error:#}"));
                    }
                }
            }
            if let Err(error) = atomic_write(&path, &text, false) {
                return status_for(
                    &path,
                    false,
                    true,
                    format!("cannot write config: {error:#}"),
                );
            }
        }
        removed_paths.push(path);
    }
    if removed_paths.is_empty() {
        return status_for(&primary, true, false, "not configured".into());
    }
    let path = removed_paths.first().cloned().unwrap_or(primary);
    if dry_run {
        return status_for(
            &path,
            true,
            true,
            format!("would remove from {scope_word} OpenCode config"),
        );
    }
    status_for(
        &path,
        true,
        false,
        format!("removed from {scope_word} OpenCode config"),
    )
}

/// Remove the `memnoth` entry from one host's config, shape-aware per host.
///
/// Peers and unrelated keys survive: JSON containers lose only our key,
/// Codex loses only its `[mcp_servers.memnoth]` table (surgical line delete,
/// so comments elsewhere in the TOML survive), and OpenCode keeps its
/// refusal to rewrite JSONC. Zed's JSONC file is handled by the surgical
/// writer in `super` (`remove_zed_jsonc`); a strict-JSON Zed file lands here.
pub fn remove_for_workspace(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    dry_run: bool,
) -> ClientStatus {
    remove_named_for_workspace(kind, home, workspace, SERVER_NAME, dry_run)
}

/// Remove one named entry from one host's config.
pub fn remove_named_for_workspace(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    name: &str,
    dry_run: bool,
) -> ClientStatus {
    if kind == ClientKind::OpenCode && name.eq_ignore_ascii_case(SERVER_NAME) {
        return remove_opencode_at(home, workspace, dry_run);
    }
    let path = match kind {
        ClientKind::OpenCode => opencode_path_with_entry(home, workspace, name),
        _ => kind.config_path_for(home, workspace),
    };
    let path_text = path.display().to_string();
    let was = status_named_for_workspace(kind, home, workspace, name, "").registered;
    let result = match kind {
        ClientKind::Codex => remove_codex(&path, name, dry_run),
        ClientKind::Claude
        | ClientKind::Cursor
        | ClientKind::Gemini
        | ClientKind::Zed
        | ClientKind::VSCode => remove_json_entry(&path, kind.container_key(), name, dry_run),
        ClientKind::OpenCode => remove_opencode_entry(&path, name, dry_run),
    };
    match result {
        Ok(true) if dry_run => ClientStatus {
            client: kind.name().to_string(),
            path: path_text,
            present: path.exists(),
            registered: true,
            found: true,
            ok: true,
            detail: format!("would remove `{name}` from {}", kind.name()),
        },
        Ok(true) => ClientStatus {
            client: kind.name().to_string(),
            path: path_text.clone(),
            present: path.exists(),
            registered: false,
            found: false,
            ok: true,
            detail: format!("removed `{name}` from {path_text}"),
        },
        Ok(false) => ClientStatus {
            client: kind.name().to_string(),
            path: path_text,
            present: path.exists(),
            registered: false,
            found: false,
            ok: true,
            detail: "not configured".to_string(),
        },
        Err(error) => ClientStatus {
            client: kind.name().to_string(),
            path: path_text,
            present: path.exists(),
            registered: was,
            found: was,
            ok: false,
            detail: format!("not removed: {error:#}"),
        },
    }
}

/// Remove one key from a JSON container file. Returns whether it was there.
/// A JSONC file is refused rather than reserialized (comments would die);
/// the Zed surgical path in `super` owns that shape.
fn remove_json_entry(path: &Path, container: &str, name: &str, dry_run: bool) -> Result<bool> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(false);
    }
    let root = parse_jsonc_value(&text).with_context(|| {
        format!(
            "{} is not valid JSONC; refusing to rewrite it",
            path.display()
        )
    })?;
    let servers = root.get(container).and_then(Value::as_object);
    let Some(servers) = servers else {
        return Ok(false);
    };
    let key = servers
        .keys()
        .find(|existing| existing.eq_ignore_ascii_case(name))
        .cloned();
    let Some(key) = key else {
        return Ok(false);
    };
    if dry_run {
        return Ok(true);
    }
    let edited = json_remove_member_preserving(&text, &[container], &key, path)?;
    atomic_write(path, &edited, false)?;
    Ok(true)
}

/// OpenCode removal for either JSON or JSONC, preserving comments and peers.
fn remove_opencode_entry(path: &Path, name: &str, dry_run: bool) -> Result<bool> {
    let mut text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    if text.trim().is_empty() {
        return Ok(false);
    }
    let mut removed = false;
    loop {
        let root = parse_jsonc_value(&text).with_context(|| {
            format!(
                "{} is not valid JSONC; refusing to rewrite it",
                path.display()
            )
        })?;
        let (shape, key) = if let Some(key) = root
            .get("mcp")
            .and_then(|mcp| mcp.get("servers"))
            .and_then(Value::as_object)
            .and_then(|servers| {
                servers
                    .keys()
                    .find(|key| key.eq_ignore_ascii_case(name))
                    .cloned()
            }) {
            (OpenCodeShape::Nested, key)
        } else if let Some(key) = root.get("mcp").and_then(Value::as_object).and_then(|mcp| {
            mcp.keys()
                .find(|key| {
                    key.as_str() != "servers"
                        && key.eq_ignore_ascii_case(name)
                        && mcp.get(*key).is_some_and(opencode_is_server_entry)
                })
                .cloned()
        }) {
            (OpenCodeShape::TopLevel, key)
        } else {
            break;
        };
        removed = true;
        if dry_run {
            return Ok(true);
        }
        let keys: Vec<&str> = match shape {
            OpenCodeShape::Nested => vec!["mcp", "servers", key.as_str()],
            OpenCodeShape::TopLevel => vec!["mcp", key.as_str()],
        };
        text = json_remove_member_preserving(&text, &keys[..keys.len() - 1], &key, path)?;
    }
    if !removed || dry_run {
        return Ok(removed);
    }
    atomic_write(path, &text, false)?;
    Ok(true)
}

/// Remove `[mcp_servers.<name>]` (and any sub-table) from a Codex TOML file
/// with `toml_edit`, so comments, formatting, trailing notes and peer tables
/// survive unchanged. Works for table syntax and inline tables alike.
fn remove_codex(path: &Path, name: &str, dry_run: bool) -> Result<bool> {
    let raw = match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => return Ok(false),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    let had_bom = raw.starts_with('\u{feff}');
    let had_crlf = raw.contains("\r\n");
    let body = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut doc = body.parse::<toml_edit::DocumentMut>().with_context(|| {
        format!(
            "{} is not valid TOML; refusing to rewrite it",
            path.display()
        )
    })?;
    let Some(servers) = doc
        .as_table_mut()
        .get_mut("mcp_servers")
        .and_then(toml_edit::Item::as_table_like_mut)
    else {
        return Ok(false);
    };
    let key = servers
        .iter()
        .map(|(key, _)| key.to_string())
        .find(|key| key.eq_ignore_ascii_case(name));
    let Some(key) = key else {
        return Ok(false);
    };
    servers.remove(&key);
    // Drop `mcp_servers` too when nothing else remains, so add then remove is a
    // true round trip rather than leaving an empty header behind.
    if doc
        .as_table_mut()
        .get("mcp_servers")
        .and_then(toml_edit::Item::as_table_like)
        .is_some_and(|servers| servers.is_empty())
    {
        doc.as_table_mut().remove("mcp_servers");
    }
    if dry_run {
        return Ok(true);
    }
    let mut out = doc.to_string();
    if had_crlf && !out.contains("\r\n") {
        out = out.replace('\n', "\r\n");
    }
    if had_bom {
        out.insert(0, '\u{feff}');
    }
    atomic_write(path, &out, false)?;
    Ok(true)
}

#[cfg(test)]
fn write_codex(path: &Path, name: &str, entry: &Entry, dry_run: bool) -> Result<()> {
    write_codex_backup(path, name, entry, dry_run, false)
}

fn write_codex_backup(
    path: &Path,
    name: &str,
    entry: &Entry,
    dry_run: bool,
    backup_once: bool,
) -> Result<()> {
    let raw = match std::fs::read_to_string(path) {
        Ok(text) if !text.trim().is_empty() => text,
        Ok(_) => String::new(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", path.display()));
        }
    };
    let had_bom = raw.starts_with('\u{feff}');
    let had_crlf = raw.contains("\r\n");
    let body = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut doc = if body.trim().is_empty() {
        toml_edit::DocumentMut::new()
    } else {
        body.parse::<toml_edit::DocumentMut>().with_context(|| {
            format!(
                "{} is not valid TOML; refusing to rewrite it",
                path.display()
            )
        })?
    };

    let root = doc.as_table_mut();
    if !root.contains_key("mcp_servers") {
        root.insert(
            "mcp_servers",
            toml_edit::Item::Table(toml_edit::Table::new()),
        );
    }
    let servers = root
        .get_mut("mcp_servers")
        .and_then(toml_edit::Item::as_table_like_mut)
        .with_context(|| format!("`mcp_servers` in {} is not a table", path.display()))?;
    let key = servers
        .iter()
        .map(|(key, _)| key.to_string())
        .find(|key| key.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| name.to_string());
    if !servers.contains_key(&key) {
        servers.insert(&key, toml_edit::Item::Table(toml_edit::Table::new()));
    }
    let server = servers
        .get_mut(&key)
        .and_then(toml_edit::Item::as_table_like_mut)
        .with_context(|| format!("`mcp_servers.{name}` in {} is not a table", path.display()))?;

    use toml_edit::TableLike;
    fn put_str(table: &mut dyn TableLike, key: &str, value: &str) {
        table.insert(key, toml_edit::Item::Value(toml_edit::Value::from(value)));
    }
    fn put_int(table: &mut dyn TableLike, key: &str, value: i64) {
        table.insert(key, toml_edit::Item::Value(toml_edit::Value::from(value)));
    }
    fn put_strings(table: &mut dyn TableLike, key: &str, values: &[String]) {
        let mut array = toml_edit::Array::new();
        for value in values {
            array.push(value.as_str());
        }
        table.insert(key, toml_edit::Item::Value(toml_edit::Value::Array(array)));
    }

    if let Some(command) = &entry.command {
        put_str(server, "command", command);
        put_strings(server, "args", &entry.args);
        if !entry.env.is_empty() {
            let mut env = toml_edit::Table::new();
            for (key, value) in &entry.env {
                put_str(&mut env, key, value);
            }
            server.insert("env", toml_edit::Item::Table(env));
        }
        server.remove("url");
        server.remove("http_headers");
        server.remove("bearer_token_env_var");
    } else {
        put_str(server, "url", &entry.url);
        server.remove("command");
        server.remove("args");
        server.remove("env");
        server.remove("bearer_token_env_var");
        if let Some(name) = entry.token_env.as_deref() {
            put_str(server, "bearer_token_env_var", name);
            server.remove("http_headers");
        } else if let Some(authorization) = entry.authorization() {
            if !server.contains_key("http_headers") {
                server.insert(
                    "http_headers",
                    toml_edit::Item::Table(toml_edit::Table::new()),
                );
            }
            let headers = server
                .get_mut("http_headers")
                .and_then(toml_edit::Item::as_table_like_mut)
                .with_context(|| {
                    format!(
                        "`mcp_servers.{name}.http_headers` in {} is not a table",
                        path.display()
                    )
                })?;
            put_str(headers, "Authorization", &authorization);
        }
    }

    if name.eq_ignore_ascii_case(SERVER_NAME) {
        if !server.contains_key("startup_timeout_sec") {
            put_int(server, "startup_timeout_sec", 30);
        }
        if !server.contains_key("tool_timeout_sec") {
            put_int(server, "tool_timeout_sec", 300);
        }
        if !server.contains_key("default_tools_approval_mode") {
            put_str(server, "default_tools_approval_mode", "writes");
        }
        if entry.disabled_tools.is_empty() {
            server.remove("disabled_tools");
        } else {
            put_strings(server, "disabled_tools", &entry.disabled_tools);
        }
    }
    server.remove("enabled");

    if dry_run {
        return Ok(());
    }
    let mut text = doc.to_string();
    if had_crlf && !text.contains("\r\n") {
        text = text.replace('\n', "\r\n");
    }
    if had_bom {
        text.insert(0, '\u{feff}');
    }
    atomic_write(path, &text, backup_once)
}
/// Whether this host's own config file or config directory exists.
///
/// The home directory itself is not a host's config directory. Claude's config
/// is `~/.claude.json`, so counting its parent would report Claude on every
/// machine with a home directory — the exact false positive this guard exists
/// to stop.
fn config_evidence(kind: ClientKind, home: &Path) -> bool {
    let path = kind.config_path(home);
    path.exists()
        || path
            .parent()
            .is_some_and(|parent| parent != home && parent.exists())
}

/// Every client this machine appears to have: a config file or config
/// directory that exists, or the host's own binary on `PATH`.
pub fn detect(home: &Path) -> Vec<ClientKind> {
    ClientKind::ALL
        .into_iter()
        .filter(|kind| config_evidence(*kind, home) || find_binary(kind.binary()).is_some())
        .collect()
}

/// Locate an executable on `PATH`.
///
/// Windows resolution also tries the executable suffix; a shell script shim
/// (`.cmd`/`.bat`) is returned as-is and the caller wraps it, because
/// `CreateProcess` cannot start one directly.
pub fn find_binary(name: &str) -> Option<PathBuf> {
    // Unit tests never resolve a host CLI: Claude Code reads its user config
    // from the OS rather than from HOME/USERPROFILE, so a test that redirects a
    // home can still run the real `claude mcp add` and write the real
    // `~/.claude.json` — which is how a test-binary `memnoth` entry ended up
    // registered for every project on a developer machine. Integration tests
    // (`tests/mcp_add.rs`) still exercise the host-CLI path by putting a fake
    // shim on a private PATH.
    //
    // The variable stays as a second latch so a guard can also cover a shim that
    // a test put on a shared PATH. It does not touch PATH itself, so unrelated
    // tests (e.g. kg's `git` calls) keep working.
    if cfg!(test) || std::env::var_os("MEMNOTH_TEST_NO_HOST_CLI").is_some() {
        return None;
    }
    let path = std::env::var_os("PATH")?;
    let candidates = binary_candidates(name, cfg!(windows));
    for dir in std::env::split_paths(&path) {
        for candidate in &candidates {
            let path = dir.join(candidate);
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn binary_candidates(name: &str, windows: bool) -> Vec<String> {
    if windows {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            format!("{name}.bat"),
            name.to_string(),
        ]
    } else {
        vec![name.to_string()]
    }
}

/// Run a host's own CLI, wrapping a shell shim where the platform needs it.
///
/// Used for `claude mcp add`, because Claude Code owns its config shape and a
/// second writer for it is a second thing that can drift.
pub fn run_host_cli(binary: &Path, args: &[String]) -> std::io::Result<std::process::Output> {
    run_host_cli_at(binary, args, None)
}

/// One `cmd.exe` command line, quoted for cmd's parser rather than for
/// `CreateProcess`.
///
/// `Command` quotes arguments for `CreateProcess`, but `cmd /C` re-parses its
/// own line: an unquoted `C:\Users\Jane Doe\npm\opencode.cmd` arrived as a
/// command named `C:\Users\Jane`. The program path and every argument that
/// contains whitespace, a quote or a cmd metacharacter is quoted here.
pub fn host_command_line(binary: &Path, args: &[String]) -> String {
    fn quote(value: &str) -> String {
        let needs_quotes = value.chars().any(|c| {
            c.is_whitespace() || matches!(c, '"' | '&' | '|' | '<' | '>' | '^' | '(' | ')')
        });
        if !needs_quotes {
            return value.to_string();
        }
        format!("\"{}\"", value.replace('"', "\"\""))
    }

    let mut line = quote(&binary.to_string_lossy());
    for arg in args {
        line.push(' ');
        line.push_str(&quote(arg));
    }
    line
}

/// Run a host CLI from the project whose config it should edit.
pub fn run_host_cli_at(
    binary: &Path,
    args: &[String],
    current_dir: Option<&Path>,
) -> std::io::Result<std::process::Output> {
    let extension = binary
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if cfg!(windows) && (extension == "cmd" || extension == "bat") {
        let line = host_command_line(binary, args);
        let mut command = std::process::Command::new("cmd");
        command.arg("/C");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            // cmd strips the first and last quote from `/C`; the outer pair
            // keeps the quoted program path intact.
            command.raw_arg(format!("\"{line}\""));
        }
        #[cfg(not(windows))]
        command.arg(format!("\"{line}\""));
        if let Some(current_dir) = current_dir {
            command.current_dir(current_dir);
        }
        return command.output();
    }
    let mut command = std::process::Command::new(binary);
    command.args(args);
    if let Some(current_dir) = current_dir {
        command.current_dir(current_dir);
    }
    command.output()
}

/// The exact line a person can paste, per client.
///
/// `claude` is a command, `cursor`/`zed`/`vscode` are JSON, `codex` is TOML. The token
/// is never rendered: a snippet goes into a transcript, a shell history and
/// sometimes an issue.
pub fn snippet(kind: ClientKind, entry: &Entry) -> String {
    if entry.is_stdio() {
        let command = entry.command.as_deref().unwrap_or_default();
        let args = entry.args.join(" ");
        let env: Vec<String> = entry
            .env
            .iter()
            .map(|(key, value)| format!("--env {key}={value}"))
            .collect();
        let env = if env.is_empty() {
            String::new()
        } else {
            format!(" {} ", env.join(" "))
        };
        return match kind {
            ClientKind::Claude => format!(
                "claude mcp add {SERVER_NAME} --scope user --transport stdio{env}-- {command} {args}"
            ),
            ClientKind::Cursor => format!(
                "// ~/.cursor/mcp.json\n\"{SERVER_NAME}\": {}",
                serde_json::to_string_pretty(&entry.json_for(kind)).unwrap_or_default()
            ),
            ClientKind::VSCode => format!(
                "// .vscode/mcp.json (or the user mcp.json)\n\"{SERVER_NAME}\": {}",
                serde_json::to_string_pretty(&entry.json_for(kind)).unwrap_or_default()
            ),
            ClientKind::Gemini => format!(
                "// ~/.gemini/settings.json\n\"{SERVER_NAME}\": {}",
                serde_json::to_string_pretty(&entry.json_for(kind)).unwrap_or_default()
            ),
            ClientKind::Codex => {
                let mut table = toml::map::Map::new();
                table.insert(
                    "command".to_string(),
                    toml::Value::String(command.to_string()),
                );
                table.insert(
                    "args".to_string(),
                    toml::Value::Array(
                        entry
                            .args
                            .iter()
                            .cloned()
                            .map(toml::Value::String)
                            .collect(),
                    ),
                );
                if !entry.env.is_empty() {
                    let mut env = toml::map::Map::new();
                    for (key, value) in &entry.env {
                        env.insert(key.clone(), toml::Value::String(value.clone()));
                    }
                    table.insert("env".to_string(), toml::Value::Table(env));
                }
                let mut server = toml::map::Map::new();
                server.insert(SERVER_NAME.to_string(), toml::Value::Table(table));
                let mut root = toml::map::Map::new();
                root.insert("mcp_servers".to_string(), toml::Value::Table(server));
                format!(
                    "# ~/.codex/config.toml\n{}",
                    toml::to_string_pretty(&toml::Value::Table(root)).unwrap_or_default()
                )
            }
            ClientKind::Zed => format!(
                "Zed: Command Palette -> `agent: add context server`, then paste:\n{{\n  \"{SERVER_NAME}\": {}\n}}",
                serde_json::to_string_pretty(&entry.json_for(kind)).unwrap_or_default()
            ),
            ClientKind::OpenCode => {
                let mut argv = vec![command.to_string()];
                argv.extend(entry.args.iter().cloned());
                let mut config = Map::new();
                config.insert("type".into(), json!("local"));
                config.insert("command".into(), json!(argv));
                if !entry.env.is_empty() {
                    config.insert("environment".into(), json!(&entry.env));
                }
                format!(
                    "// Add under mcp.servers in opencode.json(c):\n\"{SERVER_NAME}\": {}",
                    serde_json::to_string_pretty(&Value::Object(config)).unwrap_or_default()
                )
            }
        };
    }
    match kind {
        ClientKind::Claude => format!(
            "claude mcp add {SERVER_NAME} --scope user --transport http \\\n  --header \"Authorization: Bearer $MEMNOTH_MCP_TOKEN\" \\\n  {}",
            entry.url
        ),
        ClientKind::Cursor => format!(
            "// ~/.cursor/mcp.json\n\"{SERVER_NAME}\": {{\n  \"url\": \"{}\",\n  \"headers\": {{ \"Authorization\": \"{}\" }}\n}}",
            entry.url,
            mask_token(entry.token.as_deref())
        ),
        ClientKind::VSCode => format!(
            "// .vscode/mcp.json (or the user mcp.json)\n\"{SERVER_NAME}\": {{\n  \"type\": \"http\",\n  \"url\": \"{}\",\n  \"headers\": {{ \"Authorization\": \"{}\" }}\n}}",
            entry.url,
            mask_token(entry.token.as_deref())
        ),
        ClientKind::Codex => format!(
            "# ~/.codex/config.toml\n[mcp_servers.{SERVER_NAME}]\nurl = \"{}\"\nhttp_headers = {{ \"Authorization\" = \"{}\" }}",
            entry.url,
            mask_token(entry.token.as_deref())
        ),
        ClientKind::Zed => format!(
            "Zed: Command Palette -> `agent: add context server`, then paste:\n{{\n  \"{SERVER_NAME}\": {{\n    \"url\": \"{}\",\n    \"headers\": {{ \"Authorization\": \"{}\" }}\n  }}\n}}",
            entry.url,
            mask_token(entry.token.as_deref())
        ),
        ClientKind::OpenCode => format!(
            "// Add under mcp.servers in opencode.json(c):\n\"{SERVER_NAME}\": {{\n  \"type\": \"remote\",\n  \"url\": \"{}\",\n  \"oauth\": false,\n  \"headers\": {{ \"Authorization\": \"{}\" }}\n}}",
            entry.url,
            mask_token(entry.token.as_deref())
        ),
        // Manual shape only: the writer refuses a remote entry for this
        // host until a dual-era adapter lands, so a paste is labelled as
        // manual rather than presented as a registration that was written.
        ClientKind::Gemini => format!(
            "// ~/.gemini/settings.json (manual registration required; remote registration is refused until a dual-era adapter lands — register with --local for stdio)\n\"{SERVER_NAME}\": {{\n  \"type\": \"http\",\n  \"url\": \"{}\",\n  \"headers\": {{ \"Authorization\": \"{}\" }}\n}}",
            entry.url,
            mask_token(entry.token.as_deref())
        ),
    }
}

/// The only rendering of a token that may be printed.
pub fn mask_token(token: Option<&str>) -> String {
    match token {
        Some(_) => "Bearer ***".to_string(),
        None => "Bearer <token>".to_string(),
    }
}

/// Group statuses by client name, for a stable report order.
pub fn sort_statuses(rows: &mut [ClientStatus]) {
    let order: BTreeMap<&str, usize> = ClientKind::ALL
        .iter()
        .enumerate()
        .map(|(index, kind)| (kind.name(), index))
        .collect();
    rows.sort_by_key(|row| {
        order
            .get(row.client.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        Entry::http(
            "https://memnoth.astrivya.ai/mcp",
            Some("secret-token".into()),
        )
    }

    fn local_entry() -> Entry {
        let mut env = BTreeMap::new();
        env.insert("MEMNOTH_MCP_READ_ONLY".into(), "1".into());
        Entry::stdio(
            "/usr/local/bin/memnoth",
            vec![
                "mcp".into(),
                "serve".into(),
                "--db".into(),
                "/home/me/.memnoth/vault.db".into(),
            ],
            env,
        )
    }

    /// `cmd /C` re-parses the line, so a program under a profile directory
    /// whose name has a space arrived as a command named `C:\Users\Jane`.
    #[test]
    fn a_program_path_with_a_space_survives_cmd_parsing() {
        let line = host_command_line(
            Path::new(r"C:\Users\Jane Doe\AppData\Roaming\npm\opencode.cmd"),
            &[
                "mcp".to_string(),
                "add".to_string(),
                "--env".to_string(),
                "MEMNOTH_MCP_PROFILE=memory".to_string(),
            ],
        );
        assert_eq!(
            line,
            r#""C:\Users\Jane Doe\AppData\Roaming\npm\opencode.cmd" mcp add --env MEMNOTH_MCP_PROFILE=memory"#
        );
    }

    #[test]
    fn mask_never_reveals_the_token() {
        let masked = mask_token(Some("secret-token"));
        assert_eq!(masked, "Bearer ***");
        assert!(!masked.contains("secret"));
        for kind in ClientKind::ALL {
            let snippet = snippet(kind, &entry());
            assert!(
                !snippet.contains("secret-token"),
                "{} leaked the token",
                kind.name()
            );
        }
    }

    #[test]
    fn json_merge_preserves_every_other_server_and_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"theme":"dark","mcpServers":{"other":{"url":"http://other"}}}"#,
        )
        .unwrap();

        write_json(&path, "mcpServers", "memnoth", &entry(), false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["theme"], "dark");
        assert_eq!(root["mcpServers"]["other"]["url"], "http://other");
        assert_eq!(
            root["mcpServers"][SERVER_NAME]["url"],
            "https://memnoth.astrivya.ai/mcp"
        );
        assert_eq!(
            root["mcpServers"][SERVER_NAME]["headers"]["Authorization"],
            "Bearer secret-token"
        );
    }

    #[test]
    fn a_named_third_party_entry_is_written_beside_memnoth() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let path = ClientKind::Cursor.config_path(home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"url":"https://memnoth.example/mcp"},"context7":{"url":"https://old.example","disabled":true}}}"#,
        )
        .unwrap();

        let entry = Entry::http("https://mcp.context7.com/mcp", None);
        let status =
            write_named_for_workspace(ClientKind::Cursor, home, None, "Context7", &entry, false)
                .unwrap();
        assert!(status.detail.contains("wrote"), "{}", status.detail);
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            root["mcpServers"]["memnoth"]["url"], "https://memnoth.example/mcp",
            "the Memnoth entry must survive"
        );
        assert_eq!(
            root["mcpServers"]["context7"]["url"], "https://mcp.context7.com/mcp",
            "the existing capitalisation must be reused, not duplicated"
        );
        assert_eq!(
            root["mcpServers"].as_object().unwrap().len(),
            2,
            "one Memnoth entry and one Context7 entry"
        );
        assert!(
            root["mcpServers"]["context7"].get("disabled").is_none(),
            "installing is the on state"
        );
    }

    #[test]
    fn opencode_local_entry_uses_project_scope_and_preserves_other_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        std::fs::write(
            &path,
            r#"{"$schema":"https://opencode.ai/config.json","mcp":{"servers":{"other":{"type":"local","command":["node","server.js"]}}}}"#,
        )
        .unwrap();

        write_opencode(&path, "memnoth", &local_entry(), false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["$schema"], "https://opencode.ai/config.json");
        assert_eq!(root["mcp"]["servers"]["other"]["command"][0], "node");
        let memnoth = &root["mcp"]["servers"][SERVER_NAME];
        assert_eq!(memnoth["type"], "local");
        assert_eq!(memnoth["command"][0], "/usr/local/bin/memnoth");
        assert_eq!(memnoth["command"][1], "mcp");
        assert_eq!(memnoth["environment"]["MEMNOTH_MCP_READ_ONLY"], "1");
        assert!(memnoth.get("url").is_none());
    }

    #[test]
    fn opencode_status_reads_jsonc_without_rewriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.jsonc");
        let original = r#"{
  // project defaults
  "mcp": { "servers": {
    "memnoth": { "type": "local", "command": ["memnoth", "mcp", "serve"] },
  } },
}
"#;
        std::fs::write(&path, original).unwrap();

        let status = status_for_workspace(ClientKind::OpenCode, dir.path(), Some(dir.path()), "");
        assert!(status.registered, "{}", status.detail);
        assert!(status.detail.contains("local stdio"), "{}", status.detail);
        assert!(
            status.detail.contains("OpenCode JSONC"),
            "{}",
            status.detail
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[test]
    fn opencode_writer_refuses_to_destroy_jsonc_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.jsonc");
        let original = "{\n  // preserve this note\n  \"mcp\": {}\n}\n";
        std::fs::write(&path, original).unwrap();
        let error = write_opencode(&path, "memnoth", &local_entry(), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("refusing to rewrite"), "{error}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }

    #[test]
    fn opencode_remove_preserves_other_servers_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        std::fs::write(
            &path,
            r#"{"theme":"dark","mcp":{"servers":{"memnoth":{"type":"local","command":["memnoth"]},"other":{"type":"local","command":["node","mcp.js"]}}}}"#,
        )
        .unwrap();
        let removed = remove_opencode_for_workspace(dir.path(), dir.path(), false);
        assert!(removed.ok, "{}", removed.detail);
        assert!(!removed.registered);
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["theme"], "dark");
        assert_eq!(root["mcp"]["servers"]["other"]["command"][0], "node");
        assert!(root["mcp"]["servers"].get("memnoth").is_none());
        let repeated = remove_opencode_for_workspace(dir.path(), dir.path(), false);
        assert!(repeated.ok);
        assert!(!repeated.registered);
    }

    #[test]
    fn opencode_remove_splices_jsonc_preserving_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.jsonc");
        let original = "{\n  // keep comment\n  \"mcp\": {\"servers\": {\"memnoth\": {\"type\": \"local\"}}}\n}\n";
        std::fs::write(&path, original).unwrap();
        let status = remove_opencode_for_workspace(dir.path(), dir.path(), false);
        assert!(status.ok, "{status:?}");
        assert!(!status.registered);
        let edited = std::fs::read_to_string(&path).unwrap();
        assert!(edited.contains("// keep comment"), "{edited}");
        let root = parse_jsonc_value(&edited).unwrap();
        assert!(root["mcp"]["servers"].get("memnoth").is_none(), "{edited}");
    }

    #[test]
    fn opencode_project_config_path_prefers_existing_jsonc() {
        let dir = tempfile::tempdir().unwrap();
        let jsonc = dir.path().join("opencode.jsonc");
        std::fs::write(&jsonc, "{}\n").unwrap();
        assert_eq!(
            ClientKind::OpenCode.config_path_for(dir.path(), Some(dir.path())),
            jsonc
        );
        assert_eq!(
            ClientKind::OpenCode.config_path_for(dir.path(), None),
            dir.path().join(".config/opencode/opencode.json")
        );
    }

    #[test]
    fn opencode_json_is_preferred_when_jsonc_also_exists() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        std::fs::write(workspace.join("opencode.json"), "{}\n").unwrap();
        std::fs::write(workspace.join("opencode.jsonc"), "{}\n").unwrap();
        assert_eq!(
            ClientKind::OpenCode.config_path_for(dir.path(), Some(workspace)),
            workspace.join("opencode.json"),
            "the host CLI writes opencode.json even beside a JSONC file"
        );
    }

    #[test]
    fn opencode_status_reads_a_legacy_top_level_entry_from_jsonc_beside_json() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        std::fs::write(
            workspace.join("opencode.json"),
            serde_json::to_string_pretty(&json!({
                "mcp": { "servers": {
                    "other": {"type": "local", "command": ["node", "server.js"]}
                }}
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            workspace.join("opencode.jsonc"),
            r#"{
  // hand-written top-level entry
  "mcp": {
    "memnoth": {
      "type": "local",
      "command": ["memnoth", "mcp", "serve"],
      "environment": {"MEMNOTH_MCP_PROFILE": "code"},
      "enabled": false
    }
  }
}
"#,
        )
        .unwrap();

        let status = status_for_workspace(ClientKind::OpenCode, dir.path(), Some(workspace), "");
        assert!(status.registered, "{}", status.detail);
        assert!(status.path.ends_with("opencode.jsonc"), "{}", status.path);
        assert_eq!(
            enabled_state(ClientKind::OpenCode, dir.path(), Some(workspace)),
            Some(false),
            "legacy top-level entries use `enabled`, not `disabled`"
        );
        let launch = registered_launch(ClientKind::OpenCode, dir.path(), Some(workspace))
            .expect("launch reads the top-level JSONC entry");
        assert_eq!(launch.argv, ["memnoth", "mcp", "serve"]);
        assert_eq!(
            launch.env.get("MEMNOTH_MCP_PROFILE").map(String::as_str),
            Some("code")
        );
        let found = discover_servers(dir.path(), Some(workspace));
        assert!(
            found.iter().any(|server| server.name == "memnoth"
                && server.host == "opencode"
                && server.enabled == Some(false)),
            "{found:#?}"
        );
        assert!(
            found.iter().any(|server| server.name == "other"
                && server.host == "opencode"
                && server.enabled == Some(true)),
            "{found:#?}"
        );
    }

    #[test]
    fn opencode_top_level_enable_round_trips_through_enabled_field() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        let path = workspace.join("opencode.json");
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json!({
                "mcp": {
                    "memnoth": {
                        "type": "local",
                        "command": ["mn", "mcp", "serve"],
                    },
                    "other": {"type": "local", "command": ["node", "s.js"]}
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let state = || enabled_state(ClientKind::OpenCode, dir.path(), Some(workspace));
        assert_eq!(state(), Some(true));
        set_enabled(ClientKind::OpenCode, dir.path(), Some(workspace), false).unwrap();
        assert_eq!(state(), Some(false));
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["mcp"]["memnoth"]["enabled"], false);
        assert!(root["mcp"]["memnoth"].get("disabled").is_none());
        assert!(root["mcp"].get("servers").is_none());
        assert_eq!(root["mcp"]["other"]["command"][0], "node");

        set_enabled(ClientKind::OpenCode, dir.path(), Some(workspace), true).unwrap();
        assert_eq!(state(), Some(true));
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["mcp"]["memnoth"]["enabled"], true);
        assert!(root["mcp"].get("servers").is_none());
    }

    #[test]
    fn opencode_write_updates_existing_top_level_entry_without_duplicating() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json!({
                "mcp": {
                    "memnoth": {
                        "type": "local",
                        "command": ["old-mn"],
                        "enabled": false
                    },
                    "other": {"type": "local", "command": ["node", "s.js"]}
                }
            }))
            .unwrap(),
        )
        .unwrap();
        write_opencode(&path, "memnoth", &local_entry(), false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            root["mcp"]["memnoth"]["command"][0],
            "/usr/local/bin/memnoth"
        );
        assert_eq!(root["mcp"]["memnoth"]["enabled"], true);
        assert!(root["mcp"].get("servers").is_none(), "{root}");
        assert_eq!(root["mcp"]["other"]["command"][0], "node");
        assert_eq!(
            root["mcp"].as_object().unwrap().len(),
            2,
            "no duplicate memnoth entry"
        );
    }

    #[test]
    fn opencode_global_removal_reads_the_config_dir_and_both_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let global = home.join(".config").join("opencode").join("opencode.json");
        std::fs::create_dir_all(global.parent().unwrap()).unwrap();
        std::fs::write(
            &global,
            serde_json::to_string_pretty(&json!({
                "mcp": {
                    "memnoth": {
                        "type": "local",
                        "command": ["mn", "mcp", "serve"],
                        "enabled": true
                    },
                    "other": {"type": "local", "command": ["node", "s.js"]},
                    "servers": {
                        "memnoth": {"type": "local", "command": ["mn"]},
                        "peer": {"type": "remote", "url": "https://example.test/mcp"}
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let status = status_for_workspace(ClientKind::OpenCode, home, None, "");
        assert!(status.registered, "{}", status.detail);
        assert!(status.path.ends_with("opencode.json"), "{}", status.path);

        let removed = remove_for_workspace(ClientKind::OpenCode, home, None, false);
        assert!(removed.ok && !removed.registered, "{removed:?}");
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
        assert!(root["mcp"].get("memnoth").is_none(), "{root}");
        assert!(root["mcp"]["servers"].get("memnoth").is_none(), "{root}");
        assert_eq!(root["mcp"]["other"]["command"][0], "node");
        assert_eq!(
            root["mcp"]["servers"]["peer"]["url"],
            "https://example.test/mcp"
        );
        assert!(
            !home.join("opencode.json").exists(),
            "global removal must not look in the bare home directory"
        );
    }

    #[test]
    fn opencode_removal_searches_json_and_jsonc_at_one_scope() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        let json = workspace.join("opencode.json");
        let jsonc = workspace.join("opencode.jsonc");
        std::fs::write(&json, "{}\n").unwrap();
        std::fs::write(
            &jsonc,
            r#"{
  // keep me
  "mcp": { "memnoth": {"type": "local", "command": ["mn"]} }
}
"#,
        )
        .unwrap();
        let status = remove_for_workspace(ClientKind::OpenCode, dir.path(), Some(workspace), false);
        assert!(status.ok, "commented JSONC is spliced safely: {status:?}");
        assert!(!status.registered);
        let edited = std::fs::read_to_string(&jsonc).unwrap();
        assert!(edited.contains("// keep me"), "{edited}");
        assert!(
            parse_jsonc_value(&edited).unwrap()["mcp"]
                .get("memnoth")
                .is_none(),
            "{edited}"
        );
        assert_eq!(
            std::fs::read_to_string(&json).unwrap(),
            "{}\n",
            "the strict-JSON peer file is untouched"
        );
    }

    #[test]
    fn discovery_reads_every_server_each_host_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("opencode.json"),
            serde_json::to_string(&json!({
                "mcp": { "servers": {
                    "memnoth": {"type": "local", "command": ["mn"], "disabled": true},
                    "context7": {"type": "remote", "url": "https://example.test/mcp"},
                }}
            }))
            .unwrap(),
        )
        .unwrap();
        let codex = dir.path().join(".codex/config.toml");
        std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
        std::fs::write(
            &codex,
            "[mcp_servers.memnoth]\nenabled = false\n\n[mcp_servers.other]\ncommand = \"x\"\n",
        )
        .unwrap();

        let found = discover_servers(dir.path(), Some(dir.path()));
        let has = |name: &str, host: &str, enabled: Option<bool>| {
            found.iter().any(|server| {
                server.name == name && server.host == host && server.enabled == enabled
            })
        };
        assert!(has("memnoth", "opencode", Some(false)), "{found:#?}");
        assert!(has("context7", "opencode", Some(true)), "{found:#?}");
        assert!(has("memnoth", "codex", Some(false)), "{found:#?}");
        assert!(has("other", "codex", Some(true)), "{found:#?}");
    }

    #[test]
    fn opencode_disabled_round_trips_through_the_switch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opencode.json");
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&json!({
                "mcp": { "servers": { "memnoth": {
                    "type": "local",
                    "command": ["mn", "mcp", "serve"],
                }}},
            }))
            .unwrap(),
        )
        .unwrap();

        let state = |kind| enabled_state(kind, dir.path(), Some(dir.path()));
        assert_eq!(state(ClientKind::OpenCode), Some(true), "absent = enabled");

        let written = set_enabled(ClientKind::OpenCode, dir.path(), Some(dir.path()), false)
            .expect("disable writes");
        assert!(written.ends_with("opencode.json"), "{written}");
        assert_eq!(state(ClientKind::OpenCode), Some(false));

        // OpenCode v2 reads `disabled`, and rewrites it in place rather than
        // adding an `enabled` field the parser drops.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"disabled\": true"), "{text}");
        assert!(!text.contains("enabled"), "{text}");

        set_enabled(ClientKind::OpenCode, dir.path(), Some(dir.path()), true).unwrap();
        assert_eq!(state(ClientKind::OpenCode), Some(true));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("disabled"), "{text}");
    }

    #[test]
    fn codex_enabled_flag_round_trips_inside_its_own_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = ClientKind::Codex.config_path(dir.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "[mcp_servers.memnoth]\nurl = \"https://example.test/mcp\"\n\n[notice]\na = 1\n",
        )
        .unwrap();

        let state = || enabled_state(ClientKind::Codex, dir.path(), None);
        assert_eq!(state(), Some(true), "absent = enabled");

        set_enabled(ClientKind::Codex, dir.path(), None, false).unwrap();
        assert_eq!(state(), Some(false));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("enabled = false"), "{text}");
        // Everything that is not the switch survives the edit.
        assert!(
            text.contains("url = \"https://example.test/mcp\""),
            "{text}"
        );
        assert!(text.contains("[notice]"), "{text}");

        set_enabled(ClientKind::Codex, dir.path(), None, true).unwrap();
        assert_eq!(state(), Some(true));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("enabled = false"), "{text}");
    }

    #[test]
    fn a_host_without_a_native_switch_parks_and_restores_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"command":"mn","args":["mcp","serve"],"env":{"MEMNOTH_MCP_PROFILE":"code"}},"other":{"command":"other"}}}"#,
        )
        .unwrap();
        assert_eq!(
            enabled_state(ClientKind::Cursor, dir.path(), None),
            Some(true)
        );
        set_enabled(ClientKind::Cursor, dir.path(), None, false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(root["mcpServers"].get("memnoth").is_none(), "{root}");
        assert_eq!(root["mcpServers"]["other"]["command"], "other");
        assert_eq!(
            enabled_state(ClientKind::Cursor, dir.path(), None),
            Some(false)
        );
        let status = status_for_workspace(ClientKind::Cursor, dir.path(), None, "");
        assert!(status.detail.starts_with("disabled"), "{}", status.detail);
        set_enabled(ClientKind::Cursor, dir.path(), None, true).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["mcpServers"]["memnoth"]["command"], "mn", "{root}");
        assert_eq!(
            root["mcpServers"]["memnoth"]["env"]["MEMNOTH_MCP_PROFILE"],
            "code"
        );
        assert_eq!(
            enabled_state(ClientKind::Cursor, dir.path(), None),
            Some(true)
        );
    }

    #[test]
    fn every_supported_host_can_disable_and_enable_memnoth() {
        for kind in ClientKind::ALL {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path().join("home");
            let workspace = dir.path().join("repo");
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(&workspace).unwrap();
            let workspace_arg = Some(workspace.as_path());
            let entry = local_entry();
            match kind {
                ClientKind::Claude => {
                    write_for_workspace(kind, &home, workspace_arg, &entry, false).unwrap();
                    let claude_path = kind.config_path(&home);
                    let mut root: Value =
                        serde_json::from_str(&std::fs::read_to_string(&claude_path).unwrap())
                            .unwrap();
                    root.as_object_mut().unwrap().insert(
                        "projects".into(),
                        json!({
                            workspace.display().to_string(): { "allowedTools": [] }
                        }),
                    );
                    std::fs::write(&claude_path, serde_json::to_string_pretty(&root).unwrap())
                        .unwrap();
                }
                _ => {
                    // OpenCode needs its project config; Zed is JSONC by
                    // default on some platforms but a strict file is valid too.
                    write_for_workspace(kind, &home, workspace_arg, &entry, false).unwrap();
                }
            }
            let before = status_for_workspace(kind, &home, workspace_arg, "");
            assert!(before.registered, "{} setup: {before:?}", kind.name());
            set_enabled(kind, &home, workspace_arg, false).unwrap();
            assert_eq!(
                enabled_state(kind, &home, workspace_arg),
                Some(false),
                "{} reports disabled after set_enabled(false)",
                kind.name()
            );
            let (disabled, registration) =
                status_named_with_registration(kind, &home, workspace_arg, "", SERVER_NAME);
            if matches!(
                kind,
                ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode | ClientKind::Gemini
            ) {
                assert!(
                    disabled.detail.starts_with("disabled"),
                    "{} parked status should say disabled: {disabled:?}",
                    kind.name()
                );
            } else {
                assert_eq!(
                    registration.and_then(|entry| entry.enabled),
                    Some(false),
                    "{} native switch reports off",
                    kind.name()
                );
            }
            set_enabled(kind, &home, workspace_arg, true).unwrap();
            assert_eq!(
                enabled_state(kind, &home, workspace_arg),
                Some(true),
                "{} reports enabled after set_enabled(true)",
                kind.name()
            );
            assert!(
                status_for_workspace(kind, &home, workspace_arg, "").registered,
                "{} entry is back",
                kind.name()
            );
        }
    }

    #[test]
    fn zed_jsonc_park_and_restore_preserves_comments() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let path = ClientKind::Zed.config_path(&home);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{
  // zed settings note
  "context_servers": {
    "memnoth": { "command": { "path": "mn", "args": ["mcp", "serve"], "env": {"MEMNOTH_MCP_PROFILE": "code"} } },
    "other": { "command": { "path": "other", "args": [] } }
  }
}
"#,
        )
        .unwrap();
        set_enabled(ClientKind::Zed, &home, Some(&workspace), false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// zed settings note"), "{text}");
        let root = parse_jsonc_value(&text).unwrap();
        assert!(root["context_servers"].get("memnoth").is_none(), "{text}");
        assert!(root["context_servers"].get("other").is_some(), "{text}");
        set_enabled(ClientKind::Zed, &home, Some(&workspace), true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// zed settings note"), "{text}");
        let root = parse_jsonc_value(&text).unwrap();
        assert_eq!(root["context_servers"]["memnoth"]["command"]["path"], "mn");
    }

    #[test]
    fn opencode_jsonc_toggle_preserves_comments_and_flips_the_field() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path();
        let path = workspace.join("opencode.jsonc");
        let original = r#"{
  // top note
  "mcp": {
    "servers": {
      // server note
      "memnoth": { "type": "local", "command": ["mn", "mcp", "serve"] }
    }
  }
}
"#;
        std::fs::write(&path, original).unwrap();
        set_enabled(ClientKind::OpenCode, dir.path(), Some(workspace), false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// top note"), "{text}");
        assert!(text.contains("// server note"), "{text}");
        let root = parse_jsonc_value(&text).unwrap();
        assert_eq!(root["mcp"]["servers"]["memnoth"]["disabled"], true);
        assert_eq!(
            enabled_state(ClientKind::OpenCode, dir.path(), Some(workspace)),
            Some(false)
        );
        set_enabled(ClientKind::OpenCode, dir.path(), Some(workspace), true).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("// top note"), "{text}");
        assert!(text.contains("// server note"), "{text}");
        let root = parse_jsonc_value(&text).unwrap();
        assert!(root["mcp"]["servers"]["memnoth"].get("disabled").is_none());
        assert_eq!(
            enabled_state(ClientKind::OpenCode, dir.path(), Some(workspace)),
            Some(true)
        );
    }

    #[test]
    fn json_merge_keeps_an_existing_authorization_when_no_token_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"url":"http://old","headers":{"Authorization":"Bearer kept","X-Trace":"1"}}}}"#,
        )
        .unwrap();

        let entry = Entry::http("http://new", None);
        write_json(&path, "mcpServers", "memnoth", &entry, false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["mcpServers"][SERVER_NAME]["url"], "http://new");
        assert_eq!(
            root["mcpServers"][SERVER_NAME]["headers"]["Authorization"],
            "Bearer kept"
        );
        assert_eq!(root["mcpServers"][SERVER_NAME]["headers"]["X-Trace"], "1");
    }

    #[test]
    fn a_local_entry_switches_a_client_to_stdio_and_removes_stale_http_fields() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"url":"http://old","headers":{"Authorization":"Bearer old"}}}}"#,
        )
        .unwrap();

        write_json(&path, "mcpServers", "memnoth", &local_entry(), false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let entry = &root["mcpServers"][SERVER_NAME];
        assert_eq!(entry["command"], "/usr/local/bin/memnoth");
        assert_eq!(entry["args"][0], "mcp");
        assert_eq!(entry["env"]["MEMNOTH_MCP_READ_ONLY"], "1");
        assert!(entry.get("url").is_none(), "{entry}");
        assert!(entry.get("headers").is_none(), "{entry}");
    }

    #[test]
    fn codex_can_reference_a_token_by_env_instead_of_storing_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[mcp_servers.other]\nurl = \"https://example.test/mcp\"\n",
        )
        .unwrap();
        let mut entry = Entry::http("https://memnoth.astrivya.ai/mcp", Some("secret".into()));
        entry.token_env = Some("MEMNOTH_MCP_TOKEN".into());
        write_codex(&path, "memnoth", &entry, false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("bearer_token_env_var = \"MEMNOTH_MCP_TOKEN\""),
            "{text}"
        );
        assert!(
            !text.contains("secret"),
            "the bearer must not be written: {text}"
        );
        assert!(!text.contains("http_headers"), "{text}");
    }

    #[test]
    fn a_local_entry_in_codex_is_a_command_not_a_url() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".codex").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "[mcp_servers.memnoth]\nurl = \"http://old\"\nhttp_headers = { Authorization = \"Bearer old\" }\n",
        )
        .unwrap();

        write_codex(&path, "memnoth", &local_entry(), false).unwrap();
        let root: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let entry = root
            .get("mcp_servers")
            .and_then(|servers| servers.get(SERVER_NAME))
            .expect("memnoth entry");
        assert_eq!(
            entry.get("command").and_then(toml::Value::as_str),
            Some("/usr/local/bin/memnoth")
        );
        assert!(entry.get("url").is_none(), "{entry:?}");
        assert!(entry.get("http_headers").is_none(), "{entry:?}");
    }

    #[test]
    fn a_local_codex_snippet_is_valid_toml() {
        let text = snippet(ClientKind::Codex, &local_entry());
        let root: toml::Value = toml::from_str(&text).expect("snippet must parse as TOML");
        let entry = root
            .get("mcp_servers")
            .and_then(|servers| servers.get(SERVER_NAME))
            .expect("memnoth entry");
        assert_eq!(
            entry.get("command").and_then(toml::Value::as_str),
            Some("/usr/local/bin/memnoth")
        );
        assert_eq!(
            entry
                .get("env")
                .and_then(|env| env.get("MEMNOTH_MCP_READ_ONLY"))
                .and_then(toml::Value::as_str),
            Some("1")
        );
    }

    #[test]
    fn codex_merge_writes_the_documented_shape_and_keeps_other_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".codex").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "model = \"o3\"\n\n[mcp_servers.other]\nurl = \"http://other\"\n",
        )
        .unwrap();

        write_codex(&path, "memnoth", &entry(), false).unwrap();
        let root: toml::Value = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root.get("model").and_then(toml::Value::as_str), Some("o3"));
        assert_eq!(
            root.get("mcp_servers")
                .and_then(|servers| servers.get("other"))
                .and_then(|other| other.get("url"))
                .and_then(toml::Value::as_str),
            Some("http://other")
        );
        let memnoth = root
            .get("mcp_servers")
            .and_then(|servers| servers.get(SERVER_NAME))
            .expect("memnoth entry");
        assert_eq!(
            memnoth.get("url").and_then(toml::Value::as_str),
            Some("https://memnoth.astrivya.ai/mcp")
        );
        assert_eq!(
            memnoth
                .get("http_headers")
                .and_then(|headers| headers.get("Authorization"))
                .and_then(toml::Value::as_str),
            Some("Bearer secret-token")
        );
    }

    #[test]
    fn an_unparseable_file_is_refused_rather_than_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        let original = "{ not json";
        std::fs::write(&path, original).unwrap();
        let error = write_json(&path, "mcpServers", "memnoth", &entry(), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("refusing to rewrite"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn dry_run_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        write_json(&path, "mcpServers", "memnoth", &entry(), true).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn a_registered_entry_reports_the_url_mismatch_not_a_generic_ok() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"url":"http://wrong","headers":{"Authorization":"Bearer x"}}}}"#,
        )
        .unwrap();

        let status = status(ClientKind::Cursor, dir.path(), "http://right");
        assert!(status.registered);
        assert!(
            status.detail.contains("url is http://wrong"),
            "{}",
            status.detail
        );
        assert!(!status.detail.contains("Bearer x"));
    }

    #[test]
    fn client_names_parse_and_a_typo_is_refused() {
        assert_eq!(ClientKind::from_name("CLAUDE"), Some(ClientKind::Claude));
        assert_eq!(ClientKind::from_name("cursor"), Some(ClientKind::Cursor));
        assert_eq!(
            ClientKind::from_name("OpenCode"),
            Some(ClientKind::OpenCode)
        );
        assert_eq!(ClientKind::from_name("gemini"), Some(ClientKind::Gemini));
        assert_eq!(
            ClientKind::from_name("gemini-cli"),
            Some(ClientKind::Gemini)
        );
        let refusal = ClientKind::parse_list(&["zed".into(), "zen".into()])
            .unwrap_err()
            .to_string();
        assert!(refusal.contains("unknown client"), "{refusal}");
        assert!(refusal.contains("gemini"), "{refusal}");
        assert!(refusal.contains("vscode"), "{refusal}");
        assert_eq!(
            ClientKind::parse_list(&["claude".into(), "claude".into()])
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn windows_host_cli_resolution_prefers_native_shims_to_extensionless_files() {
        assert_eq!(
            binary_candidates("opencode", true),
            ["opencode.exe", "opencode.cmd", "opencode.bat", "opencode"]
        );
        assert_eq!(binary_candidates("opencode", false), ["opencode"]);
    }

    /// Zed's own settings file is JSON-with-comments, and reporting it as
    /// "cannot parse" is a check that cannot read the file it exists for.
    #[test]
    fn a_zed_settings_file_with_comments_is_read_and_says_it_is_read_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".config").join("zed").join("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{
  // the UI font, not ours to change
  "theme": "One Dark",
  "context_servers": {
    /* memnoth was registered by `mn mcp add` */
    "memnoth": {
      "url": "https://memnoth.astrivya.ai/mcp",
      "headers": { "Authorization": "Bearer zed-token" },
    },
  },
}
"#,
        )
        .unwrap();

        let status = status(
            ClientKind::Zed,
            dir.path(),
            "https://memnoth.astrivya.ai/mcp",
        );
        assert!(status.registered, "{}", status.detail);
        assert!(status.detail.contains("registered"), "{}", status.detail);
        assert!(
            status.detail.contains("JSON with comments"),
            "a read-only file has to say so: {}",
            status.detail
        );
        assert!(!status.detail.contains("zed-token"));
    }

    /// A comment marker inside a string is data, not a comment.
    #[test]
    fn comment_markers_inside_strings_survive_the_strip() {
        let text = r#"{"url": "http://example.test//path", "note": "a /* b */ c"}"#;
        let stripped = strip_jsonc(text);
        let parsed: Value = serde_json::from_str(&stripped).expect("still JSON");
        assert_eq!(parsed["url"], "http://example.test//path");
        assert_eq!(parsed["note"], "a /* b */ c");
    }

    /// Comments between real members and a trailing comma before a closing
    /// bracket both have to go, or the file still will not parse.
    #[test]
    fn comments_and_trailing_commas_outside_strings_are_removed() {
        let text = "{\n  \"a\": 1, // one\n  /* two */ \"b\": [1, 2,],\n}";
        let parsed: Value = serde_json::from_str(&strip_jsonc(text)).expect("parses");
        assert_eq!(parsed["a"], 1);
        assert_eq!(parsed["b"][1], 2);
    }

    /// The Zed path must be a pure function of the home it is given. Reading
    /// `%APPDATA%` used to send a sandbox caller to the real user's settings.
    #[test]
    fn zed_settings_path_stays_under_the_supplied_home() {
        let dir = tempfile::tempdir().unwrap();
        let path = zed_settings_path(dir.path());
        assert!(
            path.starts_with(dir.path()),
            "{path:?} escaped the supplied home {:?}",
            dir.path()
        );
        let expected = if cfg!(windows) {
            dir.path()
                .join("AppData")
                .join("Roaming")
                .join("Zed")
                .join("settings.json")
        } else {
            dir.path().join(".config").join("zed").join("settings.json")
        };
        assert_eq!(path, expected);
    }

    #[test]
    fn zed_settings_path_prefers_an_existing_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join(".config").join("zed").join("settings.json");
        std::fs::create_dir_all(existing.parent().unwrap()).unwrap();
        std::fs::write(&existing, "{}\n").unwrap();
        assert_eq!(zed_settings_path(dir.path()), existing);
    }

    /// Reading is tolerant; writing is not. A JSONC file the reader understands
    /// is still never rewritten by `mcp add`, because the stripped copy is not
    /// the file the person typed.
    #[test]
    fn a_jsonc_file_is_readable_but_still_never_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = "{\n  // keep me\n  \"context_servers\": {},\n}\n";
        std::fs::write(&path, original).unwrap();

        let error = write_json(&path, "context_servers", "memnoth", &entry(), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("refusing to rewrite"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn the_home_directory_is_not_evidence_of_a_claude_install() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            !config_evidence(ClientKind::Claude, dir.path()),
            "a bare home directory is not a Claude config"
        );
        std::fs::write(dir.path().join(".claude.json"), "{}\n").unwrap();
        assert!(config_evidence(ClientKind::Claude, dir.path()));
    }

    #[test]
    fn all_lists_exactly_the_seven_supported_hosts() {
        assert_eq!(ClientKind::ALL.len(), 7);
        assert_eq!(
            ClientKind::ALL,
            [
                ClientKind::Claude,
                ClientKind::Cursor,
                ClientKind::Codex,
                ClientKind::Zed,
                ClientKind::OpenCode,
                ClientKind::VSCode,
                ClientKind::Gemini,
            ]
        );
    }

    #[test]
    fn every_alias_round_trips_through_from_name() {
        for kind in ClientKind::ALL {
            let mut names = kind.aliases().to_vec();
            names.push(kind.name());
            for name in names {
                assert_eq!(
                    ClientKind::from_name(name),
                    Some(kind),
                    "{name} did not resolve to {}",
                    kind.name()
                );
                assert_eq!(
                    ClientKind::from_name(&name.to_ascii_uppercase()),
                    Some(kind),
                    "uppercase {name} did not resolve to {}",
                    kind.name()
                );
            }
        }
        assert_eq!(
            ClientKind::from_name("visual-studio-code"),
            Some(ClientKind::VSCode)
        );
        assert_eq!(ClientKind::from_name(" vs-code "), Some(ClientKind::VSCode));
        assert_eq!(ClientKind::from_name("code"), None);
    }

    #[test]
    fn manifest_has_one_row_per_host_in_all_order() {
        let rows = manifest();
        assert_eq!(rows.len(), ClientKind::ALL.len());
        assert_eq!(rows, manifest(), "the manifest must be deterministic");
        for (index, kind) in ClientKind::ALL.into_iter().enumerate() {
            let row = &rows[index];
            assert_eq!(row["name"], kind.name());
            assert_eq!(row["aliases"], json!(kind.aliases()));
            assert_eq!(row["binary"], kind.binary());
            assert_eq!(row["container_key"], kind.container_key());
            assert_eq!(row["registration_strategy"], kind.registration_strategy());
            assert_eq!(row["deep_link_supported"], kind.supports_deep_link());
            assert!(row["user_config_path"].as_str().is_some());
            assert!(row["project_config_path"].as_str().is_some());
        }
    }

    #[test]
    fn project_scope_support_matches_the_config_paths_that_honour_a_workspace() {
        // The toggle the Connect-host tab offers must be the same pair
        // `config_path_for` resolves differently at project scope.
        let home = Path::new("<home>");
        let workspace = Path::new("<workspace>");
        for kind in ClientKind::ALL {
            let differs =
                kind.config_path_for(home, Some(workspace)) != kind.config_path_for(home, None);
            assert_eq!(
                kind.supports_project_scope(),
                differs,
                "{}: toggle support and path behaviour must agree",
                kind.name()
            );
            assert!(
                !kind.restart_hint().is_empty(),
                "{}: every host names its restart step",
                kind.name()
            );
        }
        assert!(ClientKind::VSCode.supports_project_scope());
        assert!(ClientKind::OpenCode.supports_project_scope());
        assert!(!ClientKind::Claude.supports_project_scope());
        assert_eq!(ClientKind::VSCode.restart_hint(), "reload window");
        assert_eq!(ClientKind::Claude.restart_hint(), "start a new session");
    }

    #[test]
    fn a_parse_failure_is_reported_as_not_ok() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{ not json").unwrap();

        let status = status(ClientKind::Cursor, dir.path(), "");
        assert!(!status.ok, "{}", status.detail);
        assert!(status.detail.contains("cannot parse"), "{}", status.detail);
        assert!(!status.registered);
    }

    #[test]
    fn vscode_uses_the_servers_container_and_project_scope() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("repo");
        std::fs::create_dir_all(&workspace).unwrap();
        let project = workspace.join(".vscode").join("mcp.json");

        let status = write_for_workspace(
            ClientKind::VSCode,
            dir.path(),
            Some(&workspace),
            &entry(),
            false,
        )
        .unwrap();
        assert!(status.ok, "{}", status.detail);
        assert_eq!(status.path, project.display().to_string());
        let root: Value =
            serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
        assert_eq!(
            root["servers"][SERVER_NAME]["url"],
            "https://memnoth.astrivya.ai/mcp"
        );
        assert_eq!(
            root["servers"][SERVER_NAME]["headers"]["Authorization"],
            "Bearer secret-token"
        );
        assert!(root.get("mcpServers").is_none());

        let user = ClientKind::VSCode.config_path(dir.path());
        assert!(
            user.ends_with(Path::new("Code").join("User").join("mcp.json")),
            "{user:?}"
        );
    }

    #[test]
    fn jwt_expiry_is_parsed_and_only_past_expiries_are_flagged() {
        // Header {"alg":"none"} . Payload {"exp":1} . Signature "x".
        let expired = "eyJhbGciOiJub25lIn0.eyJleHAiOjF9.x";
        assert_eq!(jwt_exp(expired), Some(1));
        assert_eq!(
            embedded_bearer_expiry(&Some(format!("Bearer {expired}"))),
            Some(1)
        );
        let future = "eyJhbGciOiJub25lIn0.eyJleHAiOjk5OTk5OTk5OTl9.x";
        assert_eq!(jwt_exp(future), Some(9_999_999_999));
        assert_eq!(
            embedded_bearer_expiry(&Some(format!("Bearer {future}"))),
            None,
            "a future expiry is not a stale flag"
        );
        assert_eq!(jwt_exp("not-a-jwt"), None);
        assert_eq!(embedded_bearer_expiry(&None), None);
    }

    #[test]
    fn codex_remove_deletes_only_its_table_and_preserves_comments_and_peers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".codex").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "# top comment\nmodel = \"o3\"\n\n[mcp_servers.memnoth]\nurl = \"https://example.test/mcp\" # ours\n\n[mcp_servers.other]\nurl = \"https://other.example/mcp\"\n\n[notice]\na = 1\n",
        )
        .unwrap();
        let status = remove_for_workspace(ClientKind::Codex, dir.path(), None, false);
        assert!(status.ok, "{}", status.detail);
        assert!(!status.registered);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# top comment"), "{text}");
        assert!(text.contains("[mcp_servers.other]"), "{text}");
        assert!(text.contains("[notice]"), "{text}");
        assert!(!text.contains("example.test/mcp"), "{text}");
        let parsed: toml::Value = toml::from_str(&text).unwrap();
        assert!(parsed["mcp_servers"].get("other").is_some(), "{parsed:?}");
        // Idempotent: a second remove is "not configured", still ok.
        let again = remove_for_workspace(ClientKind::Codex, dir.path(), None, false);
        assert!(again.ok && !again.registered, "{}", again.detail);
    }

    #[test]
    fn codex_remove_keeps_trailing_comments_and_inline_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".codex").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "model = \"m\"\n\n[mcp_servers.other]\ncommand = \"o\"\n\n[mcp_servers.memnoth]\ncommand = \"memnoth\"\n\n# my notes, keep\n",
        )
        .unwrap();
        let status = remove_for_workspace(ClientKind::Codex, dir.path(), None, false);
        assert!(status.ok, "{}", status.detail);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my notes, keep"), "{text}");
        assert!(!text.contains("mcp_servers.memnoth"), "{text}");
        assert!(text.contains("[mcp_servers.other]"), "{text}");

        let inline = dir.path().join("inline.toml");
        std::fs::write(
            &inline,
            "# inline comment\nmcp_servers = { memnoth = { command = \"m\" }, other = { command = \"o\" } } # keep\n",
        )
        .unwrap();
        assert!(remove_codex(&inline, "memnoth", false).unwrap());
        let text = std::fs::read_to_string(&inline).unwrap();
        assert!(text.contains("# inline comment"), "{text}");
        assert!(text.contains("# keep"), "{text}");
        assert!(!text.contains("memnoth"), "{text}");
        assert!(text.contains("other"), "{text}");
    }

    #[test]
    fn json_remove_preserves_peers_and_top_level_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"theme":"dark","mcpServers":{"memnoth":{"url":"https://old.example/mcp"},"other":{"url":"https://other.example/mcp"}}}"#,
        )
        .unwrap();
        let status = remove_for_workspace(ClientKind::Cursor, dir.path(), None, false);
        assert!(status.ok, "{}", status.detail);
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["theme"], "dark");
        assert_eq!(
            root["mcpServers"]["other"]["url"],
            "https://other.example/mcp"
        );
        assert!(root["mcpServers"].get("memnoth").is_none());
    }

    #[test]
    fn codex_add_preserves_comments_and_unrelated_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".codex").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "# my codex settings\nmodel = \"my-model\"\n\n[mcp_servers.other]\ncommand = \"other-server\"\n",
        )
        .unwrap();
        write_codex_backup(
            &path,
            SERVER_NAME,
            &Entry::http("https://example.test/mcp", Some("tok".to_string())),
            false,
            false,
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my codex settings"), "{text}");
        assert!(text.contains("model = \"my-model\""), "{text}");
        assert!(text.contains("[mcp_servers.other]"), "{text}");
        assert!(text.contains("[mcp_servers.memnoth]"), "{text}");
        assert!(text.contains("https://example.test/mcp"), "{text}");
        let parsed: toml::Value = toml::from_str(&text).unwrap();
        assert_eq!(parsed["model"], toml::Value::String("my-model".into()));
        assert_eq!(
            parsed["mcp_servers"]["other"]["command"],
            toml::Value::String("other-server".into())
        );
    }

    #[test]
    fn codex_bearer_token_env_var_counts_as_authorized() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".codex").join("config.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "[mcp_servers.memnoth]\nurl = \"https://example.test/mcp\"\nbearer_token_env_var = \"MEMNOTH_MCP_TOKEN\"\n",
        )
        .unwrap();
        let (status, registration) = status_with_registration(
            ClientKind::Codex,
            dir.path(),
            None,
            "https://example.test/mcp",
        );
        assert!(status.registered, "{}", status.detail);
        let registration = registration.expect("a registration");
        assert!(
            registration.authorized,
            "token_env indirection is authorized"
        );
        assert!(!status.detail.contains("Bearer "));
    }

    #[test]
    fn an_add_writes_one_backup_holding_the_pre_add_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".cursor").join("mcp.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = r#"{"mcpServers":{"other":{"url":"https://other.example/mcp"}}}"#;
        std::fs::write(&path, original).unwrap();
        write_for_workspace(ClientKind::Cursor, dir.path(), None, &entry(), false).unwrap();
        let backup = backup_path(&path);
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
        // A second add must not overwrite the one-time backup.
        write_for_workspace(ClientKind::Cursor, dir.path(), None, &entry(), false).unwrap();
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), original);
    }

    #[test]
    fn an_env_named_config_dir_wins_and_empty_counts_as_unset() {
        let home = Path::new("/home/example");
        let relative = Path::new(".codex/config.toml");
        let named = config_path_with_override(
            home,
            relative,
            Some(std::ffi::OsString::from("/opt/host-config")),
            "config.toml",
        );
        assert_eq!(named, Path::new("/opt/host-config/config.toml"));
        for unset in [None, Some(std::ffi::OsString::new())] {
            assert_eq!(
                config_path_with_override(home, relative, unset, "config.toml"),
                home.join(".codex/config.toml"),
                "an unset or empty override keeps the home-derived path"
            );
        }
    }

    #[test]
    fn an_explicit_workspace_beats_the_env_named_project_dir() {
        let explicit = Path::new("/explicit/repo");
        assert_eq!(
            workspace_or_env_dir(Some(explicit), Some(std::ffi::OsString::from("/env/repo"))),
            Some(explicit.to_path_buf())
        );
        assert_eq!(
            workspace_or_env_dir(None, Some(std::ffi::OsString::from("/env/repo"))),
            Some(PathBuf::from("/env/repo"))
        );
        assert_eq!(
            workspace_or_env_dir(None, Some(std::ffi::OsString::new())),
            None,
            "an empty env value names no project"
        );
        assert_eq!(workspace_or_env_dir(None, None), None);
    }

    #[test]
    fn a_typed_direct_entry_names_its_transport() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".claude.json");

        write_json_backup(
            &path,
            "mcpServers",
            "memnoth",
            &entry(),
            false,
            false,
            TransportMarker::Always,
        )
        .unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let written = &root["mcpServers"][SERVER_NAME];
        assert_eq!(written["type"], "http", "{written}");
        assert_eq!(written["url"], entry().url, "{written}");

        write_json_backup(
            &path,
            "mcpServers",
            "memnoth",
            &local_entry(),
            false,
            false,
            TransportMarker::Always,
        )
        .unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let written = &root["mcpServers"][SERVER_NAME];
        assert_eq!(written["type"], "stdio", "{written}");
        assert!(written.get("url").is_none(), "{written}");
    }

    #[test]
    fn generic_writer_names_transport_only_where_the_template_marks_it() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let read_written = |status: &ClientStatus, container: &str| -> Value {
            let root: Value =
                serde_json::from_str(&std::fs::read_to_string(&status.path).unwrap()).unwrap();
            root[container][SERVER_NAME].clone()
        };

        // Every-entry templates: both transports name theirs, and switching
        // transports renames the field instead of leaving the old value.
        for kind in [ClientKind::Claude, ClientKind::VSCode] {
            let status =
                write_for_workspace(kind, &home, Some(&workspace), &entry(), false).unwrap();
            let written = read_written(&status, kind.container_key());
            assert_eq!(written["type"], "http", "{}: {written}", kind.name());
            assert_eq!(written["url"], entry().url, "{}: {written}", kind.name());

            let status =
                write_for_workspace(kind, &home, Some(&workspace), &local_entry(), false).unwrap();
            let written = read_written(&status, kind.container_key());
            assert_eq!(written["type"], "stdio", "{}: {written}", kind.name());
            assert!(written.get("url").is_none(), "{}: {written}", kind.name());
            assert_eq!(
                written["command"],
                local_entry().command.unwrap(),
                "{}: {written}",
                kind.name()
            );
        }

        // Local-only template: the local entry is marked, the remote shape
        // carries no field, and switching to remote drops the stale mark.
        let kind = ClientKind::Cursor;
        let status =
            write_for_workspace(kind, &home, Some(&workspace), &local_entry(), false).unwrap();
        let written = read_written(&status, kind.container_key());
        assert_eq!(written["type"], "stdio", "{}: {written}", kind.name());

        let status = write_for_workspace(kind, &home, Some(&workspace), &entry(), false).unwrap();
        let written = read_written(&status, kind.container_key());
        assert!(
            written.get("type").is_none(),
            "{} remote must carry no transport field: {written}",
            kind.name()
        );
        assert_eq!(written["url"], entry().url, "{}: {written}", kind.name());

        // Shape-read hosts carry no field on either transport.
        let kind = ClientKind::Zed;
        for candidate in [entry(), local_entry()] {
            let status =
                write_for_workspace(kind, &home, Some(&workspace), &candidate, false).unwrap();
            let written = read_written(&status, kind.container_key());
            assert!(
                written.get("type").is_none(),
                "{} must carry no transport field: {written}",
                kind.name()
            );
        }

        // The paste templates carry the same marks as the written files.
        assert!(snippet(ClientKind::VSCode, &entry()).contains("\"type\": \"http\""));
        assert!(snippet(ClientKind::VSCode, &local_entry()).contains("\"type\": \"stdio\""));
        assert!(snippet(ClientKind::Cursor, &local_entry()).contains("\"type\": \"stdio\""));
        assert!(!snippet(ClientKind::Cursor, &entry()).contains("\"type\""));
        assert!(!snippet(ClientKind::Zed, &entry()).contains("\"type\""));
        assert!(!snippet(ClientKind::Zed, &local_entry()).contains("\"type\""));
    }

    #[test]
    fn dedicated_writers_keep_their_existing_transport_shape() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();

        let kind = ClientKind::OpenCode;
        let status =
            write_for_workspace(kind, &home, Some(&workspace), &local_entry(), false).unwrap();
        let root: Value =
            serde_json::from_str(&std::fs::read_to_string(&status.path).unwrap()).unwrap();
        let written = &root["mcp"]["servers"][SERVER_NAME];
        assert_eq!(written["type"], "local", "{written}");
        assert_eq!(written["command"][0], "/usr/local/bin/memnoth", "{written}");
        assert!(written.get("url").is_none(), "{written}");

        let status = write_for_workspace(kind, &home, Some(&workspace), &entry(), false).unwrap();
        let root: Value =
            serde_json::from_str(&std::fs::read_to_string(&status.path).unwrap()).unwrap();
        let written = &root["mcp"]["servers"][SERVER_NAME];
        assert_eq!(written["type"], "remote", "{written}");
        assert_eq!(written["url"], entry().url, "{written}");
        assert_eq!(written["oauth"], json!(false), "{written}");
        assert_eq!(
            written["headers"]["Authorization"], "Bearer secret-token",
            "{written}"
        );
        assert!(written.get("command").is_none(), "{written}");

        let kind = ClientKind::Codex;
        for candidate in [entry(), local_entry()] {
            let status =
                write_for_workspace(kind, &home, Some(&workspace), &candidate, false).unwrap();
            let root: toml::Value =
                toml::from_str(&std::fs::read_to_string(&status.path).unwrap()).unwrap();
            let written = &root["mcp_servers"][SERVER_NAME];
            assert!(
                written.get("type").is_none(),
                "{} must carry no transport field: {written:?}",
                kind.name()
            );
        }
    }

    #[test]
    fn codex_writer_defaults_timeouts_and_approval_and_keeps_hand_set_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        write_codex(&path, "memnoth", &entry(), false).unwrap();
        let read_entry = |path: &Path| -> toml::Value {
            let root: toml::Value =
                toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            root["mcp_servers"][SERVER_NAME].clone()
        };
        let written = read_entry(&path);
        assert_eq!(written["startup_timeout_sec"], toml::Value::Integer(30));
        assert_eq!(written["tool_timeout_sec"], toml::Value::Integer(300));
        assert_eq!(
            written["default_tools_approval_mode"],
            toml::Value::String("writes".to_string())
        );

        // A hand-set budget survives a re-add untouched.
        std::fs::write(
            &path,
            "[mcp_servers.memnoth]\nstartup_timeout_sec = 45\ntool_timeout_sec = 600\ndefault_tools_approval_mode = \"prompt\"\n",
        )
        .unwrap();
        write_codex(&path, "memnoth", &entry(), false).unwrap();
        let written = read_entry(&path);
        assert_eq!(written["startup_timeout_sec"], toml::Value::Integer(45));
        assert_eq!(written["tool_timeout_sec"], toml::Value::Integer(600));
        assert_eq!(
            written["default_tools_approval_mode"],
            toml::Value::String("prompt".to_string())
        );
    }

    #[test]
    fn codex_writer_deny_list_follows_the_entry_and_stdio_clears_a_stale_bearer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");

        let mut http = Entry::http("https://example.test/mcp", None);
        http.token_env = Some("MEMNOTH_MCP_TOKEN".to_string());
        write_codex(&path, "memnoth", &http, false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("bearer_token_env_var = \"MEMNOTH_MCP_TOKEN\""),
            "{text}"
        );

        // Switching to a local entry with a deny list: the stale bearer
        // indirection goes, the deny list arrives.
        let mut local = local_entry();
        local.disabled_tools = vec!["mem_add_fact".to_string(), "kg_index".to_string()];
        write_codex(&path, "memnoth", &local, false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("bearer_token_env_var"), "{text}");
        assert!(text.contains("disabled_tools"), "{text}");
        assert!(text.contains("\"mem_add_fact\""), "{text}");

        // Re-registering without a deny list (writes allowed) removes it, so
        // a stale read-only restriction cannot outlive the switch.
        let mut writable = local_entry();
        writable
            .env
            .insert("MEMNOTH_MCP_READ_ONLY".to_string(), "0".to_string());
        write_codex(&path, "memnoth", &writable, false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("disabled_tools"), "{text}");
    }

    #[test]
    fn codex_writer_leaves_third_party_entries_on_the_old_shape() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        write_codex(&path, "other", &entry(), false).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("startup_timeout_sec"), "{text}");
        assert!(!text.contains("default_tools_approval_mode"), "{text}");
        assert!(text.contains("Bearer secret-token"), "{text}");
    }

    #[test]
    fn an_env_named_home_wins_for_the_user_settings_path_and_empty_counts_as_unset() {
        let home = Path::new("/home/example");
        assert_eq!(
            gemini_user_config_path(home, Some(std::ffi::OsString::from("/opt/host-home")),),
            Path::new("/opt/host-home/.gemini/settings.json")
        );
        for unset in [None, Some(std::ffi::OsString::new())] {
            assert_eq!(
                gemini_user_config_path(home, unset),
                home.join(".gemini/settings.json"),
                "an unset or empty named home keeps the supplied home"
            );
        }
        // The manifest path never carries a real machine's named home.
        assert_eq!(
            ClientKind::Gemini.home_config_path(Path::new("<home>")),
            Path::new("<home>/.gemini/settings.json")
        );
        assert_eq!(ClientKind::Gemini.binary(), "gemini");
        assert_eq!(ClientKind::Gemini.container_key(), "mcpServers");
        assert_eq!(ClientKind::Gemini.registration_strategy(), "direct-json");
    }

    #[test]
    fn gemini_local_stdio_writes_the_user_settings_shape_with_a_cwd_pin() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        let path = home.join(".gemini").join("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        // A stale remote, hand-written entry: every remote field, budget
        // and held-on confirmation flag must go on the local rewrite.
        std::fs::write(
            &path,
            r#"{"theme":"dark","mcpServers":{"other":{"command":"node","args":["other.js"]},"memnoth":{"url":"https://old.example/mcp","httpUrl":"https://older.example/mcp","headers":{"Authorization":"Bearer old"},"type":"http","timeout":5000,"trust":true}}}"#,
        )
        .unwrap();

        write_gemini(&path, "memnoth", &local_entry(), Some(&workspace), false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["theme"], "dark");
        assert_eq!(root["mcpServers"]["other"]["command"], "node");
        let written = &root["mcpServers"][SERVER_NAME];
        assert_eq!(written["command"], "/usr/local/bin/memnoth", "{written}");
        assert_eq!(written["args"][0], "mcp", "{written}");
        assert_eq!(written["env"]["MEMNOTH_MCP_READ_ONLY"], "1", "{written}");
        assert_eq!(
            written["cwd"],
            workspace.display().to_string(),
            "the workspace pins the launch directory: {written}"
        );
        assert_eq!(written["trust"], json!(false), "{written}");
        for absent in ["timeout", "httpUrl", "url", "headers", "type"] {
            assert!(written.get(absent).is_none(), "{absent} leaked: {written}");
        }

        // An explicit launch directory on the entry wins over the workspace.
        let named = dir.path().join("elsewhere");
        let mut entry = local_entry();
        entry.cwd = Some(named.display().to_string());
        write_gemini(&path, "memnoth", &entry, Some(&workspace), false).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            root["mcpServers"][SERVER_NAME]["cwd"],
            named.display().to_string()
        );

        // The paste shape carries the same local fields, and no budget.
        let mut paste = local_entry();
        paste.cwd = Some(workspace.display().to_string());
        let snippet = snippet(ClientKind::Gemini, &paste);
        assert!(snippet.contains("~/.gemini/settings.json"), "{snippet}");
        assert!(snippet.contains("\"trust\": false"), "{snippet}");
        assert!(snippet.contains("\"cwd\""), "{snippet}");
        assert!(!snippet.contains("timeout"), "{snippet}");
        assert!(!snippet.contains("httpUrl"), "{snippet}");
    }

    #[test]
    fn gemini_http_registration_is_refused_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        let path = home.join(".gemini").join("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let original = r#"{"mcpServers":{"other":{"command":"node"}}}"#;
        std::fs::write(&path, original).unwrap();

        let error = write_gemini(&path, "memnoth", &entry(), Some(&workspace), false)
            .unwrap_err()
            .to_string();
        assert!(error.contains("HTTP"), "{error}");
        assert!(error.contains("--local"), "{error}");
        assert!(error.contains("dual-era"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // The public writer refuses the same way, before any file appears.
        let error =
            write_for_workspace(ClientKind::Gemini, &home, Some(&workspace), &entry(), false)
                .unwrap_err()
                .to_string();
        assert!(error.contains("HTTP"), "{error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // A remote paste, if one is handed out, is manual, masked, and
        // never in the deprecated key spelling.
        let snippet = snippet(ClientKind::Gemini, &entry());
        assert!(
            snippet.contains("manual registration required"),
            "{snippet}"
        );
        assert!(snippet.contains("\"type\": \"http\""), "{snippet}");
        assert!(snippet.contains("Bearer ***"), "{snippet}");
        assert!(!snippet.contains("secret-token"), "{snippet}");
        assert!(!snippet.contains("httpUrl"), "{snippet}");

        // There is no entry to switch: the read reports no switch state.
        assert_eq!(
            enabled_state(ClientKind::Gemini, &home, Some(&workspace)),
            None
        );
    }

    #[test]
    fn gemini_detection_uses_config_presence_like_every_other_host() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            !config_evidence(ClientKind::Gemini, dir.path()),
            "a bare home directory is not evidence"
        );
        assert!(!detect(dir.path()).contains(&ClientKind::Gemini));

        let settings = dir.path().join(".gemini").join("settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, "{}\n").unwrap();
        assert!(config_evidence(ClientKind::Gemini, dir.path()));
        assert!(detect(dir.path()).contains(&ClientKind::Gemini));
    }

    #[test]
    fn opencode_detection_follows_its_config_and_jsonc_paths() {
        let dir = tempfile::tempdir().unwrap();
        assert!(
            !detect(dir.path()).contains(&ClientKind::OpenCode),
            "a bare home is not OpenCode evidence"
        );
        let config_dir = dir.path().join(".config").join("opencode");
        std::fs::create_dir_all(&config_dir).unwrap();
        let jsonc = config_dir.join("opencode.jsonc");
        std::fs::write(
            &jsonc,
            r#"{"mcp":{"memnoth":{"type":"local","command":["mn","mcp","serve"]}}}"#,
        )
        .unwrap();
        assert!(
            detect(dir.path()).contains(&ClientKind::OpenCode),
            "the XDG config file is OpenCode detection evidence"
        );
        let status = status_for_workspace(ClientKind::OpenCode, dir.path(), None, "");
        assert!(status.registered, "{}", status.detail);
        assert!(status.path.ends_with("opencode.jsonc"), "{}", status.path);
    }

    #[test]
    fn gemini_reader_accepts_a_hand_written_remote_key_and_reports_the_launch_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        let path = home.join(".gemini").join("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"httpUrl":"https://hand.example/mcp","headers":{"Authorization":"Bearer hand"}}}}"#,
        )
        .unwrap();

        let (status, registration) = status_with_registration(
            ClientKind::Gemini,
            &home,
            Some(&workspace),
            "https://hand.example/mcp",
        );
        assert!(status.registered, "{}", status.detail);
        let registration = registration.expect("a registration");
        assert_eq!(registration.transport, Transport::Http);
        assert_eq!(
            registration.url.as_deref(),
            Some("https://hand.example/mcp")
        );
        assert!(registration.authorized);
        assert!(!status.detail.contains("Bearer hand"), "{}", status.detail);

        // And the launch a local entry names comes back exactly as written.
        write_gemini(&path, "memnoth", &local_entry(), Some(&workspace), false).unwrap();
        let launch =
            registered_launch(ClientKind::Gemini, &home, Some(&workspace)).expect("a launch");
        assert_eq!(launch.argv[0], "/usr/local/bin/memnoth");
        assert_eq!(launch.cwd.as_deref(), Some(workspace.to_str().unwrap()));
        assert_eq!(
            launch.env.get("MEMNOTH_MCP_READ_ONLY").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn launch_cwd_for_prefers_a_named_cwd_and_treats_blank_as_missing() {
        let fallback = Path::new("/fallback/workspace");
        let launch = |cwd: Option<String>| RegisteredLaunch {
            argv: vec!["memnoth".to_string()],
            env: BTreeMap::new(),
            cwd,
        };

        assert_eq!(
            launch_cwd_for(&launch(Some("/repo".to_string())), fallback),
            Path::new("/repo")
        );
        assert_eq!(
            launch_cwd_for(&launch(Some("  /repo  ".to_string())), fallback),
            Path::new("/repo")
        );
        for blank in [
            None,
            Some(String::new()),
            Some("   ".to_string()),
            Some("\t\n".to_string()),
        ] {
            assert_eq!(
                launch_cwd_for(&launch(blank), fallback),
                fallback,
                "a missing or blank cwd keeps the fallback"
            );
        }
    }

    #[test]
    fn gemini_registered_launch_parses_the_written_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        let path = home.join(".gemini").join("settings.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(
            &path,
            json!({
                "mcpServers": {
                    "memnoth": {
                        "command": "/usr/local/bin/memnoth",
                        "args": ["mcp", "serve"],
                        "cwd": workspace.display().to_string(),
                    }
                }
            })
            .to_string(),
        )
        .unwrap();

        let launch =
            registered_launch(ClientKind::Gemini, &home, Some(&workspace)).expect("a launch");
        assert_eq!(launch.cwd.as_deref(), Some(workspace.to_str().unwrap()));
        assert_eq!(launch_cwd_for(&launch, Path::new("/fallback")), workspace);
    }

    #[test]
    fn a_local_registration_whose_vault_file_disappeared_is_reported_stale() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("repo");
        let state = home.join(".memnoth");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(workspace.join(".cursor")).unwrap();
        let command = home.join(if cfg!(windows) {
            "memnoth.exe"
        } else {
            "memnoth"
        });
        std::fs::write(&command, b"stub").unwrap();
        let missing_vault = state.join("vault.db");
        let path = workspace.join(".cursor").join("mcp.json");
        std::fs::write(
            &path,
            json!({
                "mcpServers": {
                    "memnoth": {
                        "command": command.display().to_string(),
                        "args": ["mcp", "serve", "--db", missing_vault.display().to_string()]
                    }
                }
            })
            .to_string(),
        )
        .unwrap();
        let (status, registration) =
            status_with_registration(ClientKind::Cursor, &workspace, Some(&workspace), "");
        let registration = registration.expect("registration");
        assert_eq!(registration.vault_exists, Some(false));
        assert!(status.detail.contains("vault"), "{}", status.detail);
        assert!(
            status.detail.contains("stale registration"),
            "{}",
            status.detail
        );

        // Creating the vault clears the stale warning without re-registering.
        std::fs::write(&missing_vault, b"vault").unwrap();
        let (status, registration) =
            status_with_registration(ClientKind::Cursor, &workspace, Some(&workspace), "");
        assert_eq!(registration.expect("registration").vault_exists, Some(true));
        assert!(!status.detail.contains("vault"), "{}", status.detail);
    }
}
