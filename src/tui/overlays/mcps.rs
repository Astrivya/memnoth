//! `/mcps` — the MCP catalog, Memnoth's host registrations, and the hosts
//! detected on this machine.
//!
//! Three rules hold the screen to what it can actually do:
//!
//! * **Catalog entries register a server; they do not run installers.**
//!   `Enter` writes the entry the vendor documents into every detected host:
//!   an HTTP endpoint or a stdio command. It never executes a vendor setup
//!   binary, so an entry cannot change anything outside the host configs.
//!   The Connect-host tab is per-host instead: `Enter` connects or repairs
//!   only the selected host (profile `code`), `x` removes only Memnoth's
//!   entry there, and `v` proves the written command with a handshake.
//! * **Wired rows are read from the host's config.** The state comes from
//!   `mcp::list`, not from a toggle this process cannot honour. `Space` writes
//!   only the host's documented enable field; a host-owned server cannot be
//!   started or stopped from here.
//! * **No metadata is invented.** Every entry carries the source it was
//!   verified against; the detail says the entry has not been scanned. An
//!   installation target that is not known is not offered.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap};

use memnoth_mcp_client::ServerConfig;

use crate::context::AppContext;
use crate::mcp::HostLaunch;
use crate::mcp::clients::{
    ClientKind, DiscoveredServer, Registration, Transport as ClientTransport,
};
use crate::tui::app::{App, ScreenReaderMode};
use crate::tui::overlays::live::{self, LiveState};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transport {
    Stdio,
    Http,
}

impl Transport {
    fn label(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    None,
    OAuth,
    ApiKey,
    /// Either OAuth or an API key is accepted.
    Both,
}

impl Access {
    /// Spelled out for the detail block: the table no longer carries an
    /// abbreviation, so this is the only place the fact appears.
    fn detail_label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::OAuth => "OAuth",
            Self::ApiKey => "API key",
            Self::Both => "OAuth or API key",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Install {
    /// A hosted streamable-HTTP endpoint. The host handles OAuth or a key.
    Http(&'static str),
    /// A local process the host launches.
    Stdio {
        command: &'static str,
        args: &'static [&'static str],
    },
}

impl Install {
    /// The registration the host receives. This is the exact entry, not the
    /// vendor's interactive installer: no command is run on the person's
    /// machine, and no environment variable is guessed.
    fn entry(self) -> crate::mcp::clients::Entry {
        match self {
            Self::Http(url) => crate::mcp::clients::Entry::http(url, None),
            Self::Stdio { command, args } => crate::mcp::clients::Entry::stdio(
                command,
                args.iter().map(|arg| (*arg).to_string()).collect(),
                BTreeMap::new(),
            ),
        }
    }

    fn label(self) -> String {
        match self {
            Self::Http(url) => format!("http {url}"),
            Self::Stdio { command, args } => {
                let mut line = command.to_string();
                for arg in args {
                    line.push(' ');
                    line.push_str(arg);
                }
                format!("stdio {line}")
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct CatalogEntry {
    name: &'static str,
    category: &'static str,
    summary: &'static str,
    transport: Transport,
    auth: Access,
    /// The vendor page the metadata below was read from.
    docs: &'static str,
    /// A copy-only setup command or endpoint, when one is verified.
    setup: Option<&'static str>,
    /// The entry `Enter` writes into each detected host.
    install: Install,
    /// The caveat that would otherwise be a false promise.
    note: &'static str,
}

// Metadata verified 2026-11-26 against the vendor documentation named in each
// entry. Endpoints and installer names change; re-check the source before
// editing a row, and do not add a setup command without one.
const CATALOG_VERIFIED: &str = "2026-11-26";
const CATALOG: &[CatalogEntry] = &[
    CatalogEntry {
        name: "Context7",
        category: "docs",
        summary: "Current, version-pinned library docs and examples.",
        transport: Transport::Http,
        auth: Access::Both,
        docs: "https://context7.com/docs/installation",
        setup: Some("npx ctx7@latest setup"),
        install: Install::Http("https://mcp.context7.com/mcp"),
        note: "Detects installed agents, then signs in with OAuth. Hosted endpoint: https://mcp.context7.com/mcp.",
    },
    CatalogEntry {
        name: "GitHub",
        category: "code",
        summary: "Repositories, issues, pull requests and Actions.",
        transport: Transport::Http,
        auth: Access::Both,
        docs: "https://github.com/github/github-mcp-server",
        setup: Some("https://api.githubcopilot.com/mcp/"),
        install: Install::Http("https://api.githubcopilot.com/mcp/"),
        note: "Hosted endpoint; auth is PAT or OAuth depending on the host. Add /readonly to a toolset URL to restrict it.",
    },
    CatalogEntry {
        name: "Playwright",
        category: "browser",
        summary: "Browser control through accessibility snapshots.",
        transport: Transport::Stdio,
        auth: Access::None,
        docs: "https://playwright.dev/docs/getting-started-mcp",
        setup: Some("npx -y @playwright/mcp@latest"),
        install: Install::Stdio {
            command: "npx",
            args: &["-y", "@playwright/mcp@latest"],
        },
        note: "Local stdio; the browser is downloaded on first use. The client starts the process.",
    },
    CatalogEntry {
        name: "Chrome DevTools",
        category: "browser",
        summary: "Inspect, debug and profile a live Chrome session.",
        transport: Transport::Stdio,
        auth: Access::None,
        docs: "https://github.com/ChromeDevTools/chrome-devtools-mcp",
        setup: Some("npx -y chrome-devtools-mcp@latest"),
        install: Install::Stdio {
            command: "npx",
            args: &["-y", "chrome-devtools-mcp@latest"],
        },
        note: "Local stdio; needs Node LTS and Chrome stable. The browser starts when a tool needs it.",
    },
    CatalogEntry {
        name: "Serena",
        category: "code",
        summary: "Symbol-level semantic code retrieval and edits.",
        transport: Transport::Stdio,
        auth: Access::None,
        docs: "https://oraios.github.io/serena/02-usage/020_running.html",
        setup: Some("uvx --from git+https://github.com/oraios/serena serena start-mcp-server"),
        install: Install::Stdio {
            command: "uvx",
            args: &[
                "--from",
                "git+https://github.com/oraios/serena",
                "serena",
                "start-mcp-server",
            ],
        },
        note: "Local stdio; requires uv. The client starts the process and activates the project.",
    },
    CatalogEntry {
        name: "Linear",
        category: "work",
        summary: "Issues, projects and cycles.",
        transport: Transport::Http,
        auth: Access::OAuth,
        docs: "https://linear.app/docs/mcp",
        setup: Some("https://mcp.linear.app/mcp"),
        install: Install::Http("https://mcp.linear.app/mcp"),
        note: "OAuth 2.1; /mcp/readonly restricts the grant to reads. Legacy /sse is deprecated.",
    },
    CatalogEntry {
        name: "Notion",
        category: "work",
        summary: "Pages, databases and workspace search.",
        transport: Transport::Http,
        auth: Access::OAuth,
        docs: "https://developers.notion.com/docs/mcp",
        setup: Some("https://mcp.notion.com/mcp"),
        install: Install::Http("https://mcp.notion.com/mcp"),
        note: "Hosted OAuth endpoint; the legacy SSE endpoint retires 2027-02-23.",
    },
    CatalogEntry {
        name: "Figma",
        category: "design",
        summary: "Design files, variables and components.",
        transport: Transport::Http,
        auth: Access::OAuth,
        docs: "https://developers.figma.com/docs/figma-mcp-server/",
        setup: Some("https://mcp.figma.com/mcp"),
        install: Install::Http("https://mcp.figma.com/mcp"),
        note: "Hosted OAuth; the desktop server runs at 127.0.0.1:3845/mcp and needs a Dev or Full seat.",
    },
    CatalogEntry {
        name: "Sentry",
        category: "observability",
        summary: "Errors, traces and root-cause triage.",
        transport: Transport::Http,
        auth: Access::OAuth,
        docs: "https://docs.sentry.io/ai/agent-setup/get-started/",
        setup: Some("https://mcp.sentry.dev/mcp/{organization}/{project}"),
        install: Install::Http("https://mcp.sentry.dev/mcp"),
        note: "OAuth; scope the endpoint to one org and project so discovery tools stay out.",
    },
    CatalogEntry {
        name: "Grafana",
        category: "observability",
        summary: "Dashboards, metrics, logs and alerts.",
        transport: Transport::Stdio,
        auth: Access::ApiKey,
        docs: "https://grafana.com/docs/grafana/latest/ai-tools/mcp/",
        setup: Some("uvx mcp-grafana"),
        install: Install::Stdio {
            command: "uvx",
            args: &["mcp-grafana"],
        },
        note: "Local stdio; needs GRAFANA_URL and GRAFANA_SERVICE_ACCOUNT_TOKEN in the client env.",
    },
    CatalogEntry {
        name: "Supabase",
        category: "data",
        summary: "Postgres, auth, storage and migrations.",
        transport: Transport::Http,
        auth: Access::OAuth,
        docs: "https://supabase.com/docs/guides/getting-started/mcp",
        setup: Some("https://mcp.supabase.com/mcp"),
        install: Install::Http("https://mcp.supabase.com/mcp"),
        note: "OAuth/DCR; scope with ?project_ref= and ?read_only=true. CI can use a scoped PAT instead.",
    },
    CatalogEntry {
        name: "Exa",
        category: "search",
        summary: "Neural web search and crawling tuned for agents.",
        transport: Transport::Http,
        auth: Access::Both,
        docs: "https://exa.ai/docs/get-started/exa-mcp",
        setup: Some("https://mcp.exa.ai/mcp"),
        install: Install::Http("https://mcp.exa.ai/mcp"),
        note: "Keyless at a free rate limit; OAuth or x-api-key for higher limits and Exa Agent.",
    },
    CatalogEntry {
        name: "Firecrawl",
        category: "search",
        summary: "Search, scrape and parse pages for an agent.",
        transport: Transport::Http,
        auth: Access::Both,
        docs: "https://docs.firecrawl.dev/mcp-server",
        setup: Some("https://mcp.firecrawl.dev/v2/mcp"),
        install: Install::Http("https://mcp.firecrawl.dev/v2/mcp"),
        note: "Keyless endpoint has daily limits; /v2/mcp-oauth is the OAuth variant.",
    },
    CatalogEntry {
        name: "Vercel",
        category: "deploy",
        summary: "Projects, deployments and logs.",
        transport: Transport::Http,
        auth: Access::OAuth,
        docs: "https://vercel.com/docs/agent-resources/vercel-mcp",
        setup: Some("npx -y add-mcp https://mcp.vercel.com -g"),
        install: Install::Http("https://mcp.vercel.com"),
        note: "The installer detects supported clients. Connecting grants the agent your Vercel account access.",
    },
    CatalogEntry {
        name: "Neon",
        category: "data",
        summary: "Postgres projects, queries and branches.",
        transport: Transport::Http,
        auth: Access::Both,
        docs: "https://neon.com/docs/ai/neon-mcp-server",
        setup: Some("npx neon@latest mcp"),
        install: Install::Http("https://mcp.neon.tech/mcp"),
        note: "Prompts for config location and auth. The vendor recommends dev/test use, not production.",
    },
    CatalogEntry {
        name: "Stripe",
        category: "payments",
        summary: "Customers, payments and Stripe documentation.",
        transport: Transport::Http,
        auth: Access::OAuth,
        docs: "https://docs.stripe.com/mcp",
        setup: Some("stripe agent setup"),
        install: Install::Http("https://mcp.stripe.com"),
        note: "Needs the Stripe CLI. OAuth sessions are revocable and full-access keys are being retired for MCP.",
    },
];

/// Why this catalog entry must not be written yet, or `None` to proceed.
///
/// Env-dependent entries refuse honestly instead of writing a config that
/// cannot start: Grafana needs its URL and service-account token in the
/// host environment, and Sentry's endpoint must be scoped to an org and
/// project this screen does not know.
fn catalog_blocker(entry: &CatalogEntry) -> Option<String> {
    match entry.name {
        "Grafana" => {
            let missing: Vec<&str> = ["GRAFANA_URL", "GRAFANA_SERVICE_ACCOUNT_TOKEN"]
                .into_iter()
                .filter(|name| {
                    std::env::var(name).map_or(true, |value| value.trim().is_empty())
                })
                .collect();
            if missing.is_empty() {
                None
            } else {
                Some(format!(
                    "Grafana needs {} in the host environment before it can be registered; set {} and retry — Memnoth will not write an entry that cannot start",
                    missing.join(" and "),
                    missing.join(", ")
                ))
            }
        }
        "Sentry" => Some(
            "Sentry's endpoint must be scoped to your org and project (https://mcp.sentry.dev/mcp/{organization}/{project}); Memnoth will not register the unscoped URL — copy the setup URL and fill in your org and project"
                .to_string(),
        ),
        _ => None,
    }
}

/// Search words for one catalog entry.
///
/// Per-entry, not one shared alias list: a word every row matches is not a
/// filter. The list stays small and task-shaped on purpose.
fn catalog_keywords(name: &str) -> &'static [&'static str] {
    match name {
        "Context7" => &["docs", "documentation", "library", "version"],
        "GitHub" => &["repo", "repository", "issues", "pull", "actions"],
        "Playwright" => &["browser", "testing", "automation", "accessibility"],
        "Chrome DevTools" => &["browser", "debug", "profile", "devtools"],
        "Serena" => &["code", "symbol", "semantic", "edit"],
        "Linear" => &["issues", "project", "cycle", "work"],
        "Notion" => &["pages", "database", "workspace", "docs"],
        "Figma" => &["design", "component", "variable"],
        "Sentry" => &["errors", "traces", "monitoring", "triage"],
        "Grafana" => &["dashboards", "metrics", "logs", "alerts"],
        "Supabase" => &["postgres", "database", "auth", "storage"],
        "Exa" => &["search", "web", "crawl"],
        "Firecrawl" => &["search", "scrape", "crawl", "web"],
        "Vercel" => &["deploy", "hosting", "logs", "projects"],
        "Neon" => &["postgres", "database", "branch", "serverless"],
        "Stripe" => &["payments", "billing", "customers", "checkout"],
        _ => &[],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    /// Connecting Memnoth to coding agents is the primary job, so `/mcps`
    /// opens here. Live traffic is one key away.
    #[default]
    Hosts,
    Servers,
    Live,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Hosts, Tab::Servers, Tab::Live];

    fn next(self, delta: isize) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        Self::ALL[(i + delta).rem_euclid(Self::ALL.len() as isize) as usize]
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hosts => "Hosts",
            Self::Servers => "Servers",
            Self::Live => "Live",
        }
    }
}

/// The source filter on the Servers tab. One server browser instead of three
/// overlapping tabs: host configs, Memnoth's own agent list, and suggestions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ServerFilter {
    #[default]
    All,
    InHosts,
    Agent,
    Suggested,
}

impl ServerFilter {
    const ALL: [ServerFilter; 4] = [
        ServerFilter::All,
        ServerFilter::InHosts,
        ServerFilter::Agent,
        ServerFilter::Suggested,
    ];

    fn next(self, delta: isize) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        Self::ALL[(i + delta).rem_euclid(Self::ALL.len() as isize) as usize]
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::InHosts => "In hosts",
            Self::Agent => "Memnoth agent",
            Self::Suggested => "Suggested",
        }
    }
}

/// The selected row, split into the pieces the screen renders. Both the
/// styled block and the plain `detail()` text are built from this, so a test
/// and a reader see the same facts.
struct DetailView {
    title: String,
    subtitle: String,
    summary: String,
    fields: Vec<(&'static str, String)>,
    note: String,
}

/// One supported host, as read from its config.
#[derive(Debug, Clone)]
struct HostRow {
    client: String,
    registered: bool,
    ok: bool,
    detail: String,
    path: String,
    /// `stdio` or `http`, taken from the typed [`Registration`] `mcp list`
    /// returns. `None` means nothing is registered — never inferred from the
    /// sentence in `detail`.
    #[allow(dead_code)]
    transport: Option<&'static str>,
    /// `project` when the config sits under the workspace root, `user` when it
    /// is a user-level config, and `None` when no config path was found at all.
    /// This is the precedence question users hit first, and it is only stated
    /// when a path was actually read.
    #[allow(dead_code)]
    scope: Option<&'static str>,
    /// `Some(true)` when the host config has the server switched on,
    /// `Some(false)` when it is registered but disabled there, and `None` when
    /// the host has no config-level switch at all.
    enabled: Option<bool>,
}

/// The result of a key press that changed something, kept in pieces so the
/// panel can draw a headline and one line per target. One wrapped sentence of
/// absolute paths in the warning colour read like a failure and buried the
/// row it described.
#[derive(Debug, Clone)]
struct Outcome {
    title: String,
    /// A completed change; `false` when nothing was written.
    ok: bool,
    lines: Vec<(OutcomeMark, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutcomeMark {
    Wrote,
    Skipped,
    Failed,
}

impl Outcome {
    fn done(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ok: true,
            lines: Vec::new(),
        }
    }

    fn warn(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ok: false,
            lines: Vec::new(),
        }
    }

    fn wrote(mut self, text: impl Into<String>) -> Self {
        self.lines.push((OutcomeMark::Wrote, text.into()));
        self
    }

    fn skipped(mut self, text: impl Into<String>) -> Self {
        self.lines.push((OutcomeMark::Skipped, text.into()));
        self
    }

    fn failed(mut self, text: impl Into<String>) -> Self {
        self.lines.push((OutcomeMark::Failed, text.into()));
        self
    }
}

/// The outcome of the last `v` receipt-chain check, kept as data so the
/// rendering is a pure formatting of it. The chain itself is checked by
/// `doctor::receipt_chain_status` — the same verifier `mn doctor` uses — so
/// this overlay cannot drift from the severities doctor reports. The only
/// case that has no file to hand it is "no vault path to check".
#[derive(Debug, Clone, PartialEq, Eq)]
enum ReceiptChainStatus {
    /// The stored chain verified; `count` receipts were in it.
    Verified { count: usize },
    /// The verifier's detail for the first bad link, naming its `origin_seq`.
    Broken { detail: String },
    /// No chain file at the resolved path.
    NoLog,
    /// No vault context (or no vault parent), so there is no path to check.
    NoContext,
}

/// One drawn line of the list: a group rule, or a selectable row by index into
/// `rows()`. The index is what selection and clicks act on, so a rule never
/// becomes a row the person can land on.
#[derive(Debug, Clone)]
enum ListEntry {
    Group { label: String, count: usize },
    Row(usize),
}

/// The hosted endpoint's token, as this screen knows it. `Ready` from the
/// environment carries no expiry (the mint that issued it is not this
/// process's to read); `Ready` from a mint here carries the expiry it
/// answered with. A minted token is session state only: the cloud client
/// keeps no MCP token store, and the bearer lives about an hour.
#[derive(Debug, Clone, PartialEq, Default)]
enum TokenState {
    #[default]
    Missing,
    Minting,
    Ready {
        expires_hhmm: String,
        token: String,
        endpoint: String,
    },
    Failed(String),
}

impl TokenState {
    #[cfg(test)]
    fn is_present(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    /// A state the `g` key (and its click twin) can act on.
    fn wants_token(&self) -> bool {
        matches!(self, Self::Missing | Self::Failed(_))
    }

    /// Fold the environment token read (`mcp::list` reports only whether
    /// `MEMNOTH_MCP_TOKEN` is set) into the state. A mint in flight, a mint
    /// already held, and a failure all survive a reload: re-reading host
    /// configs must not unmint a token or resurrect one that went away.
    /// Pure and field-free so `reload` can call it while its `ctx` borrow
    /// of `self.ctx` is still live.
    fn synced(self, present: bool, env_token: Option<String>, endpoint: &str) -> Self {
        if present {
            if matches!(self, Self::Missing) {
                return Self::Ready {
                    expires_hhmm: String::new(),
                    token: env_token.unwrap_or_default(),
                    endpoint: endpoint.to_string(),
                };
            }
        } else if matches!(&self, Self::Ready { expires_hhmm, .. } if expires_hhmm.is_empty()) {
            // An environment ready has no expiry; a minted one always
            // carries the `HH:MM` (or its `--:--` fallback), so this arm
            // only ever drops the environment copy.
            return Self::Missing;
        }
        self
    }
}

/// One host's connection state at the scope that was read: entry present and
/// its binary resolves (`connected`), entry present but the binary is gone
/// (`broken`), no entry (`absent`), or a config that could not be read
/// (`unreadable`). Pure so the row wording is pinned without a filesystem.
fn connect_state_of(
    status: &crate::mcp::clients::ClientStatus,
    registration: Option<&Registration>,
) -> &'static str {
    if !status.ok || status.detail.starts_with("unreadable") {
        "unreadable"
    } else if status.detail.starts_with("disabled") {
        "disabled"
    } else if !status.registered {
        "absent"
    } else if registration
        .is_some_and(|reg| reg.transport == ClientTransport::Stdio && !reg.command_exists)
    {
        "broken"
    } else {
        "connected"
    }
}

/// The one-line verdict of a verify handshake, as the row and the detail
/// pane show it. The count and timing come from the handshake that ran —
/// never from catalog math — and a server version that is not this CLI's
/// version is named as skew instead of being spelled over.
fn verify_status_text(verify: &crate::mcp::HostVerify, cli_version: &str) -> String {
    if !verify.ok {
        let line = verify
            .detail
            .lines()
            .next()
            .unwrap_or("verify failed")
            .trim();
        return format!("✗ {line}");
    }
    let server = verify.server_version.as_deref();
    match server {
        Some(version) if version != cli_version => format!(
            "✓ {} tools · {}ms · version skew: server {} vs cli {}",
            verify.tool_count, verify.elapsed_ms, version, cli_version
        ),
        Some(version) => format!(
            "✓ {} tools · {}ms · server {}",
            verify.tool_count, verify.elapsed_ms, version
        ),
        None => format!(
            "✓ {} tools · {}ms · server —",
            verify.tool_count, verify.elapsed_ms
        ),
    }
}

#[derive(Debug, Default)]
pub struct McpsOverlay {
    visible: bool,
    tab: Tab,
    selected: usize,
    query: String,
    searching: bool,
    server_filter: ServerFilter,
    /// Servers-tab install target picker: the catalog name and the hosts the
    /// person has checked so far. `None` means normal browsing.
    install_name: Option<String>,
    install_targets: Vec<ClientKind>,
    /// Rows in the list draw on one line except Hosts, which uses two.
    row_height: u16,
    ctx: Option<AppContext>,
    /// One row per supported host, read from `mcp::list`.
    hosts: Vec<HostRow>,
    /// Every server each host config names, Memnoth's included. The Catalog
    /// lists these before it suggests anything new.
    servers: Vec<DiscoveredServer>,
    /// The servers the agent itself connects to, read from
    /// `~/.memnoth/mcp_servers.json`. These are the rows the Enabled column and
    /// the click toggle act on for the Agent tab.
    agent_servers: Vec<ServerConfig>,
    /// Hosts detected on this machine. `None` means detection was unavailable
    /// (no home directory), not "none installed".
    detected: Option<Vec<String>>,
    /// A one-off sentence (a read error, a clipboard failure). Rendered as
    /// wrapped warning text.
    note: Option<String>,
    /// What the last toggle or install changed, drawn as a headline and one
    /// bullet per target instead of a paragraph of absolute paths.
    outcome: Option<Outcome>,
    /// The last `v` receipt-chain check. Rendered as one line in the detail
    /// block; cleared with the note so it never describes a stale row.
    receipt_status: Option<ReceiptChainStatus>,
    show_help: bool,
    /// Endpoint Memnoth registers, and the hosted token state last read or
    /// minted on this screen.
    endpoint: String,
    token_state: TokenState,
    /// Typed wiring per client, straight from `mcp::list`.
    registrations: BTreeMap<String, Registration>,
    /// Last live probe of each registered stdio entry, keyed by host name.
    /// Config presence alone never earns a `verified` label.
    probes: BTreeMap<String, HostLaunch>,
    /// A probe runs off the UI thread because it launches real processes.
    probe_rx: Option<Receiver<Vec<HostLaunch>>>,
    /// Per-host scope preference for the Connect-host tab: `true` = project
    /// scope. Only hosts with a project config file consult it; the default
    /// (absent) is project, matching what `mn mcp add` writes today.
    host_project_scope: BTreeMap<String, bool>,
    /// Connection state per host at its preferred scope, recomputed on every
    /// reload: `connected`, `broken`, `absent` or `unreadable`.
    connect_states: BTreeMap<String, &'static str>,
    /// The last single-host verify handshake per host, keyed by host name.
    verifies: BTreeMap<String, crate::mcp::HostVerify>,
    /// A verify in flight, on a worker thread (it launches a process).
    verify_rx: Option<Receiver<crate::mcp::HostVerify>>,
    /// A workspace index in flight (`i`), on a worker thread.
    index_rx: Option<Receiver<Result<(usize, usize), String>>>,
    /// The workspace graph state line, read on reload (`i` refreshes it).
    graph_line: Option<String>,
    /// The help page's own scroll offset.
    help_scroll: u16,
    help_max_scroll: u16,
    /// Last frame's geometry, so a click can be mapped back to a row.
    tabs_area: Rect,
    rows_area: Rect,
    list_offset: u16,
    /// Screen columns of the clickable Enabled cell in the last frame.
    toggle_zone: Option<(u16, u16)>,
    /// Screen columns each tab occupies, in draw order.
    tab_zones: Vec<(u16, u16, Tab)>,
    /// The Live tab's journal reader and follow state: retained events,
    /// client filter, selection, and value visibility. Survives tab
    /// switches within one open of this screen, so returning to Live does
    /// not re-read the journal.
    live: LiveState,
    /// `(y, x_start, x_end, filter)` for each client chip in the last Live
    /// frame, so a click can set the filter.
    chip_zones: Vec<(u16, u16, u16, Option<String>)>,
    /// `(y, x_start, x_end)` of the `[get token]` span in the last frame, so
    /// a click on it mints exactly as `g` does.
    token_zone: Option<(u16, u16, u16)>,
    /// Human target for MCP context/check uploads: signed-in account, org and
    /// project (or org-wide / signed out).
    know_target: String,
    /// Last upload summary, shown in the Hosts inspector.
    know_last: Option<String>,
    /// An MCP check or context upload running off the UI thread.
    know_rx: Option<Receiver<Result<(String, String), String>>>,
}

impl McpsOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    /// The screen preset to the Live traffic tab, for `/live`. `/mcps` opens
    /// on Hosts so connecting a coding agent is the first thing in view.
    pub fn with_live() -> Self {
        Self {
            tab: Tab::Live,
            ..Self::default()
        }
    }

