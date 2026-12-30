//! Where everything lives, resolved once.
//!
//! The paths are the product's memory of itself, so they are decided in one
//! place and printed by `memnoth doctor` rather than re-derived per command:
//!
//! | What | Default | Override |
//! |---|---|---|
//! | vault | `~/.memnoth/vault.db` | `--vault`, `MEMNOTH_VAULT`, config `vault` |
//! | vault namespace | `default` | `--namespace` (`vault-<name>.db`) |
//! | code graph | `<root>/.memnoth/graph.db` | `MEMNOTH_GRAPH` |
//! | sessions | `~/.memnoth/sessions/` | — |
//! | config | `~/.memnoth/config.toml` | — |
//! | MCP server binary | next to `memnoth`, then `PATH` | `MEMNOTH_MCP_BIN` |
//!
//! The vault is per-machine (`~/.memnoth`), because memory is about the person
//! and their machine; the graph is per-workspace, because it is about the code.
//! That split is deliberate and `SKILL.md` documents the same two paths.
//!
//! A token is never stored here. `MEMNOTH_MCP_TOKEN` is the only source, so a
//! config file can be read, copied or committed without carrying a credential.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::cli::Cli;

/// Make a private path private on Unix: 0700 for a directory, 0600 for a file.
///
/// A vault is a record of everything the agent has learned about a person. The
/// OS default umask (often 022) leaves it readable by every other account on a
/// shared machine. Applying the mode on every open also tightens files an older
/// version created with the looser default. Windows has no meaningful POSIX
/// mode here — its ACLs are managed by the installer — so this is a no-op
/// there.
fn restrict_private_mode(path: &Path, is_dir: bool) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if is_dir { 0o700 } else { 0o600 };
        // A failure must not stop the command: the vault is still usable, and
        // refusing to open it over a hardening best-effort would turn a
        // security improvement into an outage on a read-only mount.
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = (path, is_dir);
}

/// The default endpoint clients are registered against.
pub const DEFAULT_MCP_URL: &str = "https://memnoth.astrivya.ai/mcp";

/// Path prefix the console bundle is served under on the cloud origin.
///
/// The console is an SPA served at `/app` on the cloud origin. The API
/// (`/api/v1/*`) and the MCP endpoint (`/mcp`) stay at the origin root, so this
/// prefix belongs to console *pages* only.
pub const CONSOLE_BASE_PATH: &str = "/app";

/// Console origin: `MEMNOTH_CONSOLE_URL` when set, else production.
///
/// An **origin**, never a page path — [`console_url`] adds the mount, so a
/// self-hosted override gets the same `/app` prefix rather than a doubled one.
pub fn console_origin() -> String {
    std::env::var("MEMNOTH_CONSOLE_URL")
        .map(|url| url.trim_end_matches('/').to_string())
        .unwrap_or_else(|_| "https://memnoth.astrivya.ai".to_string())
}

/// Absolute URL of one console page, e.g. `console_url("api-keys")`.
///
/// One definition of the mount, so a page link cannot drift back to the origin
/// root where the console answers nothing.
pub fn console_url(page: &str) -> String {
    format!(
        "{}{CONSOLE_BASE_PATH}/{}",
        console_origin(),
        page.trim_start_matches('/')
    )
}

/// Origin the published documentation lives on.
///
/// Docs are served by the marketing site, not the control plane, so they keep
/// their own origin: `MEMNOTH_CONSOLE_URL` sends a self-hoster's console links
/// to their own deployment and must not drag documentation along with them.
pub const DOCS_ORIGIN: &str = "https://memnoth.astrivya.ai";

/// Absolute URL of one documentation page, e.g. `docs_url("vault/init")`.
///
/// One definition of the docs path, so a help link in an error message cannot
/// drift to a page the site does not serve.
pub fn docs_url(page: &str) -> String {
    format!("{DOCS_ORIGIN}/docs/{}", page.trim_start_matches('/'))
}

/// Console pages the CLI links to — the SPA's own top-level routes.
const CONSOLE_ROUTES: &[&str] = &[
    "api-keys",
    "connectors",
    "dashboard",
    "org",
    "projects",
    "sessions",
    "settings",
    "sharing",
    "teams",
    "usage",
    "workspaces",
];

/// Put a console page the cloud handed us back under the mount.
///
/// The device-authorization response carries its own `verification_uri`, built
/// by whichever server answered. A deployment on an older build — or one whose
/// public origin is configured as a bare host — returns `/api-keys`, the origin
/// root, where the console bundle is not served: the browser lands on a 404 and
/// the sign-in cannot be approved. Rather than trust the server's idea of the
/// mount, any URL whose first path segment is a console route gets
/// [`CONSOLE_BASE_PATH`] inserted. Everything else (the API, `/auth/*`, `/mcp`,
/// an already-mounted `/app/…`) is returned untouched.
pub fn mounted_console_page(url: &str) -> String {
    // The authority ends at the first `/`, `?` or `#` after the scheme. A URL
    // with none of them is a bare origin and holds no page to mount.
    let authority_start = url.find("://").map(|i| i + 3).unwrap_or(0);
    let rest = &url[authority_start..];
    let Some(offset) = rest.find(['/', '?', '#']) else {
        return url.to_string();
    };
    let path = &rest[offset..];
    if !path.starts_with('/') {
        return url.to_string();
    }
    let end = path.find(['?', '#']).unwrap_or(path.len());
    let first = path[1..end].split('/').next().unwrap_or("");
    if !CONSOLE_ROUTES
        .iter()
        .any(|route| route.eq_ignore_ascii_case(first))
    {
        return url.to_string();
    }
    let insert_at = authority_start + offset;
    format!(
        "{}{CONSOLE_BASE_PATH}{}",
        &url[..insert_at],
        &url[insert_at..]
    )
}

/// The default tool profile when neither the flag nor the config names one.
///
/// Aligned with the MCP server's own default (`memory`): the CLI context and
/// the server must not disagree about the profile a bare invocation serves.
pub const DEFAULT_PROFILE: &str = "memory";

/// How a session is recorded, resolved once at session start.
///
/// `IncognitoStrict` is the tighter preset: every suppression `Incognito`
/// applies, plus (in later slices) no on-demand recall reads. The session
/// crate carries only a boolean today, so both incognito presets construct
/// via `Session::new_incognito` and the strict distinction is not yet
/// recorded on the session itself; this enum keeps it at the resolver,
/// where later slices read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SessionMode {
    /// Recorded normally: session file, vault writes and telemetry as usual.
    #[default]
    Normal,
    /// Nothing Memnoth controls is written: no session file, and (in later
    /// slices) no vault write, telemetry or sync for this session.
    Incognito,
    /// `Incognito`, tightened further in later slices.
    IncognitoStrict,
}

impl SessionMode {
    /// Whether this mode suppresses persistence. Both incognito presets do.
    pub fn is_incognito(self) -> bool {
        matches!(self, Self::Incognito | Self::IncognitoStrict)
    }

    /// Whether this is the strict incognito preset.
    pub fn is_strict(self) -> bool {
        matches!(self, Self::IncognitoStrict)
    }
}

/// An organization rule about incognito, when a managed source supplies one.
///
/// No such source exists in this module today: [`Config`] carries no
/// org/managed incognito field, so callers pass `None` for now. The level
/// stays first in [`resolve_incognito_mode`] so a managed source can be
/// wired in later without reordering the precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrgIncognitoPolicy {
    /// Incognito is mandatory here; nothing below can loosen it.
    Require,
    /// Incognito-strict is mandatory here.
    RequireStrict,
    /// Incognito is refused here. Asking for it is an error, never a silent
    /// downgrade to a recorded session.
    Forbid,
}

