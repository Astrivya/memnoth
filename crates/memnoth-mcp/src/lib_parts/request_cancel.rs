// In-flight JSON-RPC request tracking, and the `notifications/cancelled` path
// on stdio.
//
// The MCP revision this server speaks (`2026-07-28`) lets a client cancel a
// request it is still waiting on. On stdio the signal is a
// `notifications/cancelled` line whose `params.requestId` names the request to
// stop. Two rules shape everything below:
//
// * The signal can only be read if the reading thread is not stuck inside the
//   request it wants to cancel. So the reader and the dispatcher are separate
//   (see `serve` in `core_1.rs`).
// * Cancellation races completion. Exactly one of the two may win, and the
//   loser must not be observable: a cancelled request sends **no** response,
//   and a request that already committed a response cannot be cancelled
//   retroactively.
//
// This module owns the second rule. It is the request-scoped half of the G2
// mechanism: each entry holds its own `tasks::CancelToken`, so a request
// token is never a background task id and `tasks/cancel` stays untouched.
//
// A request is **not** the same thing as a background task
// (`tasks`). Task ids and request ids are both client-chosen strings and can
// look identical; nothing here reads the task registry and nothing in the task
// registry reads this.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Requests this server will hold in flight at once.
///
/// The dispatcher runs one request at a time (the engine owns a single SQLite
/// connection, which is `Send` but not `Sync`, so sharing it between running
/// requests would need a lock around the whole tool call). The bound is on the
/// **queue** in front of it: a client that pipelines more than this gets an
/// explicit busy error for the excess instead of unbounded memory growth, and
/// the reader keeps reading either way — that is what makes a cancellation
/// notification reachable while the queue is full.
pub(crate) const MAX_IN_FLIGHT_REQUESTS: usize = 8;

/// A JSON-RPC request id, keeping the string and number cases apart.
///
/// The protocol says an id is a string or a number and that the server must
/// return it unchanged. `"7"` and `7` are therefore **two different requests**,
/// and keying the registry on `Value`'s `to_string()` would merge them, so the
/// type is part of the key.
///
/// Numbers are kept as their canonical JSON text. `1` and `1.0` are distinct
/// JSON numbers and stay distinct here; a float that `serde_json` renders
/// identically to an integer is the same number and is treated as the same
/// request, which is the correlation the client itself can make.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RequestId {
    /// A numeric id, stored as the number's JSON text (sign, digits, exponent).
    Number(String),
    /// A string id, stored as the string's own bytes.
    String(String),
}

impl RequestId {
    /// The id of `value`, or `None` for anything the protocol does not allow
    /// (`null`, booleans, objects, arrays). Those messages still get an answer —
    /// they are just not cancellable, because no conforming client can name
    /// them.
    pub(crate) fn parse(value: &Value) -> Option<Self> {
        match value {
            Value::Number(number) => Some(Self::Number(number.to_string())),
            Value::String(text) => Some(Self::String(text.clone())),
            _ => None,
        }
    }
}

/// The one terminal outcome a request can reach.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Work is still eligible to run and to answer.
    Running,
    /// A `notifications/cancelled` won: no response may be sent.
    Cancelled,
    /// A response was committed: a later cancellation is too late.
    Responded,
}

/// What the dispatcher learned when it tried to commit its answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Commit {
    /// The response won the race and must be written.
    Write,
    /// Cancellation won first, so the response must be dropped.
    Suppress,
}

struct EntryState {
    outcome: Outcome,
    /// The client's optional `reason`, kept for the log line only. Never part
    /// of a response, and never a place to put request data.
    reason: Option<String>,
}

/// One in-flight request: its identity, its cancellation token, and its
/// terminal state.
///
/// Generic over the key because the two transports key differently: a stdio
/// session is alone on its pipe, so the JSON-RPC id is the whole key, while
/// HTTP serves many clients at once and needs the principal or legacy session in
/// front of the id. The token, the state machine and the commitment point are
/// the same on both.
pub(crate) struct RequestEntry<K = RequestId> {
    id: K,
    cancel: tasks::CancelToken,
    state: Mutex<EntryState>,
    /// Wakes an **async** waiter when this request is cancelled.
    ///
    /// The token above is atomic and its checkpoint is synchronous, which is
    /// what a tool body on a worker thread needs. A future that is waiting on
    /// something else — the agent bridge waiting on the harness — cannot poll an
    /// atomic; it has to be woken. This is that wake-up, not a second token: the
    /// same `cancel` call sets the token and notifies, and every waiter still
    /// reads the token to decide what to do.
    cancelled: tokio::sync::Notify,
}