    fn rows_for(&self, tab: Tab) -> Vec<String> {
        let q = self.query.trim().to_ascii_lowercase();
        let hit = |fields: &[&str]| {
            q.is_empty() || fields.iter().any(|f| f.to_ascii_lowercase().contains(&q))
        };
        match tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    // The target picker replaces the server list while open.
                    return ClientKind::ALL
                        .iter()
                        .filter(|kind| self.host_detected(kind.name()) != Some(false))
                        .map(|kind| kind.name().to_string())
                        .collect();
                }
                let local_names: Vec<String> =
                    self.locals().keys().map(|s| s.to_string()).collect();
                let agent_names: Vec<String> = self
                    .agent_servers
                    .iter()
                    .map(|server| server.name.clone())
                    .collect();
                let local_hit = |name: &str| {
                    self.local_hosts(name).is_some_and(|rows| {
                        hit(&[name])
                            || rows.iter().any(|row| {
                                row.host.to_ascii_lowercase().contains(&q)
                                    || (row.enabled == Some(false) && "off disabled".contains(&q))
                            })
                    })
                };
                let agent_hit = |name: &str| {
                    self.agent_server(name).is_some_and(|server| {
                        hit(&[
                            server.name.as_str(),
                            if server.url.is_some() {
                                "http"
                            } else {
                                "stdio"
                            },
                            server.command.as_deref().unwrap_or(""),
                            server.url.as_deref().unwrap_or(""),
                            if server.enabled {
                                "on enabled"
                            } else {
                                "off disabled"
                            },
                        ])
                    })
                };
                let suggested: Vec<String> = CATALOG
                    .iter()
                    .filter(|entry| {
                        !local_names
                            .iter()
                            .chain(agent_names.iter())
                            .any(|name| name.eq_ignore_ascii_case(entry.name))
                            && (hit(&[entry.name, entry.category, entry.summary])
                                || catalog_keywords(entry.name)
                                    .iter()
                                    .any(|keyword| keyword.contains(&q)))
                    })
                    .map(|entry| entry.name.to_string())
                    .collect();
                let mut rows = Vec::new();
                match self.server_filter {
                    ServerFilter::All => {
                        rows.extend(local_names.iter().filter(|name| local_hit(name)).cloned());
                        for name in &agent_names {
                            if !rows.iter().any(|row| row.eq_ignore_ascii_case(name))
                                && agent_hit(name)
                            {
                                rows.push(name.clone());
                            }
                        }
                        rows.extend(suggested);
                    }
                    ServerFilter::InHosts => {
                        rows.extend(local_names.into_iter().filter(|name| local_hit(name)));
                    }
                    ServerFilter::Agent => {
                        rows.extend(agent_names.into_iter().filter(|name| agent_hit(name)));
                    }
                    ServerFilter::Suggested => rows.extend(suggested),
                }
                rows
            }
            // Every supported host gets a row, detected or not: an
            // undetected host stays visible (greyed) with its paste-in
            // snippet in the detail pane, because "install the host first"
            // is exactly when a person needs the exact config to write.
            Tab::Hosts => ClientKind::ALL
                .iter()
                .filter(|kind| {
                    let name = kind.name();
                    // A host row is searchable by every word it shows, so
                    // "broken" and "project" find rows the same way they
                    // do on the Wired tab.
                    hit(&[
                        name,
                        self.host_state(name),
                        self.host_connect_state(name),
                        self.host_scope_label(name),
                        self.host_path(name).unwrap_or(""),
                    ])
                })
                .map(|kind| kind.name().to_string())
                .collect(),
            // One string per shown event, so row counts, mouse mapping, and
            // the tab badge all read the filtered view the Live tab draws.
            // The events themselves live in `live`; these labels are only
            // the index the shared selection machinery walks.
            Tab::Live => self
                .live
                .filtered()
                .iter()
                .map(|event| format!("{} {}", live::client_label(event), event.tool))
                .collect(),
        }
    }

    fn rows(&self) -> Vec<String> {
        self.rows_for(self.tab)
    }

    /// Keep the row the person acted on selected across a reload.
    ///
    /// A server that becomes local moves to the top of the Catalog, and an
    /// index would land on whatever slid into that slot — so the second press
    /// of `space` would switch a row the person never chose.
    fn reselect(&mut self, name: &str) {
        if let Some(index) = self
            .rows()
            .iter()
            .position(|row| row.eq_ignore_ascii_case(name))
        {
            self.selected = index;
        }
    }

    /// Drop whatever the last key press reported.
    fn clear_note(&mut self) {
        self.note = None;
        self.outcome = None;
        self.receipt_status = None;
    }

    /// The list as drawn. On the Servers tab the All filter separates host
    /// configs from Memnoth's own agent list and suggestions; a focused filter
    /// or the install picker is one flat list.
    fn list_entries(&self) -> Vec<ListEntry> {
        let rows = self.rows();
        if self.tab != Tab::Servers
            || self.install_name.is_some()
            || self.server_filter != ServerFilter::All
        {
            return (0..rows.len()).map(ListEntry::Row).collect();
        }
        let mut entries = Vec::with_capacity(rows.len() + 3);
        let mut index = 0;
        while index < rows.len() {
            let source = self.server_source(&rows[index]);
            let start = index;
            while index < rows.len() && self.server_source(&rows[index]) == source {
                index += 1;
            }
            entries.push(ListEntry::Group {
                label: source.to_string(),
                count: index - start,
            });
            entries.extend((start..index).map(ListEntry::Row));
        }
        entries
    }

    fn server_source(&self, name: &str) -> &'static str {
        if self.local_hosts(name).is_some() {
            "in host configs"
        } else if self.agent_server(name).is_some() {
            "memnoth agent"
        } else {
            "suggested"
        }
    }

    /// Re-read host configs and detection. Returns whether the read succeeded;
    /// the error note is set here so every caller reports the same sentence.
    fn reload(&mut self) -> bool {
        self.clear_note();
        let Some(ctx) = &self.ctx else {
            self.hosts.clear();
            self.detected = None;
            return false;
        };
        match crate::mcp::list(ctx) {
            Ok(report) => {
                self.endpoint = report.url.clone();
                let env_token = ctx.mcp_token();
                let endpoint = self.endpoint.clone();
                self.token_state = std::mem::take(&mut self.token_state).synced(
                    report.token_present,
                    env_token,
                    &endpoint,
                );
                self.registrations = report.registrations;
                let registrations = self.registrations.clone();
                self.hosts = report
                    .clients
                    .into_iter()
                    .map(|row| {
                        // The transport is read from the typed registration,
                        // not from the prose in `detail`: a reworded sentence
                        // used to relabel every local server as `http`.
                        let transport =
                            registrations
                                .get(&row.client)
                                .map(|entry| match entry.transport {
                                    ClientTransport::Stdio => "stdio",
                                    ClientTransport::Http => "http",
                                });
                        let scope = if row.path.is_empty() {
                            None
                        } else if std::path::Path::new(&row.path).starts_with(&ctx.root) {
                            Some("project")
                        } else {
                            Some("user")
                        };
                        let enabled = registrations
                            .get(&row.client)
                            .and_then(|entry| entry.enabled)
                            .or_else(|| {
                                (row.detail.starts_with("disabled") && !row.registered)
                                    .then_some(false)
                            });
                        HostRow {
                            client: row.client,
                            registered: row.registered,
                            ok: row.ok,
                            detail: row.detail,
                            path: row.path,
                            transport,
                            scope,
                            enabled,
                        }
                    })
                    .collect();
            }
            Err(error) => {
                self.note = Some(format!("could not read host configs: {error:#}"));
                self.hosts.clear();
                self.registrations.clear();
                self.endpoint = ctx.mcp_url();
                let env_token = ctx.mcp_token();
                let present = env_token.is_some();
                let endpoint = self.endpoint.clone();
                self.token_state =
                    std::mem::take(&mut self.token_state).synced(present, env_token, &endpoint);
            }
        }
        self.detected = crate::mcp::clients::home_dir().map(|home| {
            crate::mcp::clients::detect(&home)
                .into_iter()
                .map(|kind| kind.name().to_string())
                .collect()
        });
        self.servers = match (&self.ctx, crate::mcp::clients::home_dir()) {
            (Some(ctx), Some(home)) => {
                crate::mcp::clients::discover_servers(&home, Some(&ctx.root))
            }
            _ => Vec::new(),
        };
        self.agent_servers = match &self.ctx {
            Some(ctx) => match crate::agent_mcp::all(ctx) {
                Ok(servers) => servers,
                Err(error) => {
                    if self.note.is_none() {
                        self.note = Some(format!("could not read the agent's MCP list: {error:#}"));
                    }
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        // Connect-host truth, recomputed per reload at each host's preferred
        // scope: a verify result describes the config as it was, so it does
        // not survive a re-read either.
        self.verifies.clear();
        self.connect_states.clear();
        if let Some(ctx) = self.ctx.clone() {
            if let Some(home) = crate::mcp::clients::home_dir() {
                let endpoint = self.endpoint.clone();
                let mut states = BTreeMap::new();
                let mut scoped_rows = Vec::with_capacity(ClientKind::ALL.len());
                let mut scoped_registrations = BTreeMap::new();
                for kind in ClientKind::ALL {
                    let workspace = self.host_scope_workspace(&ctx, kind.name());
                    let (status, registration) = crate::mcp::clients::status_with_registration(
                        kind,
                        &home,
                        workspace.as_deref(),
                        &endpoint,
                    );
                    let transport = registration.as_ref().map(|entry| match entry.transport {
                        ClientTransport::Stdio => "stdio",
                        ClientTransport::Http => "http",
                    });
                    let scope = if status.path.is_empty() {
                        None
                    } else if std::path::Path::new(&status.path).starts_with(&ctx.root) {
                        Some("project")
                    } else {
                        Some("user")
                    };
                    let enabled = registration
                        .as_ref()
                        .and_then(|entry| entry.enabled)
                        .or_else(|| {
                            (status.detail.starts_with("disabled") && !status.registered)
                                .then_some(false)
                        });
                    scoped_rows.push(HostRow {
                        client: kind.name().to_string(),
                        registered: status.registered,
                        ok: status.ok,
                        detail: status.detail.clone(),
                        path: status.path.clone(),
                        transport,
                        scope,
                        enabled,
                    });
                    states.insert(
                        kind.name().to_string(),
                        connect_state_of(&status, registration.as_ref()),
                    );
                    if let Some(registration) = registration {
                        scoped_registrations.insert(kind.name().to_string(), registration);
                    }
                }
                self.hosts = scoped_rows;
                self.registrations = scoped_registrations;
                self.connect_states = states;
            }
            self.know_target = match crate::auth::signed_in_identity() {
                Some(identity) => {
                    let org = if identity.org_name.trim().is_empty() {
                        "no org".to_string()
                    } else {
                        identity.org_name
                    };
                    let project =
                        crate::report::project_id(&ctx).unwrap_or_else(|| "org-wide".to_string());
                    format!("{} · {} · {}", identity.email, org, project)
                }
                None => "signed out — sign in, then upload".to_string(),
            };
            self.graph_line = Some(match crate::kg::status(&ctx) {
                Ok(status) if status.indexed => {
                    format!(
                        "indexed {} files · {} symbols",
                        status.files, status.symbols
                    )
                }
                _ if ctx.graph_path.exists() => "indexed".to_string(),
                _ => "missing — press i to index".to_string(),
            });
        }
        if self.tab == Tab::Live {
            // The Live selection indexes the filtered journal view and is
            // clamped by `LiveState::poll`; the shared index is not its
            // to move. A reload is also a fresh chance to tail the journal.
            self.live.poll();
        } else {
            self.selected = self.selected.min(self.rows().len().saturating_sub(1));
        }
        self.note.is_none()
    }

    fn host_row(&self, client: &str) -> Option<&HostRow> {
        self.hosts.iter().find(|row| row.client == client)
    }

    /// A config this build could not confirm. `ok` is false for a parse
    /// failure; a read error is reported in `detail` and leaves `ok` true, so
    /// both forms must count.
    fn unreadable(row: &HostRow) -> bool {
        !row.ok || row.detail.starts_with("unreadable")
    }

    /// The state as a word, so a screen reader and a test can assert it
    /// without relying on a glyph.
    /// Local servers grouped by name, in name order. One entry per host the
    /// server appears in, so a name wired in two hosts is one catalog row with
    /// two switches, not two rows.
    fn locals(&self) -> BTreeMap<&str, Vec<&DiscoveredServer>> {
        let mut map: BTreeMap<&str, Vec<&DiscoveredServer>> = BTreeMap::new();
        for server in &self.servers {
            map.entry(server.name.as_str()).or_default().push(server);
        }
        map
    }

    fn local_hosts(&self, name: &str) -> Option<Vec<&DiscoveredServer>> {
        self.locals().get(name).cloned()
    }

    /// The state word for a locally discovered row: `on`, `off`, `mixed` when
    /// its hosts disagree, or `—` when every host keeps it host-side.
    fn local_state(&self, name: &str, plain: bool) -> String {
        let Some(rows) = self.local_hosts(name) else {
            return "—".to_string();
        };
        let on = rows.iter().any(|row| row.enabled == Some(true));
        let off = rows.iter().any(|row| row.enabled == Some(false));
        let unknown = rows.iter().any(|row| row.enabled.is_none());
        let text = match (on, off, unknown) {
            (true, false, false) => "on",
            (false, true, false) => "off",
            (false, false, true) => "—",
            _ => "mixed",
        };
        match (text, plain) {
            ("on", false) => "● on".to_string(),
            ("off", false) => "○ off".to_string(),
            _ => text.to_string(),
        }
    }

    fn local_switch_hint(&self, name: &str) -> String {
        let Some(rows) = self.local_hosts(name) else {
            return "—".to_string();
        };
        if rows.iter().all(|row| row.enabled.is_none()) {
            return "host configs do not expose a switch for this row".to_string();
        }
        "t toggles the host configs (native switch, or parked where the host has none)".to_string()
    }

    /// Switch a locally discovered server in every host that supports it.
    fn toggle_local(&mut self, name: &str) {
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so host configs cannot be edited.".into());
            return;
        };
        let Some(home) = crate::mcp::clients::home_dir() else {
            self.note = Some("No home directory to locate host configs.".into());
            return;
        };
        let Some(rows) = self.local_hosts(name) else {
            return;
        };
        // Any host with it off (or unknown) turns everything on; only when all
        // known switches are on does space turn them off.
        let target = !rows.iter().all(|row| row.enabled == Some(true));
        let mut written = Vec::new();
        let mut skipped = Vec::new();
        for row in rows {
            let Some(kind) = ClientKind::from_name(&row.host) else {
                continue;
            };
            match crate::mcp::clients::set_server_enabled(
                kind,
                &home,
                Some(&ctx.root),
                name,
                target,
            ) {
                Ok(path) => written.push(path),
                Err(_) => skipped.push(row.host.clone()),
            }
        }
        self.reload();
        self.reselect(name);
        let verb = if target { "on" } else { "off" };
        let mut outcome = if written.is_empty() {
            Outcome::warn(format!("{name} stays as it is"))
                .skipped("no host config could be switched — check the detail for errors")
        } else {
            Outcome::done(format!(
                "{name} switched {verb} in {} host config(s)",
                written.len()
            ))
        };
        for path in &written {
            outcome = outcome.wrote(short_path(path));
        }
        for host in &skipped {
            outcome = outcome.skipped(format!(
                "{host} — could not switch it; open Hosts for details"
            ));
        }
        self.outcome = Some(outcome);
    }

    /// The Catalog's Enabled cell: Memnoth's own list, not a host's.
    ///
    /// A server the agent already holds gets flipped. A catalog entry it does
    /// not hold yet is added, because that is a connection this build knows
    /// how to make. A row that lives only in another app's config has no
    /// launch command here, so the press says what to do instead of writing a
    /// guess.
    fn toggle_agent_switch(&mut self, name: &str) {
        let Some(ctx) = self.ctx.clone() else {
            self.note =
                Some("No workspace context, so the agent's MCP list cannot be edited.".into());
            return;
        };
        if let Some(server) = self.agent_server(name) {
            let canonical = server.name.clone();
            let target = !server.enabled;
            match crate::agent_mcp::set_enabled(&ctx, &canonical, target) {
                Ok(path) => {
                    self.reload();
                    self.reselect(name);
                    self.outcome = Some(
                        Outcome::done(format!(
                            "{name} {} for the agent",
                            if target { "enabled" } else { "disabled" }
                        ))
                        .wrote(short_path(&path.display().to_string())),
                    );
                }
                Err(error) => {
                    self.note = Some(format!("{name}: could not switch it — {error:#}"));
                }
            }
            return;
        }
        let Some(entry) = CATALOG
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
        else {
            self.note = Some(format!(
                "{name} lives in another app's config and Memnoth has no launch command for it. Add it from chat with mcp_add, or install a catalog entry."
            ));
            return;
        };
        if let Some(blocker) = catalog_blocker(entry) {
            self.note = Some(blocker);
            return;
        }
        let (command, args, url) = match entry.install {
            Install::Http(url) => (None, Vec::new(), Some(url)),
            Install::Stdio { command, args } => (
                Some(command),
                args.iter().map(|arg| (*arg).to_string()).collect(),
                None,
            ),
        };
        match crate::agent_mcp::add(&ctx, name, command, args, BTreeMap::new(), url) {
            Ok(server) => {
                self.reload();
                self.reselect(name);
                self.outcome = Some(
                    Outcome::done(format!("{} connected to the agent", server.name)).wrote(
                        short_path(&crate::agent_mcp::path(&ctx).display().to_string()),
                    ),
                );
            }
            Err(error) => {
                self.note = Some(format!("{name}: could not add it — {error:#}"));
            }
        }
    }

    fn host_state(&self, client: &str) -> &'static str {
        match self.host_row(client) {
            Some(row) if Self::unreadable(row) => "unreadable",
            Some(row) if row.registered => "linked",
            Some(_) => "not linked",
            None => "unknown",
        }
    }

    #[cfg(test)]
    fn host_glyph(&self, client: &str) -> &'static str {
        match self.host_row(client) {
            Some(row) if !row.ok => "!",
            Some(row) if row.registered => "●",
            Some(_) => "○",
            None => "·",
        }
    }

    /// Similar entries the host configs already hold. A second `memnoth-dev`
    /// entry can win over the one we wrote; hiding it makes "linked" misleading.
    fn collisions(&self, client: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .servers
            .iter()
            .filter(|server| {
                server.host.eq_ignore_ascii_case(client)
                    && server.name.to_ascii_lowercase().contains("memnoth")
                    && !server.name.eq_ignore_ascii_case("memnoth")
            })
            .map(|server| server.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// A probe result for this host, as one detail row. Never derived from a
    /// config entry: the whole point is that config presence is not health.
    fn probe_field(&self, client: &str) -> Option<(&'static str, String)> {
        let row = self.probes.get(client)?;
        let value = if row.initialized {
            let protocol = row.protocol.as_deref().unwrap_or("—");
            let version = row.server_version.as_deref().unwrap_or("—");
            let access = match row.read_only {
                Some(true) => "read-only",
                Some(false) => "writes allowed",
                None => "switch unknown",
            };
            format!(
                "ok · {protocol} · v{version} · {} tools · {access}",
                row.tool_count
            )
        } else {
            format!("failed · {}", row.detail)
        };
        Some(("Probe", value))
    }

    fn host_path(&self, client: &str) -> Option<&str> {
        self.host_row(client).map(|row| row.path.as_str())
    }

    /// Whether this host connects at project scope. The default (no entry in
    /// the map) is project for hosts that support it — what `mn mcp add`
    /// writes today — and the toggle only ever flips for those hosts.
    fn host_project_pref(&self, client: &str) -> bool {
        self.host_project_scope.get(client).copied().unwrap_or(true)
    }

    /// The workspace a connect/read for this host scopes to: the session
    /// root at project scope, `None` at user scope. Hosts without a project
    /// config resolve their user path either way; passing the root still
    /// matters for the one whose writer pins its launch directory from it.
    fn host_scope_workspace(&self, ctx: &AppContext, client: &str) -> Option<std::path::PathBuf> {
        let kind = ClientKind::from_name(client)?;
        if kind.supports_project_scope() && !self.host_project_pref(client) {
            None
        } else {
            Some(ctx.root.clone())
        }
    }

    /// The scope this host will write at, as a word: the toggle's answer for
    /// hosts that support both, `user` for the rest (their only file).
    fn host_scope_label(&self, client: &str) -> &'static str {
        match ClientKind::from_name(client) {
            Some(kind) if kind.supports_project_scope() && self.host_project_pref(client) => {
                "project"
            }
            _ => "user",
        }
    }

    /// Detection as known here: `Some(true)`/`Some(false)` only when a home
    /// directory made detection possible at all.
    fn host_detected(&self, client: &str) -> Option<bool> {
        self.detected
            .as_ref()
            .map(|detected| detected.iter().any(|name| name == client))
    }

    /// The connection state at this host's preferred scope (see
    /// `connect_state_of`), falling back to the `mcp::list` row when no
    /// scoped re-read has run (a hand-built overlay in a test).
    fn host_connect_state(&self, client: &str) -> &'static str {
        if let Some(state) = self.connect_states.get(client) {
            return state;
        }
        match self.host_row(client) {
            Some(row) if Self::unreadable(row) => "unreadable",
            Some(row) if row.detail.starts_with("disabled") && !row.registered => "disabled",
            Some(row) if row.registered => {
                let broken = self.registrations.get(client).is_some_and(|reg| {
                    reg.transport == ClientTransport::Stdio && !reg.command_exists
                });
                if broken { "broken" } else { "connected" }
            }
            _ => "absent",
        }
    }

    /// The glyph for a connect state. Words carry the fact for a screen
    /// reader and a test; the glyph only echoes the existing row pattern.
    fn host_connect_glyph(state: &str) -> &'static str {
        match state {
            "connected" => "●",
            "broken" | "unreadable" => "!",
            "disabled" | "absent" => "○",
            _ => "·",
        }
    }

    /// The profile the registered entry actually asks for, read from its
    /// stored env; the tab profile before anything is registered.
    fn host_profile_text(&self, client: &str) -> String {
        let registered = self.host_connect_state(client) != "absent";
        if registered
            && let (Some(ctx), Some(home), Some(kind)) = (
                &self.ctx,
                crate::mcp::clients::home_dir(),
                ClientKind::from_name(client),
            )
        {
            let workspace = self.host_scope_workspace(ctx, client);
            if let Some(launch) =
                crate::mcp::clients::registered_launch(kind, &home, workspace.as_deref())
                && let Some(profile) = launch.env.get("MEMNOTH_MCP_PROFILE")
            {
                return profile.clone();
            }
            if self.host_connect_state(client) == "disabled" {
                return "code (parked)".to_string();
            }
            return "—".to_string();
        }
        "code (on connect)".to_string()
    }

    /// The config path at the preferred scope when a home is known, else the
    /// path `mcp::list` read.
    fn host_config_path_active(&self, client: &str) -> String {
        if let (Some(ctx), Some(home), Some(kind)) = (
            &self.ctx,
            crate::mcp::clients::home_dir(),
            ClientKind::from_name(client),
        ) {
            let workspace = self.host_scope_workspace(ctx, client);
            return kind
                .config_path_for(&home, workspace.as_deref())
                .display()
                .to_string();
        }
        self.host_path(client).unwrap_or("").to_string()
    }

    /// The `.bak` a writer left beside the active config, when one exists.
    fn host_backup_text(&self, client: &str) -> Option<String> {
        let path = self.host_config_path_active(client);
        if path.is_empty() {
            return None;
        }
        let backup = crate::mcp::clients::backup_path(std::path::Path::new(&path));
        backup.exists().then(|| backup.display().to_string())
    }

    /// The verify verdict for this host, as one detail row.
    fn verify_field(&self, client: &str) -> Option<(&'static str, String)> {
        self.verifies.get(client).map(|verify| {
            (
                "Verify",
                verify_status_text(verify, env!("CARGO_PKG_VERSION")),
            )
        })
    }

    /// The transport this host's entry uses, from the typed registration;
    /// `stdio` before anything is registered, because that is what this tab
    /// connects.
    fn host_transport_active(&self, client: &str) -> String {
        match self.registrations.get(client) {
            Some(registration) => match registration.transport {
                ClientTransport::Stdio => "stdio",
                ClientTransport::Http => "http",
            }
            .to_string(),
            None => "stdio".to_string(),
        }
    }

    /// The paste-in snippet for an undetected host, from the same entry a
    /// tab connect writes (`clients::snippet`, verbatim).
    fn host_snippet(&self, client: &str) -> String {
        let Some(kind) = ClientKind::from_name(client) else {
            return String::new();
        };
        let entry = match &self.ctx {
            Some(ctx) => crate::mcp::build_local_entry(
                ctx,
                memnoth_capability::Profile::Code,
                false,
                None,
                None,
                true,
            )
            .map(|(entry, _, _)| entry)
            .ok(),
            None => None,
        }
        .unwrap_or_else(|| {
            crate::mcp::clients::Entry::stdio(
                "memnoth",
                vec![
                    "mcp".to_string(),
                    "serve".to_string(),
                    "--db".to_string(),
                    "vault.db".to_string(),
                    "--trust-folder".to_string(),
                ],
                BTreeMap::from([
                    ("MEMNOTH_MCP_PROFILE".to_string(), "code".to_string()),
                    ("MEMNOTH_MCP_READ_ONLY".to_string(), "1".to_string()),
                ]),
            )
        });
        crate::mcp::clients::snippet(kind, &entry)
    }

    /// The sentence an empty Hosts tab earns. "None detected" and "could not
    /// detect" are different facts and must not share a line.
    fn hosts_empty_line(&self) -> &'static str {
        if !self.query.trim().is_empty() {
            return "No host applications match.";
        }
        match &self.detected {
            Some(detected) if detected.is_empty() => {
                "No host applications detected on this machine."
            }
            None => "Host detection is unavailable on this machine.",
            Some(_) => "No host applications detected on this machine.",
        }
    }

    /// One calm summary line above the Hosts list.
    fn hosts_summary(&self) -> String {
        let mut connected = 0;
        let mut disabled = 0;
        let mut broken = 0;
        let mut unreadable = 0;
        let mut absent = 0;
        for kind in ClientKind::ALL {
            match self.host_connect_state(kind.name()) {
                "connected" => connected += 1,
                "disabled" => disabled += 1,
                "broken" => broken += 1,
                "unreadable" => unreadable += 1,
                _ => absent += 1,
            }
        }
        let mut parts = Vec::new();
        if connected > 0 {
            parts.push(format!("{connected} connected"));
        }
        if disabled > 0 {
            parts.push(format!("{disabled} disabled"));
        }
        if broken > 0 {
            parts.push(format!("{broken} needs repair"));
        }
        if unreadable > 0 {
            parts.push(format!("{unreadable} unreadable"));
        }
        if absent > 0 {
            parts.push(format!("{absent} not connected"));
        }
        if parts.is_empty() {
            "no coding agents found".to_string()
        } else {
            parts.join(" · ")
        }
    }

    /// The second line of a Hosts row: where the config lives and what it is.
    fn host_row_detail(&self, client: &str) -> String {
        let mut parts = Vec::new();
        let path = self.host_config_path_active(client);
        if path.is_empty() {
            parts.push("no config".to_string());
        } else {
            parts.push(short_path(&path));
        }
        parts.push(format!("{} scope", self.host_scope_label(client)));
        let state = self.host_connect_state(client);
        if state == "connected" || state == "disabled" {
            parts.push(format!("profile {}", self.host_profile_text(client)));
        }
        if self.host_detected(client) == Some(false) {
            parts.push("not detected".to_string());
        }
        parts.join(" · ")
    }

    fn detail_view(&self) -> Option<DetailView> {
        if self.tab == Tab::Live {
            let event = self.live.selected_event()?;
            return Some(DetailView {
                title: event.tool.clone(),
                subtitle: format!(
                    "{} · {} · {}ms",
                    live::client_label(event),
                    event.status.as_str(),
                    event.latency_ms
                ),
                summary: match event.status {
                    live::LiveStatus::Ok => "The call finished without an error.".to_string(),
                    live::LiveStatus::Error => event
                        .error
                        .clone()
                        .unwrap_or_else(|| "The call failed.".to_string()),
                },
                fields: live::detail_fields(event, self.live.values_visible()),
                note: String::new(),
            });
        }
        if self.tab == Tab::Servers
            && let Some(name) = &self.install_name
        {
            let selected = self.rows().get(self.selected).cloned();
            let target = selected
                .as_deref()
                .and_then(ClientKind::from_name)
                .map(|kind| {
                    if self.install_targets.contains(&kind) {
                        "checked"
                    } else {
                        "not checked"
                    }
                })
                .unwrap_or("—");
            return Some(DetailView {
                title: format!("Install {name}"),
                subtitle: "choose target hosts".to_string(),
                summary: "Space checks or unchecks a host. Enter writes the selected entry into the checked host configs only.".to_string(),
                fields: vec![
                    ("Selected", selected.unwrap_or_else(|| "—".to_string())),
                    ("Target", target.to_string()),
                ],
                note: "esc cancels without writing anything.".to_string(),
            });
        }
        let name = self.rows().get(self.selected)?.clone();
        match self.tab {
            Tab::Servers => {
                if let Some(rows) = self.local_hosts(&name) {
                    let hosts: Vec<&str> = rows.iter().map(|row| row.host.as_str()).collect();
                    return Some(DetailView {
                        title: name.clone(),
                        subtitle: format!("host config · {} host(s)", rows.len()),
                        summary: format!(
                            "Found in {}. Memnoth did not install it.",
                            hosts.join(", ")
                        ),
                        fields: vec![
                            ("Enabled", self.agent_state_word(&name)),
                            ("State", format!("{} · host configs", self.local_state(&name, true))),
                            ("Switch", self.local_switch_hint(&name)),
                        ],
                        note: "space switches the agent's own copy · t switches these host configs · enter copies the path."
                            .to_string(),
                    });
                }
                if self.agent_server(&name).is_some() {
                    let server = self.agent_server(&name)?;
                    let endpoint = server
                        .url
                        .as_deref()
                        .or(server.command.as_deref())
                        .unwrap_or("—");
                    let args = if server.args.is_empty() {
                        "—".to_string()
                    } else {
                        server.args.join(" ")
                    };
                    let env = if server.env.is_empty() {
                        "—".to_string()
                    } else {
                        server.env.keys().cloned().collect::<Vec<_>>().join(", ")
                    };
                    return Some(DetailView {
                        title: name.clone(),
                        subtitle: if server.url.is_some() {
                            "memnoth agent · HTTP".to_string()
                        } else {
                            "memnoth agent · stdio".to_string()
                        },
                        summary:
                            "This server is connected to the agent itself, not to another host. \
                                  Its tools are reachable through `mcp_list` and `mcp_call`."
                                .to_string(),
                        fields: vec![
                            ("Endpoint", endpoint.to_string()),
                            ("Args", args),
                            ("Env", env),
                            ("Enabled", self.agent_enabled_cell(&name, true)),
                            (
                                "Config",
                                self.ctx
                                    .as_ref()
                                    .map(|ctx| crate::agent_mcp::path(ctx).display().to_string())
                                    .unwrap_or_else(|| "—".to_string()),
                            ),
                        ],
                        note:
                            "space or a click on Enabled switches this server for the agent's next \
                               turn. The agent can add servers from chat with mcp_add."
                                .to_string(),
                    });
                }
                CATALOG
                    .iter()
                    .find(|entry| entry.name == name)
                    .map(|entry| DetailView {
                        title: entry.name.to_string(),
                        subtitle: format!(
                            "{} · {} · checked {CATALOG_VERIFIED}",
                            entry.category,
                            entry.transport.label()
                        ),
                        summary: entry.summary.to_string(),
                        fields: vec![
                            ("Auth", entry.auth.detail_label().to_string()),
                            ("Install", entry.install.label()),
                            (
                                "Setup",
                                entry
                                    .setup
                                    .unwrap_or("no verified setup in this build")
                                    .to_string(),
                            ),
                            ("Docs", entry.docs.to_string()),
                        ],
                        note: format!(
                            "{} Enter chooses target hosts before writing anything; space connects it to the agent.",
                            entry.note
                        ),
                    })
            }
            Tab::Hosts => {
                let state = self.host_connect_state(&name);
                let detected = self.host_detected(&name);
                let summary = match state {
                    "connected" => "Memnoth's server is registered in this host's config.".to_string(),
                    "disabled" => {
                        "Memnoth is switched off here. Space or Enter turns it back on and writes the parked entry to the host config.".to_string()
                    }
                    "broken" => {
                        "Memnoth is registered here, but the binary its entry launches is not found — Enter repairs it by re-registering.".to_string()
                    }
                    "unreadable" => "The host config exists but could not be read.".to_string(),
                    _ if detected == Some(false) => {
                        let snippet = self.host_snippet(&name);
                        format!("Not detected on this machine. Paste this into its config:\n{snippet}")
                    }
                    _ => "No Memnoth entry in this host's config yet.".to_string(),
                };
                let scope = self.host_scope_label(&name);
                let mut fields = vec![
                    ("State", state.to_string()),
                    ("Enabled", self.enabled_cell(&name, true)),
                    ("Scope", scope.to_string()),
                    ("Profile", self.host_profile_text(&name)),
                ];
                let config_path = self.host_config_path_active(&name);
                if !config_path.is_empty() {
                    fields.push(("Config", config_path));
                }
                if let Some(detected) = detected {
                    fields.push(("Detected", if detected { "yes" } else { "no" }.to_string()));
                }
                fields.push(("Transport", self.host_transport_active(&name)));
                if ClientKind::from_name(&name) == Some(ClientKind::Claude)
                    && matches!(state, "connected" | "disabled")
                    && let Some(ctx) = &self.ctx
                {
                    fields.push((
                        "Switch target",
                        format!("this project only ({})", ctx.root.display()),
                    ));
                }
                if let Some(ctx) = &self.ctx {
                    fields.push(("Vault", short_path(&ctx.vault_path.display().to_string())));
                }
                fields.push(("MCP target", self.know_target.clone()));
                if let Some(last) = &self.know_last {
                    fields.push(("MCP upload", last.clone()));
                }
                if let (Some(ctx), Some(home), Some(kind)) = (
                    &self.ctx,
                    crate::mcp::clients::home_dir(),
                    ClientKind::from_name(&name),
                ) {
                    let workspace = self.host_scope_workspace(ctx, &name);
                    if let Some(launch) =
                        crate::mcp::clients::registered_launch(kind, &home, workspace.as_deref())
                    {
                        fields.push(("Launches", launch.argv.join(" ")));
                    }
                }
                if let Some(backup) = self.host_backup_text(&name) {
                    fields.push(("Backup", backup));
                }
                fields.push(("Switch", self.switch_hint(&name)));
                fields.push((
                    "Command",
                    format!("mn mcp add --local --profile code --clients {name}"),
                ));
                if let Some(kind) = ClientKind::from_name(&name) {
                    fields.push(("Restart", kind.restart_hint().to_string()));
                }
                if let Some(graph) = &self.graph_line {
                    fields.push(("Graph", graph.clone()));
                }
                if let Some(registration) = self.registrations.get(&name)
                    && registration.transport == ClientTransport::Stdio
                    && !registration.command_exists
                    && let Some(command) = registration.command.as_deref()
                {
                    fields.push((
                        "Stale",
                        format!(
                            "`{command}` not found — press enter to re-register, or run `mn mcp add --local --profile code --clients {name}`"
                        ),
                    ));
                }
                if let Some(field) = self.verify_field(&name) {
                    fields.push(field);
                } else if let Some(field) = self.probe_field(&name) {
                    fields.push(field);
                }
                let collisions = self.collisions(&name);
                if !collisions.is_empty() {
                    fields.push(("Other entries", collisions.join(", ")));
                }
                Some(DetailView {
                    title: name,
                    subtitle: format!("coding agent · {scope} scope · {state}"),
                    summary,
                    fields,
                    note: "Enter connects, repairs, or enables. Space turns it on/off (native switch, or a parked entry where the host has no switch field). v runs the full check. u uploads this host check to MCP. U uploads the full context snapshot. x disconnects only the memnoth entry. s toggles scope. i indexes this workspace.".to_string(),
                })
            }
            // Handled by the Live pre-branch above; the compiler cannot see
            // that, so the arm stays honest rather than unreachable code.
            Tab::Live => None,
        }
    }

    /// Plain text for the selected row, used by the tests that assert the
    /// facts without reading a styled buffer.
    #[cfg(test)]
    fn detail(&self) -> String {
        let Some(view) = self.detail_view() else {
            return match self.tab {
                Tab::Hosts => self.hosts_empty_line().into(),
                Tab::Servers => {
                    "No servers match. Press f for another filter or / to clear the query.".into()
                }
                Tab::Live => self.live.empty_message().unwrap_or_else(|| {
                    "No MCP traffic yet — connect a host in the Hosts tab.".to_string()
                }),
            };
        };
        let mut out = format!("{} · {}\n{}", view.title, view.subtitle, view.summary);
        for (label, value) in &view.fields {
            out.push_str(&format!("\n{label}: {value}"));
        }
        if !view.note.is_empty() {
            out.push('\n');
            out.push_str(&view.note);
        }
        if let Some(status) = &self.receipt_status {
            out.push_str(&format!("\n{}", format_receipt_chain_status(status)));
        }
        match self.tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    out.push_str(
                        "\npicker · space checks a host · enter writes the selected entry",
                    );
                } else if self.local_hosts(&view.title).is_some() {
                    out.push_str(
                        "\nlocal row · space toggles the agent copy · t switches host configs.",
                    );
                } else if self.agent_server(&view.title).is_some() {
                    out.push_str("\nspace toggles · enter copies the endpoint.");
                } else {
                    out.push_str(
                        "\ninstallable · enter chooses hosts first · not scanned by this build.",
                    );
                }
            }
            Tab::Hosts => {}
            Tab::Live => out.push_str("\nenter toggles detail · v toggles values."),
        }
        out
    }

    /// The cells of one visible row, with the state word or its glyph chosen
    /// for the current screen-reader mode.
    fn table_cells(&self, name: &str, plain: bool) -> Vec<String> {
        match self.tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    let checked = ClientKind::from_name(name)
                        .is_some_and(|kind| self.install_targets.contains(&kind));
                    return vec![
                        name.to_string(),
                        if checked { "checked" } else { "not checked" }.to_string(),
                    ];
                }
                if let Some(rows) = self.local_hosts(name) {
                    let hosts: Vec<&str> = rows.iter().map(|row| row.host.as_str()).collect();
                    return vec![
                        name.to_string(),
                        "host".to_string(),
                        hosts.join(", "),
                        self.agent_enabled_cell(name, plain),
                        self.local_state(name, plain),
                    ];
                }
                if let Some(server) = self.agent_server(name) {
                    return vec![
                        name.to_string(),
                        "agent".to_string(),
                        if server.url.is_some() {
                            "http"
                        } else {
                            "stdio"
                        }
                        .to_string(),
                        self.agent_enabled_cell(name, plain),
                        "agent list".to_string(),
                    ];
                }
                let entry = CATALOG.iter().find(|entry| entry.name == name);
                vec![
                    name.to_string(),
                    "suggested".to_string(),
                    entry
                        .map(|entry| entry.transport.label())
                        .unwrap_or("—")
                        .to_string(),
                    self.agent_enabled_cell(name, plain),
                    "not installed".to_string(),
                ]
            }
            Tab::Hosts => {
                let state = self.host_connect_state(name);
                vec![
                    name.to_string(),
                    if plain {
                        state.to_string()
                    } else {
                        format!("{} {state}", Self::host_connect_glyph(state))
                    },
                    self.host_scope_label(name).to_string(),
                    self.host_transport_active(name),
                    self.enabled_cell(name, plain),
                    {
                        let path = self.host_config_path_active(name);
                        if path.is_empty() {
                            "—".to_string()
                        } else {
                            path
                        }
                    },
                ]
            }
            // Rows on this tab are `client tool` labels (see `rows_for`); the
            // Live renderer draws the journal events directly and never
            // reaches this table. Rebuild the cells of the first shown event
            // carrying the label, for tests that walk the shared machinery.
            Tab::Live => match self
                .live
                .filtered()
                .iter()
                .find(|event| format!("{} {}", live::client_label(event), event.tool) == name)
            {
                Some(event) => vec![
                    live::format_hms(event.ts_ms, 0),
                    live::client_label(event).to_string(),
                    event.tool.clone(),
                    format!("{}ms", event.latency_ms),
                    if event.status.is_ok() {
                        "ok".to_string()
                    } else {
                        "error".to_string()
                    },
                ],
                None => vec![name.to_string()],
            },
        }
    }

    fn agent_server(&self, name: &str) -> Option<&ServerConfig> {
        self.agent_servers
            .iter()
            .find(|server| server.name.eq_ignore_ascii_case(name))
    }

    /// The agent's switch spelled out, for the detail panel: an `—` in the
    /// table reads as "off" unless something says what it means.
    fn agent_state_word(&self, name: &str) -> String {
        match self.agent_server(name) {
            Some(server) if server.enabled => "on — the agent may call it".to_string(),
            Some(_) => "off — on the agent's list, switched off".to_string(),
            None => "not connected to the agent".to_string(),
        }
    }

    /// The agent's own switch: the same word the host rows use, so one screen
    /// does not spell `on` two ways.
    fn agent_enabled_cell(&self, name: &str, plain: bool) -> String {
        match self.agent_server(name) {
            Some(server) if server.enabled && plain => "on".to_string(),
            Some(server) if !server.enabled && plain => "off".to_string(),
            Some(server) if server.enabled => "● on".to_string(),
            Some(_) => "○ off".to_string(),
            // A server the agent does not hold is off, not unknown: the agent
            // cannot call it, and `space` is the switch that changes that.
            None if plain => "off".to_string(),
            None => "○ off".to_string(),
        }
    }

    /// Wiring and enablement in one word, so the two never read as a
    /// contradiction: `on` / `off` / `no switch` for a wired host, `not wired`
    /// for one without an entry, and the read error when there is one.
    #[cfg(test)]
    fn server_cell(&self, name: &str, plain: bool) -> String {
        let state = self.host_state(name);
        let text = match state {
            "linked" => match self.host_row(name).and_then(|row| row.enabled) {
                Some(true) => "on",
                Some(false) => "off",
                None => "no switch",
            },
            "not linked" => "not wired",
            other => other,
        };
        if plain {
            text.to_string()
        } else {
            format!("{} {text}", self.host_glyph(name))
        }
    }

    /// On / off / `—`.
    ///
    /// A host with no config-level switch is not "on": its enablement lives in
    /// the host's own state, so the cell says so rather than guessing. Only a
    /// registered row can be switched, which is why an unregistered host reads
    /// `—` even on a host that supports the field.
    fn enabled_cell(&self, name: &str, plain: bool) -> String {
        let row = self.host_row(name);
        match row.and_then(|row| row.enabled) {
            Some(true) if plain => "on".to_string(),
            Some(false) if plain => "off".to_string(),
            Some(true) => "● on".to_string(),
            Some(false) => "○ off".to_string(),
            None if row.is_some_and(|row| row.registered) => "—".to_string(),
            None => "·".to_string(),
        }
    }

    /// The sentence that explains what `space` would do to this row.
    fn switch_hint(&self, name: &str) -> String {
        let Some(row) = self.host_row(name) else {
            return "—".to_string();
        };
        if !row.registered && !row.enabled.is_some_and(|enabled| !enabled) {
            return "nothing to switch until the host is wired".to_string();
        }
        match row.enabled {
            Some(true) => match ClientKind::from_name(name) {
                Some(ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode | ClientKind::Gemini) => {
                    "space turns it off: removes the entry from the host config and parks it in Memnoth".to_string()
                }
                _ => "space turns it off in the host's own config".to_string(),
            },
            Some(false) => "space turns it on and writes it back to the host config".to_string(),
            None => "space turns it off in the host's own config".to_string(),
        }
    }

    /// Flip the selected host's switch, or say why it cannot be flipped.
    ///
    /// The reload after a write is deliberate: the cell has to show what the
    /// file now says, not what this function hoped it said.
    fn toggle_enabled(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing to toggle; this section is empty.".into());
            return;
        };
        let Some(kind) = ClientKind::from_name(&name) else {
            self.note = Some(format!("{name} is not a host this build can edit."));
            return;
        };
        let Some(row) = self.host_row(&name) else {
            return;
        };
        let parked = row.detail.starts_with("disabled") && !row.registered;
        if !row.registered && !parked {
            self.note = Some(format!(
                "{name} has no Memnoth entry to switch. Enter on the Hosts tab wires it."
            ));
            return;
        }
        let current = row.enabled.unwrap_or(true);
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so the host config cannot be edited.".into());
            return;
        };
        let Some(home) = crate::mcp::clients::home_dir() else {
            self.note = Some("No home directory to locate the host config.".into());
            return;
        };
        let workspace = self.host_scope_workspace(&ctx, &name);
        match crate::mcp::clients::set_enabled(kind, &home, workspace.as_deref(), !current) {
            Ok(path) => {
                self.reload();
                self.reselect(&name);
                let parked_host = matches!(
                    kind,
                    ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode | ClientKind::Gemini
                );
                let title = if current && parked_host {
                    format!("{name} disabled · entry parked by Memnoth")
                } else if current {
                    format!("{name} disabled in its own config")
                } else {
                    format!("{name} enabled")
                };
                let mut oc = Outcome::done(title).wrote(short_path(&path));
                if let Some(hint) = ClientKind::from_name(&name).map(|kind| kind.restart_hint()) {
                    oc = oc.skipped(format!("{hint} to apply it"));
                }
                if current && parked_host {
                    oc = oc.skipped("space or enter writes the parked entry back");
                }
                self.outcome = Some(oc);
            }
            Err(error) => {
                self.note = Some(format!("{name}: could not switch it — {error:#}"));
            }
        }
    }

    /// The selected row as styled lines: name and kind, one sentence, then a
    /// label column and its values. Long values truncate; `u`/`p`/`enter`
    /// still copy the whole thing.
    fn detail_lines(&self, width: usize) -> Vec<Line<'static>> {
        let t = tokens();
        if let Some(outcome) = &self.outcome {
            return outcome_lines(outcome, width);
        }
        if let Some(note) = &self.note {
            return note
                .lines()
                .flat_map(|line| wrap_text(line, width))
                .map(|line| Line::from(Span::styled(line, Style::default().fg(t.warning))))
                .collect();
        }
        if let Some(status) = &self.receipt_status {
            let tone = match status {
                ReceiptChainStatus::Verified { .. } => t.success,
                ReceiptChainStatus::Broken { .. } => t.error,
                _ => t.warning,
            };
            return wrap_text(&format_receipt_chain_status(status), width)
                .into_iter()
                .map(|line| Line::from(Span::styled(line, Style::default().fg(tone))))
                .collect();
        }
        let Some(view) = self.detail_view() else {
            let message = match self.tab {
                Tab::Hosts => self.hosts_empty_line(),
                Tab::Servers => {
                    "No servers match. Press f for another filter or / to clear the query."
                }
                Tab::Live => "No MCP traffic yet — connect a host in the Hosts tab.",
            };
            return vec![Line::from(Span::styled(
                message,
                Style::default().fg(t.muted),
            ))];
        };
        let mut lines = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(
                view.title,
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("   {}", view.subtitle),
                Style::default().fg(t.muted),
            ),
        ]));
        for line in wrap_text(&view.summary, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(t.text))));
        }
        let label_width = view
            .fields
            .iter()
            .map(|(label, _)| label.chars().count())
            .max()
            .unwrap_or(0)
            .max(8);
        for (label, value) in &view.fields {
            let value_width = width.saturating_sub(label_width + 2);
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{label:<label_width$}"),
                    Style::default().fg(t.muted),
                ),
                Span::raw("  "),
                Span::styled(truncate(value, value_width), Style::default().fg(t.text)),
            ]));
        }
        for line in wrap_text(&view.note, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(t.muted))));
        }
        // No per-tab footer here: the bottom bar already names the keys, and
        // this panel is only six lines tall so that the list keeps the screen.
        lines
    }

    /// Enter on a suggested entry: open a target picker instead of silently
    /// writing the same server into every detected host.
    fn start_install_picker(&mut self) -> bool {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to install; this section is empty.".into());
            return true;
        };
        if self.local_hosts(&name).is_some() || self.agent_server(&name).is_some() {
            return false;
        }
        let Some(entry) = CATALOG.iter().find(|entry| entry.name == name) else {
            return false;
        };
        if let Some(blocker) = catalog_blocker(entry) {
            self.outcome =
                Some(Outcome::warn(format!("{name} was not installed")).skipped(blocker));
            return true;
        }
        let detected: Vec<ClientKind> = self
            .detected
            .clone()
            .unwrap_or_default()
            .iter()
            .filter_map(|host| ClientKind::from_name(host))
            .collect();
        if detected.is_empty() {
            self.note = Some(format!(
                "{name} is not installed: no host application was detected. Open the Hosts tab to see what this machine has."
            ));
            return true;
        }
        self.install_targets = detected.clone();
        self.install_name = Some(name.clone());
        self.selected = 0;
        self.clear_note();
        self.note = Some(format!(
            "Choose hosts for {name}: space checks/unchecks · enter installs · esc cancels"
        ));
        true
    }

    fn finish_install_picker(&mut self) {
        let Some(name) = self.install_name.clone() else {
            return;
        };
        let Some(entry) = CATALOG.iter().find(|entry| entry.name == name) else {
            self.install_name = None;
            return;
        };
        let targets = self.install_targets.clone();
        if targets.is_empty() {
            self.note = Some(format!(
                "No target host is checked for {name}; space checks one first."
            ));
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so host configs cannot be written.".into());
            return;
        };
        let Some(home) = crate::mcp::clients::home_dir() else {
            self.note = Some("No home directory to locate host configs.".into());
            return;
        };
        let (written, failed) = self.install_into(&name, entry.install, &home, &ctx.root, &targets);
        self.install_name = None;
        self.install_targets.clear();
        self.reload();
        // Pick the installed server back up where it now sorts.
        if let Some(index) = self
            .rows()
            .iter()
            .position(|row| row.eq_ignore_ascii_case(&name))
        {
            self.selected = index;
        }
        let mut outcome = if written.is_empty() {
            Outcome::warn(format!("{name} was not installed in any host"))
        } else {
            Outcome::done(format!(
                "{name} installed in {} host config(s) · restart the host to load it",
                written.len()
            ))
        };
        for path in &written {
            outcome = outcome.wrote(path.clone());
        }
        for error in &failed {
            outcome = outcome.failed(error.clone());
        }
        if matches!(entry.auth, Access::OAuth | Access::Both) {
            outcome = outcome.skipped("the host asks for OAuth or a key on first use");
        }
        self.outcome = Some(outcome);
    }

    fn cancel_install_picker(&mut self) {
        if let Some(name) = self.install_name.take() {
            self.install_targets.clear();
            self.note = Some(format!("Install cancelled for {name}."));
        }
    }

    /// Write one catalog entry into the named hosts. Split from
    /// `install_selected` so the file effect is testable with a temp home,
    /// instead of only through whatever this machine happens to have.
    fn install_into(
        &self,
        name: &str,
        install: Install,
        home: &std::path::Path,
        workspace: &std::path::Path,
        kinds: &[ClientKind],
    ) -> (Vec<String>, Vec<String>) {
        if let Some(entry) = CATALOG.iter().find(|entry| entry.name == name)
            && let Some(blocker) = catalog_blocker(entry)
        {
            return (Vec::new(), vec![format!("{name}: {blocker}")]);
        }
        let registration = install.entry();
        let mut written = Vec::new();
        let mut failed = Vec::new();
        for kind in kinds {
            // The shared dispatch `mcp add` uses: Claude/OpenCode host CLIs,
            // Zed's JSONC writer, direct writers otherwise — with read-back
            // verification inside `add_named`.
            let status = crate::mcp::add_named(*kind, home, workspace, name, &registration, false);
            if status.ok && status.registered {
                written.push(format!("{} ({})", kind.name(), short_path(&status.path)));
            } else {
                failed.push(format!("{}: {}", kind.name(), status.detail));
            }
        }
        (written, failed)
    }

    /// The text `Enter` copies, with the sentence that says what happened.
    fn copy_target(&self) -> Option<(String, String)> {
        let name = self.rows().get(self.selected)?.clone();
        match self.tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    return None;
                }
                if let Some(rows) = self.local_hosts(&name) {
                    let configs: Vec<&str> = rows
                        .iter()
                        .filter_map(|row| self.host_path(&row.host))
                        .filter(|path| !path.is_empty())
                        .collect();
                    if !configs.is_empty() {
                        return Some((
                            configs.join("\n"),
                            format!("Config path copied for locally wired {name}."),
                        ));
                    }
                }
                if let Some(server) = self.agent_server(&name) {
                    return Some((
                        server
                            .url
                            .clone()
                            .or_else(|| server.command.clone())
                            .unwrap_or_default(),
                        format!("Endpoint copied for {name}."),
                    ));
                }
                let entry = CATALOG.iter().find(|e| e.name == name)?;
                match entry.setup {
                    Some(setup) => Some((
                        setup.to_string(),
                        format!(
                            "Setup copied for {name} — run it yourself; Memnoth does not install third-party servers."
                        ),
                    )),
                    None => Some((
                        entry.docs.to_string(),
                        format!("Docs URL copied for {name}."),
                    )),
                }
            }
            Tab::Hosts => Some((
                format!("mn mcp add --local --profile code --clients {name}"),
                format!("Command copied — run it in a terminal to finish linking {name}"),
            )),
            // Enter toggles the detail block here; there is no path or URL
            // behind a journal line for the clipboard to carry.
            Tab::Live => None,
        }
    }

    /// Enter on the Connect-host tab: actually register Memnoth with the
    /// selected host through `mcp::add` (local stdio), not a clipboard copy
    /// of the command. The outcome is set *after* the reload, which clears
    /// notes — reporting before it made every success vanish.
    fn connect_host_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to connect; this section is empty.".into());
            return;
        };
        if self.host_connect_state(&name) == "disabled" {
            self.toggle_enabled();
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no host can be connected.".into());
            return;
        };
        self.register_host(&name, &ctx, None);
    }

    fn register_host(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
    ) {
        let Some(kind) = ClientKind::from_name(name) else {
            self.note = Some(format!("{name} is not a host this build can write."));
            return;
        };
        let workspace = self.host_scope_workspace(ctx, name);
        let outcome = crate::mcp::add_local_to_client(
            ctx,
            kind,
            memnoth_capability::Profile::Code,
            workspace.as_deref(),
            false,
            home_override.clone(),
        );
        self.reload();
        self.reselect(name);
        match outcome {
            Ok(status) if status.ok && status.registered => {
                let scope = self.host_scope_label(name);
                let mut oc =
                    Outcome::done(format!("{name} connected · profile code · {scope} scope"))
                        .wrote(format!("{} ({})", status.client, short_path(&status.path)));
                if self.host_detected(name) == Some(false) {
                    oc = oc.skipped("host not detected on this machine — wrote its config anyway");
                }
                if let Some(hint) = ClientKind::from_name(name).map(|kind| kind.restart_hint()) {
                    oc = oc.skipped(format!("{hint} to load it"));
                }
                self.outcome = Some(oc);
                // A written entry is a claim, not a connection: verify it on
                // a worker thread, exactly as `v` does.
                if home_override.is_none() {
                    self.spawn_verify(name, ctx, None, true);
                }
            }
            Ok(status) => {
                self.outcome = Some(
                    Outcome::warn(format!("{name} was not connected"))
                        .failed(format!("{}: {}", status.client, status.detail)),
                );
            }
            Err(error) => {
                self.note = Some(format!("Could not connect {name}: {error:#}"));
            }
        }
    }

    /// Launch one host's verify handshake on a worker thread and park the
    /// receiver for the render drain, the same shape as the `d` probe.
    /// `quiet` keeps a just-written connect outcome on screen.
    fn spawn_verify(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
        quiet: bool,
    ) {
        if self.verify_rx.is_some() {
            if !quiet {
                self.note = Some("A verify is already running.".into());
            }
            return;
        }
        let Some(kind) = ClientKind::from_name(name) else {
            return;
        };
        let workspace = self.host_scope_workspace(ctx, name);
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.verify_rx = Some(rx);
        self.verifies.remove(name);
        if !quiet {
            self.note = Some(format!("Verifying {name}…"));
        }
        std::thread::spawn(move || {
            let _ = tx.send(crate::mcp::verify_host(
                &ctx,
                kind,
                workspace.as_deref(),
                home_override,
            ));
        });
    }

    /// `v` on the Connect-host tab: verify the selected host's written
    /// command answers an initialize and lists its tools.
    fn verify_host_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to verify; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no host can be verified.".into());
            return;
        };
        self.spawn_verify(&name, &ctx, None, false);
    }

    /// `x` on the Connect-host tab: remove only Memnoth's entry from this
    /// host (at the preferred scope, and at the other scope for a host that
    /// supports both, so a moved registration never strands a copy).
    fn disconnect_host_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to disconnect; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no host can be disconnected.".into());
            return;
        };
        self.disconnect_host(&name, &ctx, None);
    }

    fn disconnect_host(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
    ) {
        let Some(kind) = ClientKind::from_name(name) else {
            self.note = Some(format!("{name} is not a host this build can write."));
            return;
        };
        let home = home_override.clone().or_else(crate::mcp::clients::home_dir);
        // Every scope that actually holds the entry gets a removal; a scope
        // with no entry is not reported as a second, empty success.
        let mut scopes: Vec<Option<std::path::PathBuf>> =
            vec![self.host_scope_workspace(ctx, name)];
        if kind.supports_project_scope() {
            let other = if scopes[0].is_some() {
                None
            } else {
                Some(ctx.root.clone())
            };
            scopes.push(other);
        }
        let mut lines: Vec<(OutcomeMark, String)> = Vec::new();
        let mut removed_any = false;
        for workspace in scopes {
            let present = match &home {
                Some(home) => {
                    crate::mcp::clients::status_for_workspace(kind, home, workspace.as_deref(), "")
                        .registered
                }
                None => true,
            };
            if !present {
                continue;
            }
            match crate::mcp::remove_from_client(
                ctx,
                kind,
                workspace.as_deref(),
                home_override.clone(),
            ) {
                Ok(status) if status.ok && !status.registered => {
                    removed_any = true;
                    lines.push((
                        OutcomeMark::Wrote,
                        format!("{}: {}", status.client, status.detail),
                    ));
                }
                Ok(status) => lines.push((
                    OutcomeMark::Failed,
                    format!("{}: {}", status.client, status.detail),
                )),
                Err(error) => lines.push((OutcomeMark::Failed, format!("{name}: {error:#}"))),
            }
        }
        self.verifies.remove(name);
        self.reload();
        self.reselect(name);
        let restart = kind.restart_hint();
        let mut oc = if removed_any {
            Outcome::done(format!(
                "{name} disconnected — only its memnoth entry was removed"
            ))
            .skipped(format!("{restart} to unload it"))
        } else if lines.iter().any(|(mark, _)| *mark == OutcomeMark::Failed) {
            Outcome::warn(format!("{name} was not fully disconnected"))
        } else {
            Outcome::done(format!("{name} was not registered anywhere"))
        };
        for (mark, text) in lines {
            oc = match mark {
                OutcomeMark::Wrote => oc.wrote(text),
                OutcomeMark::Skipped => oc.skipped(text),
                OutcomeMark::Failed => oc.failed(text),
            };
        }
        self.outcome = Some(oc);
    }

    /// `s` on the Connect-host tab: move this host between project and user
    /// scope. Hosts with no project config file say so instead of toggling
    /// a label that changes nothing.
    fn toggle_host_scope_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to rescope; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so scope cannot be changed.".into());
            return;
        };
        self.toggle_host_scope(&name, &ctx, None);
    }

    fn toggle_host_scope(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
    ) {
        let Some(kind) = ClientKind::from_name(name) else {
            return;
        };
        if !kind.supports_project_scope() {
            self.note = Some(format!("global only for {name}"));
            return;
        }
        let was_project = self.host_project_pref(name);
        let home = home_override.clone().or_else(crate::mcp::clients::home_dir);
        let was_workspace: Option<std::path::PathBuf> = if was_project {
            Some(ctx.root.clone())
        } else {
            None
        };
        let registered_there = match &home {
            Some(home) => {
                crate::mcp::clients::status_for_workspace(kind, home, was_workspace.as_deref(), "")
                    .registered
            }
            None => false,
        };
        self.host_project_scope
            .insert(name.to_string(), !was_project);
        let now = self.host_scope_label(name);
        if !registered_there {
            self.reload();
            self.reselect(name);
            self.note = Some(format!(
                "{name} will connect at {now} scope — press enter to write it there"
            ));
            return;
        }
        // Registered at the old scope: move it — remove there, write here —
        // rather than flipping a preference the file on disk disagrees with.
        let removed = crate::mcp::remove_from_client(
            ctx,
            kind,
            was_workspace.as_deref(),
            home_override.clone(),
        );
        let now_workspace = self.host_scope_workspace(ctx, name);
        let written = crate::mcp::add_local_to_client(
            ctx,
            kind,
            memnoth_capability::Profile::Code,
            now_workspace.as_deref(),
            false,
            home_override.clone(),
        );
        self.verifies.remove(name);
        self.reload();
        self.reselect(name);
        let mut oc = match (&removed, &written) {
            (Ok(r), Ok(w)) if r.ok && w.ok && w.registered => {
                Outcome::done(format!("{name} moved to {now} scope · profile code"))
            }
            _ => Outcome::warn(format!("{name} did not fully move to {now} scope")),
        };
        if let Ok(status) = &removed {
            oc = oc.wrote(format!("removed: {}", short_path(&status.path)));
        }
        if let Ok(status) = &written {
            oc = if status.registered {
                oc.wrote(format!("wrote: {}", short_path(&status.path)))
            } else {
                oc.failed(format!("write: {}", status.detail))
            };
        }
        if let Err(error) = &written {
            oc = oc.failed(format!("write: {error:#}"));
        }
        self.outcome = Some(oc);
        if home_override.is_none() && written.is_ok_and(|status| status.ok && status.registered) {
            self.spawn_verify(name, ctx, None, true);
        }
    }

    /// `u` on Hosts: publish the selected host's full check to the MCP surface.
    fn upload_selected_host_check(&mut self, app: &mut App) {
        if self.know_rx.is_some() {
            self.note = Some("An MCP upload is already running.".into());
            return;
        }
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to upload; this section is empty.".into());
            return;
        };
        let Some(kind) = ClientKind::from_name(&name) else {
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no check can be uploaded.".into());
            return;
        };
        if !app.signed_in() {
            self.note = Some(
                "MCP upload needs cloud sign-in. Signing in now; press u again when ready.".into(),
            );
            crate::tui::start_login(app, &ctx);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.know_rx = Some(rx);
        self.note = Some(format!("Checking and uploading {name} to MCP…"));
        std::thread::spawn(move || {
            let result = crate::mcp::upload_host_check(&ctx, kind)
                .map(|receipt| {
                    (
                        format!("{name} uploaded to MCP"),
                        format!(
                            "{} · handshake {} · profile {}",
                            receipt.id, receipt.handshake.status, receipt.tool_profile
                        ),
                    )
                })
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `U` on Hosts: publish the full `/mcps` context snapshot (all hosts plus
    /// local server names/state) for the selected project scope.
    fn upload_context_snapshot(&mut self, app: &mut App) {
        if self.know_rx.is_some() {
            self.note = Some("An MCP upload is already running.".into());
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no MCP context can be uploaded.".into());
            return;
        };
        if !app.signed_in() {
            self.note = Some(
                "MCP upload needs cloud sign-in. Signing in now; press U again when ready.".into(),
            );
            crate::tui::start_login(app, &ctx);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.know_rx = Some(rx);
        self.note = Some("Uploading MCP context…".into());
        std::thread::spawn(move || {
            let result = crate::mcp::upload_context_snapshot(&ctx)
                .map(|snapshot| {
                    (
                        "MCP context uploaded".to_string(),
                        format!(
                            "{} hosts · {} servers · {} · {}",
                            snapshot.hosts.len(),
                            snapshot.servers.len(),
                            snapshot.project.as_deref().unwrap_or("org-wide"),
                            snapshot.id
                        ),
                    )
                })
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `A` on Hosts: pull web-queued MCP changes for this device, apply them
    /// locally and report results back to the MCP page.
    fn apply_remote_actions(&mut self, app: &mut App) {
        if self.know_rx.is_some() {
            self.note = Some("An MCP upload or apply is already running.".into());
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note =
                Some("No workspace context, so no queued MCP changes can be applied.".into());
            return;
        };
        if !app.signed_in() {
            self.note = Some("Applying web changes needs cloud sign-in.".into());
            crate::tui::start_login(app, &ctx);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.know_rx = Some(rx);
        self.note = Some("Applying MCP changes queued from the web…".into());
        std::thread::spawn(move || {
            let result = crate::mcp::apply_remote_actions(&ctx)
                .map(|report| {
                    let title = if report.applied == 0 && report.failed == 0 && report.skipped == 0
                    {
                        "No web MCP changes pending".to_string()
                    } else if report.applied == 0 && report.failed == 0 {
                        format!("MCP apply · {} pending for another project", report.skipped)
                    } else {
                        format!(
                            "MCP apply · {} applied · {} failed{}",
                            report.applied,
                            report.failed,
                            if report.skipped > 0 {
                                format!(" · {} for another project", report.skipped)
                            } else {
                                String::new()
                            }
                        )
                    };
                    let detail = report
                        .results
                        .iter()
                        .map(|row| {
                            format!(
                                "{} {} {}: {}",
                                if row.ok { "ok" } else { "failed" },
                                row.kind,
                                row.target,
                                row.detail
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" · ");
                    (
                        title,
                        if detail.is_empty() {
                            format!("device {}", report.device_key)
                        } else {
                            detail
                        },
                    )
                })
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `i` on the Connect-host tab: index this workspace in-process, on a
    /// worker thread, through the same `kg::index` the CLI verb calls.
    fn index_workspace_selected(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so nothing can be indexed.".into());
            return;
        };
        if self.index_rx.is_some() {
            self.note = Some("An index is already running.".into());
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.index_rx = Some(rx);
        self.note = Some("Indexing this workspace…".into());
        std::thread::spawn(move || {
            let result = crate::kg::index(&ctx, false, true, &mut |_| {})
                .map(|report| (report.files, report.symbols))
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `X` on the Servers tab: remove the selected server from the agent's
    /// own list, case-insensitively, reported after the reload.
    fn remove_agent_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to remove; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note =
                Some("No workspace context, so the agent's MCP list cannot be edited.".into());
            return;
        };
        let canonical = self
            .agent_server(&name)
            .map(|server| server.name.clone())
            .unwrap_or_else(|| name.clone());
        match crate::agent_mcp::remove_at(&crate::agent_mcp::path(&ctx), &canonical) {
            Ok(true) => {
                self.reload();
                self.outcome = Some(
                    Outcome::done(format!("{canonical} removed from the agent's list")).wrote(
                        short_path(&crate::agent_mcp::path(&ctx).display().to_string()),
                    ),
                );
            }
            Ok(false) => {
                self.reload();
                self.note = Some(format!("{canonical} is not on the agent's list."));
            }
            Err(error) => {
                self.note = Some(format!("{canonical}: could not remove it — {error:#}"));
            }
        }
    }

    /// `u`: the vendor page for the selected catalog entry.
    fn docs_target(&self) -> Option<String> {
        let name = self.rows().get(self.selected)?.clone();
        CATALOG
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.docs.to_string())
    }

    /// `p`: the config file the selected host row was read from.
    fn path_target(&self) -> Option<String> {
        let name = self.rows().get(self.selected)?.clone();
        self.host_path(&name)
            .filter(|path| !path.is_empty())
            .map(str::to_string)
    }

    /// `v`: verify the call-receipt chain stored beside this vault. The
    /// chain records this server's own `tools/call` dispatches, so the
    /// selected row does not filter it — the vault context resolves the
    /// path and the whole chain is checked.
    fn check_receipt_chain(&mut self) {
        self.clear_note();
        let Some(ctx) = self.ctx.clone() else {
            self.receipt_status = Some(ReceiptChainStatus::NoContext);
            return;
        };
        let Some(path) = receipt_chain_path(&ctx.vault_path) else {
            self.receipt_status = Some(ReceiptChainStatus::NoContext);
            return;
        };
        self.receipt_status = Some(verify_receipt_chain(&path));
    }

    /// `Space` switches the row's Enabled cell: a host's own enable flag on the
    /// Connect tab, and the agent's own list everywhere else, so one key means
    /// one thing on every tab.
    ///
    /// It writes only the field the host documents, never a second config, and
    /// never claims to start or stop a process: a running host is restarted by
    /// its owner, and the note says what was written so the claim is checkable.
    fn space(&mut self) {
        match self.tab {
            // On Live, space is the follow toggle the footer promises.
            Tab::Live => self.live.toggle_pause(),
            Tab::Hosts => self.toggle_enabled(),
            Tab::Servers => {
                if self.install_name.is_some() {
                    self.toggle_install_target();
                    return;
                }
                let Some(name) = self.rows().get(self.selected).cloned() else {
                    self.note = Some("Nothing here to switch; this section is empty.".into());
                    return;
                };
                self.toggle_agent_switch(&name);
            }
        }
    }

    fn toggle_install_target(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            return;
        };
        let Some(kind) = ClientKind::from_name(&name) else {
            return;
        };
        if let Some(index) = self
            .install_targets
            .iter()
            .position(|target| *target == kind)
        {
            self.install_targets.remove(index);
        } else {
            self.install_targets.push(kind);
        }
        self.note = Some(format!(
            "Targets: {}",
            if self.install_targets.is_empty() {
                "none checked".to_string()
            } else {
                self.install_targets
                    .iter()
                    .map(|kind| kind.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
    }

    /// Move the selection by `delta` rows, wrapping, and drop the note that
    /// described the row it was on.
    fn step(&mut self, delta: isize) {
        // The Live stream does not wrap and scrolling up pauses following;
        // both facts live in `LiveState`, so the shared wrap-around walk
        // steps aside for this tab.
        if self.tab == Tab::Live {
            self.clear_note();
            self.live.move_by(delta);
            return;
        }
        let len = self.rows().len();
        self.clear_note();
        self.selected = if len == 0 {
            0
        } else {
            (self.selected as isize + delta).rem_euclid(len as isize) as usize
        };
    }

    /// Scroll the key page, clamped to the content the last frame measured.
    fn scroll_help(&mut self, delta: isize) {
        let max = self.help_max_scroll as isize;
        self.help_scroll = (self.help_scroll as isize + delta).clamp(0, max) as u16;
    }

    /// Whether a token is available, derived from the state rather than
    /// stored beside it: the environment read and a mint here are two doors
    /// to the same fact, and a second bool is how they drifted apart.
    #[cfg(test)]
    fn token_present(&self) -> bool {
        self.token_state.is_present()
    }

    /// Apply one finished mint. Pure: the worker, the channel and the login
    /// chaining all live elsewhere, so the three answers (minted, no
    /// credits, anything else) can be asserted without a network.
    fn apply_mint_result(
        &mut self,
        result: Result<memnoth_cloud_client::McpTokenResponse, memnoth_cloud_client::CloudError>,
    ) {
        match result {
            Ok(response) => {
                if !response.endpoint.is_empty() {
                    self.endpoint = response.endpoint.clone();
                }
                self.token_state = TokenState::Ready {
                    expires_hhmm: expiry_hhmm(&response.expires_at),
                    token: response.token,
                    endpoint: response.endpoint,
                };
            }
            Err(memnoth_cloud_client::CloudError::CreditsExhausted(_)) => {
                self.token_state = TokenState::Failed(format!(
                    "no credits — top up at {}",
                    credits_topup_url(&self.endpoint)
                ));
            }
            Err(error) => {
                let first = error
                    .to_string()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let first = if first.is_empty() {
                    "mint failed".to_string()
                } else {
                    first
                };
                self.token_state =
                    TokenState::Failed(format!("{} · press g to retry", truncate(&first, 56)));
            }
        }
    }

    /// Ask for a hosted token: mint it now when signed in, or start the
    /// device sign-in and let its success site start the mint. `g` is the
    /// key (`t` already switches host configs on the Catalog tab); the
    /// `[get token]` span is the same ask for a mouse.
    fn request_token(&mut self, app: &mut App) {
        match &self.token_state {
            TokenState::Ready { .. } => {
                self.note = Some("A hosted MCP token is already set on this screen.".into());
                return;
            }
            TokenState::Minting => {
                self.note = Some("Minting a hosted MCP token…".into());
                return;
            }
            TokenState::Missing | TokenState::Failed(_) => {}
        }
        self.token_state = TokenState::Minting;
        if app.signed_in() {
            if app.start_mcp_token_mint() || app.mcp_token_inflight {
                self.note = Some("Minting a hosted MCP token…".into());
            } else {
                self.token_state =
                    TokenState::Failed("could not start mint · press g to retry".into());
            }
            return;
        }
        app.mint_token_after_login = true;
        if app.login_busy {
            self.note = Some("Sign-in already in progress — the token follows it.".into());
        } else if let Some(ctx) = self.ctx.clone().or_else(|| app.ctx.clone()) {
            crate::tui::start_login(app, &ctx);
            self.note = Some("Sign in to mint a hosted MCP token…".into());
        } else {
            self.note = Some("Press g again after signing in with /login.".into());
        }
    }

    /// The endpoint and token state in one sentence, used by tests and the
    /// Wired-era detail assertions.
    #[cfg(test)]
    fn endpoint_line(&self) -> String {
        let endpoint = if self.endpoint.is_empty() {
            "no endpoint configured"
        } else {
            self.endpoint.as_str()
        };
        let token = match &self.token_state {
            TokenState::Ready { expires_hhmm, .. } if !expires_hhmm.is_empty() => {
                format!("token set · expires {expires_hhmm}")
            }
            TokenState::Ready { .. } => "token set".to_string(),
            TokenState::Minting => "minting…".to_string(),
            TokenState::Failed(message) => message.clone(),
            TokenState::Missing => "no token".to_string(),
        };
        format!("{endpoint} · {token}")
    }

    /// Point the Live reader at the journal the MCP server writes. Called
    /// on open, before the first poll; a state that already tails a
    /// directory keeps its retained window and offsets.
    fn ensure_live_dir(&mut self) {
        if self.live.dir().is_none()
            && let Some(dir) = live_journal_dir()
        {
            self.live = LiveState::new(dir);
        }
    }

    fn copy(&mut self, app: &mut App) {
        let Some((text, message)) = self.copy_target() else {
            // Enter on an empty list did nothing at all, with no way to tell
            // the key from a dead screen.
            self.note =
                Some("Nothing here to copy. This section is empty; tab switches section.".into());
            return;
        };
        match crate::auth::copy_to_clipboard(&text) {
            Ok(()) => app.notify(message, std::time::Duration::from_secs(4)),
            Err(error) => self.note = Some(format!("{text}\nClipboard unavailable: {error}")),
        }
    }

    /// The Live tab body: statistics strip, client chips, the tail-ordered
    /// stream (oldest at top, newest at the bottom), the detail block, and
    /// the keys this tab actually answers. Statistics are computed over the
    /// retained window, not the filtered view, so filtering to one client
    /// never makes the totals pretend the other traffic vanished.
    #[allow(clippy::too_many_arguments)]
    fn render_live(
        &mut self,
        frame: &mut Frame,
        stats_area: Rect,
        chips_area: Rect,
        list_chunk: Rect,
        rule_area: Rect,
        detail_area: Rect,
        footer_area: Rect,
        plain: bool,
    ) {
        let t = tokens();
        self.toggle_zone = None;
        self.chip_zones.clear();

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or(0);
        let offset_secs = chrono::Local::now().offset().local_minus_utc();

        // Statistics strip, over the retained window.
        let (spark, requests, hosts, errors, avg_ms, paused) = {
            let events = self.live.events();
            (
                live::sparkline(events, now_ms),
                live::requests_per_minute(events, now_ms),
                live::host_count(events),
                live::error_count(events),
                live::avg_latency_ms(events).round() as u64,
                !self.live.is_following(),
            )
        };
        let mut stats = format!(
            "{spark}  req/min {requests} · hosts {hosts} · errors {errors} · avg {avg_ms}ms"
        );
        if paused {
            stats.push_str(" · paused");
        }
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate(&stats, stats_area.width as usize),
                Style::default().fg(t.text),
            ))),
            stats_area,
        );

        // Client chips: All first, then one per named client. The selected
        // chip is marked in ink and, in plain mode, by a `>` — colour alone
        // is not a selection a screen reader can use.
        let active_filter = self.live.filter().map(str::to_string);
        let mut chip_spans = vec![Span::raw(" ")];
        let mut used: u16 = 1;
        for (filter, count) in self.live.chips() {
            let selected = filter == active_filter;
            let label = format!("[{} {}]", filter.as_deref().unwrap_or("All"), count);
            let marker_width = if plain && selected { 2 } else { 0 };
            let width = label.chars().count() as u16 + marker_width;
            if used + width > chips_area.width {
                break;
            }
            self.chip_zones.push((
                chips_area.y,
                chips_area.x + used,
                chips_area.x + used + width,
                filter.clone(),
            ));
            if plain && selected {
                chip_spans.push(Span::styled("> ", Style::default().fg(t.accent)));
            }
            let style = if selected {
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(t.muted)
            };
            chip_spans.push(Span::styled(label, style));
            chip_spans.push(Span::raw(" "));
            used += width + 1;
        }
        frame.render_widget(Paragraph::new(Line::from(chip_spans)), chips_area);

        // The stream, newest at the bottom. Rows are materialised as owned
        // text first so the scroll bookkeeping can borrow freely below.
        let list_area = Rect::new(
            list_chunk.x,
            list_chunk.y,
            list_chunk.width.saturating_sub(1),
            list_chunk.height,
        );
        let scroll_area = Rect::new(
            list_chunk.x + list_chunk.width.saturating_sub(1),
            list_chunk.y,
            1,
            list_chunk.height,
        );
        let selected = self.live.selected();
        let rows: Vec<(String, bool, bool)> = self
            .live
            .filtered()
            .iter()
            .enumerate()
            .map(|(index, event)| {
                (
                    live::row_text(event, offset_secs),
                    index == selected,
                    !event.status.is_ok(),
                )
            })
            .collect();
        let mut lines = Vec::new();
        if rows.is_empty() {
            let message = self.live.empty_message().unwrap_or_else(|| {
                "No MCP traffic yet — connect a host in the Hosts tab.".to_string()
            });
            lines.push(Line::from(Span::styled(
                format!(
                    "  {}",
                    truncate(&message, (list_area.width as usize).saturating_sub(2))
                ),
                Style::default().fg(t.muted),
            )));
        }
        for (text, is_selected, is_error) in &rows {
            let marker = if *is_selected {
                if plain { "> " } else { "▸ " }
            } else {
                "  "
            };
            let style = if *is_selected {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else if *is_error {
                Style::default().fg(t.error)
            } else {
                Style::default().fg(t.text)
            };
            lines.push(Line::from(vec![
                Span::styled(
                    marker,
                    Style::default()
                        .fg(if *is_selected { t.accent } else { t.muted })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate(text, (list_area.width as usize).saturating_sub(2)),
                    style,
                ),
            ]));
        }
        let view_height = list_area.height as usize;
        let offset = if rows.len() <= view_height {
            0
        } else {
            selected
                .saturating_sub(view_height.saturating_sub(1))
                .min(rows.len() - view_height)
        };
        self.list_offset = offset as u16;
        if lines.is_empty() {
            lines.push(Line::from(""));
        }
        frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), list_area);
        if view_height > 0 && rows.len() > view_height {
            let mut state = ScrollbarState::new(rows.len())
                .position(offset)
                .viewport_content_length(view_height);
            let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .end_symbol(Some("▼"))
                .track_symbol(Some("│"))
                .thumb_symbol("█")
                .thumb_style(Style::default().fg(t.accent))
                .track_style(Style::default().fg(t.border))
                .begin_style(Style::default().fg(t.muted))
                .end_style(Style::default().fg(t.muted));
            frame.render_stateful_widget(scrollbar, scroll_area, &mut state);
        }

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(rule_area.width as usize),
                Style::default().fg(t.border),
            ))),
            rule_area,
        );

        // Detail block, only when Enter opened it. Values ride along only
        // after `v`; a null preview then reads `values hidden by server`.
        let detail_lines: Vec<Line<'static>> = if self.live.detail_open() {
            match self.live.selected_event() {
                Some(event) => {
                    let fields = live::detail_fields(event, self.live.values_visible());
                    let label_width = fields
                        .iter()
                        .map(|(label, _)| label.chars().count())
                        .max()
                        .unwrap_or(8)
                        .max(8);
                    fields
                        .into_iter()
                        .map(|(label, value)| {
                            let value_width =
                                (detail_area.width as usize).saturating_sub(label_width + 2);
                            Line::from(vec![
                                Span::styled(
                                    format!("{label:<label_width$}"),
                                    Style::default().fg(t.muted),
                                ),
                                Span::raw("  "),
                                Span::styled(
                                    truncate(&value, value_width),
                                    Style::default().fg(t.text),
                                ),
                            ])
                        })
                        .collect()
                }
                None => vec![Line::from(Span::styled(
                    self.live.empty_message().unwrap_or_else(|| {
                        "No MCP traffic yet — connect a host in the Hosts tab.".to_string()
                    }),
                    Style::default().fg(t.muted),
                ))],
            }
        } else {
            vec![Line::from(Span::styled(
                "enter detail · v values",
                Style::default().fg(t.muted),
            ))]
        };
        frame.render_widget(Paragraph::new(detail_lines), detail_area);

        let get_hint =
            if self.token_state.wants_token() || matches!(self.token_state, TokenState::Minting) {
                " · g get token"
            } else {
                ""
            };
        let footer = if plain {
            format!(
                "up/down select · end follow · space pause · enter detail · v values{get_hint} · esc close"
            )
        } else {
            format!(
                "↑↓ select · end follow · space pause · enter detail · v values{get_hint} · esc close"
            )
        };
        frame.render_widget(
            Paragraph::new(footer)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Center),
            footer_area,
        );
    }
}

impl Overlay for McpsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Mcps
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.selected = 0;
        self.tab = Tab::Hosts;
        self.query.clear();
        self.searching = false;
        self.server_filter = ServerFilter::All;
        self.install_name = None;
        self.install_targets.clear();
        self.clear_note();
        self.show_help = false;
        self.live.reset_view();
    }

    fn on_open(&mut self, app: &mut App) {
        self.ctx = app.ctx.clone();
        self.ensure_live_dir();
        self.reload();
        // A mint that finished while this screen was closed was parked on
        // the app; opening is where it lands, after the reload above has
        // had its say about the environment token.
        if let Some(minted) = app.pending_mcp_token.take() {
            self.apply_mint_result(minted.result);
        }
        if self.tab == Tab::Live {
            self.live.poll();
        }
    }

    fn on_tick(&mut self, app: &mut App) {
        // The run loop ticks open overlays every poll pass (the keyboard
        // poll times out at 150ms idle / 80ms animating, see `tui::run`),
        // so the journal tail refreshes without anyone pressing a key.
        // `handle_key` polls as well, which keeps the stream current on
        // the very keypress that acts on it.
        if self.tab == Tab::Live {
            self.live.poll();
        }
        // A finished mint parks on the app (the run loop drained it there);
        // an open screen collects it here, a closed one on its next open.
        if let Some(minted) = app.pending_mcp_token.take() {
            self.apply_mint_result(minted.result);
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        if self.tab == Tab::Live {
            // Every key first tails the journal, so an arrow acts on the
            // newest stream rather than the one from the last frame.
            self.live.poll();
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('?') if !ctrl && !self.searching => {
                self.show_help = !self.show_help;
                self.help_scroll = 0;
                OverlayAction::None
            }
            KeyCode::Esc => {
                if self.show_help {
                    self.show_help = false;
                    self.help_scroll = 0;
                } else if self.tab == Tab::Servers && self.install_name.is_some() {
                    self.cancel_install_picker();
                } else if self.tab == Tab::Hosts && self.note.is_some()
                    || self.outcome.is_some()
                    || self.receipt_status.is_some()
                {
                    // Undo the last thing that changed before closing the
                    // screen: esc dismisses a note, the second press closes.
                    self.clear_note();
                } else if self.searching {
                    self.searching = false;
                    self.query.clear();
                    self.selected = 0;
                } else if self.tab == Tab::Live && self.live.detail_open() {
                    // Esc folds the detail block first; the next press
                    // closes the screen, as the footer says.
                    self.live.close_detail();
                } else {
                    return OverlayAction::Close;
                }
                OverlayAction::None
            }
            KeyCode::Tab | KeyCode::Right if !self.searching => {
                if self.install_name.is_some() {
                    self.cancel_install_picker();
                }
                self.tab = self.tab.next(1);
                self.selected = 0;
                self.clear_note();
                if self.tab == Tab::Live {
                    self.live.poll();
                }
                OverlayAction::None
            }
            KeyCode::BackTab | KeyCode::Left if !self.searching => {
                if self.install_name.is_some() {
                    self.cancel_install_picker();
                }
                self.tab = self.tab.next(-1);
                self.selected = 0;
                self.clear_note();
                if self.tab == Tab::Live {
                    self.live.poll();
                }
                OverlayAction::None
            }
            KeyCode::Char(' ') if !ctrl && !self.searching => {
                self.space();
                OverlayAction::None
            }
            KeyCode::Char('/') if !ctrl && !self.searching => {
                self.searching = true;
                self.query.clear();
                self.selected = 0;
                self.clear_note();
                OverlayAction::None
            }
            KeyCode::Char(ch) if self.searching && !ctrl => {
                self.query.push(ch);
                self.selected = 0;
                self.clear_note();
                OverlayAction::None
            }
            KeyCode::Backspace if self.searching => {
                self.query.pop();
                self.selected = 0;
                self.clear_note();
                OverlayAction::None
            }
            KeyCode::Enter if self.searching => {
                self.searching = false;
                OverlayAction::None
            }
            KeyCode::Enter => {
                if self.tab == Tab::Live {
                    self.live.toggle_detail();
                } else if self.tab == Tab::Hosts {
                    self.connect_host_selected();
                } else if self.tab == Tab::Servers && self.install_name.is_some() {
                    self.finish_install_picker();
                } else if !(self.tab == Tab::Servers && self.start_install_picker()) {
                    self.copy(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('u') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.upload_selected_host_check(app);
                } else if let Some(url) = self.docs_target() {
                    match crate::auth::copy_to_clipboard(&url) {
                        Ok(()) => app.notify(
                            format!("Documentation URL copied: {url}"),
                            std::time::Duration::from_secs(4),
                        ),
                        Err(error) => {
                            self.note = Some(format!("{url}\nClipboard unavailable: {error}"))
                        }
                    }
                } else {
                    self.note = Some("The selected row has no documentation URL.".into());
                }
                OverlayAction::None
            }
            KeyCode::Char('U') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.upload_context_snapshot(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('A') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.apply_remote_actions(app);
                }
                OverlayAction::None
            }
            KeyCode::Char('t') if !ctrl && !self.searching => {
                // The Servers tab's Enabled column is the agent's switch, so
                // the hosts' own flags need their own key.
                if self.tab == Tab::Servers {
                    if self.install_name.is_some() {
                        return OverlayAction::None;
                    }
                    let name = self.rows().get(self.selected).cloned();
                    match name {
                        Some(name) if self.local_hosts(&name).is_some() => {
                            self.toggle_local(&name);
                        }
                        Some(name) => {
                            self.note = Some(format!(
                                "{name} is not in a host config yet. Enter chooses hosts to install it there."
                            ));
                        }
                        None => {
                            self.note =
                                Some("Nothing here to switch; this section is empty.".into());
                        }
                    }
                } else {
                    self.note = Some("t switches host configs on the Servers tab.".into());
                }
                OverlayAction::None
            }
            KeyCode::Char('f') if !ctrl && !self.searching => {
                if self.tab == Tab::Servers && self.install_name.is_none() {
                    self.server_filter = self.server_filter.next(1);
                    self.selected = 0;
                    self.clear_note();
                    self.note = Some(format!("Servers source: {}", self.server_filter.label()));
                }
                OverlayAction::None
            }
            KeyCode::Char('g') if !ctrl && !self.searching => {
                // `t` already means the host switch above, so the hosted
                // token's key is the other half of its own name: get token.
                self.request_token(app);
                OverlayAction::None
            }
            KeyCode::Char('p') if !ctrl && !self.searching => {
                if let Some(path) = self.path_target() {
                    match crate::auth::copy_to_clipboard(&path) {
                        Ok(()) => app.notify(
                            format!("Config path copied: {path}"),
                            std::time::Duration::from_secs(4),
                        ),
                        Err(error) => {
                            self.note = Some(format!("{path}\nClipboard unavailable: {error}"))
                        }
                    }
                } else {
                    self.note = Some("The selected row has no config path.".into());
                }
                OverlayAction::None
            }
            KeyCode::Up | KeyCode::Char('k') if !ctrl => {
                if self.show_help {
                    self.scroll_help(-1);
                } else {
                    self.step(-1);
                }
                OverlayAction::None
            }
            KeyCode::Down | KeyCode::Char('j') if !ctrl => {
                if self.show_help {
                    self.scroll_help(1);
                } else {
                    self.step(1);
                }
                OverlayAction::None
            }
            KeyCode::PageUp => {
                if self.show_help {
                    self.scroll_help(-8);
                } else {
                    self.step(-8);
                }
                OverlayAction::None
            }
            KeyCode::PageDown => {
                if self.show_help {
                    self.scroll_help(8);
                } else {
                    self.step(8);
                }
                OverlayAction::None
            }
            KeyCode::Home => {
                if self.show_help {
                    self.help_scroll = 0;
                } else if self.tab == Tab::Live {
                    self.clear_note();
                    self.live.jump_home();
                } else {
                    self.clear_note();
                    self.selected = 0;
                }
                OverlayAction::None
            }
            KeyCode::End => {
                if self.show_help {
                    self.help_scroll = self.help_max_scroll;
                } else if self.tab == Tab::Live {
                    self.clear_note();
                    self.live.jump_end();
                } else {
                    self.clear_note();
                    self.selected = self.rows().len().saturating_sub(1);
                }
                OverlayAction::None
            }
            KeyCode::Char('d') if !ctrl && !self.searching => {
                if let Some(ctx) = self.ctx.clone() {
                    let (tx, rx) = mpsc::channel();
                    self.probe_rx = Some(rx);
                    self.note = Some("Probing registered hosts on this machine…".into());
                    std::thread::spawn(move || {
                        let _ = tx.send(crate::mcp::probe_host_launches(&ctx));
                    });
                } else {
                    self.note = Some("No session context: cannot probe hosts.".into());
                }
                OverlayAction::None
            }
            KeyCode::Char('v') if !ctrl && !self.searching => {
                // On Live, v is the footer’s values toggle; on Connect host
                // it verifies the selected host's handshake; everywhere else
                // it keeps its receipt-chain meaning.
                if self.tab == Tab::Live {
                    self.live.toggle_values();
                } else if self.tab == Tab::Hosts {
                    self.verify_host_selected();
                } else {
                    self.check_receipt_chain();
                }
                OverlayAction::None
            }
            KeyCode::Char('x') if !ctrl && !self.searching => {
                match self.tab {
                    Tab::Hosts => self.disconnect_host_selected(),
                    Tab::Servers => {
                        if self.install_name.is_some() {
                            self.cancel_install_picker();
                        } else {
                            let selected = self.rows().get(self.selected).cloned();
                            if selected
                                .as_deref()
                                .is_some_and(|name| self.agent_server(name).is_some())
                            {
                                self.remove_agent_selected();
                            } else {
                                self.note = Some(
                                    "Only the agent's own copy can be removed here; Hosts x disconnects a coding agent.".into(),
                                );
                            }
                        }
                    }
                    Tab::Live => {}
                }
                OverlayAction::None
            }
            KeyCode::Char('s') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.toggle_host_scope_selected();
                }
                OverlayAction::None
            }
            KeyCode::Char('i') if !ctrl && !self.searching => {
                if self.tab == Tab::Hosts {
                    self.index_workspace_selected();
                }
                OverlayAction::None
            }
            KeyCode::Char('c') if !ctrl && !self.searching => {
                // The Live tab’s filter cycle (the chips are also clickable).
                if self.tab == Tab::Live {
                    self.live.cycle_filter();
                }
                OverlayAction::None
            }
            KeyCode::Char('X') if !ctrl && !self.searching => {
                match self.tab {
                    Tab::Hosts => self.disconnect_host_selected(),
                    Tab::Servers => {
                        if self.install_name.is_none()
                            && self
                                .rows()
                                .get(self.selected)
                                .cloned()
                                .is_some_and(|name| self.agent_server(&name).is_some())
                        {
                            self.remove_agent_selected();
                        }
                    }
                    // A journal line is a record, not a registration.
                    Tab::Live => {}
                }
                OverlayAction::None
            }
            KeyCode::Char('r') if !ctrl && !self.searching => {
                if self.reload() {
                    self.note = Some("Re-read host configs on this machine.".into());
                }
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    /// The same work the keys do: the wheel moves the selection, a click on a
    /// tab switches section, and a click on a row selects it.
    fn handle_mouse(&mut self, mouse: MouseEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                if self.show_help {
                    self.scroll_help(-1);
                } else {
                    self.step(-1);
                }
            }
            MouseEventKind::ScrollDown => {
                if self.show_help {
                    self.scroll_help(1);
                } else {
                    self.step(1);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if self.token_zone.is_some_and(|(y, start, end)| {
                    mouse.row == y && mouse.column >= start && mouse.column < end
                }) {
                    self.request_token(app);
                    return OverlayAction::None;
                }
                if mouse.row == self.tabs_area.y
                    && let Some((_, _, tab)) = self
                        .tab_zones
                        .iter()
                        .find(|(start, end, _)| mouse.column >= *start && mouse.column < *end)
                        .copied()
                {
                    self.tab = tab;
                    self.selected = 0;
                    self.clear_note();
                    self.show_help = false;
                    if self.tab == Tab::Live {
                        self.live.poll();
                    }
                    return OverlayAction::None;
                }
                if self.tab == Tab::Live
                    && let Some((_, _, _, filter)) = self
                        .chip_zones
                        .iter()
                        .find(|(y, start, end, _)| {
                            mouse.row == *y && mouse.column >= *start && mouse.column < *end
                        })
                        .cloned()
                {
                    self.live.set_filter(filter);
                    return OverlayAction::None;
                }
                if mouse.row >= self.rows_area.y
                    && mouse.row < self.rows_area.bottom()
                    && mouse.column >= self.rows_area.x
                    && mouse.column < self.rows_area.right()
                {
                    let row_height = self.row_height.max(1) as usize;
                    let raw_line =
                        self.list_offset as usize + (mouse.row - self.rows_area.y) as usize;
                    let line = raw_line / row_height;
                    let index = match self.list_entries().get(line) {
                        Some(ListEntry::Row(index)) => Some(*index),
                        // A click on a group rule selects nothing: the rule is
                        // not a server.
                        _ => None,
                    };
                    if let Some(index) = index {
                        if self.tab == Tab::Live {
                            self.live.select(index);
                            self.clear_note();
                            return OverlayAction::None;
                        }
                        let on_switch = self.toggle_zone.is_some_and(|(start, end)| {
                            mouse.column >= start && mouse.column < end
                        });
                        self.selected = index;
                        self.clear_note();
                        if on_switch {
                            self.space();
                        }
                    }
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        if let Some(rx) = self.know_rx.take() {
            match rx.try_recv() {
                Ok(Ok((title, detail))) => {
                    self.note = None;
                    self.know_last = Some(detail.clone());
                    self.outcome = Some(Outcome::done(title).wrote(detail));
                }
                Ok(Err(error)) => {
                    self.note = None;
                    self.outcome = Some(
                        Outcome::warn("MCP upload failed")
                            .failed(error.chars().take(240).collect::<String>()),
                    );
                }
                Err(TryRecvError::Empty) => self.know_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("MCP upload ended without a result.".into());
                }
            }
        }
        if let Some(rx) = self.probe_rx.take() {
            match rx.try_recv() {
                Ok(rows) => {
                    let count = rows.len();
                    self.probes = rows
                        .into_iter()
                        .map(|row| (row.client.clone(), row))
                        .collect();
                    self.note = Some(format!(
                        "Probed {count} host registration(s) · d refreshes."
                    ));
                }
                Err(TryRecvError::Empty) => self.probe_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("Host probe ended without a result.".into());
                }
            }
        }
        if let Some(rx) = self.verify_rx.take() {
            match rx.try_recv() {
                Ok(verify) => {
                    let text = verify_status_text(&verify, env!("CARGO_PKG_VERSION"));
                    self.note = Some(format!("{}: {text}", verify.client));
                    self.verifies.insert(verify.client.clone(), verify);
                }
                Err(TryRecvError::Empty) => self.verify_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("Host verify ended without a result.".into());
                }
            }
        }
        if let Some(rx) = self.index_rx.take() {
            match rx.try_recv() {
                Ok(Ok((files, symbols))) => {
                    let line = format!("indexed {files} files · {symbols} symbols");
                    self.graph_line = Some(line.clone());
                    self.note = Some(line);
                }
                Ok(Err(error)) => {
                    let first = error.lines().next().unwrap_or("index failed").trim();
                    let clipped: String = first.chars().take(120).collect();
                    self.note = Some(format!("index failed: {clipped}"));
                }
                Err(TryRecvError::Empty) => self.index_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.note = Some("Index ended without a result.".into());
                }
            }
        }
        // Rebuilt by the endpoint row below; clearing here keeps the help
        // page and the too-small notice from honouring a stale click span.
        self.token_zone = None;
        if area.width < 60 || area.height < 20 {
            let message = vec![
                Line::from("Terminal too small for /mcps."),
                Line::from("Resize to at least 60×20; esc closes."),
            ];
            crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
            frame.render_widget(
                Paragraph::new(message)
                    .alignment(Alignment::Center)
                    .wrap(Wrap { trim: true })
                    .style(Style::default().fg(tokens().muted)),
                area,
            );
            return;
        }
        let t = tokens();
        let plain = !matches!(app.screen_reader, ScreenReaderMode::Off);
        let width = (area.width * 88 / 100).clamp(48, area.width);
        let height = (area.height * 84 / 100).clamp(20, area.height);
        let popup = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        crate::tui::theme::clear_with(frame, popup, crate::tui::theme::tokens().surface);
        frame.render_widget(
            ratatui::widgets::Block::default()
                .style(Style::default().bg(t.surface))
                .borders(ratatui::widgets::Borders::ALL)
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::default().fg(t.border))
                .title(Line::from(vec![
                    Span::styled(
                        " MCP ",
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("servers & hosts ", Style::default().fg(t.muted)),
                ])),
            popup,
        );
        let inner = Rect::new(
            popup.x + 2,
            popup.y + 1,
            popup.width.saturating_sub(4),
            popup.height.saturating_sub(2),
        );
        if inner.height < 13 {
            return;
        }
        // The key page owns the whole panel. Every key in a fixed nine-row box
        // could never show its last line.
        if self.show_help {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        "keys",
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled("  every key /mcps answers", Style::default().fg(t.muted)),
                ])),
                Rect::new(inner.x, inner.y, inner.width, 1),
            );
            let mut help_lines = Vec::new();
            for (key, action) in self.help_text() {
                let action_width = (inner.width as usize).saturating_sub(14).max(10);
                for (index, text) in wrap_text(action, action_width).into_iter().enumerate() {
                    let mut spans = Vec::new();
                    spans.push(Span::styled(
                        if index == 0 {
                            format!("{key:<12}")
                        } else {
                            " ".repeat(12)
                        },
                        Style::default().fg(t.accent),
                    ));
                    spans.push(Span::styled(text, Style::default().fg(t.text)));
                    help_lines.push(Line::from(spans));
                }
            }
            let body = Rect::new(
                inner.x,
                inner.y + 2,
                inner.width,
                inner.height.saturating_sub(4),
            );
            self.help_max_scroll = (help_lines.len() as u16).saturating_sub(body.height);
            self.help_scroll = self.help_scroll.min(self.help_max_scroll);
            frame.render_widget(
                Paragraph::new(help_lines).scroll((self.help_scroll, 0)),
                body,
            );
            let help_footer = if self.help_max_scroll > 0 {
                "↑↓ pgup/pgdn scroll   ? or esc closes"
            } else {
                "? or esc closes"
            };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    help_footer,
                    Style::default().fg(t.muted),
                )))
                .alignment(Alignment::Center),
                Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
            );
            return;
        }
        // Six fixed rows (tabs, endpoint, context, headings, rule, footer),
        // a four-row floor for the list, and a deliberately small block for
        // the selected entry: the list is what this screen is for, and a
        // 12-line detail panel used to leave only four visible servers.
        let detail_height = (inner.height as usize).saturating_sub(9).clamp(5, 10) as u16;
        let [
            tabs_area,
            endpoint_area,
            context_area,
            headings_area,
            list_chunk,
            rule_area,
            detail_area,
            footer_area,
        ] = Layout::vertical([
            Constraint::Length(1),             // tabs and position
            Constraint::Length(1),             // endpoint and token
            Constraint::Length(1),             // context, filter
            Constraint::Length(1),             // column headings
            Constraint::Min(4),                // rows
            Constraint::Length(1),             // rule
            Constraint::Length(detail_height), // selected entry
            Constraint::Length(1),             // footer
        ])
        .areas(inner);
        self.tabs_area = tabs_area;
        self.rows_area = list_chunk;
        self.tab_zones.clear();

        // The active tab is bold, underlined, and carries its count. In plain
        // mode it also gets an ASCII marker, because colour is not a signal a
        // screen reader can use.
        let rows = self.rows();
        let position = if self.tab == Tab::Live {
            // The Live selection lives in `LiveState`, indexed into the
            // filtered view; the shared index belongs to the other tabs.
            let shown = self.live.filtered_len();
            if shown == 0 {
                "0/0".to_string()
            } else {
                format!("{}/{}", self.live.selected() + 1, shown)
            }
        } else if rows.is_empty() {
            "0/0".to_string()
        } else {
            format!("{}/{}", self.selected + 1, rows.len())
        };
        let [tab_row, tab_position] =
            Layout::horizontal([Constraint::Min(30), Constraint::Length(9)]).areas(tabs_area);
        let mut tabs = Vec::new();
        let mut zones = Vec::new();
        let mut used: u16 = 0;
        for (index, tab) in Tab::ALL.into_iter().enumerate() {
            let active = tab == self.tab;
            let style = if active {
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(t.muted)
            };
            let count_style = if active {
                Style::default().fg(t.accent)
            } else {
                Style::default().fg(t.muted)
            };
            if index > 0 {
                tabs.push(Span::raw("   "));
                used += 3;
            }
            let marker = active && plain;
            let count = self.rows_for(tab).len();
            let width = tab.label().chars().count() as u16
                + 1
                + count.to_string().len() as u16
                + if marker { 2 } else { 0 };
            // A click anywhere on the label or its count switches section.
            zones.push((tab_row.x + used, tab_row.x + used + width, tab));
            if marker {
                tabs.push(Span::styled("> ", count_style));
            }
            tabs.push(Span::styled(tab.label(), style));
            tabs.push(Span::styled(format!(" {count}"), count_style));
            used += width;
        }
        self.tab_zones = zones;
        frame.render_widget(Paragraph::new(Line::from(tabs)), tab_row);
        frame.render_widget(
            Paragraph::new(position)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Right),
            tab_position,
        );

        // The hosted endpoint is only a Hosts-tab line: it used to shout on
        // every tab even when the person was there to wire a local stdio
        // server. With no token the line carries the ask itself.
        if self.tab == Tab::Hosts {
            let endpoint_text = if self.endpoint.is_empty() {
                "—".to_string()
            } else {
                self.endpoint.clone()
            };
            let mut used = "hosted endpoint  ".chars().count() as u16
                + endpoint_text.chars().count() as u16
                + "   ·   ".chars().count() as u16;
            let mut endpoint = vec![Span::styled(
                "hosted endpoint  ",
                Style::default().fg(t.muted),
            )];
            endpoint.push(Span::styled(endpoint_text, Style::default().fg(t.text)));
            endpoint.push(Span::styled("   ·   ", Style::default().fg(t.border)));
            match &self.token_state {
                TokenState::Ready { expires_hhmm, .. } => {
                    let text = if expires_hhmm.is_empty() {
                        "token set".to_string()
                    } else {
                        format!("token set · expires {expires_hhmm}")
                    };
                    endpoint.push(Span::styled(text, Style::default().fg(t.accent)));
                }
                TokenState::Minting => {
                    endpoint.push(Span::styled("minting…", Style::default().fg(t.accent)));
                }
                TokenState::Missing => {
                    endpoint.push(Span::styled("no token", Style::default().fg(t.warning)));
                    used += "no token".chars().count() as u16;
                    self.token_zone = Some((
                        endpoint_area.y,
                        endpoint_area.x + used,
                        endpoint_area.x + used + " [get token]".chars().count() as u16,
                    ));
                    endpoint.push(Span::styled(" [get token]", Style::default().fg(t.accent)));
                }
                TokenState::Failed(message) => {
                    endpoint.push(Span::styled(
                        message.clone(),
                        Style::default().fg(t.warning),
                    ));
                    used += message.chars().count() as u16;
                    self.token_zone = Some((
                        endpoint_area.y,
                        endpoint_area.x + used,
                        endpoint_area.x + used + " [get token]".chars().count() as u16,
                    ));
                    endpoint.push(Span::styled(" [get token]", Style::default().fg(t.accent)));
                }
            }
            frame.render_widget(Paragraph::new(Line::from(endpoint)), endpoint_area);
        }

        // The Live tab keeps the shared chrome above (tabs, endpoint) and
        // draws its own body below: statistics, client chips, the stream.
        if self.tab == Tab::Live {
            self.render_live(
                frame,
                context_area,
                headings_area,
                list_chunk,
                rule_area,
                detail_area,
                footer_area,
                plain,
            );
            return;
        }

        // One line answers "what am I looking at?" — the section's summary,
        // source filter, or query — with the row position on the right.
        let [context_area, hint_area] =
            Layout::horizontal([Constraint::Min(24), Constraint::Length(20)]).areas(context_area);
        let filtering = self.searching || !self.query.is_empty();
        if self.tab == Tab::Hosts {
            let text = if self.searching {
                format!("/ {}▏", self.query)
            } else if !self.query.is_empty() {
                format!("/  {}", self.query)
            } else {
                self.hosts_summary()
            };
            frame.render_widget(
                Paragraph::new(text).style(Style::default().fg(if filtering {
                    t.text
                } else {
                    t.muted
                })),
                context_area,
            );
        } else if self.tab == Tab::Servers {
            if self.searching {
                frame.render_widget(
                    Paragraph::new(format!("/ {}▏", self.query)).style(Style::default().fg(t.text)),
                    context_area,
                );
            } else if !self.query.is_empty() {
                frame.render_widget(
                    Paragraph::new(format!("/  {}", self.query)).style(Style::default().fg(t.text)),
                    context_area,
                );
            } else if let Some(name) = &self.install_name {
                frame.render_widget(
                    Paragraph::new(format!(
                        "Install {name} · space checks a host · enter writes · esc cancels"
                    ))
                    .style(Style::default().fg(t.text)),
                    context_area,
                );
            } else {
                let mut spans = vec![Span::styled("source  ", Style::default().fg(t.muted))];
                for (index, filter) in ServerFilter::ALL.into_iter().enumerate() {
                    if index > 0 {
                        spans.push(Span::styled(" · ", Style::default().fg(t.border)));
                    }
                    let active = filter == self.server_filter;
                    spans.push(Span::styled(
                        filter.label(),
                        if active {
                            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(t.muted)
                        },
                    ));
                }
                frame.render_widget(Paragraph::new(Line::from(spans)), context_area);
            }
        }
        let hint = if self.tab == Tab::Hosts {
            if plain { "tab switches" } else { "? keys" }
        } else if self.install_name.is_some() {
            "space · enter · esc"
        } else if plain {
            "f filter · tab switches"
        } else {
            "f filter · ? keys"
        };
        frame.render_widget(
            Paragraph::new(hint)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Right),
            hint_area,
        );

        // Hosts draws calm two-line rows, so it owns the list/detail/footer
        // path below. Servers keeps the dense one-line table.
        if self.tab == Tab::Hosts {
            self.row_height = 2;
            let list_area = Rect::new(
                list_chunk.x,
                list_chunk.y,
                list_chunk.width.saturating_sub(1),
                list_chunk.height,
            );
            let scroll_area = Rect::new(
                list_chunk.x + list_chunk.width.saturating_sub(1),
                list_chunk.y,
                1,
                list_chunk.height,
            );
            frame.render_widget(Paragraph::new(""), headings_area);
            let entries = self.list_entries();
            let mut lines = Vec::new();
            for entry in &entries {
                let ListEntry::Row(index) = entry else {
                    continue;
                };
                let Some(name) = rows.get(*index) else {
                    continue;
                };
                let selected = *index == self.selected;
                let state = self.host_connect_state(name);
                let undetected = self.host_detected(name) == Some(false);
                let name_style = if selected {
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                } else if undetected {
                    Style::default().fg(t.muted)
                } else {
                    Style::default().fg(t.text)
                };
                let state_style = match state {
                    "connected" => Style::default().fg(t.success),
                    "broken" | "unreadable" => Style::default().fg(t.error),
                    "disabled" => Style::default().fg(t.warning),
                    _ => Style::default().fg(t.muted),
                };
                let glyph = if plain {
                    ""
                } else {
                    Self::host_connect_glyph(state)
                };
                let marker = if selected {
                    if plain { "> " } else { "▸ " }
                } else {
                    "  "
                };
                let suffix = if plain {
                    state.to_string()
                } else {
                    format!("{glyph}  {state}")
                };
                let left = format!("{marker}{suffix} · {name}");
                let enabled = self.enabled_cell(name, true);
                let right = if state == "connected" || state == "disabled" {
                    format!("enabled {enabled}")
                } else {
                    String::new()
                };
                let right_len = right.chars().count();
                let available = list_area.width as usize;
                let left_max = available.saturating_sub(right_len + 2);
                let mut first = vec![
                    Span::styled(
                        marker.to_string(),
                        Style::default()
                            .fg(if selected { t.accent } else { t.muted })
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        truncate(&format!("{suffix} · {name}"), left_max),
                        name_style,
                    ),
                ];
                if !right.is_empty() {
                    let used = left.chars().count().min(left_max) + right_len;
                    if available > used + 1 {
                        first.push(Span::raw(" ".repeat(available - used - 1)));
                        first.push(Span::styled(right, state_style));
                    }
                }
                lines.push(Line::from(first));
                lines.push(Line::from(Span::styled(
                    format!("    {}", self.host_row_detail(name)),
                    Style::default().fg(t.muted),
                )));
            }
            if lines.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("  {}", self.hosts_empty_line()),
                    Style::default().fg(t.muted),
                )));
            }
            let row_count = rows.len();
            let visible_rows = (list_area.height as usize / 2).max(1);
            let offset_rows = if row_count <= visible_rows {
                0
            } else {
                self.selected
                    .saturating_sub(visible_rows.saturating_sub(1))
                    .min(row_count - visible_rows)
            };
            let offset_lines = offset_rows * 2;
            self.list_offset = offset_lines as u16;
            frame.render_widget(
                Paragraph::new(lines).scroll((offset_lines as u16, 0)),
                list_area,
            );
            if list_area.height > 0 && row_count > visible_rows {
                let mut state = ScrollbarState::new(row_count)
                    .position(offset_rows)
                    .viewport_content_length(visible_rows);
                let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                    .begin_symbol(Some("▲"))
                    .end_symbol(Some("▼"))
                    .track_symbol(Some("│"))
                    .thumb_symbol("█")
                    .thumb_style(Style::default().fg(t.accent))
                    .track_style(Style::default().fg(t.border))
                    .begin_style(Style::default().fg(t.muted))
                    .end_style(Style::default().fg(t.muted));
                frame.render_stateful_widget(scrollbar, scroll_area, &mut state);
            }
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "─".repeat(inner.width as usize),
                    Style::default().fg(t.border),
                ))),
                rule_area,
            );
            frame.render_widget(
                Paragraph::new(self.detail_lines(inner.width as usize)),
                detail_area,
            );
            let token_hint = if self.token_state.wants_token()
                || matches!(self.token_state, TokenState::Minting)
            {
                "  g get token"
            } else {
                ""
            };
            let footer = if plain {
                format!("up/down space enter x s  v check  u upload  U sync{token_hint}  ? keys")
            } else {
                format!("↑↓ space enter x s  v check  u upload  U sync{token_hint}  ? keys")
            };
            frame.render_widget(
                Paragraph::new(footer)
                    .style(Style::default().fg(t.muted))
                    .alignment(Alignment::Center),
                footer_area,
            );
            return;
        }
        self.row_height = 1;

        // Column headings and widths. The first column sizes to the longest
        // visible name; the rest keep a fixed width so the eye can scan a
        // single column instead of re-reading a sentence per row.
        let picker = self.install_name.is_some();
        let headers: &[&str] = if picker {
            &["Host", "Target"]
        } else {
            &["Name", "Source", "Where", "Enabled", "State"]
        };
        let longest_name = rows
            .iter()
            .map(|name| name.chars().count())
            .chain(std::iter::once(headers[0].chars().count()))
            .max()
            .unwrap_or(8);
        // Leave a one-column gutter on the right for the scrollbar, whether
        // or not it is drawn, so filtering a list never changes the column
        // widths under the reader.
        let list_area = Rect::new(
            list_chunk.x,
            list_chunk.y,
            list_chunk.width.saturating_sub(1),
            list_chunk.height,
        );
        let scroll_area = Rect::new(
            list_chunk.x + list_chunk.width.saturating_sub(1),
            list_chunk.y,
            1,
            list_chunk.height,
        );
        let fixed = if picker { 16 + 8 } else { 13 + 9 + 9 + 13 + 8 };
        let name_width = longest_name
            .clamp(8, 18)
            .min((list_area.width as usize).saturating_sub(fixed).max(8));
        let widths = if picker {
            vec![name_width, 16]
        } else {
            vec![name_width, 13, 9, 9, 13]
        };
        // The Enabled cell is the only click target that changes something.
        // Its span is recorded from the same widths the rows use, so a click
        // cannot drift onto the neighbouring column when a name grows.
        let toggle_column = if picker { 1 } else { 3 };
        let toggle_start = list_area.x
            + 2
            + widths[..toggle_column]
                .iter()
                .map(|width| width + 2)
                .sum::<usize>() as u16;
        self.toggle_zone = Some((toggle_start, toggle_start + widths[toggle_column] as u16));
        let mut headings = vec![Span::raw("  ")];
        for (column, header) in headers.iter().enumerate() {
            if column > 0 {
                headings.push(Span::raw("  "));
            }
            headings.push(Span::styled(
                fit(header, widths[column]),
                Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(headings)), headings_area);

        let entries = self.list_entries();
        let mut lines = Vec::new();
        for entry in &entries {
            let index = match entry {
                ListEntry::Group { label, count } => {
                    // A rule, not a row: the two groups answer different
                    // questions and used to read as one list.
                    let head = format!("── {label} · {count} ");
                    let used = head.chars().count();
                    lines.push(Line::from(vec![
                        Span::styled(
                            head,
                            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            "─".repeat((list_area.width as usize).saturating_sub(used + 1)),
                            Style::default().fg(t.border),
                        ),
                    ]));
                    continue;
                }
                ListEntry::Row(index) => *index,
            };
            let Some(name) = rows.get(index) else {
                continue;
            };
            let selected = index == self.selected;
            let mut spans = vec![Span::styled(
                if selected {
                    if plain { "> " } else { "▸ " }
                } else {
                    "  "
                },
                Style::default()
                    .fg(if selected { t.accent } else { t.muted })
                    .add_modifier(Modifier::BOLD),
            )];
            for (column, cell) in self.table_cells(name, plain).iter().enumerate() {
                if column > 0 {
                    spans.push(Span::raw("  "));
                }
                spans.push(Span::styled(
                    fit(cell, widths[column]),
                    if column == 0 {
                        if selected {
                            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                        } else {
                            Style::default().fg(t.text)
                        }
                    } else {
                        Style::default().fg(t.muted)
                    },
                ));
            }
            lines.push(Line::from(spans));
        }
        if lines.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No servers match. Press f for another source or / to clear the filter.",
                Style::default().fg(t.muted),
            )));
        }
        let view_height = list_area.height as usize;
        // The selection is a row index, the list is drawn in lines: the group
        // rules take space, so the offset is computed from the selected row's
        // line, not from its index.
        let selected_line = entries
            .iter()
            .position(|entry| matches!(entry, ListEntry::Row(index) if *index == self.selected))
            .unwrap_or(0);
        let offset = if entries.len() <= view_height {
            0
        } else {
            selected_line
                .saturating_sub(view_height.saturating_sub(1))
                .min(entries.len() - view_height)
        };
        self.list_offset = offset as u16;
        frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), list_area);
        if view_height > 0 && entries.len() > view_height {
            let mut state = ScrollbarState::new(entries.len())
                .position(offset)
                .viewport_content_length(view_height);
            let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .end_symbol(Some("▼"))
                .track_symbol(Some("│"))
                .thumb_symbol("█")
                .thumb_style(Style::default().fg(t.accent))
                .track_style(Style::default().fg(t.border))
                .begin_style(Style::default().fg(t.muted))
                .end_style(Style::default().fg(t.muted));
            frame.render_stateful_widget(scrollbar, scroll_area, &mut state);
        }

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(inner.width as usize),
                Style::default().fg(t.border),
            ))),
            rule_area,
        );
        frame.render_widget(
            Paragraph::new(self.detail_lines(inner.width as usize)),
            detail_area,
        );

        let get_hint =
            if self.token_state.wants_token() || matches!(self.token_state, TokenState::Minting) {
                "   g get token"
            } else {
                ""
            };
        let footer = if picker {
            if plain {
                "up/down  space check  enter install  esc cancel".to_string()
            } else {
                "↑↓  space check  enter install  esc cancel".to_string()
            }
        } else if plain {
            format!(
                "up/down  space agent  t host  enter choose/copy  f source  v receipts{get_hint}"
            )
        } else {
            format!("↑↓  space agent  t host  enter choose/copy  f source  /  v receipts{get_hint}")
        };
        frame.render_widget(
            Paragraph::new(footer)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Center),
            footer_area,
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        if self.tab == Tab::Hosts {
            return vec![
                ("↑/↓", "choose host"),
                (
                    "enter",
                    "connect, repair, or enable at profile code, then verify",
                ),
                (
                    "space",
                    "enable or disable in the host: native switch, or a parked entry where the host has no switch field",
                ),
                ("x", "disconnect: removes only the memnoth entry"),
                ("s", "toggle project/user scope (hosts that support it)"),
                ("v", "run the full local check for this host"),
                ("u", "upload this host's check and context to the MCP page"),
                (
                    "U",
                    "upload the full /mcps context snapshot (hosts and servers)",
                ),
                (
                    "A",
                    "apply MCP changes queued from the web page to this device",
                ),
                ("i", "index this workspace graph"),
                ("d", "probe every registered host"),
                ("p", "copy the host config path"),
                ("r", "re-read host configs"),
                ("tab/←→", "switch section"),
                ("?", "toggle this help"),
                ("esc", "back"),
            ];
        }
        if self.tab == Tab::Live {
            return vec![
                ("↑/↓", "select request"),
                ("end", "follow newest traffic"),
                ("space", "pause / resume following"),
                ("enter", "toggle request detail"),
                ("v", "toggle argument values"),
                (
                    "g",
                    "get a hosted MCP token (signs in first when signed out)",
                ),
                ("c", "cycle client filter (chips are clickable too)"),
                ("tab/←→", "switch section"),
                ("?", "toggle this help"),
                ("esc", "back"),
            ];
        }
        vec![
            ("↑/↓", "choose entry"),
            ("tab/←→", "switch section"),
            ("f", "cycle source: all, in hosts, memnoth agent, suggested"),
            (
                "space",
                "toggle the agent's own copy, or check a host in the install picker",
            ),
            ("t", "switch a locally found server in the host app configs"),
            (
                "g",
                "get a hosted MCP token (signs in first when signed out)",
            ),
            ("/", "filter by name, task or source"),
            (
                "enter",
                "choose target hosts for a suggested server, or copy this row's path",
            ),
            ("u", "copy the vendor documentation URL"),
            ("p", "copy the host config path"),
            ("d", "probe registered hosts: initialize + tools/list"),
            ("v", "verify the call-receipt chain beside the vault"),
            ("x/X", "remove the selected agent-owned server"),
            ("r", "re-read host configs"),
            ("?", "toggle this help"),
            ("esc", "back"),
        ]
    }
}