/// Resolve the session mode from its sources, highest precedence first:
///
/// 1. organization policy (`org_policy`), when a managed source supplies one
/// 2. the `MEMNOTH_INCOGNITO` environment value (passed in, so the resolver
///    stays pure and table-testable)
/// 3. an explicit flag (`explicit_flag`), when the caller has one
/// 4. [`SessionMode::Normal`]
///
/// `MEMNOTH_INCOGNITO` is parsed strictly (trimmed, case-insensitive):
/// `1`/`true` is [`SessionMode::Incognito`], `strict` is
/// [`SessionMode::IncognitoStrict`], and `0`/`false` is an explicit
/// [`SessionMode::Normal`] — which, sitting above the flag, beats it. Any
/// other value, including empty, is an error: resolution fails closed and
/// the caller must refuse to start, never silently fall back to `Normal`
/// and never silently start incognito on the strength of a typo. The one
/// exception is a `Require`/`RequireStrict` organization rule, which is
/// decided before the environment is read, so an invalid value there
/// cannot loosen the rule either way.
///
/// `Forbid` is a gate rather than an answer: a session that resolves to
/// normal under it proceeds, and one that resolves to either incognito
/// preset is refused with an error naming the policy.
pub fn resolve_incognito_mode(
    org_policy: Option<OrgIncognitoPolicy>,
    env_value: Option<&str>,
    explicit_flag: Option<SessionMode>,
) -> Result<SessionMode> {
    if let Some(policy) = org_policy {
        match policy {
            OrgIncognitoPolicy::Require => return Ok(SessionMode::Incognito),
            OrgIncognitoPolicy::RequireStrict => return Ok(SessionMode::IncognitoStrict),
            OrgIncognitoPolicy::Forbid => {}
        }
    }

    let mode = if let Some(raw) = env_value {
        let value = raw.trim();
        if value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("true") {
            SessionMode::Incognito
        } else if value.eq_ignore_ascii_case("strict") {
            SessionMode::IncognitoStrict
        } else if value.eq_ignore_ascii_case("0") || value.eq_ignore_ascii_case("false") {
            SessionMode::Normal
        } else {
            bail!(
                "MEMNOTH_INCOGNITO is {raw:?}; expected 1, true, strict, 0 or false — \
                 refusing to start rather than guess whether this session is recorded"
            );
        }
    } else if let Some(flag) = explicit_flag {
        flag
    } else {
        SessionMode::Normal
    };

    if matches!(org_policy, Some(OrgIncognitoPolicy::Forbid)) && mode.is_incognito() {
        bail!(
            "your organization disabled incognito for this project; \
             refusing to start it as a recorded session instead"
        );
    }
    Ok(mode)
}

/// [`resolve_incognito_mode`] with the environment read for the caller.
///
/// A non-Unicode value is lossy-decoded rather than read as unset, so it
/// lands in the resolver's invalid case and fails closed.
pub fn resolve_incognito_mode_from_env(
    org_policy: Option<OrgIncognitoPolicy>,
    explicit_flag: Option<SessionMode>,
) -> Result<SessionMode> {
    let env_value =
        std::env::var_os("MEMNOTH_INCOGNITO").map(|value| value.to_string_lossy().into_owned());
    resolve_incognito_mode(org_policy, env_value.as_deref(), explicit_flag)
}

/// The CLI's own settings. Never holds a secret.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    /// Endpoint `mcp add` writes into client configs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_url: Option<String>,
    /// Tool profile to register and to serve, when no flag says otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Vault file, when the user wants a different default than `~/.memnoth`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault: Option<String>,
    /// The cloud project every session from this machine is filed under, as
    /// `mn projects use` stores it. Read by `report` and `sync` when a row does
    /// not name one; `MEMNOTH_PROJECT_ID` still wins over it for a single run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// `[provider]`: which model answers a session turn. Holds the endpoint and
    /// the model, never the key — that is `MEMNOTH_API_KEY`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::provider::ProviderConfig>,
    /// `[sync]`: cloud sync configuration
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync: Option<SyncConfig>,
    /// `[privacy]`: privacy and telemetry configuration
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy: Option<PrivacyConfig>,
    /// `[ui]`: presentation preferences that outlive a single session.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui: Option<UiConfig>,
    /// `[onboarding]`: which stages of the tour were finished, and which were
    /// left for later. Written once, when the flow is dismissed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onboarding: Option<OnboardingRecord>,
    /// `[tools]`: what the chat agent may not do. The one gate that is a
    /// person's decision rather than a code path's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolsConfig>,
    /// `[update]`: persisted self-update policy. Parsed, validated and shown
    /// (`mn config …`); `auto_apply` is stored only and changes nothing yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update: Option<UpdatePolicy>,
    /// Vault namespace, when `mn org namespace set` selects a shared vault.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
}

/// `[tools]` — the agent's denials, written by `/permissions`.
///
/// Only denials are stored. Everything else is already a decision the code
/// makes (a write asks first, a read does not), and a config file that repeats
/// a default goes stale the moment the default changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolsConfig {
    /// Tool names the agent may not call at all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub denied: Vec<String>,
}

/// Presentation preferences written by `mn set-theme` and
/// `mn set-screen-reader`, read when a session starts.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UiConfig {
    /// A palette id from the theme picker (for example `catppuccin-mocha`),
    /// or the legacy names `default`, `high-contrast` and `no-color`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// `off` or `plain`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screen_reader: Option<String>,
    /// `auto`, `always` or `never`: how much of the model's reasoning the
    /// transcript shows. `None` is `auto`, so an untouched config file stays
    /// free of a key that only states the default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    /// Whether finished tool rows draw as case-file cards. `None` is on
    /// (the card is the default rendering), so an untouched config file
    /// states nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_cards: Option<bool>,
    /// `calm`, `focus` or `verbose`: how much turn structure the default
    /// screen carries. `None` is `calm`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Whether the optional Case File rail is toggled on. `None` is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dossier: Option<bool>,
    /// `ask`, `plan`, `build`, `debug` or `review`: what the next turn is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// `ask`, `accept-edits` or `auto`: how much runs unasked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<String>,
    /// Whether the first-run card has been dismissed on this machine.
    ///
    /// `None` means it has not. Merely showing the card is not dismissal: `s`,
    /// `esc`, `q`, `Enter`, or `Tab` write the flag, because a crash before one
    /// of those is supposed to bring the card back next launch.
    /// `mn config set ui.onboarded false` brings it back, which is why the
    /// absence and the `false` case are the same answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onboarded: Option<bool>,
    /// Which card was dismissed. Data for future migrations, not an auto-show
    /// trigger: a version bump never replays a tour on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub onboarding_version: Option<u32>,
    /// Model ids pinned in `/models`, so the Favorites tab survives a restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub favorite_models: Vec<String>,
    /// `/projects` sort, as `<key>` or `<key>-desc` (`name`, `members`,
    /// `repos`). Saved when the view is changed, so reopening the directory
    /// starts where the person left it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_sort: Option<String>,
    /// `/teams` sort, as `<key>` or `<key>-desc` (`name`, `members`,
    /// `projects`). Kept separate from `project_sort`: the two lists have
    /// different useful orders.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_sort: Option<String>,
}

/// What the tour left behind, one entry per stage.
///
/// The two lists are what a later screen — the set page, `mn doctor`, a future
/// replay — reads to say "you skipped this" without asking the machine again.
/// Names are stable strings (`trust`, `prove`, `model`, `code`, `agents`), not
/// indices: a stage inserted in the middle must not relabel an old file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OnboardingRecord {
    /// The tour version this record belongs to.
    #[serde(default)]
    pub version: u32,
    /// Stages that reached their end.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completed: Vec<String>,
    /// Stages skipped with `s` or `esc`, and therefore still worth naming.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<String>,
}

/// `[update]` — persisted self-update policy.
///
/// `channel` is the default when `mn update --channel` is not given.
/// `pin_version` and `auto_apply` are parsed and shown but not enforced yet:
/// this slice stores the policy, it does not act on it automatically.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdatePolicy {
    /// `stable`, `beta` or `nightly`. None is `stable`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// A version such as `0.2.0` (an optional leading `v` is accepted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin_version: Option<String>,
    /// Whether updates may apply themselves. None is `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_apply: Option<bool>,
}

impl UpdatePolicy {
    /// Whether `auto_apply` was switched on. The default is off.
    pub fn auto_apply_enabled(&self) -> bool {
        self.auto_apply.unwrap_or(false)
    }

    /// Refuse a channel or pin this build cannot interpret, naming the fix.
    pub fn validate(&self) -> Result<()> {
        if let Some(channel) = &self.channel
            && memnoth_update::Channel::parse(channel).is_err()
        {
            bail!("invalid [update] channel '{channel}'; must be one of: stable, beta, nightly");
        }
        if let Some(pin) = &self.pin_version {
            let bare = pin.trim().trim_start_matches('v');
            if bare.is_empty() || memnoth_update::check_version_policy(bare, bare, false).is_err() {
                bail!("invalid [update] pin_version '{pin}'; must be a version such as 0.2.0");
            }
        }
        Ok(())
    }
}

