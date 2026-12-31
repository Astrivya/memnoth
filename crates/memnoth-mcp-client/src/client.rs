//! The client: discovery, a cached tool list, and calls.
//!
//! Three decisions worth stating, because each one is a place clients usually go wrong:
//!
//! * **Discovery is fast-path first, standard second.** `connect` tries memnoth's stateless
//!   `server/discover`; a server that does not speak it falls back to the standard
//!   `initialize` → `notifications/initialized` → `tools/list` lifecycle. The version the server
//!   names during negotiation is carried on every later request.
//! * **`tools/list` is read to exhaustion, within budgets.** A `nextCursor` that is not followed
//!   is silent data loss, and a model that cannot see the tool cannot call it — but the walk is
//!   bounded on pages, items, bytes and elapsed time, a repeated cursor is an error rather than
//!   a long loop, and a duplicate tool name keeps its first definition.
//! * **Definitions are cached, and the cache carries the server's own expiry.** A cached list is
//!   served until the server announced a change (the stale flag), until its `ttlMs` ran out
//!   (checked on access, never by a background timer), or until `refresh_tools` is called by
//!   someone who knows better. A server that advertises pushed list changes is asked once, at
//!   connect, for a listen subscription where the transport can cheaply hold one — and the
//!   answer, including "no", never blocks or fails the reads that follow.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::protocol;
use crate::recovery::{
    CallId, CallIdInput, IdempotencyGuard, LogicalCall, RecoveryPolicy, RetryDecision,
    classify_error, generate_call_id, retry_decision,
};
use crate::transport::Transport;

/// How many pages of `tools/list` this client will follow before deciding the server is looping.
pub const MAX_TOOL_PAGES: usize = 50;

/// How many tools `tools/list` may return across all pages of one walk before the walk is
/// refused. Counted as the server returns them, before duplicate names are dropped: a server
/// cannot spend unbounded memory on repeats either.
pub const MAX_TOOL_ITEMS: usize = 10_000;

/// How many bytes of `tools/list` result JSON one walk may collect before it is refused,
/// measured as the serialised `result` of each page. A page count alone does not bound this:
/// fifty pages of a large schema each are a great deal of memory.
pub const MAX_TOOL_LIST_BYTES: usize = 16 * 1024 * 1024;

/// How long one whole `tools/list` walk may take, across every page, before it is refused.
/// The per-request timeout bounds one page; this bounds the sum, so a slow trickle of pages
/// cannot hold a turn for fifty request timeouts.
pub const MAX_TOOL_LIST_ELAPSED: Duration = Duration::from_secs(60);

/// The budgets bounding one `tools/list` walk. Breaching any one is a distinct named error
/// and discards the partial list: presenting half a tool list as the whole list is the
/// silent data loss the walk exists to prevent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolListBudgets {
    pub max_pages: usize,
    pub max_items: usize,
    pub max_bytes: usize,
    pub max_elapsed: Duration,
}

impl Default for ToolListBudgets {
    fn default() -> Self {
        Self {
            max_pages: MAX_TOOL_PAGES,
            max_items: MAX_TOOL_ITEMS,
            max_bytes: MAX_TOOL_LIST_BYTES,
            max_elapsed: MAX_TOOL_LIST_ELAPSED,
        }
    }
}

/// The conservative retry preset: fewer retries, longer waits.
///
/// Built on [`RecoveryPolicy::default`] so the connect, idle and call
/// deadlines — and the `backoff_cap` — keep their default values, and
/// only the retry fields move: `max_retries` drops from the default 5
/// to 2 and `backoff_base` rises from the default 1s to 4s (still
/// below the unchanged 30s cap, so every wait stays within the
/// existing cap). Fewer, slower retries suit a call whose failure is
/// likely to persist or whose repetitions are expensive: the loop
/// stops after two retries — the budget-stop behaviour
/// `retry_decision` already encodes for any policy — rather than
/// spending the default budget.
pub fn conservative_policy() -> RecoveryPolicy {
    RecoveryPolicy {
        max_retries: 2,
        backoff_base: Duration::from_secs(4),
        ..RecoveryPolicy::default()
    }
}

/// The aggressive retry preset: more retries, shorter waits.
///
/// Built on [`RecoveryPolicy::default`] so the connect, idle and call
/// deadlines — and the `backoff_cap` — keep their default values, and
/// only the retry fields move: `max_retries` rises from the default 5
/// to 10 and `backoff_base` drops from the default 1s to 250ms (still
/// below the unchanged 30s cap). More, quicker retries suit a cheap
/// read against a failure likely to clear in moments; the same
/// budget-stop behaviour in `retry_decision` still bounds the loop,
/// now after ten retries instead of five, and every wait stays
/// within the existing cap.
pub fn aggressive_policy() -> RecoveryPolicy {
    RecoveryPolicy {
        max_retries: 10,
        backoff_base: Duration::from_millis(250),
        ..RecoveryPolicy::default()
    }
}

/// A stable, human-readable summary of the two retry presets: one line
/// each, naming the retry budget and the backoff base in milliseconds.
///
/// Pure and derived from [`conservative_policy`] and
/// [`aggressive_policy`] themselves, so the text cannot drift from the
/// policies it describes — changing a preset's retries or base changes
/// this output without a second edit.
pub fn render_presets_text() -> String {
    let conservative = conservative_policy();
    let aggressive = aggressive_policy();
    format!(
        "conservative retries={} base_ms={}\naggressive retries={} base_ms={}",
        conservative.max_retries,
        conservative.backoff_base.as_millis(),
        aggressive.max_retries,
        aggressive.backoff_base.as_millis(),
    )
}

/// What the server said about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    /// The revision the server actually speaks, which may differ from the one requested.
    pub protocol: String,
}

/// One tool, as the server described it.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// The server's `annotations.readOnlyHint`: `Some(true)` read-only,
    /// `Some(false)` may mutate, `None` the server did not say.
    pub read_only_hint: Option<bool>,
    /// The server's `annotations.destructiveHint`: `Some(true)` destructive,
    /// `Some(false)` not destructive, `None` the server did not say.
    pub destructive_hint: Option<bool>,
    /// The server's `annotations.idempotentHint`: `Some(true)` idempotent,
    /// `Some(false)` not idempotent, `None` the server did not say.
    pub idempotent_hint: Option<bool>,
    /// The server's `annotations.openWorldHint`: `Some(true)` reaches out to
    /// an open world, `Some(false)` does not, `None` the server did not say.
    pub open_world_hint: Option<bool>,
}

impl ToolInfo {
    fn from_wire(value: &Value) -> Option<Self> {
        Some(Self {
            name: value.get("name")?.as_str()?.to_string(),
            description: match value.get("description").and_then(Value::as_str) {
                Some(description) => description.to_string(),
                None => String::new(),
            },
            input_schema: match value.get("inputSchema") {
                Some(schema) => schema.clone(),
                // A tool with no schema takes no arguments; `{}` says that rather than failing
                // the whole list over one sloppy definition.
                None => Value::Object(serde_json::Map::new()),
            },
            read_only_hint: value
                .pointer("/annotations/readOnlyHint")
                .and_then(Value::as_bool),
            destructive_hint: value
                .pointer("/annotations/destructiveHint")
                .and_then(Value::as_bool),
            idempotent_hint: value
                .pointer("/annotations/idempotentHint")
                .and_then(Value::as_bool),
            open_world_hint: value
                .pointer("/annotations/openWorldHint")
                .and_then(Value::as_bool),
        })
    }
}

/// Follow `tools/list` pages to exhaustion under `budgets`, returning the collected tools.
///
/// `fetch_page` is handed the cursor to send (`None` for the first page) and returns that
/// page's `result`. The rules of the walk:
///
/// * Absent or `null` `nextCursor` ends the list. An empty string is a cursor like any
///   other and is followed; it is never treated as the end.
/// * A present but non-string `nextCursor` is a protocol error naming `server` and the type
///   received, never a silent end of list.
/// * A cursor the server has already returned — immediately or in a cycle — is an error
///   before it is followed again, rather than after every page budget is spent. Cursors are
///   only ever compared for equality: never parsed, modified or persisted beyond the walk.
/// * A tool name seen again keeps its first definition; later definitions are dropped.
/// * Pages, items, bytes and elapsed time are bounded by `budgets`, each breach a distinct
///   named error. Bytes are the serialised `result` JSON summed over pages; items are the
///   tools the server returned over pages, counted before deduplication.
///
/// Any error discards the partial collection: a truncated list presented as complete would
/// hide tools from the model without a signal.
pub fn follow_tool_pages<F>(
    budgets: ToolListBudgets,
    server: &str,
    mut fetch_page: F,
) -> Result<Vec<ToolInfo>>
where
    F: FnMut(Option<&str>) -> Result<Value>,
{
    let started = Instant::now();
    let mut collected: Vec<ToolInfo> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut seen_cursors: HashSet<String> = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut pages_fetched: usize = 0;
    let mut items_returned: usize = 0;
    let mut total_bytes: usize = 0;

    loop {
        if pages_fetched >= budgets.max_pages {
            bail!(
                "the server kept returning a nextCursor after {} pages; refusing to loop",
                budgets.max_pages
            );
        }
        // Between pages, not before the first: a deadline is about work done, and checking
        // before any fetch would make a zero budget refuse a walk that has spent nothing.
        if pages_fetched > 0 {
            check_elapsed(started, budgets.max_elapsed, server)?;
        }
        let result = fetch_page(cursor.as_deref())?;
        pages_fetched += 1;
        check_elapsed(started, budgets.max_elapsed, server)?;

        let page_bytes = serde_json::to_vec(&result)
            .context("cannot measure a `tools/list` page")?
            .len();
        total_bytes = total_bytes.saturating_add(page_bytes);
        if total_bytes > budgets.max_bytes {
            bail!(
                "`tools/list` from `{server}` exceeded the bytes budget: the server returned \
                 more than {} bytes of tool list JSON; refusing to collect an unbounded list",
                budgets.max_bytes
            );
        }

        if let Some(tools) = result.get("tools").and_then(Value::as_array) {
            for wire in tools {
                items_returned += 1;
                if items_returned > budgets.max_items {
                    bail!(
                        "`tools/list` from `{server}` exceeded the items budget: the server \
                         returned more than {} tools; refusing to collect an unbounded list",
                        budgets.max_items
                    );
                }
                if let Some(info) = ToolInfo::from_wire(wire)
                    && seen_names.insert(info.name.clone())
                {
                    collected.push(info);
                }
            }
        }

        let next_cursor = match result.get("nextCursor") {
            None | Some(Value::Null) => None,
            Some(Value::String(next)) => Some(next.clone()),
            Some(other) => bail!(
                "`tools/list` protocol error from `{server}`: nextCursor must be a string \
                 cursor or absent, but the server sent a {}",
                json_type_name(other)
            ),
        };
        let Some(next) = next_cursor else {
            return Ok(collected);
        };
        if !seen_cursors.insert(next.clone()) {
            bail!(
                "`tools/list` cursor loop from `{server}`: the server returned cursor `{}` \
                 twice; refusing to loop",
                truncated_cursor(&next)
            );
        }
        cursor = Some(next);
    }
}