/// The result block: a headline that names the change, then one bullet per
/// target with the path that was written or the reason it was not.
fn outcome_lines(outcome: &Outcome, width: usize) -> Vec<Line<'static>> {
    let t = tokens();
    let (glyph, tone) = if outcome.ok {
        ("✓", t.success)
    } else {
        ("!", t.warning)
    };
    let title_style = Style::default().fg(tone).add_modifier(Modifier::BOLD);
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{glyph} "), title_style),
        Span::styled(outcome.title.clone(), title_style),
    ])];
    for (mark, text) in &outcome.lines {
        let (mark_glyph, mark_style) = match mark {
            OutcomeMark::Wrote => ("✓", Style::default().fg(t.success)),
            OutcomeMark::Skipped => ("–", Style::default().fg(t.muted)),
            OutcomeMark::Failed => ("!", Style::default().fg(t.error)),
        };
        let indent = 4;
        for (index, chunk) in wrap_text(text, width.saturating_sub(indent))
            .into_iter()
            .enumerate()
        {
            let mut spans = Vec::new();
            if index == 0 {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(format!("{mark_glyph} "), mark_style));
            } else {
                spans.push(Span::raw("    "));
            }
            spans.push(Span::styled(chunk, Style::default().fg(t.text)));
            lines.push(Line::from(spans));
        }
    }
    lines
}