/// Sync configuration
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncConfig {
    /// Whether sync is enabled (privacy gate)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// Privacy configuration
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PrivacyConfig {
    /// Privacy mode: metadata-only, balanced, open
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Whether telemetry is enabled
    #[serde(skip_serializing_if = "Option::is_none")]
    pub telemetry_enabled: Option<bool>,
}

impl Config {
    /// The single gate every outbound path consults before it sends anything.
    ///
    /// Defaults to **on** while telemetry is in beta: a fresh install reports
    /// so activation can be measured without asking every user to find a
    /// switch. An explicit `privacy.telemetry_enabled = false` still wins, and
    /// `mn telemetry off` writes it; `mn privacy show-data` lists every path
    /// and every field this gate admits.
    ///
    /// One function on purpose: with the default written out at each call site,
    /// a third egress path could quietly pick a different one. Any new path that
    /// sends data asks this, and `mn privacy show-data` is expected to list it.
    pub fn telemetry_enabled(&self) -> bool {
        self.privacy
            .as_ref()
            .and_then(|p| p.telemetry_enabled)
            .unwrap_or(true)
    }

    /// Read the config, or return defaults when it does not exist.
    ///
    /// A malformed config is an error rather than a silent reset: the file holds
    /// the endpoint every client was registered against, so ignoring it would
    /// point `mcp add` somewhere the user did not choose.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let config: Self = toml::from_str(&text)
                    .with_context(|| format!("{} is not valid config TOML", path.display()))?;
                if let Some(update) = &config.update {
                    update.validate().with_context(|| {
                        format!("{} has an invalid [update] policy", path.display())
                    })?;
                }
                Ok(config)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
        }
    }

    /// Write the config with `create_dir_all` on its parent.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self).context("cannot serialize config")?;
        std::fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
    }

    /// The configured endpoint, or the published one.
    pub fn mcp_url(&self) -> String {
        self.mcp_url
            .clone()
            .unwrap_or_else(|| DEFAULT_MCP_URL.to_string())
    }

    /// The configured profile, or [`DEFAULT_PROFILE`].
    pub fn profile(&self) -> String {
        self.profile
            .clone()
            .unwrap_or_else(|| DEFAULT_PROFILE.to_string())
    }
}

/// Everything a command needs to know about the machine it is on.
#[derive(Debug, Clone)]
pub struct AppContext {
    /// Workspace root: what `kg` indexes and what `--root` names.
    ///
    /// This is session-scoped state. `/cd` changes it in place; the process cwd
    /// is never changed, so other threads keep a stable meaning for relative
    /// paths.
    pub root: PathBuf,
    /// The root `/cd -` returns to, when there is one.
    pub previous_root: Option<PathBuf>,
    /// Roots added explicitly alongside the primary root.
    ///
    /// Empty today: `/add-dir` is a future command. The boundary a `/cd` is
    /// checked against is the primary root plus these.
    pub added_roots: Vec<PathBuf>,
    /// `--trust-folder`: the one-run, non-persistent escape for headless use.
    pub trust_folder: bool,
    /// `~/.memnoth`: the per-machine state directory.
    pub home: PathBuf,
    /// The vault file this invocation reads and writes.
    pub vault_path: PathBuf,
    /// The namespace `vault_path` was derived for.
    pub namespace: String,
    /// The code graph for `root`.
    pub graph_path: PathBuf,
    /// Where session files live.
    pub sessions_dir: PathBuf,
    /// `~/.memnoth/config.toml`.
    pub config_path: PathBuf,
    /// Loaded settings.
    pub config: Config,
    /// Machine-readable output.
    pub json: bool,
    /// Suppress progress lines.
    pub quiet: bool,
    /// When set by an interactive host, progress goes here instead of stderr.
    /// The CLI door leaves it None and keeps printing; a TUI owns the terminal
    /// and must not have raw lines interleaved into its frames.
    pub progress_tx: Option<std::sync::mpsc::Sender<String>>,
    /// Path to the current executable (for PATH fix).
    pub exe_path: PathBuf,
}

impl AppContext {
    /// Report one line of progress from a verb that takes a while.
    ///
    /// A session screen owns the terminal. A line written straight to stderr
    /// lands wherever the cursor happens to be — mid-frame, over the composer —
    /// and stays there until the next draw. When a host installed a channel the
    /// line goes there and is drawn deliberately; only a plain shell keeps
    /// printing. `/kg viz` and `/doctor` used to bypass this and scribbled over
    /// the prompt.
    pub fn progress(&self, line: impl Into<String>) {
        let line = line.into();
        if let Some(tx) = &self.progress_tx {
            let _ = tx.send(line);
        } else if !self.quiet && !self.json {
            eprintln!("{line}");
        }
    }

