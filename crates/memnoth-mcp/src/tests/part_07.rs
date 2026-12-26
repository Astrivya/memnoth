use super::*;

/// A test-only barrier that holds one request inside the dispatcher.
///
/// The properties this file has to prove — a cancellation is read *while* a
/// request runs, the reader still reads when the queue is full, a cancelled
/// request never answers — need a request that the test can hold open. A sleep
/// would make them flaky; this gate makes them deterministic. It is compiled out
/// of every non-test build, and the production dispatcher has no branch on it
/// beyond a `#[cfg(test)]` call.
pub(crate) mod gate {
    use serde_json::Value;
    use std::sync::{Arc, Condvar, Mutex, OnceLock};

    /// One named gate: "reached" and "released" are separate events so the
    /// test can act in between them.
    pub(crate) struct Gate {
        entered: Mutex<bool>,
        entered_cv: Condvar,
        released: Mutex<bool>,
        released_cv: Condvar,
    }

    impl Gate {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                entered: Mutex::new(false),
                entered_cv: Condvar::new(),
                released: Mutex::new(false),
                released_cv: Condvar::new(),
            })
        }

        fn arrive(&self) {
            *self.entered.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.entered_cv.notify_all();
        }

        /// Block until the dispatcher is inside this gate. Called from a
        /// blocking thread, never from an async task.
        pub(crate) fn wait_entered(&self) {
            let mut slot = self.entered.lock().unwrap_or_else(|p| p.into_inner());
            while !*slot {
                slot = self
                    .entered_cv
                    .wait(slot)
                    .unwrap_or_else(|p| p.into_inner());
            }
        }

        /// Let the held request continue.
        pub(crate) fn release(&self) {
            *self.released.lock().unwrap_or_else(|p| p.into_inner()) = true;
            self.released_cv.notify_all();
        }

        fn wait_release(&self) {
            let mut slot = self.released.lock().unwrap_or_else(|p| p.into_inner());
            while !*slot {
                slot = self
                    .released_cv
                    .wait(slot)
                    .unwrap_or_else(|p| p.into_inner());
            }
        }
    }

    fn gates() -> &'static Mutex<std::collections::HashMap<String, Arc<Gate>>> {
        static GATES: OnceLock<Mutex<std::collections::HashMap<String, Arc<Gate>>>> =
            OnceLock::new();
        GATES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
    }

    /// Create a gate and return the handle the test releases and waits on.
    pub(crate) fn arm(name: &str) -> Arc<Gate> {
        let gate = Gate::new();
        gates()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(name.to_string(), Arc::clone(&gate));
        gate
    }

    pub(crate) fn disarm(name: &str) {
        gates()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(name);
    }

    /// Called on the dispatcher thread before a request's work starts.
    ///
    /// The name comes from the test-only `params._meta.testGate` field, which no
    /// product code reads and no schema advertises. `"panic"` raises inside the
    /// dispatcher on purpose, to prove a panicking tool still cleans up.
    pub(crate) fn maybe_block(msg: &Value) {
        let Some(name) = msg
            .pointer("/params/_meta/testGate")
            .and_then(Value::as_str)
        else {
            return;
        };
        if name == "panic" {
            panic!("test gate: deliberate panic inside the dispatcher");
        }
        let gate = gates()
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(name)
            .cloned();
        if let Some(gate) = gate {
            gate.arrive();
            gate.wait_release();
        }
    }
}

/// One `serve` loop over in-memory pipes, plus the helpers a test needs to talk
/// to it.
///
/// Ordering, not timing: a `notifications/cancelled` line produces no answer, so
/// a test cannot wait for it directly. Every test here waits on something the
/// server *does* emit, and the reader's own answers are the markers:
///
/// * `reader_caught_up` sends a duplicate of an in-flight id, which the reader
///   refuses itself. That line can only be written after every earlier line —
///   including the cancellation — has been read.
/// * `dispatcher_finished` sends a `ping` and waits for its answer. Requests run
///   one at a time in queue order, so that answer means every earlier job has
///   left the dispatcher and released its id.
///
/// No sleeps and no arbitrary timeouts: a test that hangs is a real bug, not a
/// slow machine.
struct Server {
    to_server: tokio::io::DuplexStream,
    responses: tokio::io::BufReader<tokio::io::DuplexStream>,
    task: tokio::task::JoinHandle<Result<()>>,
}