/// The receipt-chain verdict as one line: the severity word and, for a break,
/// the verifier's detail naming the first bad `origin_seq`. No repair command
/// is offered — verification says what happened, not what to run next.
fn format_receipt_chain_status(status: &ReceiptChainStatus) -> String {
    match status {
        ReceiptChainStatus::Verified { count: 1 } => "Ok · verified 1 receipt".to_string(),
        ReceiptChainStatus::Verified { count } => format!("Ok · verified {count} receipts"),
        ReceiptChainStatus::Broken { detail } => format!("Fail · {detail}"),
        ReceiptChainStatus::NoLog => "Warn · no call receipts yet".to_string(),
        ReceiptChainStatus::NoContext => "Warn · no vault context, no receipt path".to_string(),
    }
}

/// Environment variable naming the receipt file explicitly. The rule is the
/// one `doctor` documents for its call-receipt check: env override when set
/// and non-blank, else `<vault parent>/receipts/mcp-call-receipts.jsonl`.
const RECEIPT_CHAIN_PATH_ENV: &str = "MEMNOTH_MCP_CALL_RECEIPT_PATH";

/// The chain file for this vault, or `None` when the vault path has no parent.
fn receipt_chain_path(vault: &std::path::Path) -> Option<std::path::PathBuf> {
    if let Ok(explicit) = std::env::var(RECEIPT_CHAIN_PATH_ENV) {
        let explicit = explicit.trim();
        if !explicit.is_empty() {
            return Some(std::path::PathBuf::from(explicit));
        }
    }
    let parent = vault.parent()?;
    Some(parent.join("receipts").join("mcp-call-receipts.jsonl"))
}