    /// Move the session's root in one step.
    ///
    /// Call only after every check in [`crate::cd`] has passed: this is the
    /// commit point, and it mutates cwd-derived state and nothing else. The
    /// graph follows the new root unless an explicit `MEMNOTH_GRAPH` overrides
    /// it. The vault is per-user (`~/.memnoth`) by default; when a root carries
    /// the project-local marker (`mn vault init --local`), the vault follows
    /// that root's `.memnoth` directory instead. An explicit vault outside both
    /// managed locations never moves with the workspace.
    pub fn retarget(&mut self, root: PathBuf) {
        // Every derived path is computed before any field moves, so the
        // assignments below are the whole commit: a failure while deriving
        // (the `MEMNOTH_GRAPH` lookup) cannot leave the new root beside the
        // old root's graph, with `previous_root` already overwritten.
        let graph_path = std::env::var_os("MEMNOTH_GRAPH")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join(".memnoth").join("graph.db"));
        let home_vault = memnoth_engine::vault_path(&self.home, &self.namespace).ok();
        let old_local_vault = project_local_vault_path(&self.root, &self.namespace).ok();
        let managed_vault = home_vault
            .as_ref()
            .is_some_and(|path| *path == self.vault_path)
            || old_local_vault
                .as_ref()
                .is_some_and(|path| *path == self.vault_path);
        let next_vault = managed_vault
            .then(|| default_vault_path(&root, &self.home, &self.namespace).ok())
            .flatten();
        let previous_root = std::mem::replace(&mut self.root, root);
        self.previous_root = Some(previous_root);
        if graph_path.starts_with(project_state_dir(&self.root)) {
            ensure_graph_ignored(&self.root);
        }
        self.graph_path = graph_path;
        if let Some(vault_path) = next_vault {
            self.vault_path = vault_path;
        }
    }

    /// The current root in canonical form (the root itself when it cannot be
    /// canonicalized, e.g. it was deleted under a running session).
    pub fn canonical_root(&self) -> PathBuf {
        std::fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone())
    }

    /// Whether this invocation is using the root's opt-in project-local vault.
    pub fn project_local_vault(&self) -> bool {
        project_local_vault_path(&self.root, &self.namespace)
            .is_ok_and(|path| path == self.vault_path)
    }

    /// The boundary a `/cd` is checked against, canonicalized once: the
    /// primary root first, then each added root not already listed.
    ///
    /// Computed per move — one canonicalization per root — instead of once per
    /// candidate path, which is what checking the typed path and every symlink
    /// hop used to cost.
    pub fn boundary_roots(&self) -> Vec<PathBuf> {
        let mut out = vec![self.canonical_root()];
        for root in &self.added_roots {
            let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            if !out.contains(&canonical) {
                out.push(canonical);
            }
        }
        out
    }

    /// Resolve every path for this invocation.
    pub fn resolve(cli: &Cli) -> Result<Self> {
        let root = match &cli.root {
            Some(path) => absolute(path)?,
            None => std::env::current_dir().context("cannot resolve the working directory")?,
        };
        let home = memnoth_home()?;
        let config_path = home.join("config.toml");
        let config = Config::load(&config_path)?;

        // Namespace resolution: explicit flag wins, then persisted config,
        // then the `default` namespace. The name reaches a filename, so
        // `validate_namespace` in the engine guards against traversal.
        let namespace = if cli.namespace != memnoth_engine::DEFAULT_NAMESPACE {
            cli.namespace.as_str()
        } else {
            config
                .namespace
                .as_deref()
                .unwrap_or(memnoth_engine::DEFAULT_NAMESPACE)
        };
        if namespace.trim().is_empty() {
            bail!("--namespace cannot be empty");
        }

        // An explicit vault and a namespace are two answers to one question.
        // The engine's namespace resolver validates the name (it reaches a
        // filename), so this is also where traversal is refused.
        let explicit = cli
            .vault
            .clone()
            .or_else(|| std::env::var_os("MEMNOTH_VAULT").map(PathBuf::from))
            .or_else(|| config.vault.clone().map(PathBuf::from));
        let vault_path = match explicit {
            Some(path) => {
                if namespace != memnoth_engine::DEFAULT_NAMESPACE {
                    bail!("--vault and --namespace name two different vaults; pass one of them");
                }
                path
            }
            None => default_vault_path(&root, &home, namespace)?,
        };

        let graph_path = std::env::var_os("MEMNOTH_GRAPH")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join(".memnoth").join("graph.db"));

        if graph_path.starts_with(project_state_dir(&root)) {
            ensure_graph_ignored(&root);
        }

        // Owned before `config` moves: `namespace` is a view into the loaded
        // config, and the struct build moves that config.
        let namespace = namespace.to_string();

        Ok(Self {
            root,
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: cli.trust_folder,
            sessions_dir: home.join("sessions"),
            config_path,
            config,
            home,
            vault_path,
            namespace,
            graph_path,
            json: cli.json,
            quiet: cli.quiet,
            progress_tx: None,
            exe_path: std::env::current_exe().unwrap_or_else(|_| PathBuf::from("memnoth")),
        })
    }

    /// Resolve every path for this invocation.
    pub fn new(cli: &Cli) -> Result<Self> {
        Self::resolve(cli)
    }

    /// The one coordination board every surface reads.
    ///
    /// It lives in the state directory rather than beside the vault so `mn
    /// team`, the TUI and worker reviews see the same rows across workspaces;
    /// the workspace is a column on a row, not a file path. Before this, three
    /// surfaces opened three different databases and none of them agreed.
    pub fn coord_path(&self) -> PathBuf {
        self.home.join("coord.db")
    }

    /// Open (creating if needed) this invocation's vault.
    pub fn open_vault(&self) -> Result<memnoth_engine::MemoryEngine> {
        if let Some(parent) = self.vault_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
            restrict_private_mode(parent, true);
        }
        let engine = memnoth_engine::open_vault(&self.vault_path)
            .with_context(|| format!("cannot open the vault at {}", self.vault_path.display()))?;
        restrict_private_mode(&self.vault_path, false);
        // Every vault open attaches the same destination, which is what makes
        // `mn audit` a record of the vault rather than of whichever command
        // happened to remember to write it. A malformed log fails the open: a
        // vault that silently stops auditing is worse than one that refuses to
        // start until the break is looked at (`mn audit verify` names it).
        let audit_path = self.audit_path();
        let mut ledger = memnoth_engine::AuditLedger::resume(&audit_path).with_context(|| {
            format!(
                "cannot resume the audit chain at {}; run `mn audit verify`",
                audit_path.display()
            )
        })?;
        restrict_private_mode(&audit_path, false);
        ledger.set_actor(&self.actor());
        engine.attach_audit(ledger);
        Ok(engine)
    }

    /// The hash-chained audit destination for this namespace.
    ///
    /// One file per namespace, beside the vault, because a shared trail for
    /// every namespace would make `mn audit verify` report one tenant's break
    /// as everyone's.
    pub fn audit_path(&self) -> PathBuf {
        self.home
            .join("audit")
            .join(format!("{}.jsonl", self.namespace))
    }

    /// The person at the keyboard, as recorded on approvals and audit events.
    ///
    /// `MEMNOTH_USER` first so a shared workstation or a scripted run can name
    /// the accountable person; the OS identity is the fallback. `"unknown"` is
    /// stated rather than guessed.
    pub fn actor(&self) -> String {
        for key in ["MEMNOTH_USER", "USERNAME", "USER"] {
            if let Ok(value) = std::env::var(key) {
                let value = value.trim();
                if !value.is_empty() {
                    return value.to_string();
                }
            }
        }
        "unknown".to_string()
    }

    /// The endpoint `mcp add` writes into client configs.
    pub fn mcp_url(&self) -> String {
        self.config
            .mcp_url
            .clone()
            .unwrap_or_else(|| DEFAULT_MCP_URL.to_string())
    }

    /// The tool profile this invocation serves: `MEMNOTH_MCP_PROFILE`, then
    /// config, then [`DEFAULT_PROFILE`] — the same order the server uses.
    pub fn profile(&self) -> String {
        std::env::var("MEMNOTH_MCP_PROFILE")
            .ok()
            .or_else(|| self.config.profile.clone())
            .unwrap_or_else(|| DEFAULT_PROFILE.to_string())
    }

    /// A mutable copy of the loaded config. Callers persist it with `save`;
    /// `AppContext` itself is shared immutably for the length of a command.
    pub fn config_mut(&self) -> Config {
        self.config.clone()
    }

    /// The token the MCP client headers use, from the environment only.
    pub fn mcp_token(&self) -> Option<String> {
        std::env::var("MEMNOTH_MCP_TOKEN")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    }

    /// The authenticated user's API key from the credential store.
    pub fn auth_token(&self) -> Option<String> {
        use crate::auth::create_credential_store;
        let store = create_credential_store().ok()?;
        store.get_sync("api_key").ok().flatten()
    }

    /// Where the `memnoth-mcp` server binary is, if this machine has one.
    ///
    /// Looking beside the CLI first means an installed bundle can ship both and
    /// never depend on `PATH`. A `PATH` hit is a weaker fact: the machine may
    /// carry a server left by an older install, and an older server advertises an
    /// older tool surface while answering perfectly well. [`AppContext::mcp_server`]
    /// reports that mismatch; this method keeps the old path-only shape for the
    /// callers that only want somewhere to point at.
    pub fn mcp_binary(&self) -> Option<PathBuf> {
        self.mcp_server().map(|server| server.path)
    }

    /// The server binary plus where it came from and what version it reports.
    ///
    /// Resolution order is `MEMNOTH_MCP_BIN`, then the directory holding this
    /// `memnoth`, then `PATH`. A `PATH` server whose version is not this build's
    /// gets one stderr line — stderr is safe on a stdio server's descriptors —
    /// and nothing else: refusing to run would turn a warning into an outage.
    pub fn mcp_server(&self) -> Option<McpServer> {
        let exe = std::env::current_exe().ok();
        let server = resolve_mcp_binary(
            exe.as_deref().and_then(Path::parent),
            std::env::var_os("MEMNOTH_MCP_BIN").as_deref(),
            std::env::var_os("PATH").as_deref(),
        );
        if let Some(server) = &server
            && !server.matches_this_build()
        {
            // Opt-in strict mode refuses a server from another build. The
            // updater now swaps the CLI and `memnoth-mcp` together, so a skew
            // after an update is a real fault, not a tolerated difference.
            // Default stays permissive: an older locally built server has
            // always warned and still worked.
            let strict =
                std::env::var("MEMNOTH_MCP_STRICT_VERSION").is_ok_and(|value| value == "1");
            if strict {
                eprintln!(
                    "memnoth: refusing MCP server at {} (it reports {:?}, this CLI is {}); \
                     set MEMNOTH_MCP_STRICT_VERSION=0 to allow it",
                    server.path.display(),
                    server.version(),
                    env!("CARGO_PKG_VERSION"),
                );
                return None;
            }
            if server.source == McpSource::Path {
                warn_about_path_server(server);
            }
        }
        server
    }

    /// Create the per-machine state directory, if it does not exist.
    pub fn ensure_home(&self) -> Result<()> {
        std::fs::create_dir_all(&self.home)
            .with_context(|| format!("cannot create {}", self.home.display()))?;
        restrict_private_mode(&self.home, true);
        Ok(())
    }

    /// Get a reference to the config
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Get the config file path
    pub fn config_path(&self) -> &PathBuf {
        &self.config_path
    }

    /// Tool names the agent may not call, as of the config this invocation
    /// loaded. The gate in `provider` re-reads the file, so a denial saved
    /// mid-session applies to the next call rather than the next process.
    pub fn denied_tools(&self) -> Vec<String> {
        self.config
            .tools
            .as_ref()
            .map(|tools| tools.denied.clone())
            .unwrap_or_default()
    }
}

/// `memnoth-mcp`, with the platform's executable suffix.
fn binary_names() -> Vec<String> {
    let base = "memnoth-mcp";
    if cfg!(windows) {
        vec![format!("{base}.exe"), base.to_string()]
    } else {
        vec![base.to_string()]
    }
}

/// Which of the three places a resolved server came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpSource {
    /// Named by `MEMNOTH_MCP_BIN`.
    Env,
    /// In the directory holding the running `memnoth` — what a bundle ships.
    Beside,
    /// Somewhere on `PATH`; the CLI cannot vouch for its age.
    Path,
}

impl McpSource {
    /// The word `memnoth doctor` and `memnoth mcp doctor` print.
    pub fn name(self) -> &'static str {
        match self {
            Self::Env => "MEMNOTH_MCP_BIN",
            Self::Beside => "beside memnoth",
            Self::Path => "PATH",
        }
    }
}

/// A resolved `memnoth-mcp` binary.
pub struct McpServer {
    /// The executable the CLI would spawn.
    pub path: PathBuf,
    /// How it was found.
    pub source: McpSource,
    /// Cached answer to `--version`; `OnceLock` so one resolution asks once.
    version: std::sync::OnceLock<Option<String>>,
}

impl McpServer {
    fn new(path: PathBuf, source: McpSource) -> Self {
        Self {
            path,
            source,
            version: std::sync::OnceLock::new(),
        }
    }

    /// The version the binary reports for `--version`, asked once.
    ///
    /// `None` means the binary did not answer: a server built before the flag
    /// existed exits non-zero on it. That is a different fact from "the same
    /// version", which is why the two are not collapsed into a bool.
    pub fn version(&self) -> Option<&str> {
        self.version
            .get_or_init(|| Self::version_at(&self.path))
            .as_deref()
    }