impl<K> RequestEntry<K> {
    fn new(id: K) -> Self {
        Self {
            id,
            cancel: tasks::CancelToken::new(),
            state: Mutex::new(EntryState {
                outcome: Outcome::Running,
                reason: None,
            }),
            cancelled: tokio::sync::Notify::new(),
        }
    }

    /// This request's own cancellation token. Cloned into the work body so it
    /// can be checked at a safe point; it is **not** a task token.
    pub(crate) fn token(&self) -> &tasks::CancelToken {
        &self.cancel
    }

    pub(crate) fn id(&self) -> &K {
        &self.id
    }

    fn state(&self) -> std::sync::MutexGuard<'_, EntryState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.state().outcome == Outcome::Cancelled
    }

    /// Resolve as soon as this request is cancelled. Never resolves for a
    /// request that is not cancelled, so it can be one arm of a `select!`.
    ///
    /// The notification future is registered **before** the flag is read, which
    /// is what makes this free of a lost wake-up: a cancellation that lands
    /// between the two still wakes the future, and the loop re-reads the flag
    /// rather than trusting the notification.
    pub(crate) async fn cancelled(&self) {
        loop {
            let notified = self.cancelled.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }

    /// Try to cancel. Returns `false` when the request already reached a
    /// terminal state — an unknown, finished or already-cancelled request is
    /// harmless and must stay silent.
    ///
    /// The token is set inside the same lock that decides the outcome, so a
    /// worker that reads the state cannot see "cancelled" without also seeing
    /// a set token, and the reverse holds too.
    pub(crate) fn cancel(&self, reason: Option<String>) -> bool {
        let mut state = self.state();
        match state.outcome {
            Outcome::Running => {
                state.outcome = Outcome::Cancelled;
                state.reason = reason.map(|r| truncate_reason(&r));
                self.cancel.request();
                // After the token, and inside the same lock that decided the
                // outcome, so a waiter that wakes always finds the token set.
                self.cancelled.notify_waiters();
                true
            }
            Outcome::Cancelled => false,
            Outcome::Responded => false,
        }
    }

    /// Commit the response. This is the **commitment point** of this
    /// architecture: after it returns [`Commit::Write`], the line goes to the
    /// writer and a cancellation that arrives later is too late to retract it —
    /// the protocol allows a cancellation to lose that race.
    pub(crate) fn commit(&self) -> Commit {
        let mut state = self.state();
        match state.outcome {
            Outcome::Running => {
                state.outcome = Outcome::Responded;
                Commit::Write
            }
            Outcome::Cancelled | Outcome::Responded => Commit::Suppress,
        }
    }

    /// The client's reason, if it gave one. Logged at most once, and only the
    /// length is bounded — the text is the client's own words, not request
    /// data.
    pub(crate) fn reason(&self) -> Option<String> {
        self.state().reason.clone()
    }
}

/// A `reason` is a client string with no length limit in the schema. Keeping it
/// whole would let one notification pin unbounded memory in a log path.
fn truncate_reason(reason: &str) -> String {
    const MAX_REASON_CHARS: usize = 200;
    if reason.chars().count() <= MAX_REASON_CHARS {
        return reason.to_string();
    }
    let kept: String = reason.chars().take(MAX_REASON_CHARS).collect();
    format!("{kept}…")
}

/// What a registration attempt produced.
pub(crate) enum Registered<K = RequestId> {
    /// The request owns the entry; running it is what makes the entry live.
    Entry(Arc<RequestEntry<K>>),
    /// Another request with this exact id is still in flight. JSON-RPC ids must
    /// be unique per connection while a call is outstanding, so this is refused
    /// rather than merged with the running one — cancelling "the" id would
    /// otherwise be ambiguous.
    Duplicate,
    /// The registry is at [`MAX_IN_FLIGHT_REQUESTS`].
    Full,
}

/// The registry for one server. Per-server, not global: a second server in the
/// same process (tests, an embedder) must not see this one's in-flight ids.
pub(crate) struct RequestRegistry<K: std::hash::Hash + Eq = RequestId> {
    entries: Mutex<std::collections::HashMap<K, Arc<RequestEntry<K>>>>,
    /// How many requests may be in flight at once. A field because the two
    /// transports admit different numbers: a stdio session has one queue of
    /// eight in front of one reader, while HTTP admits one per connection.
    capacity: usize,
    /// Requests this session has cancelled. Reported in the shutdown log so a
    /// reader can tell "the client stopped asking" from "the server stopped
    /// listening".
    cancelled: AtomicU64,
}