/// Check the chain at `path` with the same verifier `mn doctor` uses, so this
/// overlay cannot disagree with the severity doctor reports. A missing file
/// is `NoLog`, never a verified empty chain. The verifier's `Broken` detail
/// is kept verbatim so the first bad link is named, not just its sequence.
fn verify_receipt_chain(path: &std::path::Path) -> ReceiptChainStatus {
    if !path.is_file() {
        return ReceiptChainStatus::NoLog;
    }
    match crate::doctor::receipt_chain_status(path) {
        crate::doctor::ReceiptChainStatus::Missing => ReceiptChainStatus::NoLog,
        crate::doctor::ReceiptChainStatus::Verified { count } => {
            ReceiptChainStatus::Verified { count }
        }
        crate::doctor::ReceiptChainStatus::Broken { detail } => {
            ReceiptChainStatus::Broken { detail }
        }
    }
}

/// The journal directory, `<memnoth home>/mcp`, resolved exactly as the
/// writer resolves its home (`MEMNOTH_HOME`, else `$HOME/.memnoth`, else
/// `%USERPROFILE%/.memnoth`): the TUI and the server are different
/// processes, so the path is part of the contract between them, not a
/// detail either side may re-derive differently.
fn live_journal_dir() -> Option<std::path::PathBuf> {
    if let Some(explicit) = std::env::var_os("MEMNOTH_HOME") {
        let explicit = std::path::PathBuf::from(explicit);
        if !explicit.as_os_str().is_empty() {
            return Some(explicit.join("mcp"));
        }
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| std::path::PathBuf::from(home).join(".memnoth").join("mcp"))
}

