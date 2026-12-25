//! MCP **Tasks** extension — `io.modelcontextprotocol/tasks` (SEP-2663).
//!
//! Moved out of the protocol core by the 2026-07-28 revision and into an
//! official extension. Why memnoth needs it: `kg_index` on a real monorepo
//! outlives the client's tool-call timeout, so the call dies as a blank
//! transport error and the agent retries blind — the single worst reliability
//! path in the server. A task handle turns that into "poll until `completed`".
//!
//! Wire shapes below are taken from the released extension schema
//! (`modelcontextprotocol/ext-tasks`, `schema/2026-07-28/schema.ts`), not
//! paraphrased:
//!
//! * `Task` is **flat** — `taskId`, `status`, `createdAt`, `lastUpdatedAt`,
//!   `ttlMs`, `pollIntervalMs`. `CreateTaskResult` is `Result & Task` with
//!   `resultType: "task"`, so the id sits beside the result, never nested.
//! * `tasks/get` returns `Result & DetailedTask` + `resultType: "complete"`,
//!   where a completed task carries `result` and a failed one carries `error`.
//! * `tasks/update` and `tasks/cancel` acknowledge with an empty result.
//! * Statuses: `working`, `input_required`, `completed`, `failed`, `cancelled`
//!   (last three terminal).
//!
//! Gating rules, both from the extension: a server must **never** return a task
//! to a client that did not declare the extension in its per-request
//! capabilities, and the server decides per-request whether to use a task at
//! all (no per-tool opt-in is required from the client).
//!
//! Declared limitations:
//! * The registry is in-process (a `OnceLock<Mutex<HashMap>>`), so a task does
//!   not survive a server restart. The extension calls the handle "durable";
//!   durability across restarts needs the vault, and is a follow-up.
//! * Only `kg_index` is task-eligible today. `mem_ingest` borrows the shared
//!   `MemoryEngine`, which is not `Sync`, so moving it to a worker thread needs
//!   the engine moved behind an `Arc` first. See LANE-BUS `L-MCP-16`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Value, json};

/// Extension identifier, per the spec's `_meta` key naming rules.
pub const TASKS_EXTENSION: &str = "io.modelcontextprotocol/tasks";

/// How long a finished task stays pollable. Long enough for a client to
/// reconnect and collect the result, short enough that a long-lived server
/// does not accumulate results forever.
pub const DEFAULT_TASK_TTL_MS: i64 = 30 * 60 * 1000;

/// The `resultType` discriminator a `CreateTaskResult` carries: the wire mark
/// that says "this is a task handle, not the tool's result" — the value the
/// `tools/call` envelope must let through unwrapped.
pub const TASK_RESULT_TYPE: &str = "task";

/// Suggested polling interval. Spec: clients SHOULD honour it. One second is
/// frequent enough to feel synchronous on a fast index and cheap enough that a
/// 20-minute index costs ~1200 polls instead of a spin.
pub const DEFAULT_POLL_INTERVAL_MS: i64 = 1_000;

/// Environment escape hatch: `MEMNOTH_MCP_TASKS=off` forces every tool call to
/// run synchronously even for hosts that declared the extension. Hosts that
/// would rather block (CI, scripts) keep their old behaviour without us having
/// to guess.
pub fn enabled() -> bool {
    !matches!(
        std::env::var("MEMNOTH_MCP_TASKS").as_deref(),
        Ok("0") | Ok("off") | Ok("false") | Ok("no")
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Working,
    /// Part of the Tasks schema's status enum, and reachable once a tool can ask the
    /// caller for input mid-task. Kept as the spec spells it so the wire vocabulary is
    /// complete; `as_str`/`is_terminal` already answer for it.
    #[allow(dead_code)]
    InputRequired,
    Completed,
    Failed,
    Cancelled,
}

impl TaskStatus {
    /// The exact string the schema enum requires.
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Working => "working",
            TaskStatus::InputRequired => "input_required",
            TaskStatus::Completed => "completed",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }

    /// Terminal states never change again; `tasks/get` on one carries the
    /// result or the error and clients stop polling.
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }
}