fn check_elapsed(started: Instant, max_elapsed: Duration, server: &str) -> Result<()> {
    if started.elapsed() > max_elapsed {
        bail!(
            "`tools/list` from `{server}` exceeded the elapsed budget: pagination took longer \
             than {max_elapsed:?}; refusing to be held by a slow trickle of pages"
        );
    }
    Ok(())
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A cursor in an error message, cut short: cursors travel unlogged by design, and a long
/// one is no more informative truncated than whole.
fn truncated_cursor(cursor: &str) -> String {
    const SHOWN: usize = 32;
    let mut shown: String = cursor.chars().take(SHOWN).collect();
    if cursor.char_indices().nth(SHOWN).is_some() {
        shown.push_str("...");
    }
    shown
}

/// What a `tools/call` returned.
#[derive(Clone, Debug, PartialEq)]
pub struct CallOutcome {
    pub content: Vec<Value>,
    /// The server's own verdict. A tool that answers "that file does not exist" is not a transport
    /// failure, and a caller that treats it as one loses the server's explanation.
    pub is_error: bool,
}

impl CallOutcome {
    /// The text blocks joined, which is what a model reads.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Where the one `subscriptions/listen` attempt made at connect landed.
///
/// The attempt happens once, at connect, and only when the server
/// advertised `tools.listChanged: true`. It is never retried by `tools()`
/// or `call()`: a refused or unheld subscription leaves the stale flag
/// and TTL expiry in charge, which already bound how long a changed list
/// can be served.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ListenState {
    /// The server did not advertise pushed tool-list changes, so no
    /// listen request was sent. A conforming server that never promised
    /// push is never asked for it.
    #[default]
    NotAdvertised,
    /// The server advertised pushed changes but listen is not available
    /// on this connection: the transport makes no attempt (stdio, whose
    /// unsolicited frames already queue for classification), a held
    /// stream could not be opened, or the bounded probe was refused —
    /// a method-not-found from a server without the RPC included. Freshness
    /// continues through the stale flag and TTL expiry.
    Unsupported,
    /// The server accepted the bounded `subscriptions/listen` probe, but
    /// the transport cannot hold that stream open (probe-only), so no
    /// stream is being read while idle. Announcements can still arrive
    /// beside later replies and are classified as usual.
    ProbeAccepted,
    /// A held listen stream was opened through the transport. Frames it
    /// delivers while idle enter the same pending queue as any other
    /// notification and mark the cached list stale.
    Listening,
}

/// The most a `subscriptions/listen` attempt at connect may wait for its
/// acknowledgement, whatever the connect timeout is. A server that
/// holds the probe connection open as its stream cannot be read
/// incrementally by a probe-only transport: waiting the full request
/// timeout for it would only delay `connect`, so the attempt is bounded
/// here and its failure degrades to [`ListenState::Unsupported`].
const LISTEN_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The most telling a server about an abandoned request may add to a call
/// that already ran out of time.
const CANCEL_TIMEOUT: Duration = Duration::from_secs(1);

/// Whether a discovery or `initialize` result advertises pushed tool-list
/// changes (`capabilities.tools.listChanged`).
fn tools_list_changed_advertised(result: &Value) -> bool {
    result
        .pointer("/capabilities/tools/listChanged")
        .and_then(Value::as_bool)
        == Some(true)
}

/// The `subscriptions/listen` request asking for tool-list-change
/// announcements, in the named revision. Built here rather than in
/// `protocol.rs` because the listen attempt is connect-time client
/// policy, not wire vocabulary shared with anyone else.
fn subscriptions_listen_request(id: u64, protocol_version: &str) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": crate::transport::SUBSCRIPTIONS_LISTEN,
        "params": {
            "toolsListChanged": true,
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": protocol_version,
                "io.modelcontextprotocol/clientCapabilities": { "tools": {} },
            },
        },
    })
}

/// The expiry bounding one cached list fetch: the earlier of the
/// discovery `ttlMs` and the `ttlMs` the list pages themselves carried,
/// either of which may be absent. The list's own hint is the more
/// specific one; the discovery hint is the floor the connect-time answer
/// set. Taking the minimum honours whichever server statement expires
/// first, and `None` on both sides means nothing expires the cache.
fn effective_tools_ttl_ms(discover_ttl_ms: Option<u64>, list_ttl_ms: Option<u64>) -> Option<u64> {
    match (discover_ttl_ms, list_ttl_ms) {
        (Some(discover), Some(list)) => Some(discover.min(list)),
        (Some(discover), None) => Some(discover),
        (None, Some(list)) => Some(list),
        (None, None) => None,
    }
}

/// FNV-1a over `bytes`: the small stable hash behind backoff seeds and
/// generated call-id seeds. Deterministic across runs and processes,
/// unlike the standard hasher's per-instance keys.
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        state ^= u64::from(*byte);
        state = state.wrapping_mul(0x0000_0100_0000_01B3);
    }
    state
}

/// The deterministic backoff seed for one logical request: a hash of its
/// method and params, computed once before the first attempt. The
/// transport request id is deliberately excluded — it rotates per
/// attempt, and the seed must not.
fn stable_seed(message: &Value) -> u64 {
    let mut bytes = Vec::new();
    if let Some(method) = message.get("method").and_then(Value::as_str) {
        bytes.extend_from_slice(method.as_bytes());
    }
    if let Some(params) = message.get("params") {
        bytes.extend_from_slice(&serde_json::to_vec(params).unwrap_or_default());
    }
    fnv1a_64(&bytes)
}

/// Opens a new transport to the server a [`Client`] was connected to.
type Reconnect = Box<dyn FnMut() -> Result<Box<dyn Transport>> + Send>;

/// Stands in for a transport that was closed because its server stopped
/// answering. It keeps the address for diagnostics and refuses everything
/// else, so a failed reconnect is tried again by the next operation.
struct ClosedTransport {
    label: String,
}

impl Transport for ClosedTransport {
    fn round_trip(&mut self, _message: &Value, _timeout: Duration) -> Result<Value> {
        bail!("the connection to `{}` is closed", self.label)
    }

    fn describe(&self) -> String {
        self.label.clone()
    }
}

pub struct Client {
    transport: Box<dyn Transport>,
    /// How to open a replacement transport. `None` for a client built from
    /// a bare transport: it can report a dead connection, not replace it.
    reconnect: Option<Reconnect>,
    /// When the server last answered a request, by `now_fn`. The idle check
    /// in [`Self::ensure_live`] measures from here.
    last_reply_at: Instant,
    next_id: u64,
    info: ServerInfo,
    tools: Option<Vec<ToolInfo>>,
    /// Split deadlines for this connection: requests made while
    /// connecting (discovery, the standard handshake and its verifying
    /// list fetch) use `connect_timeout`; every later request uses
    /// `call_timeout`. `idle_timeout` is checked on access, before a
    /// request is sent (see [`Self::ensure_live`]).
    policy: RecoveryPolicy,
    /// The revision to declare on every request. Initially the stateless
    /// revision; replaced by the server's answer to `initialize` on a legacy
    /// connection.
    protocol_version: String,
    /// The cached list is known to be out of date: the server announced a
    /// tools change (`notifications/tools/list_changed`) since it was
    /// fetched. Consumed by the list path — the next `tools()` re-reads
    /// instead of serving the cache. Coalesced by construction: however
    /// many announcements arrive, there is one stale flag and one re-read.
    tools_stale: bool,
    /// Bumped on every tools-change announcement, so a fetch can tell a
    /// change that predates it (this fetch answers it) from one that landed
    /// during it (the fetched pages may already be superseded).
    tools_generation: u64,
    /// `notifications/progress` frames classified so far. There is no
    /// progress callback on this client, so progress is counted and
    /// otherwise ignored — explicitly, never silently dropped with the
    /// frame queue.
    progress_notifications_seen: u64,
    /// The top-level `ttlMs` of the `server/discover` result, when the
    /// server sent one. Stored verbatim, and used — with any `ttlMs` the
    /// list pages carried — as the expiry bounding the cached list. It
    /// is checked on access in `tools()`, never treated as a polling
    /// interval: no timer refetches in the background.
    discover_ttl_ms: Option<u64>,
    /// When the cached list was fetched, by `now_fn`. `None` until a
    /// fetch has been stored; the standard handshake stores one too, so
    /// a list verified at connect expires on the same terms as any
    /// other.
    tools_fetched_at: Option<Instant>,
    /// The expiry bounding the currently cached list, resolved at fetch
    /// time by [`effective_tools_ttl_ms`]. `None` means the server gave
    /// the cache no expiry and only an announcement (or an explicit
    /// refresh) ends it.
    tools_cache_ttl_ms: Option<u64>,
    /// Whether discovery or `initialize` advertised
    /// `capabilities.tools.listChanged: true`. Only then is a listen
    /// attempt made; a server that did not promise push is never asked.
    tools_list_changed_advertised: bool,
    /// The outcome of the single listen attempt made at connect. Set by
    /// `attempt_listen` and never revisited for this connection.
    listen_state: ListenState,
    /// The clock `tools_fetched_at` is stamped and expiry is measured
    /// against. Production uses `Instant::now`; tests substitute a fake
    /// so an expiry can be crossed without sleeping.
    now_fn: Arc<dyn Fn() -> Instant + Send + Sync>,
    /// How backoff waits between retry attempts are spent. Production
    /// uses `thread::sleep`; tests substitute a recorder (paired with a
    /// fake `now_fn` the recorder advances) so the waits a retry loop
    /// chooses can be asserted without actually waiting.
    sleep_fn: Arc<dyn Fn(Duration) + Send + Sync>,
    /// Monotonic sequence for generated call ids: at most one increment
    /// per logical call that asks for a key, so generated keys never
    /// repeat within this client's lifetime.
    logical_call_seq: u64,
    /// The in-memory dedupe set of call ids claimed for keyed logical
    /// calls (see [`IdempotencyGuard`]). Together with the
    /// `idempotencyKey` carried in `params._meta`, this is the client
    /// side of the dedupe contract: a key is claimed once, before the
    /// first attempt, and resent unchanged on every retry.
    idempotency_guard: IdempotencyGuard,
}

impl Client {
    /// Connect to a server: memnoth's stateless `server/discover` first, then
    /// the standard MCP lifecycle when that RPC is not available.
    ///
    /// Deadlines come from a [`RecoveryPolicy`]: the connect-phase
    /// requests use `connect_timeout` and later requests use
    /// `call_timeout`. This constructor uses [`RecoveryPolicy::default`].
    /// The `timeout` argument is retained so existing call sites keep
    /// compiling; it no longer bounds requests. Use
    /// [`Self::connect_with_policy`] to supply a policy whose
    /// `connect_timeout` governs this initial handshake, or
    /// [`Self::with_policy`] to replace the stored policy afterwards.
    pub fn connect(transport: Box<dyn Transport>, _timeout: Duration) -> Result<Self> {
        Self::connect_with_policy(transport, RecoveryPolicy::default())
    }