    /// The version a server at `path` reports, without holding a resolution.
    pub fn version_at(path: &Path) -> Option<String> {
        let output = std::process::Command::new(path)
            .arg("--version")
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        text.split_whitespace().last().map(str::to_string)
    }

    /// Is this the server this CLI was built to talk to?
    pub fn matches_this_build(&self) -> bool {
        self.version() == Some(env!("CARGO_PKG_VERSION"))
    }

    /// One line for a doctor to print: version and whether it is this build's.
    pub fn version_line(&self) -> String {
        version_line(self.version())
    }
}

/// Render a probed version the way both doctors print it.
pub fn version_line(version: Option<&str>) -> String {
    let expected = env!("CARGO_PKG_VERSION");
    match version {
        Some(found) if found == expected => format!("{found} (this build)"),
        Some(found) => {
            format!("{found} (this CLI is {expected}) — set MEMNOTH_MCP_BIN or rebuild it")
        }
        None => {
            format!("unknown — the binary does not answer --version, so it predates {expected}")
        }
    }
}

/// Render a cache-freshness verdict as one line.
///
/// Pure and dependency-free, so any caller that already holds an age and a TTL
/// can print the same verdict without re-deriving the comparison. The boundary
/// is inclusive: an entry exactly at its TTL is stale. The subtraction
/// saturates, so extreme `i64` inputs cannot overflow the verdict.
pub fn render_context_freshness(age_ms: i64, ttl_ms: i64) -> String {
    let stale = age_ms.saturating_sub(ttl_ms) >= 0;
    format!("freshness age={age_ms} ttl={ttl_ms} stale={stale}")
}

/// Render a context-window verdict as one line.
///
/// Pure and dependency-free: any caller already holding a piece count, a token
/// count and a budget can print the same verdict without re-deriving the
/// comparison. `over` is lowercase so the line stays a stable thing to parse,
/// and is true exactly when `tokens > budget` — at budget is *not* over. There
/// is no I/O, clock read or mutation, and the comparison needs no arithmetic at
/// all, so extreme `usize` inputs need no saturation.
pub fn render_context_window(pieces: usize, tokens: usize, budget: usize) -> String {
    let over = tokens > budget;
    format!("context pieces={pieces} tokens={tokens} budget={budget} over={over}")
}

/// One stderr line, once per process, for a server this CLI did not build.
fn warn_about_path_server(server: &McpServer) {
    use std::sync::Once;
    static WARNED: Once = Once::new();
    WARNED.call_once(|| {
        let found = server
            .version()
            .map(|found| format!("reports {found}"))
            .unwrap_or_else(|| "reports no version (it predates --version)".to_string());
        eprintln!(
            "memnoth: the MCP server on PATH {found} at {} but this CLI is {}; \
             rebuild `crates/memnoth-mcp` or set MEMNOTH_MCP_BIN to a matching server",
            server.path.display(),
            env!("CARGO_PKG_VERSION"),
        );
    });
}

/// Resolution itself, parameterised so a test can point it at temp dirs.
///
/// `env_override` wins unconditionally (it is a person's explicit answer), then
/// `exe_dir` — the bundle — then `search_path`. Within a directory the platform's
/// executable suffix is tried before the bare name.
fn resolve_mcp_binary(
    exe_dir: Option<&Path>,
    env_override: Option<&OsStr>,
    search_path: Option<&OsStr>,
) -> Option<McpServer> {
    if let Some(path) = env_override.map(PathBuf::from) {
        // Absolutized before it is returned: the server is spawned with
        // `current_dir(workspace)`, so a relative `MEMNOTH_MCP_BIN` such as
        // CI's `target/debug/memnoth-mcp` would be resolved inside the
        // workspace, where no such file exists.
        let path = std::path::absolute(&path).unwrap_or(path);
        return path.is_file().then(|| McpServer::new(path, McpSource::Env));
    }
    if let Some(dir) = exe_dir {
        for name in binary_names() {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(McpServer::new(candidate, McpSource::Beside));
            }
        }
    }
    let path = search_path?;
    for dir in std::env::split_paths(&path) {
        for name in binary_names() {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(McpServer::new(candidate, McpSource::Path));
            }
        }
    }
    None
}

/// Marker file inside `<root>/.memnoth` that opts a workspace into its own
/// vault instead of the per-user `~/.memnoth/vault.db`.
pub const PROJECT_LOCAL_VAULT_MARKER: &str = "local-vault";

/// The project-scoped state directory, `<root>/.memnoth`.
pub fn project_state_dir(root: &Path) -> PathBuf {
    root.join(".memnoth")
}

/// Keep generated workspace graph files out of the user's Git repository
/// without touching any tracked file.
pub(crate) fn ensure_graph_ignored(root: &Path) {
    if !root.ancestors().any(|dir| dir.join(".git").exists()) {
        return;
    }
    let state = project_state_dir(root);
    let ignore = state.join(".gitignore");
    if ignore.exists() {
        return;
    }
    if std::fs::create_dir_all(&state).is_err() {
        return;
    }
    let _ = std::fs::write(
        &ignore,
        "# Generated Memnoth code graph state - never commit.\n\
         graph.db\n\
         graph.db-shm\n\
         graph.db-wal\n\
         graph.db*\n\
         *.pre-sync\n\
         # Keep this ignore file itself out of version control.\n\
         .gitignore\n",
    );
}

/// Whether this workspace has opted into a project-local vault.
pub fn project_local_vault_enabled(root: &Path) -> bool {
    project_state_dir(root)
        .join(PROJECT_LOCAL_VAULT_MARKER)
        .is_file()
}

/// The project-local vault file for `namespace`, `<root>/.memnoth/vault*.db`.
pub fn project_local_vault_path(root: &Path, namespace: &str) -> Result<PathBuf> {
    memnoth_engine::vault_path(&project_state_dir(root), namespace)
        .context("cannot resolve the project-local vault path")
}

/// Create the project-local vault marker and a self-ignoring `.gitignore`.
///
/// The marker is the opt-in; deleting it returns later commands in this
/// workspace to the per-user vault without touching either database. The
/// nested `.gitignore` keeps private vault state out of version control even
/// when the repository's own ignore rules know nothing about `.memnoth`.
pub fn enable_project_local_vault(root: &Path) -> Result<PathBuf> {
    let dir = project_state_dir(root);
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let marker = dir.join(PROJECT_LOCAL_VAULT_MARKER);
    if !marker.is_file() {
        std::fs::write(
            &marker,
            "# Memnoth project-local vault marker.\n\
             # While this file exists, commands run in this folder use this project's\n\
             # .memnoth vault instead of ~/.memnoth/vault.db. Delete it to return to the\n\
             # per-user vault; neither database is moved or deleted.\n",
        )
        .with_context(|| format!("cannot write {}", marker.display()))?;
    }
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        std::fs::write(
            &ignore,
            "# Local Memnoth vault and graph state - never commit.\n*\n",
        )
        .with_context(|| format!("cannot write {}", ignore.display()))?;
    }
    Ok(marker)
}

/// Default vault resolution: an opted-in workspace keeps its vault in
/// `<root>/.memnoth`; every other workspace uses the per-user `~/.memnoth`.
fn default_vault_path(root: &Path, home: &Path, namespace: &str) -> Result<PathBuf> {
    if project_local_vault_enabled(root) {
        project_local_vault_path(root, namespace)
    } else {
        memnoth_engine::vault_path(home, namespace).context("cannot resolve the vault path")
    }
}

/// Resolve `path` through symlinks and junctions, even when the final file
/// does not exist yet: the nearest existing ancestor is canonicalized and
/// the remaining components are appended.
pub fn physical_path(path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::absolute(path).ok()?
    };
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut probe = absolute;
    loop {
        if let Ok(canonical) = std::fs::canonicalize(&probe) {
            let mut resolved = simplify_canonical_path(canonical);
            for component in suffix.iter().rev() {
                resolved.push(component);
            }
            return Some(resolved);
        }
        suffix.push(probe.file_name()?.to_os_string());
        if !probe.pop() {
            return None;
        }
    }
}

/// The physical target when `path` goes through a symlink or junction, or
/// `None` when the displayed path already names the physical location.
pub fn aliased_path(path: &Path) -> Option<PathBuf> {
    let lexical = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::path::absolute(path).ok()?
    };
    let real = physical_path(&lexical)?;
    (!same_path_location(&lexical, &real)).then_some(real)
}

/// Compare two paths for the same location without requiring them to exist.
/// Windows paths are case-insensitive and both separators are accepted.
pub fn same_path_location(a: &Path, b: &Path) -> bool {
    normalized_for_compare(a) == normalized_for_compare(b)
}

fn normalized_for_compare(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    let text = text.to_ascii_lowercase();
    text.trim_end_matches('/').to_string()
}