impl Server {
    fn start() -> Self {
        let (engine, coord) = setup();
        let (to_server, from_client) = tokio::io::duplex(16_384);
        let (to_client, from_server) = tokio::io::duplex(1 << 20);
        let task = tokio::spawn(serve(
            engine,
            coord,
            Profile::Full,
            None,
            from_client,
            from_server,
            None,
        ));
        Self {
            to_server,
            responses: tokio::io::BufReader::new(to_client),
            task,
        }
    }

    async fn send(&mut self, value: Value) {
        use tokio::io::AsyncWriteExt;
        let line = format!("{value}\n");
        self.to_server.write_all(line.as_bytes()).await.unwrap();
        self.to_server.flush().await.unwrap();
    }

    async fn request(&mut self, id: Value, method: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {}}))
            .await;
    }

    /// A request that the gate named `gate` holds inside the dispatcher.
    async fn gated(&mut self, id: Value, gate: &str) {
        self.send(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "ping",
            "params": {"_meta": {"testGate": gate}},
        }))
        .await;
    }

    async fn cancel(&mut self, id: Value, reason: Option<&str>) {
        let mut params = json!({"requestId": id});
        if let Some(reason) = reason {
            params["reason"] = json!(reason);
        }
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": params}))
            .await;
    }

    /// Wait for the next *answer*: a line with an id, not a notification.
    async fn next_answer(&mut self) -> Value {
        use tokio::io::AsyncBufReadExt;
        loop {
            let mut line = String::new();
            if self.responses.read_line(&mut line).await.unwrap() == 0 {
                panic!("the server closed the pipe before answering");
            }
            if line.trim().is_empty() {
                continue;
            }
            let value: Value = serde_json::from_str(&line).unwrap();
            if value.get("id").is_some() && value.get("method").is_none() {
                return value;
            }
        }
    }

    /// Prove the reader has read every line sent so far, by sending a duplicate
    /// of an id that is still in flight. The reader refuses that itself, without
    /// the dispatcher, so its refusal is the marker.
    async fn reader_caught_up(&mut self, in_flight: Value) {
        self.request(in_flight.clone(), "ping").await;
        let refused = self.next_answer().await;
        assert_eq!(
            refused["error"]["code"],
            json!(-32600),
            "expected the duplicate refusal for {in_flight}, got: {refused}"
        );
    }

    /// Prove the dispatcher has finished every job queued before this call.
    async fn dispatcher_finished(&mut self, marker: Value) {
        self.request(marker.clone(), "ping").await;
        let answer = self.next_answer().await;
        assert_eq!(answer["id"], marker, "{answer}");
        assert_eq!(
            answer["result"]["resultType"],
            json!("complete"),
            "{answer}"
        );
    }

    /// Close the input, read every line the server wrote, and assert the loop
    /// ended without an error.
    async fn finish(mut self) -> Vec<Value> {
        use tokio::io::AsyncBufReadExt;
        drop(self.to_server);
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if self.responses.read_line(&mut line).await.unwrap() == 0 {
                break;
            }
            if line.trim().is_empty() {
                continue;
            }
            lines.push(
                serde_json::from_str(&line)
                    .unwrap_or_else(|e| panic!("a line was not JSON: {line:?} ({e})")),
            );
        }
        self.task.await.unwrap().unwrap();
        lines
    }
}

/// Wait until the dispatcher is inside `gate`, without sleeping.
async fn entered(gate: std::sync::Arc<gate::Gate>) {
    tokio::task::spawn_blocking(move || gate.wait_entered())
        .await
        .unwrap();
}