impl RequestRegistry<RequestId> {
    pub(crate) fn new() -> Self {
        Self::with_capacity(MAX_IN_FLIGHT_REQUESTS)
    }
}

impl<K: std::hash::Hash + Eq> RequestRegistry<K> {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Mutex::new(std::collections::HashMap::new()),
            capacity,
            cancelled: AtomicU64::new(0),
        }
    }

    fn entries(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<K, Arc<RequestEntry<K>>>> {
        self.entries.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Claim `id` for a request that is about to be queued. Called by the
    /// **reader** before the job is enqueued, which is what removes the need for
    /// an early-cancellation map: by the time another line can be read, the
    /// entry exists.
    pub(crate) fn register(&self, id: K) -> Registered<K>
    where
        K: Clone,
    {
        let mut entries = self.entries();
        if entries.contains_key(&id) {
            return Registered::Duplicate;
        }
        if entries.len() >= self.capacity {
            return Registered::Full;
        }
        let entry = Arc::new(RequestEntry::new(id.clone()));
        entries.insert(id, Arc::clone(&entry));
        Registered::Entry(entry)
    }

    pub(crate) fn unregister(&self, id: &K) {
        self.entries().remove(id);
    }

    /// Look up a live entry. Unknown ids are the normal case for a late or
    /// bogus cancellation, not an error.
    fn get(&self, id: &K) -> Option<Arc<RequestEntry<K>>> {
        self.entries().get(id).cloned()
    }

    pub(crate) fn cancelled_count(&self) -> u64 {
        self.cancelled.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries().len()
    }
}

impl RequestRegistry<RequestId> {
    /// Cancel the request named by `requestId` in a `notifications/cancelled`
    /// payload. Returns the entry that was cancelled, so the caller can log its
    /// optional reason.
    pub(crate) fn cancel_request(&self, params: &Value) -> Option<Arc<RequestEntry>> {
        let id = RequestId::parse(params.get("requestId")?)?;
        let entry = self.get(&id)?;
        let reason = params
            .get("reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        if entry.cancel(reason) {
            self.cancelled.fetch_add(1, Ordering::Relaxed);
            Some(entry)
        } else {
            None
        }
    }
}

/// Removes the entry when the request leaves the dispatcher, on **every** path:
/// a normal answer, an error, a cancellation, and a panic (`Drop` runs during
/// unwinding too). Without this a crashed or cancelled request would keep its id
/// held forever and the next request with that id would be refused as a
/// duplicate.
pub(crate) struct EntryGuard<K: std::hash::Hash + Eq = RequestId> {
    registry: Arc<RequestRegistry<K>>,
    id: K,
}

impl<K: std::hash::Hash + Eq> EntryGuard<K> {
    pub(crate) fn new(registry: Arc<RequestRegistry<K>>, id: K) -> Self {
        Self { registry, id }
    }
}

impl<K: std::hash::Hash + Eq> Drop for EntryGuard<K> {
    fn drop(&mut self) {
        self.registry.unregister(&self.id);
    }
}

thread_local! {
    /// The token of the request running on **this** thread, if any.
    ///
    /// Thread-scoped for the same reason the `kg_index` progress sink is
    /// (see `model_1.rs`): the work body already reads its per-thread context,
    /// and threading an extra parameter through every tool signature would
    /// touch the whole tool surface for one caller. A token is only ever
    /// visible to the request that installed it, and only for as long as it
    /// runs.
    static CURRENT_REQUEST_TOKEN: std::cell::RefCell<Option<tasks::CancelToken>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `work` with `token` as the current request's token, restoring the
/// previous value afterwards (including on panic, via `Drop`).
pub(crate) fn with_request_token<T>(token: Option<&tasks::CancelToken>, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<tasks::CancelToken>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            CURRENT_REQUEST_TOKEN.with(|slot| *slot.borrow_mut() = previous);
        }
    }

    let previous = CURRENT_REQUEST_TOKEN.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), token.cloned()));
    let _restore = Restore(previous);
    work()
}

/// The token of the request running on this thread. `None` on a thread that is
/// not running a cancellable request (the HTTP transport, an embedder, a test
/// that calls the dispatcher directly).
pub(crate) fn current_request_token() -> Option<tasks::CancelToken> {
    CURRENT_REQUEST_TOKEN.with(|slot| slot.borrow().clone())
}
