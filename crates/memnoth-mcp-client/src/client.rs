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
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::protocol;
use crate::recovery::RecoveryPolicy;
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

pub struct Client {
    transport: Box<dyn Transport>,
    next_id: u64,
    info: ServerInfo,
    tools: Option<Vec<ToolInfo>>,
    /// Split deadlines for this connection: requests made while
    /// connecting (discovery, the standard handshake and its verifying
    /// list fetch) use `connect_timeout`; every later request uses
    /// `call_timeout`. `idle_timeout` is stored and exposed here only —
    /// no idle timer runs on it yet.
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

    fn request(&mut self, message: Value, what: &str) -> Result<Value> {
        let timeout = self.policy.call_timeout;
        self.request_with_timeout(message, what, timeout)
    }

    /// A request made while connecting, bounded by the policy's
    /// `connect_timeout` rather than the per-call deadline.
    fn request_connect(&mut self, message: Value, what: &str) -> Result<Value> {
        let timeout = self.policy.connect_timeout;
        self.request_with_timeout(message, what, timeout)
    }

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
        // Whatever rode beside the reply — a `progress` for this very call,
        // a tools-change announcement — is classified now, so the stale
        // flag and the progress count are current before the caller acts
        // on the reply. The reply itself is untouched.
        self.drain_pending_notifications();
        Ok(reply)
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

    /// The recovery policy stored on this client. `idle_timeout` is
    /// exposed here only in this slice: it is stored, but no idle
    /// check runs on it yet.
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
        if self.tools.is_none() || self.tools_stale || self.tools_cache_expired() {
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

    /// Re-read the list, discarding the cache. The re-read is stamped
    /// with a fresh fetch time and the expiry it carries, like any
    /// other fetch.
    pub fn refresh_tools(&mut self) -> Result<&[ToolInfo]> {
        self.drain_pending_notifications();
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
            let reply = self.request_with_timeout(
                protocol::tools_list_version(id, cursor, &self.protocol_version),
                "tools/list",
                timeout,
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
    pub fn call(&mut self, tool: &str, arguments: Value) -> Result<CallOutcome> {
        let id = self.next_id();
        let reply = self.request(
            protocol::tools_call_version(id, tool, arguments, &self.protocol_version),
            &format!("tools/call `{tool}`"),
        )?;
        let result = protocol::result_of(&reply)?;
        Ok(CallOutcome {
            content: match result.get("content").and_then(Value::as_array) {
                Some(blocks) => blocks.clone(),
                None => Vec::new(),
            },
            is_error: matches!(result.get("isError").and_then(Value::as_bool), Some(true)),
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
        // deadline, and the idle bound is stored and exposed only.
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
        assert_eq!(
            deadline_for(&deadlines, "tools/list"),
            Some(default.call_timeout),
            "a list fetch after connect uses call_timeout"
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
            client.policy().idle_timeout,
            Duration::from_secs(44),
            "idle_timeout is stored and exposed, not yet run"
        );
        assert_eq!(
            deadline_for(&deadlines, "server/discover"),
            Some(Duration::from_secs(3))
        );
        assert_eq!(tool_names(&mut client), ["old"]);
        assert_eq!(
            deadline_for(&deadlines, "tools/list"),
            Some(Duration::from_secs(17))
        );
        client.call("old", json!({})).unwrap();
        assert_eq!(
            deadline_for(&deadlines, "tools/call"),
            Some(Duration::from_secs(17))
        );

        // The setter replaces the stored policy for later requests.
        let policy = RecoveryPolicy {
            call_timeout: Duration::from_secs(29),
            ..policy
        };
        let mut client = client.with_policy(policy);
        assert_eq!(client.policy(), policy);
        client.call("old", json!({})).unwrap();
        assert_eq!(
            deadline_for(&deadlines, "tools/call"),
            Some(Duration::from_secs(29)),
            "with_policy governs requests made after it is applied"
        );
    }
}