    /// Connect with an explicit [`RecoveryPolicy`], stored on the client
    /// (see [`Self::policy`]). The initial handshake — discovery or the
    /// standard lifecycle, the initialized notification, and the
    /// verifying `tools/list` fetch — runs under `policy.connect_timeout`;
    /// requests made after connect run under `policy.call_timeout`.
    pub fn connect_with_policy(
        transport: Box<dyn Transport>,
        policy: RecoveryPolicy,
    ) -> Result<Self> {
        let mut client = Self {
            transport,
            reconnect: None,
            last_reply_at: Instant::now(),
            next_id: 1,
            info: ServerInfo::default(),
            tools: None,
            policy,
            protocol_version: protocol::PROTOCOL_VERSION.to_string(),
            tools_stale: false,
            tools_generation: 0,
            progress_notifications_seen: 0,
            discover_ttl_ms: None,
            tools_fetched_at: None,
            tools_cache_ttl_ms: None,
            tools_list_changed_advertised: false,
            listen_state: ListenState::NotAdvertised,
            now_fn: Arc::new(Instant::now),
            sleep_fn: Arc::new(std::thread::sleep),
            logical_call_seq: 0,
            idempotency_guard: IdempotencyGuard::new(),
        };
        let id = client.next_id();
        // The fast path is deliberately permissive about *why* it failed: a
        // missing method, a transport error or a version mismatch all mean the
        // same thing — try the standard handshake before declaring defeat.
        if let Ok(reply) = client.request_connect(protocol::discover(id), "server/discover")
            && let Ok(result) = protocol::result_of(&reply)
        {
            let speaks_named = result
                .get("protocolVersions")
                .and_then(Value::as_array)
                .is_some_and(|versions| {
                    versions
                        .iter()
                        .any(|version| version.as_str() == Some(protocol::PROTOCOL_VERSION))
                });
            if speaks_named {
                client.discover_ttl_ms = result.get("ttlMs").and_then(Value::as_u64);
                client.tools_list_changed_advertised = tools_list_changed_advertised(&result);
                client.info.protocol = protocol::PROTOCOL_VERSION.to_string();
                if let Some(server) = result.get("serverInfo") {
                    client.info.name = text_field(server, "name");
                    client.info.version = text_field(server, "version");
                }
                if client.info.name.is_empty() {
                    // A name is cosmetic; a working server is never refused over it.
                    client.info.name = client.address();
                }
                // One bounded listen attempt, made now and never again:
                // its outcome is recorded, never allowed to fail a
                // connection that discovery already succeeded on.
                client.attempt_listen();
                return Ok(client);
            }
        }
        client.connect_standard()?;
        // Same one bounded listen attempt as the discovery path, made
        // after the handshake list is stored: an acknowledgement that
        // rides beside a probe reply can only stale that stored list,
        // which the next `tools()` then re-reads.
        client.attempt_listen();
        Ok(client)
    }