/// `C:\Users\me\.codex\config.toml` → `~\.codex\config.toml`. The path is
/// still the whole path; only the part the reader already knows is dropped.
fn short_path(path: &str) -> String {
    if let Some(home) = crate::mcp::clients::home_dir() {
        let home = home.display().to_string();
        if let Some(rest) = path.strip_prefix(&home) {
            return format!("~{rest}");
        }
    }
    path.to_string()
}

/// `HH:MM` local for an RFC 3339 instant, the stats clock's shape, with the
/// same `--:--` for one the server sent in a form chrono cannot read.
fn expiry_hhmm(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_else(|_| "--:--".to_string())
}

/// The customer console page that sells credits, built from the endpoint's
/// own origin: the console mounts at `/app` on that origin and the credits
/// card lives on its Usage page. An endpoint with no origin falls back to
/// the one console URL definition every other link uses.
fn credits_topup_url(endpoint: &str) -> String {
    if endpoint.is_empty() {
        return crate::context::console_url("usage");
    }
    let origin = match endpoint.find("://") {
        Some(scheme_end) => {
            let after_scheme = &endpoint[scheme_end + 3..];
            match after_scheme.find('/') {
                Some(host_end) => &endpoint[..scheme_end + 3 + host_end],
                None => endpoint.trim_end_matches('/'),
            }
        }
        None => endpoint.trim_end_matches('/'),
    };
    format!("{origin}/app/usage")
}

/// Truncate to `width` characters, marking the cut with an ellipsis.
fn truncate(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out: String = text.chars().take(width - 1).collect();
    out.push('…');
    out
}

/// A table cell: truncated if needed, then padded so the next column starts
/// where the heading says it does.
fn fit(text: &str, width: usize) -> String {
    let cell = truncate(text, width);
    let used = cell.chars().count();
    format!("{cell}{}", " ".repeat(width.saturating_sub(used)))
}

