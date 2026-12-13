//! F130 receipts: an access is recorded, reading the audit records itself, and
//! the returned JSON is the query surface for both.

use memnoth::context_access_audit::{self, AUDIT_ACTOR, AUDIT_CONTEXT_ID, AccessRecord, SCHEMA};
use serde_json::{Value, json};

/// Read a field by name, failing with the row when a receipt is missing one.
fn field<'a>(row: &'a Value, key: &str) -> &'a Value {
    row.get(key)
        .unwrap_or_else(|| panic!("receipt has no {key} field: {row}"))
}

#[test]
fn access_is_recorded_as_a_receipt() {
    let mut records = Vec::new();
    context_access_audit::record(&mut records, "agent-1", "ctx-42", true);
    context_access_audit::record(&mut records, "agent-2", "ctx-42", false);

    assert_eq!(records.len(), 2, "both decisions are kept");
    let first: &AccessRecord = &records[0];
    assert_eq!(first.actor, "agent-1");
    assert_eq!(first.context_id, "ctx-42");
    assert!(first.decision);
    assert!(!first.at.is_empty(), "a receipt carries a timestamp");
    assert!(
        first.at.parse::<u128>().is_ok(),
        "the timestamp is decimal epoch milliseconds: {}",
        first.at
    );
    assert!(
        !records[1].decision,
        "a denial is recorded as a decision, not dropped"
    );
    assert_ne!(records[0].actor, records[1].actor);
}

#[test]
fn an_audit_read_is_itself_recorded() {
    let mut records = Vec::new();
    context_access_audit::record(&mut records, "agent-1", "ctx-42", true);
    let view = context_access_audit::audit_reads(&records);

    assert_eq!(field(&view, "schema"), &json!(SCHEMA));
    let self_record = field(&view, "self_record");
    assert_eq!(field(self_record, "actor"), &json!(AUDIT_ACTOR));
    assert_eq!(field(self_record, "context_id"), &json!(AUDIT_CONTEXT_ID));
    assert_eq!(field(self_record, "decision"), &json!(true));
    assert!(
        !field(self_record, "at")
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "the audit read carries its own timestamp"
    );

    // The self-record is the last row of the returned ledger, so a consumer
    // reading the trail cannot miss the fact that it was read.
    let rows = field(&view, "records")
        .as_array()
        .expect("records is an array");
    assert_eq!(field(&view, "audit_total"), &json!(rows.len()));
    assert_eq!(field(&view, "total"), &json!(records.len()));
    assert_eq!(rows.last(), Some(self_record));
}

#[test]
fn the_ledger_is_queryable_from_the_returned_value() {
    let mut records = Vec::new();
    context_access_audit::record(&mut records, "alice", "ctx-a", true);
    context_access_audit::record(&mut records, "bob", "ctx-a", false);
    context_access_audit::record(&mut records, "alice", "ctx-b", true);
    let view = context_access_audit::audit_reads(&records);

    assert_eq!(field(&view, "total"), &json!(3));
    assert_eq!(field(&view, "allowed"), &json!(2));
    assert_eq!(field(&view, "denied"), &json!(1));
    assert_eq!(field(&view, "audit_total"), &json!(4));

    let rows = field(&view, "records")
        .as_array()
        .expect("records is an array");
    let alice: Vec<&Value> = rows
        .iter()
        .filter(|row| field(row, "actor") == &json!("alice"))
        .collect();
    assert_eq!(alice.len(), 2);
    assert!(
        alice
            .iter()
            .all(|row| field(row, "decision") == &json!(true)),
        "every recorded alice access was allowed"
    );

    let denials: Vec<&Value> = rows
        .iter()
        .filter(|row| field(row, "decision") == &json!(false))
        .collect();
    assert_eq!(denials.len(), 1);
    assert_eq!(field(denials[0], "actor"), &json!("bob"));
    assert_eq!(field(denials[0], "context_id"), &json!("ctx-a"));

    let audit_reads: Vec<&Value> = rows
        .iter()
        .filter(|row| field(row, "actor") == &json!(AUDIT_ACTOR))
        .collect();
    assert_eq!(
        audit_reads.len(),
        1,
        "the audit read appears exactly once in the ledger"
    );
}
