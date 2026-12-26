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

use crate::context::AppContext;
use crate::mcp::HostLaunch;
use crate::mcp::clients::{
    ClientKind, DiscoveredServer, Registration, Transport as ClientTransport,
};
use crate::tui::app::{App, ScreenReaderMode};
use crate::tui::overlays::live::{self, LiveState};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use memnoth_mcp_client::ServerConfig;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transport {
    Stdio,
    Http,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    None,
    OAuth,
    ApiKey,
    /// Either OAuth or an API key is accepted.
    Both,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    /// Connecting Memnoth to coding agents is the primary job, so `/mcps`
    /// opens here. Live traffic is one key away.
    #[default]
    Hosts,
    Servers,
    Live,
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
    /// A lightweight local MCP config read, used to notice changes applied by
    /// the paired companion while this overlay remains open.
    host_refresh_rx: Option<Receiver<Result<u64, String>>>,
    /// Hash of the last host state this overlay rendered.
    host_refresh_fingerprint: Option<u64>,
    /// Last start time for the background host-state read.
    host_refresh_started: Option<Instant>,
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
/// Environment variable naming the receipt file explicitly. The rule is the
/// one `doctor` documents for its call-receipt check: env override when set
/// and non-blank, else `<vault parent>/receipts/mcp-call-receipts.jsonl`.
const RECEIPT_CHAIN_PATH_ENV: &str = "MEMNOTH_MCP_CALL_RECEIPT_PATH";
#[cfg(test)]
mod tests;

include!("mcps/actions.rs");
include!("mcps/core_1.rs");
include!("mcps/core_2.rs");
include!("mcps/core_3.rs");
include!("mcps/core_4.rs");
include!("mcps/core_5.rs");
include!("mcps/overlay_impl_1.rs");
include!("mcps/view.rs");