    /// The fallback for a server that speaks the standard MCP lifecycle rather
    /// than memnoth's stateless discovery. `initialize` names the revision the
    /// server will actually speak; `tools/list` proves the handshake finished
    /// before a client is handed back.
    fn connect_standard(&mut self) -> Result<()> {
        let id = self.next_id();
        let reply = self.request_connect(protocol::initialize(id), "initialize")?;
        let result = protocol::result_of(&reply)?;
        let negotiated = result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| !version.trim().is_empty())
            .unwrap_or(protocol::NEGOTIATION_VERSION)
            .to_string();
        self.protocol_version = negotiated.clone();
        self.info.protocol = negotiated.clone();
        self.tools_list_changed_advertised = tools_list_changed_advertised(&result);
        self.transport.set_protocol_version(&negotiated);
        if let Some(server) = result.get("serverInfo") {
            self.info.name = text_field(server, "name");
            self.info.version = text_field(server, "version");
        }
        if self.info.name.is_empty() {
            self.info.name = self.address();
        }
        // Notifications are acknowledged by silence. `notify` is the only
        // correct path: `round_trip` would wait for a reply that never comes.
        let ready = protocol::initialized();
        self.transport.notify(&ready, self.policy.connect_timeout)?;
        // Verify the handshake with a real tools/list and keep its result: a
        // second identical call on the first `tools()` would be pure waste.
        // Stored through the same stamping as every later fetch, so the
        // expiry that bounds the cache runs from this fetch too. This
        // fetch verifies the handshake, so it runs under the connect
        // deadline, not the per-call one.
        let (tools, list_ttl_ms) = self.fetch_tools_with(self.policy.connect_timeout)?;
        self.store_tools(tools, list_ttl_ms);
        Ok(())
    }

    /// Give this client a way to open a new transport to the same server.
    /// It is used when the connection has been idle for
    /// `policy.idle_timeout` and the server no longer answers.
    pub fn with_reconnect(
        mut self,
        reconnect: impl FnMut() -> Result<Box<dyn Transport>> + Send + 'static,
    ) -> Self {
        self.reconnect = Some(Box::new(reconnect));
        self
    }

    /// Check a connection that has been idle for `policy.idle_timeout`
    /// before it is used, and replace it if the server is gone.
    ///
    /// Idle alone does not close a connection: a stdio server may hold
    /// state (an open browser, a login) that a restart would throw away.
    /// One `ping`, bounded by `connect_timeout`, decides instead. This runs
    /// before the caller's request is sent, so recovering here can never
    /// apply a mutating call twice.
    fn ensure_live(&mut self) -> Result<()> {
        let idle = self
            .now()
            .checked_duration_since(self.last_reply_at)
            .unwrap_or(Duration::ZERO);
        if idle < self.policy.idle_timeout {
            return Ok(());
        }
        let id = self.next_id();
        let ping = protocol::ping_version(id, &self.protocol_version);
        let Err(error) = self.request_with_timeout(ping, "ping", self.policy.connect_timeout)
        else {
            return Ok(());
        };
        let error = error.context(format!(
            "`{}` was idle for {}s and no longer answers",
            self.address(),
            idle.as_secs()
        ));
        let Some(mut reconnect) = self.reconnect.take() else {
            return Err(error);
        };
        let outcome = self.replace_connection(&mut reconnect);
        self.reconnect = Some(reconnect);
        outcome.with_context(|| format!("{error:#}; reconnecting failed"))
    }

    /// Close the current transport, open a new one and repeat the
    /// handshake. Everything learned from the old connection is dropped,
    /// the tool list included. What belongs to the client is kept: its
    /// policy, clocks, counters and claimed idempotency keys.
    fn replace_connection(&mut self, reconnect: &mut Reconnect) -> Result<()> {
        // Close first: two copies of a server can fight over a port or a
        // database lock.
        self.transport = Box::new(ClosedTransport {
            label: self.address(),
        });
        let fresh = Self::connect_with_policy(reconnect()?, self.policy)?;
        let now = self.now();
        self.transport = fresh.transport;
        self.next_id = fresh.next_id;
        self.info = fresh.info;
        self.protocol_version = fresh.protocol_version;
        self.tools_fetched_at = fresh.tools.as_ref().map(|_| now);
        self.tools = fresh.tools;
        self.tools_stale = fresh.tools_stale;
        self.tools_generation = self.tools_generation.wrapping_add(1);
        self.progress_notifications_seen = self
            .progress_notifications_seen
            .saturating_add(fresh.progress_notifications_seen);
        self.discover_ttl_ms = fresh.discover_ttl_ms;
        self.tools_cache_ttl_ms = fresh.tools_cache_ttl_ms;
        self.tools_list_changed_advertised = fresh.tools_list_changed_advertised;
        self.listen_state = fresh.listen_state;
        self.last_reply_at = now;
        Ok(())
    }

    /// The clock reading expiry is measured against.
    fn now(&self) -> Instant {
        (self.now_fn)()
    }

    /// Whether the cached list's server-given expiry has run out.
    ///
    /// Checked on access only — `tools()` and `tools_stale()` — never by
    /// a background timer. A list is fresh strictly inside its TTL and
    /// stale at or after it, so a `ttlMs` of zero is never served from
    /// cache twice. A clock reading earlier than the fetch stamp (a
    /// substituted clock restarted, say) reads as not expired rather
    /// than expiring everything at once.
    fn tools_cache_expired(&self) -> bool {
        let (Some(fetched_at), Some(ttl_ms)) = (self.tools_fetched_at, self.tools_cache_ttl_ms)
        else {
            return false;
        };
        match self.now().checked_duration_since(fetched_at) {
            Some(age) => age >= Duration::from_millis(ttl_ms),
            None => false,
        }
    }

    /// Store a freshly fetched list with the stamp and expiry that bound
    /// how long it may be served.
    fn store_tools(&mut self, tools: Vec<ToolInfo>, list_ttl_ms: Option<u64>) {
        self.tools_cache_ttl_ms = effective_tools_ttl_ms(self.discover_ttl_ms, list_ttl_ms);
        self.tools_fetched_at = Some(self.now());
        self.tools = Some(tools);
    }

    /// The single `subscriptions/listen` attempt for this connection.
    ///
    /// Made only when the server advertised pushed tool-list changes,
    /// only at connect, and bounded by [`LISTEN_PROBE_TIMEOUT`] so it can
    /// neither fail the connection nor delay the first `tools()` read by
    /// more than that bound. Every outcome is recorded in
    /// `listen_state`; there is no retry, and `tools()`/`call()` never
    /// revisit it — when listen is unavailable the stale flag and TTL
    /// expiry above are the freshness mechanism.
    fn attempt_listen(&mut self) {
        if !self.tools_list_changed_advertised {
            self.listen_state = ListenState::NotAdvertised;
            return;
        }
        let probe_timeout = self.policy.connect_timeout.min(LISTEN_PROBE_TIMEOUT);
        let id = self.next_id();
        let message = subscriptions_listen_request(id, &self.protocol_version);
        self.listen_state = match self.transport.listen_capability() {
            crate::transport::ListenCapability::Unavailable => ListenState::Unsupported,
            crate::transport::ListenCapability::HeldStream => {
                match self.transport.open_listen_stream(&message, probe_timeout) {
                    Ok(reply) => {
                        // Frames shelved by the opening (an acknowledgement
                        // among them) classify exactly like any others.
                        self.drain_pending_notifications();
                        if protocol::result_of(&reply).is_ok() {
                            ListenState::Listening
                        } else {
                            ListenState::Unsupported
                        }
                    }
                    Err(_) => {
                        self.drain_pending_notifications();
                        ListenState::Unsupported
                    }
                }
            }
            crate::transport::ListenCapability::ProbeOnly => {
                // One ordinary bounded request as a capability probe. A
                // method-not-found (or any other refusal, including a
                // transport that cannot complete it inside the bound)
                // marks listen unsupported for this connection; an
                // accepted probe is reported honestly as accepted, not
                // as a stream this transport is not holding.
                match self.request_with_timeout(message, "subscriptions/listen", probe_timeout) {
                    Ok(reply) if protocol::result_of(&reply).is_ok() => ListenState::ProbeAccepted,
                    _ => ListenState::Unsupported,
                }
            }
        };
    }

    /// The next request id. One counter per connection, so a reply can never be matched to the
    /// wrong request after an error.
    fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// A post-connect request under the per-call deadline, with bounded
    /// retries: `logical` states what kind of call this is for
    /// retry-safety purposes, and decides (with the policy) whether a
    /// transport failure may be re-sent. This is the `tools/call` path.
    fn request(&mut self, message: Value, what: &str, logical: &LogicalCall) -> Result<Value> {
        let budget = self.policy.call_timeout;
        self.request_with_retry(message, what, budget, logical)
    }

    /// A request made while connecting, bounded by the policy's
    /// `connect_timeout` rather than the per-call deadline. Single-shot
    /// by design: discovery failure falls back to the standard
    /// handshake, and retrying it would only spend the connect budget
    /// before that fallback starts.
    fn request_connect(&mut self, message: Value, what: &str) -> Result<Value> {
        let timeout = self.policy.connect_timeout;
        self.request_with_timeout(message, what, timeout)
    }

    /// One single-shot request under an explicit deadline. Used where a
    /// retry would change the meaning of the attempt — the connect
    /// handshake above and the bounded listen probe — never as the
    /// post-connect call path, which is [`Self::request_with_retry`].
    fn request_with_timeout(
        &mut self,
        message: Value,
        what: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let reply = self
            .transport
            .round_trip(&message, timeout)
            .with_context(|| format!("{what} failed"))?;
        self.last_reply_at = self.now();
        // Whatever rode beside the reply — a `progress` for this very call,
        // a tools-change announcement — is classified now, so the stale
        // flag and the progress count are current before the caller acts
        // on the reply. The reply itself is untouched.
        self.drain_pending_notifications();
        Ok(reply)
    }

    /// One logical request, retried under `budget` when the recovery
    /// policy allows it.
    ///
    /// Each attempt runs under the budget remaining when it starts, so
    /// attempts plus backoff waits together are capped by `budget`
    /// (`call_timeout` on the call path): a retry whose backoff wait
    /// would exceed the remaining budget is not started, and the last
    /// failure is surfaced instead. Whether a failure may retry at all
    /// is [`retry_decision`]'s call over `policy`, the classified kind
    /// and `logical` — reads retry, keyed mutating calls retry under
    /// their stable key, and an unkeyed mutating call never does. A
    /// 408/429 failure is not retried here: this client surfaces no
    /// `Retry-After` guidance from its transports, and the policy
    /// refuses to guess a wait the server never sanctioned.
    ///
    /// Retries are re-issues of the same logical call: any
    /// idempotency key already in the message is unchanged, while the
    /// transport request id rotates to a fresh one per attempt, so a
    /// lost reply can never be matched to the wrong attempt.
    fn request_with_retry(
        &mut self,
        mut message: Value,
        what: &str,
        budget: Duration,
        logical: &LogicalCall,
    ) -> Result<Value> {
        let policy = self.policy;
        let seed = stable_seed(&message);
        let started = self.now();
        let mut retries_used: u32 = 0;
        loop {
            let remaining = self.remaining_budget(started, budget);
            let attempt = self
                .transport
                .round_trip(&message, remaining)
                .with_context(|| format!("{what} failed"));
            match attempt {
                Ok(reply) => {
                    self.last_reply_at = self.now();
                    self.drain_pending_notifications();
                    return Ok(reply);
                }
                Err(error) => {
                    let kind = classify_error(&error);
                    // Giving up on a request does not stop it: the server
                    // would keep working for nobody, and a retry would run
                    // beside it.
                    if kind == crate::recovery::ErrorKind::Timeout
                        && let Some(id) = message.get("id").and_then(Value::as_u64)
                    {
                        drop(
                            self.transport
                                .notify(&protocol::cancelled(id), CANCEL_TIMEOUT),
                        );
                    }
                    let delay =
                        match retry_decision(&policy, kind, logical, retries_used, seed, None) {
                            RetryDecision::Retry(delay) => delay,
                            RetryDecision::Stop(_) => return Err(error),
                        };
                    if delay > self.remaining_budget(started, budget) {
                        return Err(error);
                    }
                    (self.sleep_fn)(delay);
                    retries_used += 1;
                    if message.get("id").is_some() {
                        let fresh = self.next_id();
                        message["id"] = serde_json::json!(fresh);
                    }
                }
            }
        }
    }

    /// The part of `budget` not yet spent since `started`, by the
    /// client's clock. A clock reading earlier than `started` reads as
    /// nothing spent rather than panicking the retry loop.
    fn remaining_budget(&self, started: Instant, budget: Duration) -> Duration {
        let elapsed = self
            .now()
            .checked_duration_since(started)
            .unwrap_or(Duration::ZERO);
        budget.saturating_sub(elapsed)
    }

    /// Drain and classify every notification the transport has shelved.
    ///
    /// A tools-change announcement marks the cached list stale (and bumps
    /// the generation, so an in-flight fetch does not clear a change that
    /// landed during it). A progress notification is counted: no callback
    /// exists on this client, and counting is the explicit alternative to
    /// dropping it silently. Anything else is consumed and ignored, which
    /// is the correct handling for a notification this client did not ask
    /// for. Returns the drained frames, in arrival order.
    fn drain_pending_notifications(&mut self) -> Vec<Value> {
        let frames = self.transport.take_notifications();
        for frame in &frames {
            match frame.get("method").and_then(Value::as_str) {
                Some(method) if tools_list_changed(method) => {
                    self.tools_stale = true;
                    self.tools_generation = self.tools_generation.wrapping_add(1);
                }
                Some(crate::transport::PROGRESS_NOTIFICATION) => {
                    self.progress_notifications_seen =
                        self.progress_notifications_seen.saturating_add(1);
                }
                _ => {}
            }
        }
        frames
    }

    /// Drain pending notifications now, classifying them exactly as a
    /// request would (tools-change announcements mark the cached list
    /// stale; progress is counted). Between requests this is also how
    /// frames that arrived while the connection sat idle — stdio delivers
    /// them without any request in flight — enter the stale flag before
    /// `tools_stale()` is read.
    pub fn take_notifications(&mut self) -> Vec<Value> {
        self.drain_pending_notifications()
    }

    /// Whether the cached list is known to be out of date: the server has
    /// announced a tools change since it was fetched, as of the last
    /// drain (every request, `tools()`, `refresh_tools()` and
    /// `take_notifications()` drain first) — or the expiry the server
    /// gave that fetch has run out, measured when this is read. Before
    /// any list is fetched this is `false`; the first `tools()` fetches
    /// because there is no cache, not because this says so.
    pub fn tools_stale(&self) -> bool {
        self.tools_stale || (self.tools.is_some() && self.tools_cache_expired())
    }

    /// The expiry bounding the currently cached list, when the server
    /// gave it one (see `discover_ttl_ms` and the list pages' own hint).
    /// `None` before the first fetch, and `None` when no statement
    /// expired the cache.
    pub fn tools_cache_ttl_ms(&self) -> Option<u64> {
        self.tools_cache_ttl_ms
    }

    /// The outcome of the single listen attempt made at connect. See
    /// [`ListenState`] for what each outcome does and does not promise.
    pub fn listen_state(&self) -> ListenState {
        self.listen_state
    }

    /// How many `notifications/progress` frames this client has classified
    /// so far. Progress has no callback here: it is counted, not dropped.
    pub fn progress_notifications_seen(&self) -> u64 {
        self.progress_notifications_seen
    }

    /// The top-level `ttlMs` of the `server/discover` result, when the
    /// server sent one at connect time. With the list pages' own `ttlMs`
    /// it bounds the cached tool list; see [`Self::tools_cache_ttl_ms`]
    /// for the expiry resolved for the fetch currently cached.
    pub fn discover_ttl_ms(&self) -> Option<u64> {
        self.discover_ttl_ms
    }

    /// The recovery policy stored on this client.
    pub fn policy(&self) -> RecoveryPolicy {
        self.policy
    }

    /// Replace the stored recovery policy. Requests made afterwards run
    /// under the new `call_timeout`; the handshake that produced this
    /// client already ran under the previous policy's `connect_timeout`,
    /// so a custom connect deadline for the initial handshake belongs
    /// on [`Self::connect_with_policy`].
    pub fn with_policy(mut self, policy: RecoveryPolicy) -> Self {
        self.policy = policy;
        self
    }

    /// The dedupe set of call ids claimed for keyed logical calls on
    /// this connection (see [`IdempotencyGuard`]). Exposed for
    /// inspection and for callers that build recovery receipts; the set
    /// itself is claimed in by [`Self::call_keyed`] only.
    pub fn idempotency_guard(&self) -> &IdempotencyGuard {
        &self.idempotency_guard
    }

    pub fn server(&self) -> &ServerInfo {
        &self.info
    }

    pub fn address(&self) -> String {
        self.transport.describe()
    }

    pub fn stderr_tail(&self) -> Vec<String> {
        self.transport.stderr_tail()
    }

    /// The tool list, fetching it once per connection — and again whenever
    /// the server has announced a tools change since the cached fetch, or
    /// the expiry the server gave that fetch has run out. The expiry is
    /// checked here, on access: nothing refetches in the background.
    pub fn tools(&mut self) -> Result<&[ToolInfo]> {
        // Frames that arrived while idle (stdio needs no request in flight
        // to deliver them) must be classified before the cache is consulted.
        self.drain_pending_notifications();
        if self.tools_need_fetch() {
            // May reconnect, and a standard handshake fetches the list
            // itself, so ask again before fetching.
            self.ensure_live()?;
        }
        if self.tools_need_fetch() {
            let generation = self.tools_generation;
            let (tools, list_ttl_ms) = self.fetch_tools()?;
            self.store_tools(tools, list_ttl_ms);
            // Clear the stale flag only if no announcement landed during
            // the fetch itself: such a change postdates at least the first
            // pages, so the just-fetched list stays marked stale and the
            // next read fetches again.
            if self.tools_generation == generation {
                self.tools_stale = false;
            }
        }
        match self.tools.as_deref() {
            Some(tools) => Ok(tools),
            None => bail!("the tool list vanished between assignment and read"),
        }
    }

    fn tools_need_fetch(&self) -> bool {
        self.tools.is_none() || self.tools_stale || self.tools_cache_expired()
    }

    /// Re-read the list, discarding the cache. The re-read is stamped
    /// with a fresh fetch time and the expiry it carries, like any
    /// other fetch.
    pub fn refresh_tools(&mut self) -> Result<&[ToolInfo]> {
        self.drain_pending_notifications();
        self.ensure_live()?;
        let generation = self.tools_generation;
        let (tools, list_ttl_ms) = self.fetch_tools()?;
        self.store_tools(tools, list_ttl_ms);
        if self.tools_generation == generation {
            self.tools_stale = false;
        }
        match self.tools.as_deref() {
            Some(tools) => Ok(tools),
            None => bail!("the tool list vanished between assignment and read"),
        }
    }

    /// Fetch the whole list after connect, under the per-call deadline.
    fn fetch_tools(&mut self) -> Result<(Vec<ToolInfo>, Option<u64>)> {
        let timeout = self.policy.call_timeout;
        self.fetch_tools_with(timeout)
    }

    /// Fetch the whole list, returning it with the earliest `ttlMs` any
    /// page carried. The page hint is captured here, where the pages
    /// pass through, because the pagination walk collects tools only;
    /// the caller resolves it against the discovery hint and stamps the
    /// stored cache with the result. Every page runs under `timeout`:
    /// the connect deadline for the fetch that verifies the handshake,
    /// the per-call deadline afterwards.
    fn fetch_tools_with(&mut self, timeout: Duration) -> Result<(Vec<ToolInfo>, Option<u64>)> {
        let server = if self.info.name.is_empty() {
            self.address()
        } else {
            self.info.name.clone()
        };
        let mut list_ttl_ms: Option<u64> = None;
        let tools = follow_tool_pages(ToolListBudgets::default(), &server, |cursor| {
            let id = self.next_id();
            // A page fetch is a read: re-issuing it under a fresh request
            // id is always safe, so pages retry within the phase budget
            // handed in here (the connect deadline while verifying the
            // handshake, the per-call deadline afterwards).
            let reply = self.request_with_retry(
                protocol::tools_list_version(id, cursor, &self.protocol_version),
                "tools/list",
                timeout,
                &LogicalCall::read_only(),
            )?;
            let result = protocol::result_of(&reply)?;
            if let Some(ttl_ms) = result.get("ttlMs").and_then(Value::as_u64) {
                list_ttl_ms = Some(list_ttl_ms.map_or(ttl_ms, |earliest| earliest.min(ttl_ms)));
            }
            Ok(result)
        })?;
        Ok((tools, list_ttl_ms))
    }

    /// Call one tool. A JSON-RPC error is returned as an error here; a tool-level failure comes
    /// back as [`CallOutcome`] with `is_error` set, because those are different facts.
    ///
    /// This legacy form is an *unkeyed* mutating call: it carries no
    /// idempotency key, so a transport failure is surfaced immediately
    /// and never auto-retried — the first attempt may have committed
    /// before its reply was lost, and resending could apply it twice.
    /// Callers that know a call is safe to re-issue use
    /// [`Self::call_read_only`]; mutating callers that want retry under
    /// a stable dedupe key use [`Self::call_keyed`].
    pub fn call(&mut self, tool: &str, arguments: Value) -> Result<CallOutcome> {
        self.call_with_logical(tool, arguments, &LogicalCall::mutating_without_key())
    }

    /// Call a tool the caller has *verified* is read-only, retrying
    /// transport failures within the policy budget.
    ///
    /// "Verified" is load-bearing: this assertion must come from
    /// knowledge the caller trusts about this specific call, never from
    /// the server's own `readOnlyHint` annotation alone — a hint a
    /// server merely asserts about itself is not proof a call has no
    /// effect, and must never by itself unlock an auto-retry. A call
    /// whose effect is merely claimed belongs in [`Self::call_keyed`]
    /// or the unkeyed [`Self::call`].
    pub fn call_read_only(&mut self, tool: &str, arguments: Value) -> Result<CallOutcome> {
        self.call_with_logical(tool, arguments, &LogicalCall::read_only())
    }

    /// Call a mutating tool under a stable idempotency key, retrying
    /// transport failures within the policy budget.
    ///
    /// The key is generated once for this logical call (see
    /// [`generate_call_id`]), claimed in this client's in-memory
    /// dedupe guard (see [`Self::idempotency_guard`]), and carried in
    /// the request's `params._meta` as `idempotencyKey` — the field
    /// the `tools/call` shape already provides. Every retry resends
    /// the same key with a fresh transport request id, so a server
    /// with a dedupe store can recognise a resend and replay instead
    /// of applying the mutation twice. Until a server holds such a
    /// store the key is a stable client-side identity, not a
    /// correctness guarantee, and this form is for callers that have
    /// decided that trade-off explicitly.
    pub fn call_keyed(&mut self, tool: &str, arguments: Value) -> Result<CallOutcome> {
        let key = self.generate_call_id_for(tool, &arguments);
        self.idempotency_guard.claim(&key);
        let logical = LogicalCall::mutating_with_key(key);
        self.call_with_logical(tool, arguments, &logical)
    }

    /// The shared `tools/call` path: build the request (embedding the
    /// idempotency key in `params._meta` for a keyed logical call,
    /// where that field exists), run it through the retry loop the
    /// logical call shape selects, and read the outcome.
    fn call_with_logical(
        &mut self,
        tool: &str,
        arguments: Value,
        logical: &LogicalCall,
    ) -> Result<CallOutcome> {
        self.ensure_live()?;
        let id = self.next_id();
        let mut message = protocol::tools_call_version(id, tool, arguments, &self.protocol_version);
        if let LogicalCall::MutatingWithIdempotencyKey(key) = logical
            && let Some(meta) = message.pointer_mut("/params/_meta")
            && let Some(meta) = meta.as_object_mut()
        {
            meta.insert(
                "idempotencyKey".to_string(),
                Value::String(key.as_str().to_string()),
            );
        }
        let reply = self.request(message, &format!("tools/call `{tool}`"), logical)?;
        let result = protocol::result_of(&reply)?;
        Ok(CallOutcome {
            content: match result.get("content").and_then(Value::as_array) {
                Some(blocks) => blocks.clone(),
                None => Vec::new(),
            },
            is_error: matches!(result.get("isError").and_then(Value::as_bool), Some(true)),
        })
    }

    /// Generate the idempotency key for one logical call to `tool` with
    /// these `arguments`: the server label, the tool name, a fresh
    /// monotonic sequence, a hash of tool + arguments, and the issue
    /// time in milliseconds. Deterministic in its inputs; the caller
    /// stores the result and reuses it verbatim on every retry, never
    /// regenerating.
    fn generate_call_id_for(&mut self, tool: &str, arguments: &Value) -> CallId {
        self.logical_call_seq = self.logical_call_seq.wrapping_add(1);
        let server = if self.info.name.is_empty() {
            self.address()
        } else {
            self.info.name.clone()
        };
        let mut seed_bytes = Vec::new();
        seed_bytes.extend_from_slice(tool.as_bytes());
        seed_bytes.extend_from_slice(&serde_json::to_vec(arguments).unwrap_or_default());
        let issued_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as u64)
            .unwrap_or(0);
        generate_call_id(&CallIdInput {
            server: &server,
            tool,
            sequence: self.logical_call_seq,
            seed: fnv1a_64(&seed_bytes),
            issued_at_ms,
        })
    }
}

