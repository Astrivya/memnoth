//! Legacy 2025-11-25 server-initiated elicitation for confirmed writes.
//!
//! MCP 2026-07-28 moved confirmation to multi-round-trip `input_required`
//! results (see `mrtr`), but older stdio hosts still speak the lifecycle
//! handshake and expect the server to open a request on the stream:
//!
//! ```text
//! server -> client  {"method":"elicitation/create","id":...,
//!                    "params":{"mode":"form","message":...,"requestedSchema":...}}
//! client -> server  {"id":...,"result":{"action":"accept",
//!                                       "content":{"confirm":true}}}
//! ```
//!
//! The bridge is created by the stdio `serve` loop. The reader remembers
//! whether the client declared `capabilities.elicitation` during `initialize`,
//! delivers responses addressed to our pending request ids, and exposes a
//! blocking `elicit` call to the dispatcher thread that owns the vault. The
//! dispatcher already runs on its own thread, so it can wait for the user
//! while the reader keeps the connection alive.
//!
//! Nothing is written unless the answer is `action: "accept"` with
//! `content.confirm == true`. Decline, cancel, an error response, EOF and
//! timeout all answer `false`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedSender;

/// How long a legacy host gets to answer an elicitation request.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(300);
/// Test and operator override for the legacy elicitation timeout, in
/// milliseconds. Values that are absent, zero or unparsable keep the default.
pub(crate) const TIMEOUT_ENV: &str = "MEMNOTH_MCP_ELICITATION_TIMEOUT_MS";

/// Pending server-initiated requests plus the closed flag.
///
/// The closed flag is checked under the same lock as the insert so a late
/// request cannot race past `close` and leave a dispatcher waiting after the
/// client has gone.
struct Pending {
    closed: bool,
    waiters: HashMap<String, SyncSender<Value>>,
}

/// Per-connection bridge between the stdio reader and the dispatcher thread.
pub(crate) struct LegacyElicitationBridge {
    out: UnboundedSender<Value>,
    pending: Mutex<Pending>,
    declared: AtomicBool,
    next_id: AtomicU64,
    timeout: Duration,
}

impl LegacyElicitationBridge {
    /// Build a bridge that writes server-initiated requests to `out`.
    pub(crate) fn new(out: UnboundedSender<Value>) -> Self {
        Self::with_timeout(out, timeout_from_env())
    }

    fn with_timeout(out: UnboundedSender<Value>, timeout: Duration) -> Self {
        Self {
            out,
            pending: Mutex::new(Pending {
                closed: false,
                waiters: HashMap::new(),
            }),
            declared: AtomicBool::new(false),
            next_id: AtomicU64::new(1),
            timeout,
        }
    }

    /// Record whether the lifecycle client declared elicitation support.
    pub(crate) fn set_declared(&self, declared: bool) {
        self.declared.store(declared, Ordering::SeqCst);
    }

    /// Whether the lifecycle client declared elicitation support.
    pub(crate) fn declared(&self) -> bool {
        self.declared.load(Ordering::SeqCst)
    }

    /// Deliver a JSON-RPC response addressed to a pending server request.
    ///
    /// Returns `true` when the message was consumed; anything else (a request,
    /// a notification, a response to an unknown id) belongs to the normal
    /// dispatcher path.
    pub(crate) fn route_response(&self, msg: &Value) -> bool {
        if msg.get("method").is_some() {
            return false;
        }
        let Some(id) = msg.get("id").and_then(Value::as_str) else {
            return false;
        };
        let waiter = {
            let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            pending.waiters.remove(id)
        };
        match waiter {
            Some(waiter) => {
                let _ = waiter.send(msg.clone());
                true
            }
            None => false,
        }
    }

    /// Treat `notifications/cancelled` for a pending server request as a
    /// decline by dropping its waiter.
    pub(crate) fn cancel(&self, id: &Value) {
        let Some(id) = id.as_str() else {
            return;
        };
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending.waiters.remove(id);
    }