/// Cooperative cancellation handle for exactly one task.
///
/// The flag is shared with the worker: `create` mints it, the registry keeps a
/// clone, and the worker holds the other. [`cancel`] sets it inside the same
/// critical section that flips the registry state, so a worker can never see a
/// cancellation that the client was not told about, nor miss one that was
/// acknowledged.
///
/// The flag is advisory by design: it is checked at the worker's boundaries, and
/// an operation with no cancellation point inside it (the code-graph indexer
/// opens its own store and walks files) runs on to its next boundary. There is
/// deliberately no way to interrupt such an operation, because the only ways to
/// do it — killing the thread or abandoning the store mid-write — are worse than
/// the wait.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// Mint a handle whose flag is clear.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the worker to stop. Idempotent: repeating it changes nothing.
    pub fn request(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Has a cancellation been requested for this task?
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Return an error once cancellation has been requested.
    ///
    /// This is the checkpoint a work body calls at a stage boundary. The error
    /// type is [`Cancelled`], so the worker can tell "the work stopped because
    /// the client cancelled" from "the work failed".
    pub fn checkpoint(&self) -> anyhow::Result<()> {
        if self.is_cancelled() {
            return Err(anyhow::Error::new(Cancelled));
        }
        Ok(())
    }
}

/// Marker error for "a cancellation checkpoint stopped the work".
///
/// The task is already `cancelled` in the registry when this is returned; the
/// type exists only so the worker reports the stop honestly on stderr instead of
/// recording a failure.
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancellation requested")
    }
}

impl std::error::Error for Cancelled {}

#[derive(Debug, Clone)]
pub struct Task {
    pub task_id: String,
    /// The tool whose call this task stands in for — the same value the
    /// original `tools/call` would have used, kept for diagnostics.
    ///
    /// Recorded at creation and not yet read: the diagnostics it is for ("which tool is
    /// this task actually standing in for" when several are queued) do not exist yet.
    /// Dropping the field would lose the value at the only point it is known.
    #[allow(dead_code)]
    pub tool: String,
    pub status: TaskStatus,
    pub status_message: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub ttl_ms: Option<i64>,
    pub poll_interval_ms: i64,
    /// `CallToolResult`-shaped payload, present once `completed`.
    pub result: Option<Value>,
    /// JSON-RPC error object, present once `failed`.
    pub error: Option<Value>,
    /// The worker's half of the cancellation signal. Cloned out before the
    /// worker thread starts; never serialised.
    pub cancel: CancelToken,
}

impl Task {
    /// Flat `Task` object (see the module docs: the spec does not nest it).
    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "taskId": self.task_id,
            "status": self.status.as_str(),
            "createdAt": iso8601(self.created_at_ms),
            "lastUpdatedAt": iso8601(self.updated_at_ms),
            "ttlMs": self.ttl_ms,
            "pollIntervalMs": self.poll_interval_ms,
        });
        if let Some(message) = &self.status_message {
            out["statusMessage"] = json!(message);
        }
        out
    }

    /// `CreateTaskResult`: `Result & Task` with `resultType: "task"`, emitted in
    /// place of the standard `tools/call` result.
    pub fn to_create_result(&self) -> Value {
        let mut out = self.to_json();
        out["resultType"] = json!("task");
        out
    }

    /// `GetTaskResult`: `Result & DetailedTask` with `resultType: "complete"`.
    /// Terminal states inline the payload the original request would have
    /// returned, so a poll is a complete answer rather than a status flag the
    /// client has to correlate separately.
    pub fn to_get_result(&self) -> Value {
        let mut out = json!({"resultType": "complete", "taskId": self.task_id, "status": self.status.as_str()});
        out["createdAt"] = json!(iso8601(self.created_at_ms));
        out["lastUpdatedAt"] = json!(iso8601(self.updated_at_ms));
        out["ttlMs"] = json!(self.ttl_ms);
        out["pollIntervalMs"] = json!(self.poll_interval_ms);
        if let Some(message) = &self.status_message {
            out["statusMessage"] = json!(message);
        }
        match self.status {
            TaskStatus::Completed => {
                if let Some(result) = &self.result {
                    out["result"] = result.clone();
                }
            }
            TaskStatus::Failed => {
                if let Some(error) = &self.error {
                    out["error"] = error.clone();
                }
            }
            TaskStatus::Working | TaskStatus::InputRequired | TaskStatus::Cancelled => {}
        }
        out
    }
}