/// The ids of the responses in `lines`, i.e. every line that is not a
/// notification.
fn answered(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line.get("id").is_some() && line.get("method").is_none())
        .map(|line| line["id"].clone())
        .collect()
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_normal_in_flight_request_answers_exactly_once() {
    let _queue = hold_notification_queue();
    let mut server = Server::start();
    server.request(json!(1), "ping").await;
    let lines = server.finish().await;
    assert_eq!(answered(&lines), vec![json!(1)], "lines: {lines:?}");
    assert_eq!(lines.len(), 1, "one request, one line: {lines:?}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn the_reader_takes_a_cancellation_while_a_request_runs() {
    let _queue = hold_notification_queue();
    let g = gate::arm("p7_reader_live");
    let mut server = Server::start();
    server.gated(json!(1), "p7_reader_live").await;
    entered(std::sync::Arc::clone(&g)).await;
    // The dispatcher is inside request 1 and cannot read anything. Both lines
    // below can only be handled by the reader.
    server.cancel(json!(1), None).await;
    server.reader_caught_up(json!(1)).await;
    g.release();
    server.request(json!(2), "ping").await;
    let lines = server.finish().await;
    gate::disarm("p7_reader_live");
    assert_eq!(
        answered(&lines),
        vec![json!(2)],
        "the cancelled request must send nothing; lines: {lines:?}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn no_response_follows_a_cancellation_that_won() {
    let _queue = hold_notification_queue();
    let g = gate::arm("p7_no_late_answer");
    let mut server = Server::start();
    server.gated(json!(41), "p7_no_late_answer").await;
    entered(std::sync::Arc::clone(&g)).await;
    server
        .cancel(json!(41), Some("user cancelled the search"))
        .await;
    server.reader_caught_up(json!(41)).await;
    g.release();
    let lines = server.finish().await;
    gate::disarm("p7_no_late_answer");
    assert_eq!(
        answered(&lines),
        Vec::<Value>::new(),
        "a cancelled request must be silent: {lines:?}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_cancellation_that_arrives_before_the_worker_starts_is_honoured() {
    let _queue = hold_notification_queue();
    let g = gate::arm("p7_queued_cancel");
    let mut server = Server::start();
    // Request 1 holds the dispatcher, so request 2 is still in the queue: it has
    // a registry entry but no running worker.
    server.gated(json!(1), "p7_queued_cancel").await;
    entered(std::sync::Arc::clone(&g)).await;
    server.request(json!(2), "ping").await;
    server.cancel(json!(2), None).await;
    server.reader_caught_up(json!(2)).await;
    g.release();
    let lines = server.finish().await;
    gate::disarm("p7_queued_cancel");
    assert_eq!(answered(&lines), vec![json!(1)], "lines: {lines:?}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn an_unknown_or_finished_request_id_is_ignored() {
    let _queue = hold_notification_queue();
    let mut server = Server::start();
    server.request(json!(1), "ping").await;
    let first = server.next_answer().await;
    assert_eq!(first["id"], json!(1));
    // 1 has answered, so its cancellation is late; 999 never existed.
    server.cancel(json!(1), None).await;
    server.cancel(json!(999), None).await;
    server.request(json!(2), "ping").await;
    let lines = server.finish().await;
    assert_eq!(answered(&lines), vec![json!(2)], "lines: {lines:?}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_string_id_is_not_the_same_request_as_a_numeric_id() {
    let _queue = hold_notification_queue();
    let g = gate::arm("p7_id_types");
    let mut server = Server::start();
    // The request id is the *string* "7"; the cancellation names the *number* 7.
    server.gated(json!("7"), "p7_id_types").await;
    entered(std::sync::Arc::clone(&g)).await;
    server.cancel(json!(7), None).await;
    server.reader_caught_up(json!("7")).await;
    g.release();
    let lines = server.finish().await;
    gate::disarm("p7_id_types");
    assert_eq!(
        answered(&lines),
        vec![json!("7")],
        "the string request must survive a numeric cancellation: {lines:?}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn two_requests_are_answered_and_only_the_cancelled_one_is_dropped() {
    let _queue = hold_notification_queue();
    let g = gate::arm("p7_two_ids");
    let mut server = Server::start();
    server.gated(json!(1), "p7_two_ids").await;
    entered(std::sync::Arc::clone(&g)).await;
    // 2 is queued behind 1, so both are in flight from the registry's point of
    // view.
    server.gated(json!("b"), "p7_two_ids").await;
    server.cancel(json!(1), None).await;
    server.reader_caught_up(json!(1)).await;
    g.release();
    let lines = server.finish().await;
    gate::disarm("p7_two_ids");
    assert_eq!(
        answered(&lines),
        vec![json!("b")],
        "cancelling one request must not touch the other: {lines:?}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_malformed_cancellation_is_ignored() {
    let _queue = hold_notification_queue();
    let mut server = Server::start();
    for broken in [
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled"}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {}}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": null}}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": true}}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": [1]}}),
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": ["not an object"]}),
    ] {
        server.send(broken).await;
    }
    server.request(json!(1), "ping").await;
    let lines = server.finish().await;
    assert_eq!(answered(&lines), vec![json!(1)], "lines: {lines:?}");
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_full_registry_answers_the_excess_and_still_takes_cancellations() {
    let _queue = hold_notification_queue();
    let g = gate::arm("p7_full");
    let mut server = Server::start();
    // Every slot, held by request 1. 2..=8 wait in the queue.
    for id in 1..=8 {
        server.gated(json!(id), "p7_full").await;
    }
    entered(std::sync::Arc::clone(&g)).await;
    // The ninth cannot be admitted. It is answered at once, which shows the
    // reader was not blocked waiting for room.
    server.request(json!(9), "ping").await;
    let busy = server.next_answer().await;
    assert_eq!(busy["id"], json!(9), "{busy}");
    assert_eq!(busy["error"]["code"], json!(-32000), "{busy}");
    // A cancellation is still processed while the registry is full: the
    // duplicate refusal for 5 is the proof that the reader read it.
    server.cancel(json!(5), None).await;
    server.reader_caught_up(json!(5)).await;
    g.release();
    let lines = server.finish().await;
    gate::disarm("p7_full");
    let mut ids = answered(&lines);
    ids.sort_by_key(|id| id.to_string());
    assert_eq!(
        ids,
        vec![
            json!(1),
            json!(2),
            json!(3),
            json!(4),
            json!(6),
            json!(7),
            json!(8)
        ],
        "5 was cancelled and 9 was already answered as busy: {lines:?}"
    );
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_panicking_request_answers_with_an_error_and_frees_its_id() {
    let _queue = hold_notification_queue();
    let mut server = Server::start();
    server
        .send(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "ping",
            "params": {"_meta": {"testGate": "panic"}},
        }))
        .await;
    let panicked = server.next_answer().await;
    assert_eq!(panicked["error"]["code"], json!(-32603), "{panicked}");
    // A later job proves the panicking one has left the dispatcher and released
    // its id; without the release, the reuse below would be a duplicate refusal.
    server.dispatcher_finished(json!(100)).await;
    server.request(json!(1), "ping").await;
    let again = server.next_answer().await;
    assert_eq!(again["result"]["resultType"], json!("complete"), "{again}");
    assert!(server.finish().await.is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_request_id_is_reusable_after_a_successful_request() {
    let _queue = hold_notification_queue();
    let mut server = Server::start();
    server.request(json!(1), "ping").await;
    let first = server.next_answer().await;
    assert_eq!(first["result"]["resultType"], json!("complete"), "{first}");
    server.dispatcher_finished(json!(100)).await;
    server.request(json!(1), "ping").await;
    let second = server.next_answer().await;
    assert_eq!(
        second["result"]["resultType"],
        json!("complete"),
        "{second}"
    );
    assert!(server.finish().await.is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_request_id_is_reusable_after_a_failed_request() {
    let _queue = hold_notification_queue();
    let mut server = Server::start();
    server.request(json!(1), "no/such/method").await;
    let failed = server.next_answer().await;
    assert_eq!(failed["error"]["code"], json!(-32601), "{failed}");
    server.dispatcher_finished(json!(100)).await;
    server.request(json!(1), "ping").await;
    let again = server.next_answer().await;
    assert_eq!(again["result"]["resultType"], json!("complete"), "{again}");
    assert!(server.finish().await.is_empty());
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_request_id_is_reusable_after_a_cancellation() {
    let _queue = hold_notification_queue();
    let g = gate::arm("p7_reuse");
    let mut server = Server::start();
    server.gated(json!(1), "p7_reuse").await;
    entered(std::sync::Arc::clone(&g)).await;
    server.cancel(json!(1), None).await;
    server.reader_caught_up(json!(1)).await;
    g.release();
    // The marker proves the cancelled job has left the dispatcher and released
    // id 1.
    server.dispatcher_finished(json!(100)).await;
    server.request(json!(1), "ping").await;
    let again = server.next_answer().await;
    gate::disarm("p7_reuse");
    assert_eq!(again["result"]["resultType"], json!("complete"), "{again}");
    assert!(server.finish().await.is_empty());
}

#[test]
fn completion_and_cancellation_have_exactly_one_winner() {
    use std::sync::{Arc, Barrier};

    for _ in 0..64 {
        let registry = RequestRegistry::new();
        let Registered::Entry(entry) = registry.register(RequestId::Number("1".to_string())) else {
            panic!("a fresh registry must accept the first id");
        };
        let barrier = Arc::new(Barrier::new(2));

        let canceller = {
            let entry = Arc::clone(&entry);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                entry.cancel(None)
            })
        };
        let completer = {
            let entry = Arc::clone(&entry);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                entry.commit() == Commit::Write
            })
        };

        let cancelled = canceller.join().unwrap();
        let committed = completer.join().unwrap();
        assert_ne!(
            cancelled, committed,
            "exactly one of cancellation and completion may win"
        );
        // The loser cannot flip the state afterwards either.
        assert!(!entry.cancel(None) || cancelled);
        assert_eq!(entry.commit(), Commit::Suppress);
    }
}

#[test]
fn a_committed_response_cannot_be_cancelled_afterwards() {
    let registry = RequestRegistry::new();
    let Registered::Entry(entry) = registry.register(RequestId::String("done".to_string())) else {
        panic!("fresh registry accepts the first id");
    };
    assert_eq!(entry.commit(), Commit::Write);
    assert!(!entry.cancel(Some("too late".to_string())));
    assert!(!entry.is_cancelled());
    assert_eq!(entry.commit(), Commit::Suppress, "one commitment only");
}

#[test]
fn a_cancellation_reason_is_kept_short() {
    let registry = RequestRegistry::new();
    let Registered::Entry(entry) = registry.register(RequestId::Number("2".to_string())) else {
        panic!("fresh registry accepts the first id");
    };
    assert!(entry.cancel(Some("x".repeat(500))));
    let reason = entry.reason().expect("the reason is kept for the log");
    assert_eq!(reason.chars().count(), 201, "200 kept plus the ellipsis");
    assert!(reason.ends_with('…'));

    let quiet = RequestRegistry::new();
    let Registered::Entry(quiet_entry) = quiet.register(RequestId::Number("3".to_string())) else {
        panic!("fresh registry accepts the first id");
    };
    assert!(quiet_entry.cancel(None));
    assert_eq!(quiet_entry.reason(), None);
}

#[test]
fn the_registry_drops_an_entry_when_its_guard_drops() {
    let registry = std::sync::Arc::new(RequestRegistry::new());
    let id = RequestId::Number("9".to_string());
    {
        let Registered::Entry(_entry) = registry.register(id.clone()) else {
            panic!("fresh registry accepts the first id");
        };
        let _guard = EntryGuard::new(std::sync::Arc::clone(&registry), id.clone());
        assert_eq!(registry.len(), 1);
    }
    assert_eq!(registry.len(), 0, "the guard is the only cleanup path");
}

#[test]
fn a_duplicate_in_flight_id_is_refused_and_the_registry_is_bounded() {
    let registry = RequestRegistry::new();
    let id = RequestId::Number("1".to_string());
    assert!(matches!(
        registry.register(id.clone()),
        Registered::Entry(_)
    ));
    assert!(
        matches!(registry.register(id.clone()), Registered::Duplicate),
        "the same id while in flight must not share one entry"
    );

    for n in 2..=(MAX_IN_FLIGHT_REQUESTS as u64) {
        assert!(
            matches!(
                registry.register(RequestId::Number(n.to_string())),
                Registered::Entry(_)
            ),
            "slot {n} is within the bound"
        );
    }
    assert!(matches!(
        registry.register(RequestId::Number("overflow".to_string())),
        Registered::Full
    ));
    assert_eq!(registry.len(), MAX_IN_FLIGHT_REQUESTS);
}

#[test]
fn a_cancellation_notification_never_reaches_the_task_registry() {
    let task = crate::tasks::create("mem_ingest", None);
    let registry = RequestRegistry::new();
    // The notification names the task id, but request ids are a separate space:
    // nothing here may touch the task.
    assert!(
        registry
            .cancel_request(&json!({"requestId": task.task_id}))
            .is_none()
    );
    assert_eq!(
        crate::tasks::get(&task.task_id).unwrap()["status"],
        json!("working"),
        "request cancellation must not cancel a task"
    );

    // And the G2 task path still works on its own.
    assert!(crate::tasks::cancel(&task.task_id));
    assert_eq!(
        crate::tasks::get(&task.task_id).unwrap()["status"],
        json!("cancelled")
    );
}