    /// Fail every pending request, and refuse any later one. Called when the
    /// input stream ends so the dispatcher cannot block until the timeout.
    pub(crate) fn close(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        pending.closed = true;
        pending.waiters.clear();
    }
}

impl crate::mrtr::LegacyElicit for LegacyElicitationBridge {
    fn elicit(&self, params: &Value) -> bool {
        let id = format!(
            "memnoth-elicit-{}",
            self.next_id.fetch_add(1, Ordering::Relaxed)
        );
        let (waiter, answer) = mpsc::sync_channel(1);
        {
            let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
            if pending.closed {
                return false;
            }
            pending.waiters.insert(id.clone(), waiter);
        }
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": crate::mrtr::ELICIT_METHOD,
            "params": params,
        });
        if self.out.send(request).is_err() {
            self.cancel(&json!(id));
            return false;
        }
        let response = match answer.recv_timeout(self.timeout) {
            Ok(response) => response,
            Err(_) => {
                self.cancel(&json!(id));
                return false;
            }
        };
        legacy_accepts(&response)
    }
}

/// The legacy elicitation result is an approval only when the form was
/// accepted *and* the confirmation box was ticked.
pub(crate) fn legacy_accepts(response: &Value) -> bool {
    let Some(result) = response.get("result") else {
        return false;
    };
    result.get("action").and_then(Value::as_str) == Some("accept")
        && result
            .get("content")
            .and_then(|content| content.get("confirm"))
            == Some(&json!(true))
}

fn timeout_from_env() -> Duration {
    std::env::var(TIMEOUT_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mrtr::LegacyElicit;

    #[test]
    fn only_an_accepted_ticked_form_is_approved() {
        assert!(legacy_accepts(&json!({
            "result": {"action": "accept", "content": {"confirm": true}}
        })));
        for response in [
            json!({"result": {"action": "accept", "content": {}}}),
            json!({"result": {"action": "accept", "content": {"confirm": false}}}),
            json!({"result": {"action": "decline"}}),
            json!({"result": {"action": "cancel"}}),
            json!({"error": {"code": -32000, "message": "no"}}),
            json!({}),
        ] {
            assert!(!legacy_accepts(&response), "must not approve on {response}");
        }
    }

    #[test]
    fn timeout_declines_without_a_response() {
        let (out, _rx) = tokio::sync::mpsc::unbounded_channel();
        let bridge = LegacyElicitationBridge::with_timeout(out, Duration::from_millis(20));
        assert!(!bridge.elicit(&json!({"mode": "form", "message": "ok?"})));
    }

    #[test]
    fn a_response_with_the_matching_id_is_routed_to_the_waiter() {
        let (out, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let bridge = std::sync::Arc::new(LegacyElicitationBridge::with_timeout(
            out,
            Duration::from_secs(5),
        ));
        let ask = std::thread::spawn({
            let bridge = std::sync::Arc::clone(&bridge);
            move || bridge.elicit(&json!({"mode": "form", "message": "ok?"}))
        });
        let request = rx
            .blocking_recv()
            .expect("server sent an elicitation request");
        assert_eq!(request["method"], "elicitation/create");
        let id = request["id"].clone();
        let answer = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {"action": "accept", "content": {"confirm": true}}
        });
        assert!(bridge.route_response(&answer));
        assert!(ask.join().expect("elicitation thread"));
    }

    #[test]
    fn closing_fails_waiters_promptly() {
        let (out, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let bridge = std::sync::Arc::new(LegacyElicitationBridge::with_timeout(
            out,
            Duration::from_secs(30),
        ));
        let ask = std::thread::spawn({
            let bridge = std::sync::Arc::clone(&bridge);
            move || bridge.elicit(&json!({"mode": "form", "message": "ok?"}))
        });
        let _request = rx
            .blocking_recv()
            .expect("server sent an elicitation request");
        bridge.close();
        assert!(!ask.join().expect("elicitation thread"));
        assert!(!bridge.elicit(&json!({"mode": "form", "message": "again?"})));
    }
}