/// Whether a notification method announces a tools change. The canonical
/// spelling names the primitive; the bare spelling is accepted too, because
/// a server that announces the change has said the one thing that matters
/// here. Other primitives' list-changed notifications do not touch the
/// cached tool list.
fn tools_list_changed(method: &str) -> bool {
    method == crate::transport::TOOLS_LIST_CHANGED || method == "notifications/list_changed"
}

fn text_field(value: &Value, key: &str) -> String {
    match value.get(key).and_then(Value::as_str) {
        Some(text) => text.to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use anyhow::bail;
    use serde_json::json;

    use super::*;
    use crate::transport::{ListenCapability, Transport};

    type Handler = Box<dyn FnMut(&Value) -> Result<Value> + Send>;
    type SeenFrames = Arc<Mutex<Vec<Value>>>;
    type PendingFrames = Arc<Mutex<VecDeque<Value>>>;

    /// A scripted transport for the TTL and listen contract: requests are
    /// recorded and answered by a closure, notifications are pushed by
    /// the test between requests, and the listen capability (with an
    /// optional held-stream opener) is whatever the test declares.
    struct Scripted {
        seen: SeenFrames,
        /// The deadline handed to each round trip / notification, beside
        /// the method it was handed for, in arrival order.
        deadlines: Arc<Mutex<Vec<(String, Duration)>>>,
        pending: PendingFrames,
        handler: Handler,
        capability: ListenCapability,
        listen_opens: SeenFrames,
        open_listen: Option<Handler>,
    }

    impl Scripted {
        fn probe_only(handler: Handler) -> Self {
            Self {
                seen: Arc::new(Mutex::new(Vec::new())),
                deadlines: Arc::new(Mutex::new(Vec::new())),
                pending: Arc::new(Mutex::new(VecDeque::new())),
                handler,
                capability: ListenCapability::ProbeOnly,
                listen_opens: Arc::new(Mutex::new(Vec::new())),
                open_listen: None,
            }
        }

        fn with_capability(handler: Handler, capability: ListenCapability) -> Self {
            Self {
                capability,
                ..Self::probe_only(handler)
            }
        }

        fn with_open_listen(mut self, open_listen: Handler) -> Self {
            self.open_listen = Some(open_listen);
            self
        }
    }

    impl Transport for Scripted {
        fn round_trip(&mut self, message: &Value, timeout: Duration) -> Result<Value> {
            self.seen.lock().unwrap().push(message.clone());
            self.deadlines.lock().unwrap().push((
                message["method"].as_str().unwrap_or("").to_string(),
                timeout,
            ));
            (self.handler)(message)
        }

        fn notify(&mut self, message: &Value, timeout: Duration) -> Result<()> {
            self.seen.lock().unwrap().push(message.clone());
            self.deadlines.lock().unwrap().push((
                message["method"].as_str().unwrap_or("").to_string(),
                timeout,
            ));
            Ok(())
        }

        fn take_notifications(&mut self) -> Vec<Value> {
            self.pending.lock().unwrap().drain(..).collect()
        }

        fn listen_capability(&self) -> ListenCapability {
            self.capability
        }

        fn open_listen_stream(&mut self, message: &Value, _timeout: Duration) -> Result<Value> {
            self.listen_opens.lock().unwrap().push(message.clone());
            match &mut self.open_listen {
                Some(handler) => handler(message),
                None => bail!("this scripted transport holds no listen stream"),
            }
        }

        fn describe(&self) -> String {
            "scripted-ttl-listen".to_string()
        }
    }

    /// A discovery reply with the knobs these tests turn: an optional
    /// top-level `ttlMs` and an optional pushed-changes advertisement.
    fn discover_with(message: &Value, ttl_ms: Option<u64>, list_changed: bool) -> Value {
        let mut result = json!({
            "protocolVersions": ["2026-07-28"],
            "capabilities": { "tools": { "listChanged": list_changed } },
            "serverInfo": { "name": "scripted", "version": "1.2.3" }
        });
        if let Some(ttl_ms) = ttl_ms {
            result["ttlMs"] = json!(ttl_ms);
        }
        json!({ "jsonrpc": "2.0", "id": message["id"], "result": result })
    }

    fn tool(name: &str) -> Value {
        json!({
            "name": name,
            "description": format!("does {name}"),
            "inputSchema": { "type": "object", "properties": {} }
        })
    }

    /// One `tools/list` reply, optionally carrying the list's own `ttlMs`.
    fn list_page(message: &Value, tools: Value, ttl_ms: Option<u64>) -> Value {
        let mut result = json!({ "tools": tools });
        if let Some(ttl_ms) = ttl_ms {
            result["ttlMs"] = json!(ttl_ms);
        }
        json!({ "jsonrpc": "2.0", "id": message["id"], "result": result })
    }

    /// A handler whose tool list renames its one tool on the second
    /// fetch, so a fetch count is visible in the names a test reads.
    fn renaming(ttl_ms: Option<u64>, list_ttl_ms: Option<u64>, list_changed: bool) -> Handler {
        let mut fetches = 0usize;
        Box::new(move |message| match message["method"].as_str() {
            Some("server/discover") => Ok(discover_with(message, ttl_ms, list_changed)),
            Some("tools/list") => {
                fetches += 1;
                let name = if fetches == 1 { "old" } else { "new" };
                Ok(list_page(message, json!([tool(name)]), list_ttl_ms))
            }
            Some("subscriptions/listen") => Ok(json!({
                "jsonrpc": "2.0",
                "id": message["id"],
                "error": { "code": -32601, "message": "method not found: subscriptions/listen" }
            })),
            _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
        })
    }

    fn connect(transport: Scripted) -> (Client, SeenFrames, PendingFrames) {
        let seen = Arc::clone(&transport.seen);
        let pending = Arc::clone(&transport.pending);
        let client = Client::connect(Box::new(transport), Duration::from_millis(500)).unwrap();
        (client, seen, pending)
    }

    fn method_count(seen: &SeenFrames, method: &str) -> usize {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|message| message["method"] == method)
            .count()
    }

    fn tool_names(client: &mut Client) -> Vec<String> {
        client
            .tools()
            .unwrap()
            .iter()
            .map(|tool| tool.name.clone())
            .collect()
    }

    /// Substitute the client's clock with a fake the test advances by
    /// hand, and return the shared reading to advance.
    fn install_fake_clock(client: &mut Client) -> Arc<Mutex<Instant>> {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let reading = Arc::clone(&clock);
        client.now_fn = Arc::new(move || *reading.lock().unwrap());
        clock
    }

    fn advance(clock: &Arc<Mutex<Instant>>, by: Duration) {
        *clock.lock().unwrap() += by;
    }

    /// A policy whose backoff waits are milliseconds, so a retry loop
    /// under test records its choices instead of spending real seconds.
    fn fast_policy() -> RecoveryPolicy {
        RecoveryPolicy {
            connect_timeout: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(5),
            call_timeout: Duration::from_secs(5),
            max_retries: 5,
            backoff_base: Duration::from_millis(10),
            backoff_cap: Duration::from_millis(100),
        }
    }

    fn connect_fast(
        transport: Scripted,
        policy: RecoveryPolicy,
    ) -> (Client, SeenFrames, PendingFrames) {
        let seen = Arc::clone(&transport.seen);
        let pending = Arc::clone(&transport.pending);
        let client = Client::connect_with_policy(Box::new(transport), policy).unwrap();
        (client, seen, pending)
    }

    /// Substitute both clocks the retry loop reads: `now_fn` becomes a
    /// fake the test can advance by hand, and `sleep_fn` records every
    /// backoff wait the loop chooses and advances the fake by that
    /// wait — so elapsed-time budget checks run on the recorded waits
    /// alone, with no real sleeping. Returns the fake clock and the
    /// recorded waits, in order.
    fn install_fake_clock_and_sleep(
        client: &mut Client,
    ) -> (Arc<Mutex<Instant>>, Arc<Mutex<Vec<Duration>>>) {
        let clock = Arc::new(Mutex::new(Instant::now()));
        let delays = Arc::new(Mutex::new(Vec::<Duration>::new()));
        {
            let reading = Arc::clone(&clock);
            client.now_fn = Arc::new(move || *reading.lock().unwrap());
        }
        {
            let advanced = Arc::clone(&clock);
            let recorded = Arc::clone(&delays);
            client.sleep_fn = Arc::new(move |delay| {
                recorded.lock().unwrap().push(delay);
                *advanced.lock().unwrap() += delay;
            });
        }
        (clock, delays)
    }

    /// A handler that answers discovery and list normally, fails the
    /// first `fail_times` `tools/call` attempts with a retryable
    /// transport timeout (numbered, so a test can tell *which* failure
    /// surfaced), then succeeds with a one-block text result.
    fn failing_calls(fail_times: usize) -> Handler {
        let mut calls = 0usize;
        Box::new(move |message| match message["method"].as_str() {
            Some("server/discover") => Ok(discover_with(message, None, false)),
            Some("tools/list") => Ok(list_page(message, json!([tool("old")]), None)),
            Some("tools/call") => {
                calls += 1;
                if calls <= fail_times {
                    bail!("timed out on attempt {calls}")
                } else {
                    Ok(json!({
                        "jsonrpc": "2.0",
                        "id": message["id"],
                        "result": {
                            "content": [{ "type": "text", "text": "ok" }],
                            "isError": false
                        }
                    }))
                }
            }
            _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
        })
    }

    /// Every `tools/call` frame the transport was handed, in order.
    fn call_attempts(seen: &SeenFrames) -> Vec<Value> {
        seen.lock()
            .unwrap()
            .iter()
            .filter(|message| message["method"] == "tools/call")
            .cloned()
            .collect()
    }

    /// The transport request ids of the given attempt frames, as text.
    fn attempt_ids(attempts: &[Value]) -> Vec<String> {
        attempts
            .iter()
            .map(|frame| frame["id"].to_string())
            .collect()
    }

    /// Whether the most recent recorded request for `method` ran under
    /// a deadline within a second of (and never over) `budget`. A
    /// first attempt under the retry loop is handed the budget
    /// remaining when it starts, which is the full budget minus a few
    /// microseconds of real elapsed time — hence the range, where the
    /// single-shot connect requests keep their exact assertions.
    fn deadline_within(
        deadlines: &Arc<Mutex<Vec<(String, Duration)>>>,
        method: &str,
        budget: Duration,
    ) -> bool {
        match deadline_for(deadlines, method) {
            Some(deadline) => deadline <= budget && deadline > budget - Duration::from_secs(1),
            None => false,
        }
    }

    #[test]
    fn discover_ttl_expiry_forces_a_refetch_on_the_next_tools_read() {
        let (mut client, _seen, _pending) =
            connect(Scripted::probe_only(renaming(Some(1_000), None, false)));
        // No pushed changes were advertised, so no listen request was
        // made at connect; the expiry below is the whole freshness story.
        assert_eq!(client.listen_state(), ListenState::NotAdvertised);
        assert_eq!(client.discover_ttl_ms(), Some(1_000));

        let clock = install_fake_clock(&mut client);
        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(
            client.tools_cache_ttl_ms(),
            Some(1_000),
            "the discovery ttlMs bounds the fetch it preceded"
        );
        assert!(!client.tools_stale());

        advance(&clock, Duration::from_millis(999));
        assert!(!client.tools_stale(), "strictly inside the ttl is fresh");
        assert_eq!(tool_names(&mut client), ["old"]);

        advance(&clock, Duration::from_millis(1));
        assert!(
            client.tools_stale(),
            "at the ttl boundary the cache reads stale before any read"
        );
        assert_eq!(
            tool_names(&mut client),
            ["new"],
            "the expired cache is re-fetched, not served"
        );
        assert!(!client.tools_stale(), "the refetch answers the expiry");
        assert_eq!(tool_names(&mut client), ["new"]);
    }

    #[test]
    fn the_list_pages_own_ttl_bounds_the_cache_ahead_of_the_discovery_ttl() {
        let (mut client, seen, _pending) = connect(Scripted::probe_only(renaming(
            Some(60_000),
            Some(500),
            false,
        )));
        let clock = install_fake_clock(&mut client);

        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(
            client.tools_cache_ttl_ms(),
            Some(500),
            "the earlier of the two server statements expires the fetch"
        );

        advance(&clock, Duration::from_millis(500));
        assert!(client.tools_stale());
        assert_eq!(tool_names(&mut client), ["new"]);
        assert_eq!(method_count(&seen, "tools/list"), 2);
    }

    #[test]
    fn a_zero_list_ttl_is_never_served_from_cache_twice() {
        // The real clock suffices: an age of zero is already at a
        // zero ttl's boundary.
        let (mut client, seen, _pending) =
            connect(Scripted::probe_only(renaming(None, Some(0), false)));

        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(client.tools_cache_ttl_ms(), Some(0));
        assert!(client.tools_stale(), "zero ttl expires immediately");
        assert_eq!(tool_names(&mut client), ["new"]);
        assert_eq!(method_count(&seen, "tools/list"), 2);
    }

    #[test]
    fn an_unsupported_listen_probe_falls_back_to_stale_flag_polling() {
        let (mut client, seen, pending) = connect(Scripted::probe_only(renaming(None, None, true)));

        // The probe was refused with method-not-found by the handler
        // above; connect still succeeded and recorded exactly that.
        assert_eq!(
            client.listen_state(),
            ListenState::Unsupported,
            "a refused probe marks listen unsupported, never a failed connect"
        );
        assert_eq!(method_count(&seen, "subscriptions/listen"), 1);
        let probe = seen
            .lock()
            .unwrap()
            .iter()
            .find(|message| message["method"] == "subscriptions/listen")
            .unwrap()
            .clone();
        assert_eq!(
            probe["params"]["toolsListChanged"].as_bool(),
            Some(true),
            "the probe asks for tool-list changes: {probe}"
        );

        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(
            method_count(&seen, "subscriptions/listen"),
            1,
            "tools() never re-probes: the attempt is connect-time only"
        );
        assert_eq!(method_count(&seen, "tools/list"), 1);

        // The fallback is the stale flag: an announcement that arrives
        // while idle still forces a re-read on the next tools().
        pending.lock().unwrap().push_back(json!({
            "jsonrpc": "2.0",
            "method": "notifications/tools/list_changed",
            "params": {}
        }));
        assert_eq!(tool_names(&mut client), ["new"]);
        assert_eq!(method_count(&seen, "tools/list"), 2);
        assert_eq!(
            method_count(&seen, "subscriptions/listen"),
            1,
            "still no second probe after the fallback refetch"
        );
    }

    #[test]
    fn an_accepted_listen_probe_is_reported_without_claiming_a_held_stream() {
        let mut handler = renaming(None, None, true);
        let base = move |message: &Value| {
            if message["method"] == "subscriptions/listen" {
                Ok(json!({
                    "jsonrpc": "2.0",
                    "id": message["id"],
                    "result": { "subscriptionId": "sub-1" }
                }))
            } else {
                handler(message)
            }
        };
        let (mut client, seen, _pending) = connect(Scripted::probe_only(Box::new(base)));

        assert_eq!(client.listen_state(), ListenState::ProbeAccepted);
        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(method_count(&seen, "subscriptions/listen"), 1);
    }

    #[test]
    fn a_transport_that_makes_no_listen_attempt_skips_the_probe() {
        // Mirrors the stdio contract: advertised push, no attempt, and
        // the unsolicited-frame queue remains the freshness path.
        let (mut client, seen, _pending) = connect(Scripted::with_capability(
            renaming(None, None, true),
            ListenCapability::Unavailable,
        ));

        assert_eq!(client.listen_state(), ListenState::Unsupported);
        assert_eq!(
            method_count(&seen, "subscriptions/listen"),
            0,
            "an unavailable transport is never probed"
        );
        assert_eq!(tool_names(&mut client), ["old"]);
    }

    #[test]
    fn a_held_stream_transport_opens_listen_instead_of_probing() {
        let transport =
            Scripted::with_capability(renaming(None, None, true), ListenCapability::HeldStream)
                .with_open_listen(Box::new(|message| {
                    Ok(json!({
                        "jsonrpc": "2.0",
                        "id": message["id"],
                        "result": { "subscriptionId": "sub-held" }
                    }))
                }));
        let listen_opens = Arc::clone(&transport.listen_opens);
        let (mut client, seen, _pending) = connect(transport);

        assert_eq!(client.listen_state(), ListenState::Listening);
        assert_eq!(listen_opens.lock().unwrap().len(), 1);
        assert_eq!(
            listen_opens.lock().unwrap()[0]["method"],
            crate::transport::SUBSCRIPTIONS_LISTEN
        );
        assert_eq!(
            method_count(&seen, "subscriptions/listen"),
            0,
            "the held stream replaced the probe request entirely"
        );
        assert_eq!(tool_names(&mut client), ["old"]);
    }

    #[test]
    fn a_held_stream_that_cannot_open_marks_listen_unsupported_and_tools_still_work() {
        let transport =
            Scripted::with_capability(renaming(None, None, true), ListenCapability::HeldStream)
                .with_open_listen(Box::new(|_message| {
                    Err(anyhow::anyhow!("server error -32601: method not found"))
                }));
        let (mut client, _seen, _pending) = connect(transport);

        assert_eq!(client.listen_state(), ListenState::Unsupported);
        assert_eq!(tool_names(&mut client), ["old"]);
    }

    /// The deadline the most recent recorded request for `method` ran under.
    fn deadline_for(
        deadlines: &Arc<Mutex<Vec<(String, Duration)>>>,
        method: &str,
    ) -> Option<Duration> {
        deadlines
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(seen, _)| seen == method)
            .map(|(_, timeout)| *timeout)
    }

    #[test]
    fn policy_timeouts_are_applied_to_connect_and_call_requests() {
        // Default policy through the compatibility constructor: the
        // connect-phase discovery runs under the default connect
        // deadline.
        let transport = Scripted::probe_only(renaming(None, None, false));
        let deadlines = Arc::clone(&transport.deadlines);
        let mut client = Client::connect(Box::new(transport), Duration::from_millis(500)).unwrap();
        let default = RecoveryPolicy::default();
        assert_eq!(client.policy(), default);
        assert_eq!(client.policy().idle_timeout, Duration::from_secs(300));
        assert_eq!(default.connect_timeout, Duration::from_secs(8));
        assert_eq!(default.call_timeout, Duration::from_secs(120));
        assert_eq!(
            deadline_for(&deadlines, "server/discover"),
            Some(default.connect_timeout),
            "connect-phase discovery uses connect_timeout, not a single deadline"
        );
        assert_eq!(tool_names(&mut client), ["old"]);
        assert!(
            deadline_within(&deadlines, "tools/list", default.call_timeout),
            "a list fetch after connect runs under call_timeout (remaining budget): {:?}",
            deadline_for(&deadlines, "tools/list")
        );

        // A custom policy supplied at connect: discovery under
        // connect_timeout, the list fetch and the call under call_timeout.
        let transport = Scripted::probe_only(renaming(None, None, false));
        let deadlines = Arc::clone(&transport.deadlines);
        let policy = RecoveryPolicy {
            connect_timeout: Duration::from_secs(3),
            idle_timeout: Duration::from_secs(44),
            call_timeout: Duration::from_secs(17),
            ..RecoveryPolicy::default()
        };
        let mut client = Client::connect_with_policy(Box::new(transport), policy).unwrap();
        assert_eq!(client.policy(), policy);
        assert_eq!(
            deadline_for(&deadlines, "server/discover"),
            Some(Duration::from_secs(3))
        );
        assert_eq!(tool_names(&mut client), ["old"]);
        assert!(
            deadline_within(&deadlines, "tools/list", Duration::from_secs(17)),
            "list fetch runs under the remaining call_timeout: {:?}",
            deadline_for(&deadlines, "tools/list")
        );
        client.call("old", json!({})).unwrap();
        assert!(
            deadline_within(&deadlines, "tools/call", Duration::from_secs(17)),
            "call runs under the remaining call_timeout: {:?}",
            deadline_for(&deadlines, "tools/call")
        );

        // The setter replaces the stored policy for later requests.
        let policy = RecoveryPolicy {
            call_timeout: Duration::from_secs(29),
            ..policy
        };
        let mut client = client.with_policy(policy);
        assert_eq!(client.policy(), policy);
        client.call("old", json!({})).unwrap();
        assert!(
            deadline_within(&deadlines, "tools/call", Duration::from_secs(29)),
            "with_policy governs requests made after it is applied: {:?}",
            deadline_for(&deadlines, "tools/call")
        );
    }

    #[test]
    fn a_read_call_retries_twice_then_succeeds_with_recorded_backoff() {
        let (mut client, seen, _pending) =
            connect_fast(Scripted::probe_only(failing_calls(2)), fast_policy());
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        let outcome = client.call_read_only("reader", json!({ "q": 1 })).unwrap();
        assert_eq!(outcome.text(), "ok");
        assert!(!outcome.is_error);
        assert_eq!(
            method_count(&seen, "tools/call"),
            3,
            "two failures and one success, all on the wire"
        );

        let delays = delays.lock().unwrap().clone();
        assert_eq!(delays.len(), 2, "one backoff wait before each retry");
        // Base 10ms plus at most 25% deterministic jitter, doubling per
        // retry: these bounds hold whatever the seed computes.
        assert!(
            (Duration::from_millis(10)..=Duration::from_micros(12_500)).contains(&delays[0]),
            "first wait is the base plus jitter: {:?}",
            delays[0]
        );
        assert!(
            (Duration::from_millis(20)..=Duration::from_micros(25_000)).contains(&delays[1]),
            "second wait doubles the base plus jitter: {:?}",
            delays[1]
        );

        let attempts = call_attempts(&seen);
        let ids = attempt_ids(&attempts);
        let unique: HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), 3, "each attempt carries a fresh request id");
        for attempt in &attempts {
            assert!(
                attempt["params"]["_meta"].get("idempotencyKey").is_none(),
                "a read carries no idempotency key: {attempt}"
            );
        }
    }

    #[test]
    fn a_tools_list_page_retries_once_as_a_read() {
        let mut list_calls = 0usize;
        let handler: Handler = Box::new(move |message| match message["method"].as_str() {
            Some("server/discover") => Ok(discover_with(message, None, false)),
            Some("tools/list") => {
                list_calls += 1;
                if list_calls == 1 {
                    bail!("timed out waiting for the tools/list reply")
                } else {
                    Ok(list_page(message, json!([tool("old")]), None))
                }
            }
            _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
        });
        let (mut client, seen, _pending) =
            connect_fast(Scripted::probe_only(handler), fast_policy());
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(method_count(&seen, "tools/list"), 2);
        let delays = delays.lock().unwrap().clone();
        assert_eq!(delays.len(), 1);
        assert!(
            (Duration::from_millis(10)..=Duration::from_micros(12_500)).contains(&delays[0]),
            "the list retry waited one backoff step: {:?}",
            delays[0]
        );
    }

    #[test]
    fn an_unkeyed_write_is_never_retried() {
        let (mut client, seen, _pending) = connect_fast(
            Scripted::probe_only(failing_calls(usize::MAX)),
            fast_policy(),
        );
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        let error = client.call("writer", json!({ "v": 1 })).unwrap_err();
        assert!(
            format!("{error:#}").contains("timed out on attempt 1"),
            "the single failure surfaces as-is: {error:#}"
        );
        assert_eq!(
            method_count(&seen, "tools/call"),
            1,
            "an unkeyed mutating call is single-shot, whatever the failure"
        );
        assert!(delays.lock().unwrap().is_empty(), "no backoff was waited");
        assert!(
            client.idempotency_guard().is_empty(),
            "the legacy form claims no key"
        );
    }

    #[test]
    fn a_keyed_write_retries_under_one_stable_call_id() {
        let (mut client, seen, _pending) =
            connect_fast(Scripted::probe_only(failing_calls(2)), fast_policy());
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        let outcome = client.call_keyed("writer", json!({ "v": 1 })).unwrap();
        assert_eq!(outcome.text(), "ok");
        assert_eq!(method_count(&seen, "tools/call"), 3);
        assert_eq!(delays.lock().unwrap().len(), 2);

        let attempts = call_attempts(&seen);
        let keys: Vec<String> = attempts
            .iter()
            .map(|frame| {
                frame["params"]["_meta"]["idempotencyKey"]
                    .as_str()
                    .expect("every attempt carries the key")
                    .to_string()
            })
            .collect();
        assert!(!keys[0].is_empty());
        assert!(
            keys.iter().all(|key| key == &keys[0]),
            "one logical call, one key, resent unchanged: {keys:?}"
        );
        let ids = attempt_ids(&attempts);
        let unique: HashSet<&String> = ids.iter().collect();
        assert_eq!(
            unique.len(),
            3,
            "…while each attempt still rotates its request id"
        );
        assert_eq!(client.idempotency_guard().len(), 1);
        assert!(
            client
                .idempotency_guard()
                .seen()
                .iter()
                .any(|claimed| claimed.as_str() == keys[0]),
            "the claimed key is the one that went on the wire"
        );

        // A second logical call is a second key, claimed alongside the first.
        client.call_keyed("writer", json!({ "v": 1 })).unwrap();
        let attempts = call_attempts(&seen);
        assert_eq!(attempts.len(), 4);
        let second = attempts[3]["params"]["_meta"]["idempotencyKey"]
            .as_str()
            .unwrap();
        assert_ne!(second, keys[0], "a new logical call generates a new key");
        assert_eq!(client.idempotency_guard().len(), 2);
    }

    #[test]
    fn an_exhausted_retry_budget_surfaces_the_last_error() {
        let policy = RecoveryPolicy {
            max_retries: 2,
            ..fast_policy()
        };
        let (mut client, seen, _pending) =
            connect_fast(Scripted::probe_only(failing_calls(usize::MAX)), policy);
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        let error = client.call_read_only("reader", json!({})).unwrap_err();
        assert!(
            format!("{error:#}").contains("timed out on attempt 3"),
            "the failure that surfaces is the last attempt's, not the first: {error:#}"
        );
        assert_eq!(
            method_count(&seen, "tools/call"),
            3,
            "first attempt plus the two retries the budget allows"
        );
        assert_eq!(delays.lock().unwrap().len(), 2);
    }

    #[test]
    fn retry_presets_move_only_the_retry_fields_from_the_default() {
        let default = RecoveryPolicy::default();
        let conservative = conservative_policy();
        let aggressive = aggressive_policy();

        // Both presets keep the default deadlines and cap, and neither
        // base reaches past that cap.
        for preset in [conservative, aggressive] {
            assert_eq!(preset.connect_timeout, default.connect_timeout);
            assert_eq!(preset.idle_timeout, default.idle_timeout);
            assert_eq!(preset.call_timeout, default.call_timeout);
            assert_eq!(preset.backoff_cap, default.backoff_cap);
            assert!(
                preset.backoff_base <= preset.backoff_cap,
                "the base wait stays within the existing cap: {preset:?}"
            );
        }

        // Conservative: fewer retries than the default, longer base.
        assert_eq!(conservative.max_retries, 2);
        assert_eq!(conservative.backoff_base, Duration::from_secs(4));
        assert!(conservative.max_retries < default.max_retries);
        assert!(conservative.backoff_base > default.backoff_base);

        // Aggressive: more retries than the default, shorter base.
        assert_eq!(aggressive.max_retries, 10);
        assert_eq!(aggressive.backoff_base, Duration::from_millis(250));
        assert!(aggressive.max_retries > default.max_retries);
        assert!(aggressive.backoff_base < default.backoff_base);
    }

    #[test]
    fn render_presets_text_is_a_stable_two_line_summary() {
        // Exact string: the retries and the base in ms, read from the
        // presets themselves (conservative 2 / 4s, aggressive 10 / 250ms).
        assert_eq!(
            render_presets_text(),
            "conservative retries=2 base_ms=4000\naggressive retries=10 base_ms=250"
        );
    }

    #[test]
    fn a_conservative_preset_stops_after_its_retry_budget() {
        let (mut client, seen, _pending) = connect_fast(
            Scripted::probe_only(failing_calls(usize::MAX)),
            conservative_policy(),
        );
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        let error = client.call_read_only("reader", json!({})).unwrap_err();
        assert!(
            format!("{error:#}").contains("timed out on attempt 3"),
            "the preset's two retries are spent before the last failure surfaces: {error:#}"
        );
        assert_eq!(
            method_count(&seen, "tools/call"),
            3,
            "first attempt plus the two retries the conservative preset allows"
        );
        let delays = delays.lock().unwrap().clone();
        assert_eq!(delays.len(), 2);
        // Base 4s plus at most 25% deterministic jitter, doubling per
        // retry: these bounds hold whatever the seed computes.
        assert!(
            (Duration::from_secs(4)..=Duration::from_secs(5)).contains(&delays[0]),
            "first wait is the preset base plus jitter: {:?}",
            delays[0]
        );
        assert!(
            (Duration::from_secs(8)..=Duration::from_secs(10)).contains(&delays[1]),
            "second wait doubles the preset base plus jitter: {:?}",
            delays[1]
        );
    }

    #[test]
    fn a_backoff_that_would_exceed_the_call_budget_stops_the_retry() {
        // Call budget 15ms: the first backoff (10ms base, at most
        // 12.5ms with jitter) fits, the second (20ms base at least)
        // cannot once the first wait has been spent.
        let policy = RecoveryPolicy {
            call_timeout: Duration::from_millis(15),
            ..fast_policy()
        };
        let (mut client, seen, _pending) =
            connect_fast(Scripted::probe_only(failing_calls(usize::MAX)), policy);
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        let error = client.call_read_only("reader", json!({})).unwrap_err();
        assert!(
            format!("{error:#}").contains("timed out on attempt 2"),
            "the second failure surfaces when its retry no longer fits: {error:#}"
        );
        assert_eq!(method_count(&seen, "tools/call"), 2);
        assert_eq!(
            delays.lock().unwrap().len(),
            1,
            "only the backoff that fit the remaining budget was waited"
        );
    }

    #[test]
    fn an_auth_failure_is_not_retried_even_for_a_read() {
        let handler: Handler = Box::new(|message| match message["method"].as_str() {
            Some("server/discover") => Ok(discover_with(message, None, false)),
            Some("tools/call") => bail!("`srv` answered 401 Unauthorized: nope"),
            _ => Ok(json!({ "jsonrpc": "2.0", "id": message["id"], "result": {} })),
        });
        let (mut client, seen, _pending) =
            connect_fast(Scripted::probe_only(handler), fast_policy());
        let (_clock, delays) = install_fake_clock_and_sleep(&mut client);

        let error = client.call_read_only("reader", json!({})).unwrap_err();
        assert!(
            format!("{error:#}").contains("401"),
            "the auth refusal surfaces unchanged: {error:#}"
        );
        assert_eq!(
            method_count(&seen, "tools/call"),
            1,
            "retrying with the same credentials only repeats the refusal"
        );
        assert!(delays.lock().unwrap().is_empty());
    }

    /// What a scripted server does with a `ping`.
    #[derive(Clone, Copy)]
    enum Ping {
        Answers,
        Refuses,
        Stalls,
    }

    /// A server whose only tool, and whose reply to a call, is `name`.
    /// Once it stalls it answers nothing, as a hung process would.
    fn server_named(name: &'static str, ping: Ping) -> Scripted {
        let mut stalled = false;
        Scripted::probe_only(Box::new(move |message| {
            if stalled {
                bail!("timed out after 5s waiting for the reply");
            }
            let id = message["id"].clone();
            match (message["method"].as_str(), ping) {
                (Some("server/discover"), _) => Ok(discover_with(message, None, false)),
                (Some("tools/list"), _) => Ok(list_page(message, json!([tool(name)]), None)),
                (Some("ping"), Ping::Refuses) => Ok(json!({
                    "jsonrpc": "2.0", "id": id,
                    "error": { "code": -32601, "message": "method not found: ping" }
                })),
                (Some("ping"), Ping::Stalls) => {
                    stalled = true;
                    bail!("timed out after 5s waiting for the reply")
                }
                (Some("tools/call"), _) => Ok(json!({
                    "jsonrpc": "2.0", "id": id,
                    "result": { "content": [{ "type": "text", "text": name }] }
                })),
                _ => Ok(json!({ "jsonrpc": "2.0", "id": id, "result": {} })),
            }
        }))
    }

    /// Give `client` replacement servers, handed out in order; when they run
    /// out the reconnect fails. Returns how many reconnects were attempted.
    fn reconnect_to(client: Client, servers: Vec<Scripted>) -> (Client, Arc<Mutex<usize>>) {
        let attempts = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&attempts);
        let mut servers = VecDeque::from(servers);
        let client = client.with_reconnect(move || {
            *counter.lock().unwrap() += 1;
            match servers.pop_front() {
                Some(server) => Ok(Box::new(server) as Box<dyn Transport>),
                None => bail!("cannot start `scripted`"),
            }
        });
        (client, attempts)
    }

    #[test]
    fn a_stalled_idle_connection_is_replaced_before_the_call_is_sent() {
        let (client, old, _) = connect_fast(server_named("old", Ping::Stalls), fast_policy());
        let replacement = server_named("new", Ping::Answers);
        let new = Arc::clone(&replacement.seen);
        let (mut client, attempts) = reconnect_to(client, vec![replacement]);
        let clock = install_fake_clock(&mut client);
        client.last_reply_at = *clock.lock().unwrap();
        assert_eq!(tool_names(&mut client), ["old"]);
        client.call_keyed("old", json!({})).unwrap();

        // Just inside the limit: no check, no reconnect.
        advance(
            &clock,
            fast_policy().idle_timeout - Duration::from_millis(1),
        );
        assert_eq!(client.call("old", json!({})).unwrap().text(), "old");
        assert_eq!(method_count(&old, "ping"), 0);

        // At the limit the check runs, fails, and the call goes to the new
        // server only, although an unkeyed write is never retried.
        advance(&clock, fast_policy().idle_timeout);
        assert_eq!(client.call("new", json!({})).unwrap().text(), "new");
        assert_eq!(method_count(&old, "ping"), 1);
        assert_eq!(
            method_count(&old, "tools/call"),
            2,
            "the stalled server never saw the third call"
        );
        assert_eq!(method_count(&new, "tools/call"), 1);
        assert_eq!(*attempts.lock().unwrap(), 1);

        // The old server's tool list went with it; the claimed key did not.
        assert_eq!(tool_names(&mut client), ["new"]);
        assert_eq!(client.idempotency_guard().len(), 1);
        client.call("new", json!({})).unwrap();
        assert_eq!(method_count(&new, "ping"), 0, "the idle clock restarted");
    }

    #[test]
    fn an_idle_server_that_still_answers_is_kept() {
        // A refusal is an answer too: not every server implements `ping`.
        for ping in [Ping::Answers, Ping::Refuses] {
            let (client, seen, _) = connect_fast(server_named("old", ping), fast_policy());
            let (mut client, attempts) = reconnect_to(client, Vec::new());
            let clock = install_fake_clock(&mut client);

            advance(&clock, fast_policy().idle_timeout * 2);
            assert_eq!(client.call("old", json!({})).unwrap().text(), "old");
            assert_eq!(method_count(&seen, "ping"), 1);
            assert_eq!(*attempts.lock().unwrap(), 0, "its state must survive");
        }
    }

    #[test]
    fn listing_tools_also_recovers_and_a_cached_list_needs_no_check() {
        let (client, old, _) = connect_fast(server_named("old", Ping::Stalls), fast_policy());
        let (mut client, attempts) = reconnect_to(client, vec![server_named("new", Ping::Answers)]);
        let clock = install_fake_clock(&mut client);
        assert_eq!(tool_names(&mut client), ["old"]);

        advance(&clock, fast_policy().idle_timeout * 2);
        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(method_count(&old, "ping"), 0, "nothing was sent");

        assert_eq!(client.refresh_tools().unwrap()[0].name, "new");
        assert_eq!(*attempts.lock().unwrap(), 1);
    }

    #[test]
    fn a_failed_reconnect_is_reported_and_tried_again() {
        let (client, _, _) = connect_fast(server_named("old", Ping::Stalls), fast_policy());
        // The first replacement is refused by its own handshake.
        let broken = Scripted::probe_only(Box::new(|_| bail!("cannot reach `scripted`")));
        let (mut client, attempts) =
            reconnect_to(client, vec![broken, server_named("new", Ping::Answers)]);
        let clock = install_fake_clock(&mut client);

        advance(&clock, fast_policy().idle_timeout);
        let error = format!("{:#}", client.call("old", json!({})).unwrap_err());
        assert!(error.contains("no longer answers"), "{error}");
        assert!(error.contains("cannot reach"), "{error}");

        assert_eq!(client.call("new", json!({})).unwrap().text(), "new");
        assert_eq!(*attempts.lock().unwrap(), 2);
    }

    /// Every attempt that timed out is cancelled, by its own id. One that was
    /// answered is not, whether the answer was a result or an error.
    #[test]
    fn only_a_timed_out_attempt_is_cancelled() {
        let cancelled = |seen: &SeenFrames| -> Vec<String> {
            seen.lock()
                .unwrap()
                .iter()
                .filter(|frame| frame["method"] == "notifications/cancelled")
                .map(|frame| frame["params"]["requestId"].to_string())
                .collect()
        };

        let (mut client, seen, _) = connect(Scripted::probe_only(failing_calls(1)));
        install_fake_clock_and_sleep(&mut client);
        assert_eq!(
            client.call_read_only("old", json!({})).unwrap().text(),
            "ok"
        );
        let attempts = attempt_ids(&call_attempts(&seen));
        assert_eq!(attempts.len(), 2);
        assert_eq!(cancelled(&seen), attempts[..1]);

        let (mut client, seen, _) = connect(Scripted::probe_only(Box::new(|message| {
            Ok(match message["method"].as_str() {
                Some("server/discover") => discover_with(message, None, false),
                _ => json!({ "jsonrpc": "2.0", "id": message["id"],
                    "error": { "code": -32602, "message": "bad arguments" } }),
            })
        })));
        assert!(client.call("old", json!({})).is_err());
        assert!(cancelled(&seen).is_empty());
    }

    /// Over a real process: the server is told, and the call still fails with
    /// the timeout.
    #[cfg(unix)]
    #[test]
    fn a_slow_stdio_server_is_told_to_stop() {
        let dir = tempfile::tempdir().unwrap();
        let told = dir.path().join("told");
        let script = format!(
            r#"read -r _; echo '{{"jsonrpc":"2.0","id":2,"result":{{"protocolVersions":["2026-07-28"]}}}}'
            read -r _; read -r line; printf '%s' "$line" > '{0}.part'; mv '{0}.part' '{0}'; read -r _"#,
            told.display()
        );
        let transport = crate::StdioTransport::spawn(
            "sh",
            &["-c".to_string(), script],
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        let policy = RecoveryPolicy {
            call_timeout: Duration::from_millis(200),
            ..RecoveryPolicy::default()
        };
        let mut client = Client::connect_with_policy(Box::new(transport), policy).unwrap();
        let error = format!("{:#}", client.call("slow", json!({})).unwrap_err());
        assert!(error.contains("timed out"), "{error}");

        let deadline = Instant::now() + Duration::from_secs(5);
        while !told.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        let line: Value = serde_json::from_str(&std::fs::read_to_string(told).unwrap()).unwrap();
        assert_eq!(line, protocol::cancelled(3));
    }

    #[test]
    fn without_a_reconnect_a_stalled_idle_connection_is_an_error() {
        let (mut client, seen, _) = connect_fast(server_named("old", Ping::Stalls), fast_policy());
        let clock = install_fake_clock(&mut client);
        advance(&clock, fast_policy().idle_timeout);

        let error = format!("{:#}", client.call("old", json!({})).unwrap_err());
        assert!(error.contains("no longer answers"), "{error}");
        assert_eq!(method_count(&seen, "tools/call"), 0);
    }

    /// The same recovery over a real process: the first server exits after
    /// the handshake, the second one answers the call.
    #[cfg(unix)]
    #[test]
    fn a_stdio_server_that_died_while_idle_is_restarted() {
        let spawn = |script: &str| -> Result<Box<dyn Transport>> {
            Ok(Box::new(crate::StdioTransport::spawn(
                "sh",
                &["-c".to_string(), script.to_string()],
                &std::collections::BTreeMap::new(),
            )?))
        };
        // Ids are per connection: discovery is always 2, the call after it 3.
        const DISCOVER: &str = r#"read -r _; echo '{"jsonrpc":"2.0","id":2,"result":{"protocolVersions":["2026-07-28"]}}'"#;
        const CALL: &str = r#"read -r _; echo '{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"restarted"}]}}'; read -r _"#;
        let policy = RecoveryPolicy {
            idle_timeout: Duration::ZERO,
            ..RecoveryPolicy::default()
        };
        let mut client = Client::connect_with_policy(spawn(DISCOVER).unwrap(), policy)
            .unwrap()
            .with_reconnect(move || spawn(&format!("{DISCOVER}; {CALL}")));
        assert_eq!(client.call("any", json!({})).unwrap().text(), "restarted");
    }
}
