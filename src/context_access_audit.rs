//! Wave-6 F130 — context access audit: who read which context, and whether it was allowed.
//!
//! A session can read a context without leaving any record of the decision.
//! This module keeps that decision as a receipt: one row per access, with the
//! actor, the context, a timestamp and the allow/deny outcome.
//!
//! # The audit reads itself
//!
//! Reading the ledger is an access to the ledger, so it must leave a row too.
//! [`audit_reads`] takes an immutable slice, so it cannot append to the caller's
//! vector; instead the self-record is part of the value it returns, as both a
//! top-level field and the last row of the `records` array. An audit whose own
//! reads were invisible would be a hole in the trail.

use serde_json::{Value, json};

/// The schema name written into every audit view.
pub const SCHEMA: &str = "mn-context-access-audit/1";

/// Actor recorded when the audit is read.
pub const AUDIT_ACTOR: &str = "audit";

/// Context id recorded when the audit reads its own ledger.
pub const AUDIT_CONTEXT_ID: &str = "context-access-ledger";

/// One recorded context access decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessRecord {
    /// Who performed the access.
    pub actor: String,
    /// Which context was accessed.
    pub context_id: String,
    /// When the decision was made: decimal epoch milliseconds.
    pub at: String,
    /// Whether the access was allowed.
    pub decision: bool,
}

impl AccessRecord {
    /// The machine-readable shape of one receipt.
    pub fn as_value(&self) -> Value {
        json!({
            "actor": self.actor,
            "context_id": self.context_id,
            "at": self.at,
            "decision": self.decision,
        })
    }
}

/// Current time as decimal epoch milliseconds.
///
/// A clock set before the epoch is not a reason to refuse a receipt: the row
/// still needs a value, and `0` is an honest, queryable sentinel for it.
fn now_ms() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
        .to_string()
}

/// Append one access decision to the ledger.
pub fn record(records: &mut Vec<AccessRecord>, actor: &str, context_id: &str, allowed: bool) {
    records.push(AccessRecord {
        actor: actor.to_string(),
        context_id: context_id.to_string(),
        at: now_ms(),
        decision: allowed,
    });
}

/// Query the ledger and return an audit view that records the query itself.
///
/// `total`, `allowed` and `denied` describe the caller's rows; `audit_total`
/// counts them plus the self-record. The self-record is the last row of
/// `records`, so every consumer of the view can see that the audit was read.
pub fn audit_reads(records: &[AccessRecord]) -> Value {
    let total = records.len();
    let allowed = records.iter().filter(|row| row.decision).count();
    let denied = total - allowed;

    let mut rows: Vec<Value> = records.iter().map(AccessRecord::as_value).collect();
    let self_record = AccessRecord {
        actor: AUDIT_ACTOR.to_string(),
        context_id: AUDIT_CONTEXT_ID.to_string(),
        at: now_ms(),
        decision: true,
    }
    .as_value();
    rows.push(self_record.clone());

    json!({
        "schema": SCHEMA,
        "total": total,
        "allowed": allowed,
        "denied": denied,
        "audit_total": rows.len(),
        "self_record": self_record,
        "records": rows,
    })
}