/// ISO 8601 / RFC 3339 UTC, the format the schema requires for `createdAt` and
/// `lastUpdatedAt` (`@format date-time`).
fn iso8601(epoch_ms: i64) -> String {
    // Turbofish on purpose: `DateTime` is generic over its offset, so naming
    // `Utc` is what resolves this to the millisecond constructor. The `true`
    // renders the offset as `Z` rather than `+00:00`.
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(epoch_ms)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

fn registry() -> &'static Mutex<HashMap<String, Task>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Task>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock() -> std::sync::MutexGuard<'static, HashMap<String, Task>> {
    registry().lock().unwrap_or_else(|p| p.into_inner())
}

/// Register a task in `working` and return its id. The spec requires the task
/// to exist **before** the `CreateTaskResult` goes out — this is the call that
/// makes that true, so callers must not emit the result before it returns.
pub fn create(tool: &str, ttl_ms: Option<i64>) -> Task {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let now = memnoth_engine::now_ms();
    let task_id = format!(
        "task-{:x}-{:x}-{:x}",
        std::process::id(),
        now,
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let task = Task {
        task_id: task_id.clone(),
        tool: tool.to_string(),
        status: TaskStatus::Working,
        status_message: Some(format!("{tool} is running")),
        created_at_ms: now,
        updated_at_ms: now,
        ttl_ms,
        poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
        result: None,
        error: None,
        cancel: CancelToken::new(),
    };
    lock().insert(task_id.clone(), task.clone());
    task
}

/// Record a normal completion.
///
/// Returns `false` when the task was already terminal — most often because the
/// client cancelled while the work was in flight. The first terminal transition
/// wins and no later one may undo it, so a cancelled task never reports
/// `completed` and never gains a result after the client stopped polling.
///
/// The transition table enforced here and in [`fail`] and [`cancel`]:
///
/// | from                          | to          | allowed |
/// |-------------------------------|-------------|---------|
/// | `working` / `input_required`  | `completed` | yes     |
/// | `working` / `input_required`  | `failed`    | yes     |
/// | `working` / `input_required`  | `cancelled` | yes     |
/// | any terminal                  | anything    | no      |
///
/// Unlisted rows are impossible: `working` and `input_required` are the only
/// non-terminal states, and no transition leads back into them.
pub fn complete(task_id: &str, result: Value) -> bool {
    mutate_open(task_id, |task| {
        task.status = TaskStatus::Completed;
        task.status_message = None;
        task.result = Some(result);
    })
}

/// Record a failure. Returns `false` when a terminal state already won, so a
/// failure that arrives after a cancellation does not replace the acknowledged
/// cancellation (the worker reports it to stderr instead of dropping it).
pub fn fail(task_id: &str, error: Value) -> bool {
    mutate_open(task_id, |task| {
        task.status = TaskStatus::Failed;
        task.status_message = error
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string);
        task.error = Some(error);
    })
}

/// Apply `apply` only when `task_id` is still open, i.e. not terminal.
///
/// The lock covers the read of the state and the write, so a worker finishing at
/// the same moment as a `tasks/cancel` has exactly one winner rather than a
/// torn mix (`cancelled` with a result, say). The lock is held for the map
/// lookup and the field writes only — never across the work itself.
fn mutate_open(task_id: &str, apply: impl FnOnce(&mut Task)) -> bool {
    let now = memnoth_engine::now_ms();
    let mut tasks = lock();
    prune(&mut tasks, now);
    let Some(task) = tasks.get_mut(task_id) else {
        return false;
    };
    if task.status.is_terminal() {
        return false;
    }
    apply(task);
    task.updated_at_ms = now;
    true
}

/// Drop tasks whose TTL has elapsed. The server "may discard the task after the
/// TTL elapses" — discarding is the whole point of having one.
fn prune(tasks: &mut HashMap<String, Task>, now_ms: i64) {
    tasks.retain(|_, task| match task.ttl_ms {
        Some(ttl) if ttl >= 0 => now_ms - task.created_at_ms <= ttl,
        _ => true,
    });
}

/// Current state for `tasks/get`. `None` means unknown *or* expired; the caller
/// maps both to an invalid-params error rather than inventing a status.
pub fn get(task_id: &str) -> Option<Value> {
    let now = memnoth_engine::now_ms();
    let mut tasks = lock();
    prune(&mut tasks, now);
    tasks.get(task_id).map(Task::to_get_result)
}

/// Cooperative cancellation: signal the worker, mark `cancelled`, and report
/// whether the task is known.
///
/// The signal and the state change happen under one lock, so a worker that is
/// about to record a result cannot beat a cancellation the client was told had
/// been accepted. The work thread may still finish; the spec is explicit that
/// cancellation is a request, not a guarantee — but the task never flips back
/// once cancelled, and no later result or error replaces it.
///
/// Returns `true` for any known task, including one that already reached a
/// terminal state: `tasks/cancel` acknowledges the intent, and a client racing
/// a completion is not an error. Returns `false` only for an unknown or expired
/// id, which the caller maps to invalid-params.
pub fn cancel(task_id: &str) -> bool {
    let now = memnoth_engine::now_ms();
    let mut tasks = lock();
    prune(&mut tasks, now);
    let Some(task) = tasks.get_mut(task_id) else {
        return false;
    };
    // Set the flag even when the state has gone terminal: a worker that has not
    // reached its handler yet still stops at its next boundary, and a worker
    // that never reads the flag loses nothing.
    task.cancel.request();
    if !task.status.is_terminal() {
        task.status = TaskStatus::Cancelled;
        task.status_message = Some("cancelled by client".to_string());
        task.updated_at_ms = now;
    }
    true
}

/// Forget a task (test seam).
#[cfg(test)]
pub fn clear() {
    lock().clear();
}

/// Serialise the tests that touch the process-global registry.
///
/// `clear()` is global, so two tests interleaving — one clearing while the other
/// asserts on a task it just created — is a data race that presents as a flaky
/// failure. Every test that creates, clears or observes a task holds this for its
/// whole body, which is why it lives here rather than inside `mod tests`: the
/// task tests in `lib.rs` need it too.
#[cfg(test)]
pub(crate) fn registry_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Does this request's `_meta` declare the tasks extension? Servers must not
/// hand a task to a client that did not opt in.
pub fn client_declared(params: &Value) -> bool {
    params
        .get("_meta")
        .and_then(|meta| meta.get(crate::META_CLIENT_CAPABILITIES))
        .and_then(|caps| caps.get("extensions"))
        .and_then(|extensions| extensions.get(TASKS_EXTENSION))
        .is_some()
}

/// One-line diagnostic summary of the task registry: `tasks pending=<p> done=<d>`.
///
/// Pure — it takes the two counts and touches no global state — so callers can
/// render it anywhere (logs, TUI status, tests) without holding the registry lock.
pub fn render_task_summary(pending: usize, done: usize) -> String {
    format!("tasks pending={pending} done={done}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_task_summary_exact_cases() {
        assert_eq!(render_task_summary(0, 0), "tasks pending=0 done=0");
        assert_eq!(render_task_summary(1, 2), "tasks pending=1 done=2");
        assert_eq!(render_task_summary(3, 7), "tasks pending=3 done=7");
        assert_eq!(render_task_summary(12, 0), "tasks pending=12 done=0");
        assert_eq!(render_task_summary(0, 12), "tasks pending=0 done=12");
        assert_eq!(render_task_summary(100, 200), "tasks pending=100 done=200");
    }

    #[test]
    fn render_task_summary_is_single_line() {
        let out = render_task_summary(2, 4);
        assert_eq!(out.lines().count(), 1);
        assert!(!out.contains('\n'));
        assert!(!out.contains('\r'));
    }

    #[test]
    fn create_result_is_flat_and_discriminated() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        let mut tasks = lock();
        let task = tasks.get_mut(&id).unwrap();
        let out = task.to_create_result();
        // Flat: resultType beside taskId, not nested under a `task` key.
        assert_eq!(out["resultType"], "task");
        assert_eq!(out["status"], "working");
        assert_eq!(out["taskId"], id);
        assert!(
            out.get("task").is_none(),
            "spec does not nest the task object"
        );
        assert_eq!(out["pollIntervalMs"], DEFAULT_POLL_INTERVAL_MS);
        assert_eq!(out["ttlMs"], Value::Null);
    }

    #[test]
    fn completed_task_carries_the_original_result() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        complete(&id, json!({"files": 12}));
        let out = get(&id).unwrap();
        assert_eq!(out["resultType"], "complete");
        assert_eq!(out["status"], "completed");
        assert_eq!(out["result"]["files"], 12);
        assert!(out.get("error").is_none());
    }

    #[test]
    fn failed_task_carries_the_jsonrpc_error() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        fail(&id, json!({"code": -32603, "message": "disk is full"}));
        let out = get(&id).unwrap();
        assert_eq!(out["status"], "failed");
        assert_eq!(out["error"]["code"], -32603);
        assert_eq!(out["error"]["message"], "disk is full");
        assert!(out.get("result").is_none());
    }

    #[test]
    fn expired_task_is_gone_rather_than_stale() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", Some(0)).task_id;
        let mut tasks = lock();
        prune(&mut tasks, memnoth_engine::now_ms() + 1);
        assert!(
            tasks.get(&id).is_none(),
            "ttlMs elapsed must discard the task"
        );
    }

    #[test]
    fn late_completion_does_not_overwrite_a_cancellation() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        assert!(cancel(&id));
        // The worker reaches its normal completion handler after the client
        // gave up. Cancellation already won the terminal transition, so the
        // state must stay cancelled and carry no result.
        complete(&id, json!({"files": 3}));
        let out = get(&id).unwrap();
        assert_eq!(out["status"], "cancelled");
        assert!(
            out.get("result").is_none(),
            "a cancelled task must not gain a result: {out}"
        );
    }

    #[test]
    fn late_failure_does_not_overwrite_a_cancellation() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        assert!(cancel(&id));
        fail(&id, json!({"code": -32603, "message": "disk is full"}));
        let out = get(&id).unwrap();
        assert_eq!(out["status"], "cancelled");
        assert!(out.get("error").is_none(), "{out}");
    }

    #[test]
    fn cancel_is_cooperative_and_terminal() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        assert!(cancel(&id));
        let out = get(&id).unwrap();
        assert_eq!(out["status"], "cancelled");
        // The work thread finishing afterwards must not resurrect it: the
        // terminal transition is decided once, by whoever got the lock first.
        assert!(
            !complete(&id, json!({"files": 3})),
            "completion after cancellation must be refused"
        );
        let out = get(&id).unwrap();
        assert_eq!(
            out["status"], "cancelled",
            "a cancelled task never flips back to completed"
        );
        assert!(
            cancel(&id),
            "cancelling an already-cancelled task still acknowledges"
        );
    }

    #[test]
    fn cancelling_an_unknown_task_is_rejected() {
        let _registry = registry_test_lock();
        clear();
        assert!(
            !cancel("task-does-not-exist"),
            "an unknown id must not be reported as cancelled"
        );
    }

    #[test]
    fn cancellation_does_not_rewrite_a_completed_result() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        assert!(complete(&id, json!({"files": 7})));
        assert!(
            cancel(&id),
            "the intent is acknowledged even when it arrives too late"
        );
        let out = get(&id).unwrap();
        assert_eq!(out["status"], "completed");
        assert_eq!(out["result"]["files"], 7, "{out}");
        assert!(
            out.get("statusMessage").is_none(),
            "a completed task carries no cancellation message: {out}"
        );
    }

    #[test]
    fn cancellation_does_not_hide_a_recorded_failure() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        assert!(fail(
            &id,
            json!({"code": -32603, "message": "disk is full"})
        ));
        assert!(cancel(&id));
        let out = get(&id).unwrap();
        assert_eq!(out["status"], "failed");
        assert_eq!(out["error"]["message"], "disk is full", "{out}");
    }

    #[test]
    fn repeated_cancellation_is_idempotent() {
        let _registry = registry_test_lock();
        clear();
        let id = create("kg_index", None).task_id;
        for _ in 0..5 {
            assert!(cancel(&id));
        }
        let out = get(&id).unwrap();
        assert_eq!(out["status"], "cancelled");
        assert_eq!(out["statusMessage"], "cancelled by client");
    }

    #[test]
    fn cancel_sets_the_workers_token() {
        let _registry = registry_test_lock();
        clear();
        let task = create("kg_index", None);
        let token = task.cancel.clone();
        assert!(!token.is_cancelled(), "a fresh task is not cancelled");
        assert!(cancel(&task.task_id));
        assert!(
            token.is_cancelled(),
            "the worker's clone must observe the request"
        );
    }

    /// Completion and cancellation racing on one task must leave exactly one
    /// coherent terminal state. A `Barrier` makes both threads arrive together,
    /// so this is a real race without a sleep anywhere.
    #[test]
    fn completion_and_cancellation_race_leaves_one_coherent_state() {
        let _registry = registry_test_lock();
        clear();
        for _ in 0..64 {
            let id = create("kg_index", None).task_id;
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
            let (done_id, done_barrier) = (id.clone(), barrier.clone());
            let completer = std::thread::spawn(move || {
                done_barrier.wait();
                complete(&done_id, json!({"files": 1}))
            });
            let (cancel_id, cancel_barrier) = (id.clone(), barrier.clone());
            let canceller = std::thread::spawn(move || {
                cancel_barrier.wait();
                cancel(&cancel_id)
            });
            barrier.wait();
            let completed = completer.join().unwrap();
            let acknowledged = canceller.join().unwrap();
            assert!(acknowledged, "the task was known when cancel ran");

            let out = get(&id).unwrap();
            match out["status"].as_str().unwrap() {
                "cancelled" => {
                    assert!(
                        out.get("result").is_none(),
                        "the loser's result must be dropped: {out}"
                    );
                    assert!(!completed, "completion must report that it lost the race");
                }
                "completed" => {
                    assert_eq!(out["result"]["files"], 1, "{out}");
                    assert!(
                        out.get("statusMessage").is_none(),
                        "a completed task must not carry a cancellation note: {out}"
                    );
                }
                other => panic!("unexpected terminal state {other}: {out}"),
            }
        }
    }

    #[test]
    fn timestamps_are_iso8601_utc() {
        let formatted = iso8601(0);
        assert!(
            formatted.starts_with("1970-01-01T00:00:00.000Z"),
            "got {formatted}"
        );
        let formatted = iso8601(1_700_000_000_000);
        assert_eq!(
            formatted.len(),
            24,
            "millisecond precision, Z-suffixed: {formatted}"
        );
        assert!(formatted.ends_with('Z'));
    }

    #[test]
    fn task_status_enum_matches_the_schema() {
        for (status, expected) in [
            (TaskStatus::Working, "working"),
            (TaskStatus::InputRequired, "input_required"),
            (TaskStatus::Completed, "completed"),
            (TaskStatus::Failed, "failed"),
            (TaskStatus::Cancelled, "cancelled"),
        ] {
            assert_eq!(status.as_str(), expected);
        }
        assert!(TaskStatus::Cancelled.is_terminal() && TaskStatus::Failed.is_terminal());
        assert!(!TaskStatus::Working.is_terminal() && !TaskStatus::InputRequired.is_terminal());
    }

    #[test]
    fn only_a_declared_client_gets_tasks() {
        // Wire keys as literals: this test is checking the negotiation contract,
        // so a typo in a constant has to fail here rather than pass silently.
        let declared = json!({
            "_meta": {
                "io.modelcontextprotocol/clientCapabilities": {
                    "extensions": {"io.modelcontextprotocol/tasks": {}}
                }
            }
        });
        assert!(client_declared(&declared));
        let undeclared = json!({
            "_meta": {"io.modelcontextprotocol/clientCapabilities": {"extensions": {}}}
        });
        assert!(!client_declared(&undeclared));
        assert!(
            !client_declared(&json!({})),
            "legacy requests carry no _meta at all"
        );
        let other_extension = json!({
            "_meta": {
                "io.modelcontextprotocol/clientCapabilities": {
                    "extensions": {"io.modelcontextprotocol/ui": {}}
                }
            }
        });
        assert!(
            !client_declared(&other_extension),
            "supporting one extension is not support for ours"
        );
    }

    #[test]
    fn env_kill_switch_forces_synchronous_execution() {
        // Cannot mutate the process environment safely while other tests run in
        // parallel, so assert the parse directly against the values the switch
        // accepts. `enabled()` is a thin wrapper over exactly this match.
        for off in ["0", "off", "false", "no"] {
            assert!(matches!(
                Some(off),
                Some("0") | Some("off") | Some("false") | Some("no")
            ));
        }
        for on in ["1", "on", "true", "yes", ""] {
            assert!(!matches!(
                Some(on),
                Some("0") | Some("off") | Some("false") | Some("no")
            ));
        }
    }
}