/// Word wrap with a hard split for a token longer than the line. Manual, so
/// the detail block can put its own labels beside the first line.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if line.is_empty() {
            push_word(&mut lines, &mut line, word, width);
        } else if line.chars().count() + 1 + word.chars().count() <= width {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(std::mem::take(&mut line));
            push_word(&mut lines, &mut line, word, width);
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

fn push_word(lines: &mut Vec<String>, line: &mut String, word: &str, width: usize) {
    let mut chars: Vec<char> = word.chars().collect();
    while chars.len() > width {
        lines.push(chars.drain(..width).collect());
    }
    *line = chars.into_iter().collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn host(client: &str, registered: bool, ok: bool) -> HostRow {
        HostRow {
            client: client.into(),
            registered,
            ok,
            detail: if registered {
                "registered (local stdio)".into()
            } else {
                "no `memnoth` entry".into()
            },
            path: format!("/home/u/{client}.json"),
            transport: registered.then_some("stdio"),
            scope: Some("user"),
            enabled: None,
        }
    }

    fn frame_text(overlay: &mut McpsOverlay, app: &App, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), app))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_second_memnoth_entry_is_surfaced_as_a_collision() {
        let overlay = McpsOverlay {
            servers: vec![
                DiscoveredServer {
                    name: "memnoth".into(),
                    host: "cursor".into(),
                    enabled: Some(true),
                },
                DiscoveredServer {
                    name: "memnoth-dev".into(),
                    host: "cursor".into(),
                    enabled: None,
                },
                DiscoveredServer {
                    name: "github".into(),
                    host: "cursor".into(),
                    enabled: None,
                },
            ],
            ..Default::default()
        };
        assert_eq!(overlay.collisions("cursor"), ["memnoth-dev"]);
        assert!(overlay.collisions("claude").is_empty());
    }

    #[test]
    fn a_probe_is_shown_only_after_it_ran() {
        let mut overlay = McpsOverlay::default();
        assert!(overlay.probe_field("cursor").is_none());
        overlay.probes.insert(
            "cursor".to_string(),
            HostLaunch {
                client: "cursor".to_string(),
                path: "/home/u/.cursor/mcp.json".to_string(),
                command: "memnoth mcp serve".to_string(),
                started: true,
                initialized: true,
                tool_count: 22,
                tools_list_ok: true,
                probed_at_ms: None,
                protocol: Some("2026-07-28".to_string()),
                server_version: Some("9.9.9".to_string()),
                read_only: Some(true),
                detail: "initialize answered".to_string(),
            },
        );
        let (_, value) = overlay.probe_field("cursor").expect("probe row");
        assert!(value.contains("ok"), "{value}");
        assert!(value.contains("2026-07-28"), "{value}");
        assert!(value.contains("v9.9.9"), "{value}");
        assert!(value.contains("22 tools"), "{value}");
        assert!(value.contains("read-only"), "{value}");
    }

    #[test]
    fn tab_labels_are_truthful_about_what_memnoth_can_do() {
        // Three surfaces: connect hosts first, one server browser, live tail.
        assert_eq!(Tab::ALL, [Tab::Hosts, Tab::Servers, Tab::Live]);
        assert_eq!(Tab::Hosts.label(), "Hosts");
        assert_eq!(Tab::Servers.label(), "Servers");
        assert_eq!(Tab::Live.label(), "Live");
        assert_eq!(Tab::ALL[0], Tab::Hosts, "Hosts is the first tab");
        assert_eq!(McpsOverlay::default().tab, Tab::Hosts, "and the default");
        assert!(!Tab::ALL.iter().any(|t| t.label().contains("Installed")));
    }

    #[test]
    fn every_catalog_entry_is_sourced_and_has_a_transport() {
        let mut names = std::collections::BTreeSet::new();
        for entry in CATALOG {
            assert!(names.insert(entry.name), "duplicate {}", entry.name);
            assert!(
                entry.docs.starts_with("https://"),
                "{} has no source URL",
                entry.name
            );
            if let Some(setup) = entry.setup {
                assert!(
                    !setup.trim().is_empty(),
                    "{} has an empty setup",
                    entry.name
                );
            }
            assert!(
                !entry.note.trim().is_empty(),
                "{} has no caveat",
                entry.name
            );
            // Keywords are keyed by exact name with a silent `_ => &[]`
            // fallback, so a renamed row loses its search words without a
            // failure. This pin makes that loud instead.
            assert!(
                !catalog_keywords(entry.name).is_empty(),
                "{} has no search keywords",
                entry.name
            );
        }
        assert!(CATALOG.len() >= 12, "the catalog lost entries");
    }

    #[test]
    fn catalog_detail_names_its_source_and_says_it_is_unscanned() {
        let overlay = McpsOverlay {
            tab: Tab::Servers,
            ..Default::default()
        };
        let detail = overlay.detail();
        assert!(detail.contains("Docs: https://"), "{detail}");
        assert!(detail.contains("not scanned"), "{detail}");
        assert!(detail.contains("Install: http https://"), "{detail}");
        assert!(detail.contains("installable"), "{detail}");
    }

    #[test]
    fn wired_rows_report_registration_without_a_placebo_toggle() {
        let mut overlay = McpsOverlay {
            tab: Tab::Servers,
            server_filter: ServerFilter::InHosts,
            servers: vec![DiscoveredServer {
                name: "context7".into(),
                host: "claude".into(),
                enabled: Some(true),
            }],
            ..Default::default()
        };
        assert_eq!(overlay.rows(), vec!["context7"]);
        assert_eq!(overlay.local_state("context7", true), "on");
        let detail = overlay.detail();
        assert!(
            detail.contains("Found in claude. Memnoth did not install it."),
            "{detail}"
        );
        assert!(
            detail.contains("t switches these host configs"),
            "the agent copy and host config switches are distinct: {detail}"
        );
        // Space flips the agent's own copy; it does not pretend to be a host switch.
        overlay.space();
        assert!(
            overlay.note.is_some() || overlay.outcome.is_some(),
            "space acts on the agent copy and reports what it did"
        );
    }

    #[test]
    fn hosts_tab_reports_linked_and_offers_only_detected_hosts() {
        let overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![host("claude", true, true)],
            detected: Some(vec!["claude".into(), "cursor".into()]),
            ..Default::default()
        };
        // Every supported host is listed now; detection greys a row instead
        // of dropping it (its snippet is the point of showing it).
        let all: Vec<&str> = ClientKind::ALL.iter().map(|kind| kind.name()).collect();
        assert_eq!(overlay.rows(), all);
        assert_eq!(overlay.host_state("claude"), "linked");
        assert_eq!(overlay.host_state("cursor"), "unknown");
        assert_eq!(overlay.host_connect_state("claude"), "connected");
        assert_eq!(overlay.host_connect_state("cursor"), "absent");
        assert_eq!(overlay.host_detected("zed"), Some(false));
        let detail = overlay.detail();
        assert!(detail.contains("State: connected"), "{detail}");
        assert!(
            detail.contains("mn mcp add --local --profile code --clients claude"),
            "{detail}"
        );
        assert!(detail.contains("Restart:"), "{detail}");
    }

    #[test]
    fn hosts_without_detection_say_so_instead_of_none_installed() {
        let overlay = McpsOverlay {
            tab: Tab::Hosts,
            detected: None,
            query: "zzz".into(),
            ..Default::default()
        };
        assert_eq!(overlay.detail(), "No host applications match.");
        let empty = McpsOverlay {
            tab: Tab::Hosts,
            detected: None,
            ..Default::default()
        };
        assert!(empty.hosts_empty_line().contains("unavailable"));
    }

    #[test]
    fn a_project_config_is_labelled_project_scope() {
        let mut overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![HostRow {
                client: "opencode".into(),
                registered: true,
                ok: true,
                detail: "registered (local stdio)".into(),
                path: "/work/memnoth/opencode.json".into(),
                transport: Some("stdio"),
                scope: Some("project"),
                enabled: Some(true),
            }],
            ..Default::default()
        };
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| row == "opencode")
            .unwrap();
        let detail = overlay.detail();
        assert!(detail.contains("project scope"), "{detail}");
        assert!(detail.contains("coding agent"), "{detail}");
    }

    #[test]
    fn hosts_tab_hides_hosts_that_are_not_on_this_machine() {
        // Changed with the per-host journey: an undetected host is kept
        // visible (greyed, snippet in flight) rather than hidden.
        let overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![host("claude", true, true), host("cursor", false, true)],
            detected: Some(vec!["cursor".into()]),
            ..Default::default()
        };
        assert_eq!(overlay.rows().len(), ClientKind::ALL.len());
        assert!(overlay.rows().iter().any(|row| row == "claude"));
        assert_eq!(overlay.host_detected("claude"), Some(false));
        assert_eq!(overlay.host_detected("cursor"), Some(true));
        assert_eq!(overlay.host_connect_state("cursor"), "absent");
    }

    #[test]
    fn connect_state_names_a_missing_binary_broken() {
        let status = crate::mcp::clients::ClientStatus {
            client: "cursor".into(),
            path: "/home/u/.cursor/mcp.json".into(),
            present: true,
            registered: true,
            found: true,
            ok: true,
            detail: "registered (local stdio)".into(),
        };
        let stale = Registration {
            transport: ClientTransport::Stdio,
            url: None,
            authorized: false,
            command: Some("gone-binary".into()),
            command_exists: false,
            enabled: None,
        };
        assert_eq!(connect_state_of(&status, Some(&stale)), "broken");
        let live = Registration {
            command_exists: true,
            ..stale
        };
        assert_eq!(connect_state_of(&status, Some(&live)), "connected");
    }

    #[test]
    fn verify_status_text_reports_the_handshake_and_names_skew() {
        let verify = crate::mcp::HostVerify {
            client: "cursor".into(),
            ok: true,
            tool_count: 20,
            elapsed_ms: 42,
            server_version: Some("0.2.8".into()),
            detail: "initialize answered · 20 tools".into(),
        };
        assert_eq!(
            verify_status_text(&verify, "0.2.8"),
            "✓ 20 tools · 42ms · server 0.2.8"
        );
        let skewed = crate::mcp::HostVerify {
            server_version: Some("0.2.7".into()),
            ..verify.clone()
        };
        assert_eq!(
            verify_status_text(&skewed, "0.2.8"),
            "✓ 20 tools · 42ms · version skew: server 0.2.7 vs cli 0.2.8"
        );
        let failed = crate::mcp::HostVerify {
            ok: false,
            tool_count: 0,
            server_version: None,
            detail: "did not answer within 5s\nextra noise".into(),
            ..verify
        };
        assert_eq!(
            verify_status_text(&failed, "0.2.8"),
            "✗ did not answer within 5s"
        );
    }

    #[test]
    fn scope_toggle_on_a_global_only_host_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = agent_context(dir.path());
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Hosts,
            ctx: Some(ctx),
            detected: Some(vec!["claude".into()]),
            ..Default::default()
        };
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| row == "claude")
            .unwrap();
        overlay.toggle_host_scope_selected();
        assert_eq!(overlay.note.as_deref(), Some("global only for claude"));
    }

    #[test]
    fn scope_toggle_moves_a_vscode_registration_to_user_scope() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = agent_context(dir.path());
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Hosts,
            ctx: Some(ctx.clone()),
            detected: Some(vec!["vscode".into()]),
            ..Default::default()
        };
        // Connect at the default (project) scope first.
        overlay.register_host("vscode", &ctx, Some(home.clone()));
        let project = dir.path().join(".vscode").join("mcp.json");
        let at_project: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
        assert!(at_project["servers"]["memnoth"].is_object(), "{at_project}");
        assert_eq!(
            at_project["servers"]["memnoth"]["env"]["MEMNOTH_MCP_PROFILE"],
            "code"
        );
        overlay.toggle_host_scope("vscode", &ctx, Some(home.clone()));
        assert!(!overlay.host_project_pref("vscode"));
        let at_project: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
        assert!(
            at_project["servers"]["memnoth"].is_null(),
            "the project copy moved away: {at_project}"
        );
        let user_path = ClientKind::VSCode.config_path_for(&home, None);
        let at_user: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&user_path).unwrap()).unwrap();
        assert!(at_user["servers"]["memnoth"].is_object(), "{at_user}");
        assert_eq!(
            at_user["servers"]["memnoth"]["env"]["MEMNOTH_MCP_PROFILE"],
            "code"
        );
    }

    #[test]
    fn opencode_connects_moves_scope_and_disconnects_through_the_connect_tab() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = agent_context(dir.path());
        let project = dir.path().join("opencode.json");
        std::fs::write(
            &project,
            serde_json::to_string_pretty(&serde_json::json!({
                "mcp": {
                    "other": {"type": "local", "command": ["node", "peer.js"]}
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Hosts,
            ctx: Some(ctx.clone()),
            detected: Some(vec!["opencode".into()]),
            ..Default::default()
        };

        overlay.register_host("opencode", &ctx, Some(home.clone()));
        let outcome = overlay
            .outcome
            .as_ref()
            .expect("connect reports an outcome");
        assert!(outcome.ok, "{:?}", outcome.title);
        assert_eq!(overlay.host_connect_state("opencode"), "connected");
        assert_eq!(overlay.enabled_cell("opencode", true), "on");
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
        assert_eq!(
            root["mcp"]["servers"]["memnoth"]["environment"]["MEMNOTH_MCP_PROFILE"], "code",
            "{root}"
        );
        assert_eq!(
            root["mcp"]["other"]["command"][0], "node",
            "legacy top-level peers survive"
        );

        overlay.toggle_host_scope("opencode", &ctx, Some(home.clone()));
        assert!(!overlay.host_project_pref("opencode"));
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
        assert!(
            root["mcp"]["servers"].get("memnoth").is_none(),
            "project entry moved away: {root}"
        );
        assert_eq!(
            root["mcp"]["other"]["command"][0], "node",
            "the project peer stays after the move: {root}"
        );
        let global = home.join(".config").join("opencode").join("opencode.json");
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
        assert_eq!(
            root["mcp"]["servers"]["memnoth"]["environment"]["MEMNOTH_MCP_PROFILE"], "code",
            "{root}"
        );

        overlay.disconnect_host("opencode", &ctx, Some(home.clone()));
        let outcome = overlay
            .outcome
            .as_ref()
            .expect("disconnect reports an outcome");
        assert!(
            outcome.title.contains("disconnected"),
            "{:?}",
            outcome.title
        );
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
        assert!(
            root["mcp"]["servers"].get("memnoth").is_none(),
            "user-scope entry removed: {root}"
        );
    }

    #[test]
    fn disconnect_removes_only_the_memnoth_entry() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cursor_dir = home.join(".cursor");
        std::fs::create_dir_all(&cursor_dir).unwrap();
        std::fs::write(
            cursor_dir.join("mcp.json"),
            "{\"mcpServers\":{\"other\":{\"command\":\"other-bin\",\"args\":[]}}}\n",
        )
        .unwrap();
        let ctx = agent_context(dir.path());
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Hosts,
            ctx: Some(ctx.clone()),
            detected: Some(vec!["cursor".into()]),
            ..Default::default()
        };
        overlay.register_host("cursor", &ctx, Some(home.clone()));
        overlay.disconnect_host("cursor", &ctx, Some(home));
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(cursor_dir.join("mcp.json")).unwrap())
                .unwrap();
        assert!(written["mcpServers"]["memnoth"].is_null(), "{written}");
        assert_eq!(written["mcpServers"]["other"]["command"], "other-bin");
        let outcome = overlay.outcome.expect("disconnect reports an outcome");
        assert!(outcome.title.contains("disconnected"), "{}", outcome.title);
        assert!(
            outcome
                .lines
                .iter()
                .any(|(_, line)| line.contains("restart Cursor")),
            "{:?}",
            outcome.lines
        );
    }

    #[test]
    fn an_undetected_host_detail_shows_its_snippet() {
        let mut overlay = McpsOverlay {
            tab: Tab::Hosts,
            detected: Some(vec!["claude".into()]),
            ..Default::default()
        };
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| row == "cursor")
            .unwrap();
        let detail = overlay.detail();
        assert!(detail.contains("~/.cursor/mcp.json"), "{detail}");
        assert!(detail.contains("MEMNOTH_MCP_PROFILE"), "{detail}");
        assert!(detail.contains("Detected: no"), "{detail}");
    }

    #[test]
    fn an_unreadable_config_is_shown_as_unreadable_not_as_missing() {
        let mut overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![HostRow {
                client: "zed".into(),
                registered: false,
                ok: false,
                detail: "cannot parse: trailing comma".into(),
                path: "/home/u/zed/settings.json".into(),
                transport: None,
                scope: Some("user"),
                enabled: None,
            }],
            ..Default::default()
        };
        overlay.selected = overlay.rows().iter().position(|row| row == "zed").unwrap();
        assert_eq!(overlay.host_state("zed"), "unreadable");
        assert_eq!(overlay.host_glyph("zed"), "!");
        assert_eq!(overlay.host_connect_state("zed"), "unreadable");
        let detail = overlay.detail();
        assert!(detail.contains("could not be read"), "{detail}");
        assert!(detail.contains("unreadable"), "{detail}");
    }

    #[test]
    fn filter_searches_task_words_not_just_names() {
        let overlay = McpsOverlay {
            tab: Tab::Servers,
            query: "browser".into(),
            ..Default::default()
        };
        let rows = overlay.rows();
        assert!(rows.iter().any(|r| r == "Playwright"));
        assert!(!rows.iter().any(|r| r == "Context7"));
    }

    #[test]
    fn a_generic_word_does_not_match_every_catalog_row() {
        let overlay = McpsOverlay {
            tab: Tab::Servers,
            query: "server".into(),
            ..Default::default()
        };
        let rows = overlay.rows();
        assert!(
            rows.len() < CATALOG.len(),
            "a word every row matches is not a filter"
        );
        assert!(!rows.iter().any(|r| r == "Context7"), "{rows:?}");
    }

    #[test]
    fn question_mark_while_filtering_is_text_not_help() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            searching: true,
            ..Default::default()
        };
        let mut app = App::new("s", false);
        let action = overlay.handle_key(
            KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE),
            &mut app,
        );
        assert!(matches!(action, OverlayAction::None));
        assert_eq!(overlay.query, "?");
        assert!(!overlay.show_help);
    }

    #[test]
    fn every_catalog_entry_has_a_verified_install_target() {
        for entry in CATALOG {
            match entry.install {
                Install::Http(url) => assert!(
                    url.starts_with("https://"),
                    "{} has a non-TLS endpoint",
                    entry.name
                ),
                Install::Stdio { command, args } => {
                    assert!(!command.trim().is_empty(), "{} has no command", entry.name);
                    assert!(!args.is_empty(), "{} has no arguments", entry.name);
                }
            }
        }
        let context7 = CATALOG
            .iter()
            .find(|entry| entry.name == "Context7")
            .expect("Context7");
        let entry = context7.install.entry();
        assert_eq!(entry.url, "https://mcp.context7.com/mcp");
        assert!(!entry.is_stdio());
    }

    #[test]
    fn install_writes_a_real_host_entry_for_a_stdio_catalog_row() {
        let dir = std::env::temp_dir().join(format!(
            "memnoth-mcps-install-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let overlay = McpsOverlay::default();
        let playwright = CATALOG
            .iter()
            .find(|entry| entry.name == "Playwright")
            .expect("Playwright");
        let (written, failed) = overlay.install_into(
            "Playwright",
            playwright.install,
            &dir,
            &dir,
            &[ClientKind::Cursor],
        );
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(written.len(), 1, "{written:?}");
        let path = dir.join(".cursor").join("mcp.json");
        let root: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(root["mcpServers"]["Playwright"]["command"], "npx");
        assert_eq!(root["mcpServers"]["Playwright"]["args"][0], "-y");
        assert_eq!(
            root["mcpServers"]["Playwright"]["args"][1],
            "@playwright/mcp@latest"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_setup_command_remains_copyable_beside_the_install() {
        let overlay = McpsOverlay {
            tab: Tab::Servers,
            ..Default::default()
        };
        let (text, message) = overlay.copy_target().expect("a copy target");
        assert_eq!(text, "npx ctx7@latest setup");
        assert!(message.contains("Setup copied"), "{message}");
    }

    #[test]
    fn enter_on_a_host_row_registers_instead_of_copying() {
        // Connect-host Enter runs the real registration against a temp home:
        // the cursor config must exist afterwards, with the outcome reported
        // (verification may fail in a unit-test process — the write is the
        // behaviour under test, and the outcome must survive the reload).
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = agent_context(dir.path());
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Hosts,
            ctx: Some(ctx),
            detected: Some(vec!["cursor".into()]),
            ..Default::default()
        };
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| row == "cursor")
            .expect("cursor is a detected host row");
        let register_ctx = overlay.ctx.clone().expect("overlay context");
        overlay.register_host("cursor", &register_ctx, Some(home.clone()));
        let config = home.join(".cursor").join("mcp.json");
        let root: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(&config).expect("enter must write the cursor config"),
        )
        .unwrap();
        assert!(root["mcpServers"]["memnoth"].is_object(), "{root}");
        assert_eq!(
            root["mcpServers"]["memnoth"]["env"]["MEMNOTH_MCP_PROFILE"], "code",
            "a tab connect writes the code profile: {root}"
        );
        assert!(
            overlay.outcome.is_some(),
            "the registration outcome must survive the reload"
        );
    }

    #[test]
    fn x_on_the_agent_tab_removes_the_server_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = agent_context(dir.path());
        crate::agent_mcp::add(
            &ctx,
            "Context7",
            Some("npx"),
            vec!["-y".into()],
            Default::default(),
            None,
        )
        .unwrap();
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            server_filter: ServerFilter::Agent,
            ctx: Some(ctx.clone()),
            ..Default::default()
        };
        overlay.reload();
        assert_eq!(overlay.rows().len(), 1);
        overlay.remove_agent_selected();
        assert!(crate::agent_mcp::all(&ctx).unwrap().is_empty());
        assert!(
            overlay.outcome.is_some()
                && overlay.outcome.as_ref().unwrap().title.contains("removed"),
            "removal must be reported after the reload: {:?}",
            overlay.outcome
        );
    }

    #[test]
    fn a_small_terminal_says_so_instead_of_rendering_nothing() {
        let mut overlay = McpsOverlay {
            visible: true,
            ..Default::default()
        };
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 40, 10);
        assert!(text.contains("too small"), "{text}");
        assert!(text.contains("60×20"), "{text}");
    }

    #[test]
    fn the_full_screen_shows_counts_and_every_section() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ..Default::default()
        };
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("Hosts"), "{text}");
        assert!(text.contains("Servers"), "{text}");
        assert!(text.contains("Live"), "{text}");
        assert!(text.contains("source"), "{text}");
        assert!(text.contains("Context7"), "{text}");
    }

    #[test]
    fn catalog_rows_are_a_table_not_a_dot_run() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ..Default::default()
        };
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(
            !text.contains("· ·"),
            "empty fields must not emit separators: {text}"
        );
        for heading in ["Name", "Source", "Where", "Enabled", "State"] {
            assert!(text.contains(heading), "missing {heading}: {text}");
        }
    }

    #[test]
    fn hosts_summary_and_in_hosts_filter_are_truthful() {
        let overlay = McpsOverlay {
            tab: Tab::Servers,
            server_filter: ServerFilter::InHosts,
            servers: vec![
                DiscoveredServer {
                    name: "zeta".into(),
                    host: "cursor".into(),
                    enabled: None,
                },
                DiscoveredServer {
                    name: "alpha".into(),
                    host: "cursor".into(),
                    enabled: None,
                },
            ],
            hosts: vec![
                HostRow {
                    client: "zed".into(),
                    registered: false,
                    ok: false,
                    detail: "cannot parse: trailing comma".into(),
                    path: "/home/u/zed/settings.json".into(),
                    transport: None,
                    scope: Some("user"),
                    enabled: None,
                },
                host("claude", true, true),
                HostRow {
                    client: "cursor".into(),
                    registered: false,
                    ok: true,
                    detail: "unreadable: access denied".into(),
                    path: "/home/u/cursor/mcp.json".into(),
                    transport: None,
                    scope: Some("user"),
                    enabled: None,
                },
            ],
            ..Default::default()
        };
        assert_eq!(overlay.rows(), vec!["alpha", "zeta"]);
        let summary = overlay.hosts_summary();
        assert!(summary.contains("1 connected"), "{summary}");
        assert!(summary.contains("2 unreadable"), "{summary}");
    }

    #[test]
    fn a_list_longer_than_the_viewport_draws_a_scrollbar() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ..Default::default()
        };
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 22);
        assert!(
            text.contains('█'),
            "a sixteen-row catalog in a four-row viewport needs a thumb: {text}"
        );
    }

    #[test]
    fn the_detail_block_puts_every_value_in_one_column() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ..Default::default()
        };
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 30);
        let auth = text
            .lines()
            .find(|line| line.contains("OAuth or API key"))
            .unwrap_or_else(|| panic!("no auth detail row: {text}"));
        let install = text
            .lines()
            .find(|line| line.contains("Install") && line.contains("https://"))
            .unwrap_or_else(|| panic!("no install detail row: {text}"));
        let auth_value = auth.find("OAuth").expect("auth value");
        let install_value = install.find("http").expect("install value");
        assert_eq!(auth_value, install_value);
        assert!(
            text.lines().any(|line| line.contains("docs · http")),
            "{text}"
        );
        assert!(text.lines().any(|line| line.contains("Setup")), "{text}");
        assert!(text.lines().any(|line| line.contains("Docs")), "{text}");
    }

    #[test]
    fn screen_reader_mode_uses_words_instead_of_glyphs() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Hosts,
            hosts: vec![host("claude", true, true)],
            detected: Some(vec!["claude".into()]),
            ..Default::default()
        };
        let mut app = App::new("s", false);
        app.screen_reader = ScreenReaderMode::Plain;
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("connected"), "{text}");
        assert!(
            !text.contains('●'),
            "glyphs must be words in plain mode: {text}"
        );
    }

    #[test]
    fn a_host_with_no_config_has_no_scope_to_report() {
        // The Scope column now names the scope this tab will write at (the
        // toggle's answer), so a config-less row reads absent at its scope
        // instead of scope-less; the Wired tab keeps the read-scope word.
        let mut overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![HostRow {
                client: "vscode".into(),
                registered: false,
                ok: true,
                detail: "no config file".into(),
                path: String::new(),
                transport: None,
                scope: None,
                enabled: None,
            }],
            detected: Some(vec!["vscode".into()]),
            ..Default::default()
        };
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| row == "vscode")
            .unwrap();
        assert_eq!(overlay.table_cells("vscode", true)[1], "absent");
        assert_eq!(overlay.table_cells("vscode", true)[2], "project");
        let detail = overlay.detail();
        assert!(detail.contains("State: absent"), "{detail}");
        assert!(detail.contains("Scope: project"), "{detail}");
        assert!(detail.contains("Profile: code (on connect)"), "{detail}");
    }

    #[test]
    fn a_note_does_not_outlive_the_row_it_described() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            note: Some("this sentence used to hide the detail block".into()),
            ..Default::default()
        };
        let mut app = App::new("s", false);
        overlay.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &mut app);
        assert!(overlay.note.is_none());
        assert!(overlay.detail().contains("Install"));
    }

    #[test]
    fn esc_dismisses_a_note_before_it_closes_the_screen() {
        let mut overlay = McpsOverlay {
            visible: true,
            note: Some("note".into()),
            ..Default::default()
        };
        let mut app = App::new("s", false);
        let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
        assert!(matches!(action, OverlayAction::None));
        assert!(overlay.note.is_none());
        let second = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
        assert!(matches!(second, OverlayAction::Close));
    }

    #[test]
    fn the_key_page_shows_its_last_key_instead_of_clipping_it() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ..Default::default()
        };
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE),
            &mut app,
        );
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("every key /mcps answers"), "{text}");
        assert!(text.contains("toggle this help"), "{text}");
        assert!(
            text.contains("back"),
            "the tenth key was cut off by the detail box: {text}"
        );
        assert!(overlay.show_help, "help must be open");
    }

    #[test]
    fn the_header_names_the_endpoint_and_whether_a_token_exists() {
        let mut overlay = McpsOverlay {
            visible: true,
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            ..Default::default()
        };
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("https://memnoth.astrivya.ai/mcp"), "{text}");
        assert!(text.contains("no token"), "{text}");
        assert!(text.contains("[get token]"), "{text}");
        assert!(overlay.token_zone.is_some(), "the ask must be clickable");
        assert!(text.contains("g get token"), "{text}");
        let endpoint = overlay.endpoint.clone();
        overlay.token_state = TokenState::Ready {
            expires_hhmm: String::new(),
            token: String::new(),
            endpoint,
        };
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("token set"), "{text}");
        assert!(!text.contains("[get token]"), "{text}");
        assert!(overlay.token_zone.is_none());
    }

    fn minted_response() -> memnoth_cloud_client::McpTokenResponse {
        memnoth_cloud_client::McpTokenResponse {
            token: "test-token-value".into(),
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            expires_at: "2099-01-02T03:04:05Z".into(),
        }
    }

    #[test]
    fn applying_a_mint_shows_token_set_with_its_expiry() {
        let mut overlay = McpsOverlay {
            visible: true,
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            token_state: TokenState::Minting,
            ..Default::default()
        };
        overlay.apply_mint_result(Ok(minted_response()));
        assert!(overlay.token_present());
        let TokenState::Ready { expires_hhmm, .. } = &overlay.token_state else {
            panic!("a mint must land Ready, got {:?}", overlay.token_state);
        };
        assert_eq!(expires_hhmm.len(), 5, "{expires_hhmm}");
        assert_ne!(expires_hhmm, "--:--");
        let line = overlay.endpoint_line();
        assert!(line.contains("token set"), "{line}");
        assert!(line.contains("expires "), "{line}");
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("token set"), "{text}");
        assert!(text.contains("expires"), "{text}");
    }

    #[test]
    fn a_zero_balance_mint_points_at_the_credits_page() {
        let mut overlay = McpsOverlay {
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            token_state: TokenState::Minting,
            ..Default::default()
        };
        overlay.apply_mint_result(Err(memnoth_cloud_client::CloudError::CreditsExhausted(
            "zero balance".into(),
        )));
        let TokenState::Failed(message) = &overlay.token_state else {
            panic!("402 must land Failed, got {:?}", overlay.token_state);
        };
        assert!(
            message.contains("no credits — top up at https://memnoth.astrivya.ai/app/usage"),
            "{message}"
        );
        assert!(!overlay.token_present());
    }

    #[test]
    fn another_mint_error_is_one_clipped_line_with_a_retry_key() {
        let mut overlay = McpsOverlay {
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            token_state: TokenState::Minting,
            ..Default::default()
        };
        overlay.apply_mint_result(Err(memnoth_cloud_client::CloudError::NetworkError(
            "connection refused\nsecond line that must not show".into(),
        )));
        let TokenState::Failed(message) = &overlay.token_state else {
            panic!(
                "other errors must land Failed, got {:?}",
                overlay.token_state
            );
        };
        assert!(message.contains("connection refused"), "{message}");
        assert!(!message.contains("second line"), "{message}");
        assert!(message.contains("press g to retry"), "{message}");
    }

    #[test]
    fn g_asks_for_a_token_and_waits_for_sign_in_when_signed_out() {
        // No ctx and no account: the transition and the ask are the whole
        // observable, and neither may touch the network or the keyring.
        let mut overlay = McpsOverlay {
            visible: true,
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            ..Default::default()
        };
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
            &mut app,
        );
        assert!(matches!(overlay.token_state, TokenState::Minting));
        assert!(app.mint_token_after_login, "login success must mint next");
    }

    #[test]
    fn clicking_get_token_asks_exactly_like_g() {
        let mut overlay = McpsOverlay {
            visible: true,
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            ..Default::default()
        };
        let app = App::new("s", false);
        let _ = frame_text(&mut overlay, &app, 100, 30);
        let (y, start, end) = overlay.token_zone.expect("the ask has a hit area");
        assert!(end > start);
        let mut app = App::new("s", false);
        overlay.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: start,
                row: y,
                modifiers: KeyModifiers::NONE,
            },
            &mut app,
        );
        assert!(matches!(overlay.token_state, TokenState::Minting));
        assert!(app.mint_token_after_login);
    }

    #[test]
    fn a_mint_parked_on_the_app_lands_on_the_next_open() {
        let mut overlay = McpsOverlay {
            endpoint: "https://memnoth.astrivya.ai/mcp".into(),
            ..Default::default()
        };
        let mut app = App::new("s", false);
        app.pending_mcp_token = Some(crate::tui::app::McpTokenMinted {
            result: Ok(minted_response()),
        });
        overlay.on_open(&mut app);
        assert!(overlay.token_present());
        assert!(app.pending_mcp_token.is_none());
        let line = overlay.endpoint_line();
        assert!(line.contains("token set"), "{line}");
        assert!(line.contains("expires"), "{line}");
    }

    #[test]
    fn enter_on_an_empty_section_says_so() {
        // The Hosts list itself is never empty now (every host has a row);
        // a filter with no match is the empty section Enter must name.
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Hosts,
            detected: Some(Vec::new()),
            query: "zzz".into(),
            ..Default::default()
        };
        let mut app = App::new("s", false);
        overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
        assert!(
            overlay
                .note
                .as_deref()
                .is_some_and(|note| note.contains("Nothing here to connect")),
            "{:?}",
            overlay.note
        );
    }

    #[test]
    fn the_catalog_puts_local_servers_first_without_duplicating_a_suggestion() {
        let overlay = McpsOverlay {
            tab: Tab::Servers,
            servers: vec![
                DiscoveredServer {
                    name: "context7".into(),
                    host: "opencode".into(),
                    enabled: Some(true),
                },
                DiscoveredServer {
                    name: "zeta-local".into(),
                    host: "codex".into(),
                    enabled: Some(false),
                },
            ],
            ..Default::default()
        };
        let rows = overlay.rows();
        assert_eq!(&rows[..2], &["context7", "zeta-local"], "{rows:?}");
        assert_eq!(
            rows.iter().filter(|name| *name == "context7").count(),
            1,
            "a locally wired name must not appear twice: {rows:?}"
        );
        assert!(rows.len() > 2, "suggestions still follow: {rows:?}");
        assert_eq!(overlay.table_cells("context7", true)[1], "host");
        assert_eq!(overlay.table_cells("context7", true)[2], "opencode");
        // Enabled is the agent's own switch; State is what the host configs
        // say. A server the agent does not hold yet is not "off" — it is not
        // there, and the column must say so.
        assert_eq!(overlay.table_cells("context7", true)[3], "off");
        assert_eq!(overlay.table_cells("context7", true)[4], "on");
        assert!(
            overlay.detail().contains("Memnoth did not install it"),
            "local detail must not claim ownership"
        );
    }

    #[test]
    fn local_state_reports_mixed_and_host_side_rows_honestly() {
        let overlay = McpsOverlay {
            servers: vec![
                DiscoveredServer {
                    name: "mixed".into(),
                    host: "opencode".into(),
                    enabled: Some(true),
                },
                DiscoveredServer {
                    name: "mixed".into(),
                    host: "codex".into(),
                    enabled: Some(false),
                },
                DiscoveredServer {
                    name: "host-side".into(),
                    host: "cursor".into(),
                    enabled: None,
                },
            ],
            ..Default::default()
        };
        assert_eq!(overlay.local_state("mixed", true), "mixed");
        assert_eq!(overlay.local_state("host-side", true), "—");
        assert!(
            overlay
                .local_switch_hint("host-side")
                .contains("do not expose a switch")
        );
        assert!(overlay.local_switch_hint("mixed").contains("t toggles"));
    }

    #[test]
    fn the_server_cell_keeps_wiring_and_enablement_one_word() {
        let mut linked = host("opencode", true, true);
        linked.enabled = Some(false);
        let mut no_switch = host("cursor", true, true);
        no_switch.enabled = None;
        let overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![linked, no_switch, host("zed", false, true)],
            ..Default::default()
        };
        assert_eq!(overlay.server_cell("opencode", true), "off");
        assert_eq!(overlay.server_cell("cursor", true), "no switch");
        assert_eq!(overlay.server_cell("zed", true), "not wired");
    }

    #[test]
    fn the_enabled_column_separates_on_off_and_host_side_only() {
        let mut enabled = host("opencode", true, true);
        enabled.enabled = Some(true);
        let mut disabled = host("vscode", true, true);
        disabled.enabled = Some(false);
        let mut host_side = host("cursor", true, true);
        host_side.enabled = None;
        let mut unregistered = host("zed", false, true);
        unregistered.enabled = None;
        let overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![enabled, disabled, host_side, unregistered],
            ..Default::default()
        };

        assert_eq!(overlay.enabled_cell("opencode", true), "on");
        assert_eq!(overlay.enabled_cell("vscode", true), "off");
        assert_eq!(overlay.enabled_cell("cursor", true), "—");
        assert_eq!(overlay.enabled_cell("zed", true), "·");
        assert!(overlay.enabled_cell("opencode", false).contains("on"));
        assert!(overlay.enabled_cell("vscode", false).contains("off"));

        // The hint has to say which of the three states the row is in, or the
        // `—` reads as "off" and space looks broken.
        assert!(overlay.switch_hint("opencode").contains("turns it off"));
        assert!(overlay.switch_hint("vscode").contains("turns it on"));
        assert!(overlay.switch_hint("cursor").contains("turns it off"));
        assert!(overlay.switch_hint("zed").contains("nothing to switch"));
    }

    #[test]
    fn the_catalog_separates_the_machine_from_the_suggestions() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            servers: vec![DiscoveredServer {
                name: "context7".into(),
                host: "opencode".into(),
                enabled: Some(true),
            }],
            ..Default::default()
        };
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 110, 32);
        assert!(text.contains("in host configs · 1"), "{text}");
        assert!(text.contains("suggested · "), "{text}");
        // A rule is not a row: the selection starts on the server under it.
        assert!(matches!(overlay.list_entries()[0], ListEntry::Group { .. }));
        assert_eq!(overlay.rows()[0], "context7");
    }

    #[test]
    fn space_on_the_enabled_cell_connects_a_catalog_entry_to_the_agent() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = agent_context(dir.path());
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ctx: Some(ctx.clone()),
            ..Default::default()
        };
        let name = "Context7".to_string();
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| *row == name)
            .expect("the catalog still lists Context7");
        assert_eq!(overlay.agent_enabled_cell(&name, true), "off");
        overlay.space();
        let servers = crate::agent_mcp::all(&ctx).unwrap();
        assert_eq!(servers.len(), 1);
        assert!(servers[0].enabled);
        assert_eq!(overlay.agent_enabled_cell(&name, true), "on");
        let outcome = overlay
            .outcome
            .as_ref()
            .expect("space reports what it wrote");
        assert!(outcome.ok, "a completed write is not a warning");
        assert!(outcome.title.contains("connected to the agent"));
        assert!(
            outcome.lines[0].1.contains("mcp_servers.json"),
            "{:?}",
            outcome.lines
        );
        // The second press turns the agent's copy off instead of dropping it.
        overlay.space();
        assert!(!crate::agent_mcp::all(&ctx).unwrap()[0].enabled);
        assert_eq!(overlay.agent_enabled_cell(&name, true), "off");
    }

    /// Two sealed `mn-call/1` receipts, copied from doctor's golden vectors so
    /// this test drives the real verifier instead of a locally re-sealed
    /// approximation of it.
    const VALID_RECEIPTS: &str = r#"{"schema":"mn-call/1","origin_seq":1,"prev_hash":"sha256:0000000000000000000000000000000000000000000000000000000000000000","recorded_at_ms":1000,"tool_name":"mem_search","definition_hash":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","args_hash":"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","result_hash":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","principal":"alice","session_id":"session-1","client":"test-host","ok":true,"duration_ms":3,"receipt_hash":"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee"}
{"schema":"mn-call/1","origin_seq":2,"prev_hash":"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee","recorded_at_ms":2000,"tool_name":"now","definition_hash":"sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd","args_hash":"sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","result_hash":"sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff","principal":null,"session_id":null,"client":null,"ok":true,"duration_ms":1,"receipt_hash":"sha256:2c315d037d66e5d4b99784a732bbaf1c647205877bd84ec1233a0cafa3535465"}
"#;

    #[test]
    fn receipt_status_formatting_shows_severity_and_first_bad_detail() {
        let cases = [
            (
                ReceiptChainStatus::Verified { count: 3 },
                "Ok · verified 3 receipts",
            ),
            (
                ReceiptChainStatus::Verified { count: 1 },
                "Ok · verified 1 receipt",
            ),
            (
                ReceiptChainStatus::Verified { count: 0 },
                "Ok · verified 0 receipts",
            ),
            (
                ReceiptChainStatus::Broken {
                    detail: "chain break at origin_seq 2: expected origin_seq 1".into(),
                },
                "Fail · chain break at origin_seq 2: expected origin_seq 1",
            ),
            (ReceiptChainStatus::NoLog, "Warn · no call receipts yet"),
        ];
        for (status, expected) in cases {
            let line = format_receipt_chain_status(&status);
            assert_eq!(line, expected, "{status:?}");
            assert!(!line.contains('\n'), "{line}");
        }
        assert!(
            format_receipt_chain_status(&ReceiptChainStatus::NoContext).starts_with("Warn"),
            "no path to check is a warning, not a verified chain"
        );
        assert!(
            !format_receipt_chain_status(&ReceiptChainStatus::NoLog).contains("Failed"),
            "a missing log is not a repaired or failed chain"
        );
    }

    #[test]
    fn verify_receipt_chain_counts_a_valid_chain_and_names_the_first_break() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("receipts").join("mcp-call-receipts.jsonl");
        std::fs::create_dir_all(path.parent().expect("receipts dir")).unwrap();
        assert_eq!(verify_receipt_chain(&path), ReceiptChainStatus::NoLog);

        std::fs::write(&path, VALID_RECEIPTS).unwrap();
        assert_eq!(
            verify_receipt_chain(&path),
            ReceiptChainStatus::Verified { count: 2 }
        );

        // Editing a stored field breaks that receipt's own hash. The verdict
        // carries the verifier's detail, which names the first bad seq.
        let tampered = VALID_RECEIPTS.replace("mem_search", "mem_search_x");
        std::fs::write(&path, tampered).unwrap();
        let status = verify_receipt_chain(&path);
        let ReceiptChainStatus::Broken { detail } = status else {
            panic!("a tampered chain must be broken: {status:?}");
        };
        assert!(detail.contains("origin_seq 1"), "{detail}");
        assert!(detail.contains("receipt_hash mismatch"), "{detail}");

        // Rewriting a predecessor link breaks the second receipt even though
        // its own body is internally consistent.
        let relinked = VALID_RECEIPTS.replacen(
            "\"origin_seq\":2,\"prev_hash\":\"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee\"",
            "\"origin_seq\":2,\"prev_hash\":\"sha256:0000000000000000000000000000000000000000000000000000000000000000\"",
            1,
        );
        std::fs::write(&path, relinked).unwrap();
        let status = verify_receipt_chain(&path);
        let ReceiptChainStatus::Broken { detail } = status else {
            panic!("a rewired predecessor must break the chain: {status:?}");
        };
        assert!(detail.contains("origin_seq 2"), "{detail}");
    }

    #[test]
    fn v_key_verifies_the_chain_beside_the_vault_and_shows_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = agent_context(dir.path());
        let path = dir
            .path()
            .join("state")
            .join("receipts")
            .join("mcp-call-receipts.jsonl");
        std::fs::create_dir_all(path.parent().expect("receipts dir")).unwrap();
        std::fs::write(&path, VALID_RECEIPTS).unwrap();

        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ctx: Some(ctx),
            ..Default::default()
        };
        assert!(
            overlay.help_text().iter().any(|(key, _)| *key == "v"),
            "the key page must document v"
        );
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            &mut app,
        );
        assert_eq!(
            overlay.receipt_status,
            Some(ReceiptChainStatus::Verified { count: 2 })
        );
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("Ok · verified 2 receipts"), "{text}");

        // A break renders as Fail with the verifier's first-bad detail, not a
        // bare sequence number and not a repair command.
        std::fs::write(&path, VALID_RECEIPTS.replace("mem_search", "mem_search_x")).unwrap();
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            &mut app,
        );
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 100, 30);
        assert!(text.contains("Fail"), "{text}");
        assert!(text.contains("origin_seq 1"), "{text}");
        assert!(text.contains("receipt_hash mismatch"), "{text}");
        assert!(
            !text.contains("retry"),
            "verify must not invent a repair: {text}"
        );

        // No chain file beside this vault yet: the screen says so instead
        // of reporting an empty chain as verified.
        let missing = tempfile::tempdir().unwrap();
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ctx: Some(agent_context(missing.path())),
            ..Default::default()
        };
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            &mut app,
        );
        assert_eq!(overlay.receipt_status, Some(ReceiptChainStatus::NoLog));
        assert!(
            overlay.detail().contains("Warn · no call receipts yet"),
            "{}",
            overlay.detail()
        );

        // Without a vault context there is no path to check.
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ..Default::default()
        };
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            &mut app,
        );
        assert_eq!(overlay.receipt_status, Some(ReceiptChainStatus::NoContext));
    }

    fn agent_context(dir: &std::path::Path) -> AppContext {
        AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: dir.join("state"),
            vault_path: dir.join("state").join("vault.db"),
            namespace: "default".into(),
            graph_path: dir.join(".memnoth").join("graph.db"),
            sessions_dir: dir.join("state").join("sessions"),
            config_path: dir.join("state").join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: false,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        }
    }

    #[test]
    fn the_agent_tab_lists_its_servers_and_a_click_on_enabled_toggles_one() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = agent_context(dir.path());
        crate::agent_mcp::add(
            &ctx,
            "context7",
            Some("npx"),
            vec!["-y".into(), "@upstash/context7-mcp".into()],
            Default::default(),
            None,
        )
        .unwrap();
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            server_filter: ServerFilter::Agent,
            ctx: Some(ctx.clone()),
            ..Default::default()
        };
        overlay.reload();
        assert_eq!(overlay.rows(), vec!["context7"]);
        assert_eq!(overlay.table_cells("context7", true)[1], "agent");
        assert_eq!(overlay.table_cells("context7", true)[2], "stdio");
        assert_eq!(overlay.table_cells("context7", true)[3], "on");

        let app = App::new("s", false);
        let _ = frame_text(&mut overlay, &app, 100, 30);
        let (start, _) = overlay
            .toggle_zone
            .expect("the Enabled cell has a hit area");
        let mut app = App::new("s", false);
        overlay.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: start,
                row: overlay.rows_area.y,
                modifiers: KeyModifiers::NONE,
            },
            &mut app,
        );
        assert!(
            !crate::agent_mcp::all(&ctx).unwrap()[0].enabled,
            "a click on Enabled must write the agent's own list"
        );
        assert_eq!(overlay.agent_enabled_cell("context7", true), "off");
    }

    #[test]
    fn a_click_selects_its_row_and_a_tab_click_switches_section() {
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ..Default::default()
        };
        let app = App::new("s", false);
        let _ = frame_text(&mut overlay, &app, 100, 30);
        let rows_area = overlay.rows_area;
        let tabs_area = overlay.tabs_area;
        let mut app = App::new("s", false);
        overlay.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: rows_area.x + 2,
                row: rows_area.y + 2,
                modifiers: KeyModifiers::NONE,
            },
            &mut app,
        );
        // The first line is the "suggested" rule, so the second selectable
        // row sits one line lower than its index.
        assert_eq!(overlay.selected, 1);
        let (start, _, tab) = overlay.tab_zones[0];
        assert_eq!(tab, Tab::Hosts);
        overlay.handle_mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: start + 1,
                row: tabs_area.y,
                modifiers: KeyModifiers::NONE,
            },
            &mut app,
        );
        assert_eq!(overlay.tab, Tab::Hosts);
    }

    fn journal_event(
        client: Option<&str>,
        tool: &str,
        status: live::LiveStatus,
        latency_ms: u64,
        ago_ms: i64,
        preview: Option<&str>,
    ) -> live::LiveEvent {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or(0);
        live::LiveEvent {
            ts_ms: now_ms - ago_ms,
            pid: 7,
            client: client.map(str::to_string),
            client_version: Some("1.0".to_string()),
            tool: tool.to_string(),
            args_keys: vec!["q".to_string()],
            args_bytes: 9,
            args_preview: preview.map(str::to_string),
            status,
            latency_ms,
            receipt: Some("rc_test".to_string()),
            error: (status == live::LiveStatus::Error).then(|| "boom".to_string()),
        }
    }

    fn live_overlay(events: Vec<live::LiveEvent>) -> McpsOverlay {
        McpsOverlay {
            visible: true,
            tab: Tab::Live,
            live: live::LiveState::from_events(events),
            ..Default::default()
        }
    }

    #[test]
    fn the_live_tab_renders_statistics_chips_and_the_stream() {
        let mut overlay = live_overlay(vec![
            journal_event(
                Some("cursor"),
                "mem_now",
                live::LiveStatus::Error,
                3,
                2_000,
                None,
            ),
            journal_event(
                Some("claude"),
                "mem_search",
                live::LiveStatus::Ok,
                12,
                1_000,
                None,
            ),
        ]);
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 110, 30);
        assert!(text.contains("req/min 2"), "{text}");
        assert!(text.contains("hosts 2"), "{text}");
        assert!(text.contains("errors 1"), "{text}");
        assert!(text.contains("avg 8ms"), "{text}");
        assert!(text.contains("[All 2]"), "{text}");
        assert!(text.contains("mem_search"), "{text}");
        assert!(text.contains("mem_now"), "{text}");
        assert!(text.contains("end follow"), "{text}");
        assert!(text.contains("enter detail"), "{text}");
        // Newest at the bottom: the cursor call is older, so it sits above.
        let claude_row = text.find("mem_search").expect("claude row");
        let cursor_row = text.find("mem_now").expect("cursor row");
        assert!(cursor_row < claude_row, "oldest first, newest last: {text}");
    }

    #[test]
    fn enter_opens_detail_and_v_reveals_recorded_values() {
        let mut overlay = live_overlay(vec![journal_event(
            Some("claude"),
            "mem_search",
            live::LiveStatus::Ok,
            5,
            1_000,
            Some("preview-token"),
        )]);
        let mut app = App::new("s", false);
        overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
        assert!(overlay.live.detail_open());
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 110, 30);
        assert!(text.contains("rc_test"), "{text}");
        assert!(
            !text.contains("preview-token"),
            "values stay hidden until v: {text}"
        );
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            &mut app,
        );
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 110, 30);
        assert!(text.contains("preview-token"), "{text}");
        // Esc folds the detail block instead of closing the screen.
        let mut app = App::new("s", false);
        let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
        assert!(matches!(action, OverlayAction::None));
        assert!(!overlay.live.detail_open());
    }

    #[test]
    fn v_names_the_server_when_no_values_were_recorded() {
        let mut overlay = live_overlay(vec![journal_event(
            Some("claude"),
            "mem_search",
            live::LiveStatus::Ok,
            5,
            1_000,
            None,
        )]);
        let mut app = App::new("s", false);
        overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
            &mut app,
        );
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 110, 30);
        assert!(text.contains("values hidden by server"), "{text}");
    }

    #[test]
    fn space_pauses_following_and_end_resumes_it() {
        let mut overlay = live_overlay(vec![
            journal_event(Some("claude"), "a", live::LiveStatus::Ok, 1, 3_000, None),
            journal_event(Some("claude"), "b", live::LiveStatus::Ok, 1, 2_000, None),
            journal_event(Some("claude"), "c", live::LiveStatus::Ok, 1, 1_000, None),
        ]);
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            &mut app,
        );
        assert!(!overlay.live.is_following(), "space pauses");
        let mut app = App::new("s", false);
        overlay.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &mut app);
        assert_eq!(overlay.live.selected(), 1);
        let mut app = App::new("s", false);
        overlay.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &mut app);
        assert!(overlay.live.is_following(), "end resumes following");
        assert_eq!(overlay.live.selected(), 2);
        let app = App::new("s", false);
        let text = frame_text(&mut overlay, &app, 110, 30);
        assert!(
            !text.contains("paused"),
            "following shows no pause mark: {text}"
        );
    }

    #[test]
    fn the_live_empty_states_name_the_journal_and_the_filter() {
        let mut absent = live_overlay(Vec::new());
        let app = App::new("s", false);
        let text = frame_text(&mut absent, &app, 110, 30);
        assert!(
            text.contains("No MCP traffic yet") && text.contains("Hosts tab"),
            "{text}"
        );

        let mut filtered = live_overlay(vec![journal_event(
            Some("claude"),
            "mem_search",
            live::LiveStatus::Ok,
            5,
            1_000,
            None,
        )]);
        filtered.live.set_filter(Some("cursor".to_string()));
        let app = App::new("s", false);
        let text = frame_text(&mut filtered, &app, 110, 30);
        assert!(text.contains("No traffic from cursor yet."), "{text}");
    }

    #[test]
    fn c_cycles_the_client_filter_on_live() {
        let mut overlay = live_overlay(vec![
            journal_event(Some("cursor"), "a", live::LiveStatus::Ok, 1, 2_000, None),
            journal_event(Some("claude"), "b", live::LiveStatus::Ok, 1, 1_000, None),
        ]);
        assert_eq!(overlay.live.filter(), None);
        for expected in [Some("claude"), Some("cursor"), None] {
            let mut app = App::new("s", false);
            overlay.handle_key(
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
                &mut app,
            );
            assert_eq!(overlay.live.filter(), expected);
        }
    }

    #[test]
    fn suggested_install_opens_a_target_picker_and_cancel_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = agent_context(dir.path());
        let mut overlay = McpsOverlay {
            visible: true,
            tab: Tab::Servers,
            ctx: Some(ctx),
            detected: Some(vec!["cursor".into()]),
            ..Default::default()
        };
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| row == "Context7")
            .expect("suggested row");
        let mut app = App::new("s", false);
        overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
        assert_eq!(overlay.install_name.as_deref(), Some("Context7"));
        assert_eq!(overlay.rows(), vec!["cursor"]);
        assert!(overlay.install_targets.contains(&ClientKind::Cursor));
        // Space unchecks the only target; Enter refuses to write zero hosts.
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
            &mut app,
        );
        assert!(overlay.install_targets.is_empty());
        overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
        assert!(overlay.install_name.is_some());
        assert!(
            overlay
                .note
                .as_deref()
                .is_some_and(|note| note.contains("No target host")),
            "{:?}",
            overlay.note
        );
        overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
        assert!(overlay.install_name.is_none());
        assert!(
            !dir.path().join(".cursor").join("mcp.json").exists(),
            "cancelling the picker must not write a config"
        );
    }

    #[test]
    fn a_parked_disabled_host_is_named_and_offered_for_enable() {
        let mut overlay = McpsOverlay {
            tab: Tab::Hosts,
            hosts: vec![HostRow {
                client: "cursor".into(),
                registered: false,
                ok: true,
                detail: "disabled (parked) — enable to restore `memnoth`".into(),
                path: "/home/u/.cursor/mcp.json".into(),
                transport: None,
                scope: Some("user"),
                enabled: Some(false),
            }],
            connect_states: BTreeMap::from([("cursor".to_string(), "disabled")]),
            ..Default::default()
        };
        overlay.selected = overlay
            .rows()
            .iter()
            .position(|row| row == "cursor")
            .unwrap();
        assert_eq!(overlay.host_connect_state("cursor"), "disabled");
        assert_eq!(overlay.enabled_cell("cursor", true), "off");
        assert!(
            overlay.hosts_summary().contains("1 disabled"),
            "{}",
            overlay.hosts_summary()
        );
        let detail = overlay.detail();
        assert!(detail.contains("State: disabled"), "{detail}");
        assert!(detail.contains("switched off here"), "{detail}");
    }
}