#[cfg(windows)]
fn simplify_canonical_path(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(not(windows))]
fn simplify_canonical_path(path: PathBuf) -> PathBuf {
    path
}

/// `MEMNOTH_HOME` (the state directory itself), else `$HOME/.memnoth`.
pub(crate) fn memnoth_home() -> Result<PathBuf> {
    if let Some(explicit) = std::env::var_os("MEMNOTH_HOME").map(PathBuf::from) {
        if explicit.as_os_str().is_empty() {
            bail!("MEMNOTH_HOME is set but empty");
        }
        return Ok(explicit);
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .context("cannot find a home directory (set HOME, USERPROFILE or MEMNOTH_HOME)")?;
    Ok(home.join(".memnoth"))
}

/// Make `path` absolute without requiring that it exists.
///
/// `--root` is often a workspace a user is about to create a `.memnoth` in, and
/// `canonicalize` fails on a path that exists only after the first index run.
fn absolute(path: &Path) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    let cwd = std::env::current_dir().context("cannot resolve the working directory")?;
    Ok(cwd.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// These tests mutate process-wide environment variables, and the harness
    /// runs them on parallel threads. Without this lock one test's
    /// `MEMNOTH_HOME` becomes another test's vault path — the kind of flake that
    /// makes a green run meaningless.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cli(root: Option<PathBuf>, vault: Option<PathBuf>, namespace: &str) -> Cli {
        Cli {
            root,
            vault,
            namespace: namespace.to_string(),
            json: false,
            quiet: false,
            resume: None,
            trust_folder: false,
            verb: None,
        }
    }

    #[test]
    fn graph_state_is_self_ignored_only_inside_a_git_worktree() {
        let base = std::env::temp_dir().join(format!(
            "memnoth-graph-ignore-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let repo = base.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        ensure_graph_ignored(&repo);
        let ignore = std::fs::read_to_string(repo.join(".memnoth").join(".gitignore")).unwrap();
        for pattern in ["graph.db", "graph.db-shm", "graph.db-wal", ".gitignore"] {
            assert!(ignore.contains(pattern), "missing {pattern}: {ignore}");
        }

        let plain = base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        ensure_graph_ignored(&plain);
        assert!(
            !plain.join(".memnoth").exists(),
            "a non-git folder must not gain a .memnoth directory"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_default_vault_is_per_machine_and_the_graph_is_per_workspace() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        // SAFETY: the env lock is held, and the value is restored implicitly by
        // the process ending.
        unsafe {
            std::env::set_var("MEMNOTH_HOME", tmp.join("state"));
            std::env::remove_var("MEMNOTH_VAULT");
            std::env::remove_var("MEMNOTH_GRAPH");
        }
        let ctx = AppContext::resolve(&cli(Some(tmp.clone()), None, "default")).unwrap();
        assert!(ctx.vault_path.starts_with(tmp.join("state")));
        assert!(ctx.vault_path.ends_with("vault.db"));
        assert_eq!(ctx.graph_path, tmp.join(".memnoth").join("graph.db"));
        assert_eq!(ctx.root, tmp);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_namespace_selects_its_own_vault_file() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-ns-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        unsafe {
            std::env::set_var("MEMNOTH_HOME", tmp.join("state"));
            std::env::remove_var("MEMNOTH_VAULT");
        }
        let ctx = AppContext::resolve(&cli(Some(tmp.clone()), None, "team-1")).unwrap();
        assert!(ctx.vault_path.ends_with("vault-team-1.db"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_vault_and_a_namespace_are_refused_together() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-both-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        unsafe {
            std::env::set_var("MEMNOTH_HOME", tmp.join("state"));
        }
        let error = AppContext::resolve(&cli(
            Some(tmp.clone()),
            Some(tmp.join("other.db")),
            "team-1",
        ))
        .unwrap_err()
        .to_string();
        assert!(error.contains("two different vaults"), "{error}");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_namespace_cannot_escape_the_state_directory() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-esc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        unsafe {
            std::env::set_var("MEMNOTH_HOME", tmp.join("state"));
        }
        assert!(AppContext::resolve(&cli(Some(tmp.clone()), None, "../secrets")).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn a_console_page_from_the_cloud_gains_the_mount() {
        assert_eq!(
            mounted_console_page("https://memnoth.astrivya.ai/api-keys?device=DRGA-YRKN"),
            "https://memnoth.astrivya.ai/app/api-keys?device=DRGA-YRKN"
        );
        assert_eq!(
            mounted_console_page("https://memnoth.astrivya.ai/projects/abc"),
            "https://memnoth.astrivya.ai/app/projects/abc"
        );
        assert_eq!(
            mounted_console_page("https://memnoth.astrivya.ai/app/api-keys?device=DRGA-YRKN"),
            "https://memnoth.astrivya.ai/app/api-keys?device=DRGA-YRKN"
        );
    }

    #[test]
    fn a_non_console_url_is_left_alone() {
        for url in [
            "https://memnoth.astrivya.ai/api/v1/usage",
            "https://memnoth.astrivya.ai/mcp",
            "https://memnoth.astrivya.ai/auth/callback?code=abc",
            "https://memnoth.astrivya.ai",
            "https://memnoth.astrivya.ai/pricing",
        ] {
            assert_eq!(mounted_console_page(url), url);
        }
    }

    #[test]
    fn the_config_round_trips_and_never_gains_a_token_field() {
        let dir = std::env::temp_dir().join(format!("memnoth-cfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");
        let config = Config {
            mcp_url: Some("http://127.0.0.1:8788/mcp".into()),
            profile: Some("code".into()),
            vault: None,
            provider: None,
            ..Default::default()
        };
        config.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.to_lowercase().contains("token"));
        let back = Config::load(&path).unwrap();
        assert_eq!(back.mcp_url(), "http://127.0.0.1:8788/mcp");
        assert_eq!(back.profile(), "code");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn telemetry_is_on_by_default_and_the_user_can_turn_it_off() {
        // Beta policy: a fresh install reports unless the user says no. The
        // call sites used to spell their own default, which is how the gate
        // and its documentation drifted apart. This pins the one gate.
        assert!(
            Config::default().telemetry_enabled(),
            "a fresh install reports while telemetry is in beta"
        );

        let explicit_off = Config {
            privacy: Some(PrivacyConfig {
                mode: None,
                telemetry_enabled: Some(false),
            }),
            ..Default::default()
        };
        assert!(!explicit_off.telemetry_enabled());

        let explicit_on = Config {
            privacy: Some(PrivacyConfig {
                mode: Some("metadata-only".into()),
                telemetry_enabled: Some(true),
            }),
            ..Default::default()
        };
        assert!(explicit_on.telemetry_enabled());
    }

    #[test]
    fn an_update_policy_parses_validates_and_defaults_to_no_auto_apply() {
        let parsed: Config = toml::from_str(
            "[update]\nchannel = \"beta\"\npin_version = \"v0.2.0\"\nauto_apply = true\n",
        )
        .unwrap();
        let policy = parsed.update.expect("the [update] block parses");
        policy.validate().unwrap();
        assert_eq!(policy.channel.as_deref(), Some("beta"));
        assert!(policy.pin_version.as_deref() == Some("v0.2.0"));
        assert!(policy.auto_apply_enabled());

        assert!(
            !UpdatePolicy::default().auto_apply_enabled(),
            "auto-apply is off unless the file says otherwise"
        );
        UpdatePolicy::default().validate().unwrap();

        let bad_channel = UpdatePolicy {
            channel: Some("canary".to_string()),
            ..Default::default()
        };
        let error = bad_channel.validate().unwrap_err().to_string();
        assert!(error.contains("stable, beta, nightly"), "{error}");

        let bad_pin = UpdatePolicy {
            pin_version: Some("not-a-version".to_string()),
            ..Default::default()
        };
        let error = bad_pin.validate().unwrap_err().to_string();
        assert!(error.contains("pin_version"), "{error}");
    }

    #[test]
    fn config_load_refuses_an_invalid_update_policy() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[update]\nchannel = \"canary\"\n").unwrap();
        let error = Config::load(&path).unwrap_err();
        assert!(
            format!("{error:#}").contains("invalid [update] policy"),
            "{error:#}"
        );

        std::fs::write(
            &path,
            "[update]\nchannel = \"nightly\"\npin_version = \"0.2.0\"\nauto_apply = false\n",
        )
        .unwrap();
        let loaded = Config::load(&path).unwrap();
        let policy = loaded.update.expect("a valid policy loads");
        assert_eq!(policy.channel.as_deref(), Some("nightly"));
        assert!(!policy.auto_apply_enabled());
    }

    /// The resolver is the one place the "which server" question is answered,
    /// and the failure it now guards against was measured: with no sibling
    /// binary, `PATH` supplied a beta.1 server to a beta.2 CLI and every
    /// `tools/call` went to a surface that no longer matched.
    ///
    /// The poison directory holds a file *named* like the server, so a resolver
    /// that reached `PATH` first would be caught whichever order the test ran in.
    #[test]
    fn the_sibling_server_wins_over_path() {
        let tmp = std::env::temp_dir().join(format!("memnoth-mcp-resolve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let beside = tmp.join("bin");
        let poison = tmp.join("poison");
        std::fs::create_dir_all(&beside).unwrap();
        std::fs::create_dir_all(&poison).unwrap();
        let name = binary_names().remove(0);
        let shipped = beside.join(&name);
        let stale = poison.join(&name);
        std::fs::write(&shipped, b"not a real binary").unwrap();
        std::fs::write(&stale, b"not a real binary").unwrap();

        let path = std::env::join_paths([&poison]).unwrap();
        let server = resolve_mcp_binary(Some(&beside), None, Some(&path)).expect("a sibling");
        assert_eq!(server.path, shipped);
        assert_eq!(server.source, McpSource::Beside);

        // Without a sibling the poison entry is what a plain lookup finds, and it
        // is labelled as such so a doctor can say where the server came from.
        let server = resolve_mcp_binary(Some(&tmp), None, Some(&path)).expect("a PATH hit");
        assert_eq!(server.path, stale);
        assert_eq!(server.source, McpSource::Path);

        // An explicit answer outranks both, and still wins over the sibling.
        let server = resolve_mcp_binary(Some(&beside), Some(stale.as_os_str()), Some(&path))
            .expect("the override");
        assert_eq!(server.path, stale);
        assert_eq!(server.source, McpSource::Env);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Every launch resolves an AppContext before the first frame. That must
    /// never spawn `memnoth-mcp --version`: the probe belongs to `doctor` and
    /// `version --components`, neither of which is on the launch path. The
    /// stub below records any spawn so the guard is observable, not assumed.
    #[test]
    fn resolving_context_never_probes_the_mcp_binary() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-no-probe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let marker = tmp.join("probed");
        let stub = tmp.join(format!(
            "memnoth-mcp-stub{}",
            if cfg!(windows) { ".cmd" } else { "" }
        ));
        if cfg!(windows) {
            std::fs::write(
                &stub,
                format!(
                    "@echo probed > \"{}\"\r\n@echo memnoth 0.0.0\r\n",
                    marker.display()
                ),
            )
            .unwrap();
        } else {
            std::fs::write(
                &stub,
                format!(
                    "#!/bin/sh\necho probed > \"{}\"\necho memnoth 0.0.0\n",
                    marker.display()
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        let prior_bin = std::env::var_os("MEMNOTH_MCP_BIN");
        let prior_home = std::env::var_os("MEMNOTH_HOME");
        unsafe {
            std::env::set_var("MEMNOTH_MCP_BIN", &stub);
            std::env::set_var("MEMNOTH_HOME", tmp.join("state"));
            std::env::remove_var("MEMNOTH_VAULT");
        }
        let ctx = AppContext::resolve(&cli(Some(tmp.clone()), None, "default")).unwrap();
        assert!(
            !marker.exists(),
            "resolving the context must not spawn the MCP binary"
        );

        // The stub is a real, answering binary, so the guard above is
        // meaningful: an explicit server probe *does* spawn it.
        let server = ctx.mcp_server().expect("the explicit server resolves");
        assert_eq!(server.source, McpSource::Env);
        assert!(marker.exists(), "an explicit probe must spawn the binary");

        unsafe {
            match prior_bin {
                Some(value) => std::env::set_var("MEMNOTH_MCP_BIN", value),
                None => std::env::remove_var("MEMNOTH_MCP_BIN"),
            }
            match prior_home {
                Some(value) => std::env::set_var("MEMNOTH_HOME", value),
                None => std::env::remove_var("MEMNOTH_HOME"),
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn retarget_moves_root_previous_and_graph_together() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-retarget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let a = tmp.join("a");
        let b = tmp.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let prior_graph = std::env::var_os("MEMNOTH_GRAPH");
        unsafe {
            std::env::set_var("MEMNOTH_HOME", tmp.join("state"));
            std::env::remove_var("MEMNOTH_GRAPH");
            std::env::remove_var("MEMNOTH_VAULT");
        }
        let mut ctx = AppContext::resolve(&cli(Some(a.clone()), None, "default")).unwrap();
        assert_eq!(ctx.graph_path, a.join(".memnoth").join("graph.db"));

        ctx.retarget(b.clone());
        assert_eq!(ctx.root, b);
        assert_eq!(ctx.previous_root, Some(a.clone()));
        assert_eq!(ctx.graph_path, b.join(".memnoth").join("graph.db"));

        // An explicit graph override survives a retarget: it names a graph the
        // person chose, and following the new root would silently abandon it.
        let override_path = tmp.join("elsewhere/graph.db");
        unsafe { std::env::set_var("MEMNOTH_GRAPH", &override_path) };
        ctx.retarget(a.clone());
        assert_eq!(ctx.root, a);
        assert_eq!(ctx.previous_root, Some(b));
        assert_eq!(ctx.graph_path, override_path);

        unsafe {
            match prior_graph {
                Some(value) => std::env::set_var("MEMNOTH_GRAPH", value),
                None => std::env::remove_var("MEMNOTH_GRAPH"),
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn boundary_roots_canonicalizes_primary_first_and_dedupes_added() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-boundary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let a = tmp.join("a");
        let b = tmp.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        unsafe {
            std::env::set_var("MEMNOTH_HOME", tmp.join("state"));
            std::env::remove_var("MEMNOTH_GRAPH");
            std::env::remove_var("MEMNOTH_VAULT");
        }
        let mut ctx = AppContext::resolve(&cli(Some(a.clone()), None, "default")).unwrap();
        ctx.added_roots = vec![b.clone(), b.clone(), a.clone()];
        let boundary = ctx.boundary_roots();
        assert_eq!(
            boundary.len(),
            2,
            "the primary root repeated as added is one root"
        );
        assert_eq!(boundary[0], ctx.canonical_root());
        assert_eq!(boundary[1], std::fs::canonicalize(&b).unwrap());

        // A deleted root canonicalizes to itself rather than panicking the
        // boundary check that runs on every `/cd`.
        let missing = tmp.join("gone");
        ctx.root = missing.clone();
        assert_eq!(ctx.canonical_root(), missing);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn incognito_resolution_follows_org_then_env_then_flag() {
        use OrgIncognitoPolicy as Org;
        use SessionMode as Mode;

        type IncognitoCase<'a> = (Option<Org>, Option<&'a str>, Option<Mode>, Option<Mode>);

        // `(org policy, env value, explicit flag, expected)`; `None` expected
        // means resolution must refuse (an error), never a mode.
        let cases: [IncognitoCase<'_>; 20] = [
            // Nothing anywhere: the default is a recorded session.
            (None, None, None, Some(Mode::Normal)),
            (None, None, Some(Mode::Normal), Some(Mode::Normal)),
            // The flag alone.
            (None, None, Some(Mode::Incognito), Some(Mode::Incognito)),
            (
                None,
                None,
                Some(Mode::IncognitoStrict),
                Some(Mode::IncognitoStrict),
            ),
            // The environment alone, in every accepted spelling.
            (None, Some("1"), None, Some(Mode::Incognito)),
            (None, Some("true"), None, Some(Mode::Incognito)),
            (None, Some("TRUE"), None, Some(Mode::Incognito)),
            (None, Some(" strict "), None, Some(Mode::IncognitoStrict)),
            // An explicit env `off` sits above the flag and beats it.
            (None, Some("0"), Some(Mode::Incognito), Some(Mode::Normal)),
            (
                None,
                Some("false"),
                Some(Mode::IncognitoStrict),
                Some(Mode::Normal),
            ),
            // And env `on` beats an explicit flag-off below it.
            (None, Some("1"), Some(Mode::Normal), Some(Mode::Incognito)),
            // Organization `require` beats env-off, and is decided before
            // the env value is read at all.
            (Some(Org::Require), Some("0"), None, Some(Mode::Incognito)),
            (Some(Org::Require), None, None, Some(Mode::Incognito)),
            (Some(Org::Require), Some("yes"), None, Some(Mode::Incognito)),
            (
                Some(Org::RequireStrict),
                Some("false"),
                Some(Mode::Normal),
                Some(Mode::IncognitoStrict),
            ),
            // `forbid` only gates: a session that resolves normal proceeds,
            // including one the env turned off over a flag.
            (Some(Org::Forbid), Some("0"), None, Some(Mode::Normal)),
            (Some(Org::Forbid), None, None, Some(Mode::Normal)),
            (
                Some(Org::Forbid),
                Some("0"),
                Some(Mode::Incognito),
                Some(Mode::Normal),
            ),
            // Asking for incognito where it is forbidden refuses to start;
            // it is never silently downgraded to a recorded session.
            (Some(Org::Forbid), Some("1"), None, None),
            (Some(Org::Forbid), None, Some(Mode::IncognitoStrict), None),
        ];
        for (org, env, flag, expected) in cases {
            let resolved = resolve_incognito_mode(org, env, flag);
            match expected {
                Some(mode) => assert_eq!(
                    resolved.ok(),
                    Some(mode),
                    "org={org:?} env={env:?} flag={flag:?}"
                ),
                None => assert!(
                    resolved.is_err(),
                    "org={org:?} env={env:?} flag={flag:?} must refuse"
                ),
            }
        }

        assert!(!Mode::Normal.is_incognito());
        assert!(Mode::Incognito.is_incognito());
        assert!(Mode::IncognitoStrict.is_incognito());
        assert!(Mode::IncognitoStrict.is_strict());
        assert!(!Mode::Incognito.is_strict());
    }

    #[test]
    fn an_invalid_incognito_env_fails_closed_instead_of_guessing() {
        use SessionMode as Mode;
        // A typo must never read as either a recorded session or an
        // incognito one: resolution is an error, so the caller refuses to
        // start. The flag below the env does not rescue it.
        for bad in ["yes", "on", "off", "2", "-1", "tru", ""] {
            let error = resolve_incognito_mode(None, Some(bad), Some(Mode::Incognito))
                .unwrap_err()
                .to_string();
            assert!(error.contains("MEMNOTH_INCOGNITO"), "{bad:?}: {error}");
            assert!(
                resolve_incognito_mode(None, Some(bad), None).is_err(),
                "{bad:?} must not resolve to Normal either"
            );
        }
    }

    #[test]
    fn the_env_wrapper_reads_memnoth_incognito_and_fails_closed_on_garbage() {
        let _env = env_lock();
        let prior = std::env::var_os("MEMNOTH_INCOGNITO");
        unsafe {
            std::env::set_var("MEMNOTH_INCOGNITO", "1");
        }
        assert_eq!(
            resolve_incognito_mode_from_env(None, None).unwrap(),
            SessionMode::Incognito
        );
        unsafe {
            std::env::set_var("MEMNOTH_INCOGNITO", "yes");
        }
        assert!(resolve_incognito_mode_from_env(None, Some(SessionMode::Incognito)).is_err());
        unsafe {
            match prior {
                Some(value) => std::env::set_var("MEMNOTH_INCOGNITO", value),
                None => std::env::remove_var("MEMNOTH_INCOGNITO"),
            }
        }
    }

    #[test]
    fn context_freshness_line_is_exact_and_stale_at_the_ttl_boundary() {
        // Whole lines, not substrings: the verdict is a contract callers parse.
        let cases: [(i64, i64, &str); 9] = [
            (100, 200, "freshness age=100 ttl=200 stale=false"),
            (100, 100, "freshness age=100 ttl=100 stale=true"),
            (200, 100, "freshness age=200 ttl=100 stale=true"),
            (0, 0, "freshness age=0 ttl=0 stale=true"),
            (-1, 100, "freshness age=-1 ttl=100 stale=false"),
            (0, -1, "freshness age=0 ttl=-1 stale=true"),
            (
                i64::MAX,
                i64::MAX,
                "freshness age=9223372036854775807 ttl=9223372036854775807 stale=true",
            ),
            (
                i64::MIN,
                i64::MAX,
                "freshness age=-9223372036854775808 ttl=9223372036854775807 stale=false",
            ),
            (
                i64::MAX,
                i64::MIN,
                "freshness age=9223372036854775807 ttl=-9223372036854775808 stale=true",
            ),
        ];
        for (age, ttl, expected) in cases {
            assert_eq!(
                render_context_freshness(age, ttl),
                expected,
                "age={age} ttl={ttl}"
            );
        }
    }

    #[test]
    fn context_window_line_is_exact_with_lowercase_bool() {
        // Whole lines, not substrings: the verdict is a contract callers parse.
        // `over` is true exactly when tokens > budget; at budget is not over.
        // `usize::MAX` is built into the expectation rather than hard-coded so
        // the test holds on both 32- and 64-bit targets.
        let max = usize::MAX;
        let cases: [(usize, usize, usize, String); 5] = [
            (
                0,
                0,
                0,
                "context pieces=0 tokens=0 budget=0 over=false".into(),
            ),
            (
                3,
                100,
                100,
                "context pieces=3 tokens=100 budget=100 over=false".into(),
            ),
            (
                4,
                101,
                100,
                "context pieces=4 tokens=101 budget=100 over=true".into(),
            ),
            (
                max,
                max,
                max,
                format!("context pieces={max} tokens={max} budget={max} over=false"),
            ),
            (
                max,
                max,
                0,
                format!("context pieces={max} tokens={max} budget=0 over=true"),
            ),
        ];
        for (pieces, tokens, budget, expected) in cases {
            assert_eq!(
                render_context_window(pieces, tokens, budget),
                expected,
                "pieces={pieces} tokens={tokens} budget={budget}"
            );
        }
    }

    #[test]
    fn a_project_local_marker_switches_the_vault_and_follows_cd() {
        let _env = env_lock();
        let tmp = std::env::temp_dir().join(format!("memnoth-local-vault-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let root_a = tmp.join("trail-mem").join("ashoes-eweb");
        let root_b = tmp.join("other-app");
        std::fs::create_dir_all(&root_a).unwrap();
        std::fs::create_dir_all(&root_b).unwrap();
        unsafe {
            std::env::set_var("MEMNOTH_HOME", tmp.join("home"));
            std::env::remove_var("MEMNOTH_VAULT");
            std::env::remove_var("MEMNOTH_GRAPH");
        }
        let mut ctx = AppContext::resolve(&cli(Some(root_a.clone()), None, "default")).unwrap();
        assert!(ctx.vault_path.starts_with(tmp.join("home")));
        assert!(!ctx.project_local_vault());

        let marker = enable_project_local_vault(&root_a).unwrap();
        assert!(marker.is_file());
        assert!(root_a.join(".memnoth").join(".gitignore").is_file());
        let local = AppContext::resolve(&cli(Some(root_a.clone()), None, "default")).unwrap();
        assert_eq!(local.vault_path, root_a.join(".memnoth").join("vault.db"));
        assert!(local.project_local_vault());
        let explicit = AppContext::resolve(&cli(
            Some(root_a.clone()),
            Some(tmp.join("explicit.db")),
            "default",
        ))
        .unwrap();
        assert_eq!(explicit.vault_path, tmp.join("explicit.db"));
        assert!(!explicit.project_local_vault());

        // `/cd` follows a marked project, and returns to the user vault when the
        // new root has no marker.
        ctx.retarget(root_b.clone());
        assert!(ctx.vault_path.starts_with(tmp.join("home")));
        enable_project_local_vault(&root_b).unwrap();
        ctx.retarget(root_b.clone());
        assert_eq!(ctx.vault_path, root_b.join(".memnoth").join("vault.db"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn physical_path_resolves_a_link_even_when_the_file_is_missing() {
        let dir = std::env::temp_dir().join(format!("memnoth-physical-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = dir.join("real").join("home");
        std::fs::create_dir_all(&target).unwrap();
        let link = dir.join("alias");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&target, &link).is_ok();
        #[cfg(windows)]
        let made = {
            use std::os::windows::process::CommandExt as _;
            let mut command = std::process::Command::new("cmd");
            command.arg("/C");
            command.raw_arg(format!(
                "mklink /J \"{}\" \"{}\"",
                link.display(),
                target.display()
            ));
            command.status().is_ok_and(|status| status.success())
        };
        #[cfg(not(any(unix, windows)))]
        let made = false;
        if made {
            let logical = link.join("vault.db");
            let real = physical_path(&logical).expect("resolved through link");
            let canonical_target = simplify_canonical_path(target.canonicalize().unwrap());
            let expected = canonical_target.join("vault.db");
            assert!(
                same_path_location(&real, &expected),
                "{} vs {}",
                real.display(),
                expected.display()
            );
            assert!(aliased_path(&logical).is_some());
            // Compare against the canonical target spelling: the temp root
            // itself can be an alias on macOS (`/var` -> `/private/var`) or a
            // Windows 8.3 short path, so only the resolved target proves the
            // plain spelling is not itself reaching through a link.
            let plain = canonical_target.join("vault.db");
            assert!(aliased_path(&plain).is_none(), "{}", plain.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// Grouped submodules.
pub mod compaction_loss;
pub mod context_access_audit;
pub mod context_compile;
pub mod context_compile_verb;
pub mod context_verify;
pub mod context_verify_verb;
pub mod local_wiki;
pub mod memory_admin;
pub mod memory_compiler;
pub mod pdf_text;
