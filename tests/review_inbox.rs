//! F102 receipts: approve applies a claimed inference, decline rejects it,
//! and undo restores the prior belief.
//!
//! Each test checks both halves of a decision: the receipt says what happened
//! and the inbox reflects the same state. A receipt that disagrees with the
//! queue it describes would be a guess, not an audit record.

use memnoth::review_inbox::{self, Disposition, SCHEMA};
use serde_json::{Value, json};

fn seeded() -> Vec<(String, Disposition)> {
    vec![
        ("inferred/stack".to_string(), Disposition::Pending),
        ("inferred/preference".to_string(), Disposition::Pending),
    ]
}

fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt has no '{key}': {receipt}"))
}

#[test]
fn approve_applies_the_inferred_memory() {
    let mut inbox = seeded();
    let receipt = review_inbox::decide(&mut inbox, "inferred/stack", true);

    assert_eq!(field(&receipt, "schema"), SCHEMA);
    assert_eq!(field(&receipt, "action"), "approve");
    assert_eq!(field(&receipt, "status"), "decided");
    assert_eq!(field(&receipt, "found"), true);
    assert_eq!(field(&receipt, "from"), "pending");
    assert_eq!(field(&receipt, "to"), "approved");
    assert_eq!(field(&receipt, "applied"), true);
    assert_eq!(field(&receipt, "rejected"), false);
    assert_eq!(
        inbox[0],
        ("inferred/stack".to_string(), Disposition::Approved)
    );
    assert_eq!(inbox[1].1, Disposition::Pending, "other cards untouched");

    // The receipt carries the resulting inbox, not a guessed summary.
    assert_eq!(
        field(&receipt, "inbox"),
        &json!([
            {"id": "inferred/stack", "disposition": "approved"},
            {"id": "inferred/preference", "disposition": "pending"},
        ])
    );

    // A second approval is a named receipt, never a silent overwrite.
    let again = review_inbox::decide(&mut inbox, "inferred/stack", true);
    assert_eq!(field(&again, "status"), "already_decided");
    assert_eq!(field(&again, "from"), "approved");
    assert_eq!(inbox[0].1, Disposition::Approved);
}

#[test]
fn decline_rejects_the_claim() {
    let args = json!({
        "action": "decline",
        "id": "inferred/preference",
        "inbox": [
            {"id": "inferred/stack", "disposition": "pending"},
            {"id": "inferred/preference", "disposition": "pending"}
        ]
    });
    let receipt = review_inbox::run(&args).expect("decline receipt");

    assert_eq!(field(&receipt, "schema"), SCHEMA);
    assert_eq!(field(&receipt, "action"), "decline");
    assert_eq!(field(&receipt, "status"), "decided");
    assert_eq!(field(&receipt, "from"), "pending");
    assert_eq!(field(&receipt, "to"), "declined");
    assert_eq!(field(&receipt, "applied"), false);
    assert_eq!(field(&receipt, "rejected"), true);
    let effect = field(&receipt, "effect").as_str().expect("effect string");
    assert!(effect.contains("parents untouched"), "{effect}");
    assert_eq!(
        field(&receipt, "inbox"),
        &json!([
            {"id": "inferred/stack", "disposition": "pending"},
            {"id": "inferred/preference", "disposition": "declined"},
        ])
    );

    // Unknown ids are receipts, not guessed decisions; unknown actions are
    // errors, not a fallback to decline.
    let missing = review_inbox::run(&json!({
        "action": "decline", "id": "absent", "inbox": []
    }))
    .expect("not-found receipt");
    assert_eq!(field(&missing, "status"), "not_found");
    assert_eq!(field(&missing, "found"), false);
    assert!(
        review_inbox::run(&json!({
            "action": "forget", "id": "inferred/preference", "inbox": []
        }))
        .is_err()
    );
}

#[test]
fn undo_restores_the_prior_belief() {
    let mut inbox = seeded();
    let approved = review_inbox::decide(&mut inbox, "inferred/stack", true);
    assert_eq!(field(&approved, "to"), "approved");

    let undone = review_inbox::undo(&mut inbox, "inferred/stack");
    assert_eq!(field(&undone, "schema"), SCHEMA);
    assert_eq!(field(&undone, "action"), "undo");
    assert_eq!(field(&undone, "status"), "undone");
    assert_eq!(field(&undone, "reversed"), "approve");
    assert_eq!(field(&undone, "from"), "approved");
    assert_eq!(field(&undone, "to"), "pending");
    assert_eq!(field(&undone, "restored"), true);
    assert_eq!(inbox[0].1, Disposition::Pending, "prior belief restored");
    assert_eq!(
        field(&undone, "inbox"),
        &json!([
            {"id": "inferred/stack", "disposition": "pending"},
            {"id": "inferred/preference", "disposition": "pending"},
        ])
    );

    // Undo of a decline requeues the claim the same way.
    let _ = review_inbox::decide(&mut inbox, "inferred/preference", false);
    let undone_decline = review_inbox::undo(&mut inbox, "inferred/preference");
    assert_eq!(field(&undone_decline, "reversed"), "decline");
    assert_eq!(field(&undone_decline, "to"), "pending");
    assert_eq!(inbox[1].1, Disposition::Pending);

    // Undo with no decision to reverse is a named no-op, not a mutation.
    let noop = review_inbox::undo(&mut inbox, "inferred/stack");
    assert_eq!(field(&noop, "status"), "nothing_to_undo");
    assert_eq!(field(&noop, "restored"), false);
    assert_eq!(inbox[0].1, Disposition::Pending);
}
