//! F02 receipts: a proposed dream is invisible to recall, approval opens the
//! gate, and an approval for an unknown draft is refused.
//!
//! The module is included by path so these tests run without any change to the
//! library's module list. Integrating it into the binary only adds a `pub mod`
//! line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../../src/features/dreaming.rs"]
mod dreaming;

use dreaming::{SCHEMA, approve, propose, recallable, run, run_json};
use serde_json::json;

#[test]
fn proposed_draft_is_not_recallable() {
    let mut drafts = Vec::new();
    propose(&mut drafts, "a shelved thought");

    assert_eq!(drafts.len(), 1);
    let id = drafts[0].id.clone();
    assert!(!drafts[0].approved, "a proposal starts gated");
    assert!(
        recallable(&drafts).is_empty(),
        "a draft is invisible to recall until a person approves it"
    );

    let args = json!({
        "action": "recall",
        "drafts": [{"id": id, "content": "a shelved thought", "approved": false}],
    });
    let receipt = run(&args).expect("recall receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["action"], "recall");
    assert_eq!(receipt["status"], "recalled");
    assert_eq!(receipt["count"], 0);
    assert_eq!(receipt["recallable"], json!([]));
    assert_eq!(receipt["hidden"], 1);
    assert!(
        !receipt.to_string().contains("a shelved thought"),
        "a recall receipt must not leak the gated content"
    );
}

#[test]
fn approved_draft_becomes_recallable() {
    let mut drafts = Vec::new();
    propose(&mut drafts, "keep this one");
    let id = drafts[0].id.clone();

    approve(&mut drafts, &id).expect("a known id opens the gate");
    assert!(drafts[0].approved);
    let visible = recallable(&drafts);
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, id);
    assert_eq!(visible[0].content, "keep this one");

    let receipt = run(&json!({
        "action": "approve",
        "id": id,
        "drafts": [{"id": id, "content": "keep this one", "approved": false}],
    }))
    .expect("approve receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["action"], "approve");
    assert_eq!(receipt["status"], "approved");
    assert_eq!(receipt["id"], id);
    assert_eq!(receipt["approved"], true);
    assert_eq!(receipt["drafts"][0]["approved"], true);

    // The JSON-string wrapper reaches the same receipt, not a second path.
    let via_json = run_json(
        &json!({
            "action": "approve",
            "id": id,
            "drafts": [{"id": id, "content": "keep this one", "approved": false}],
        })
        .to_string(),
    )
    .expect("JSON string arguments are accepted");
    assert_eq!(via_json["status"], "approved");
    assert_eq!(via_json["drafts"][0]["approved"], true);

    let recalled = run(&json!({
        "action": "recall",
        "drafts": receipt["drafts"].clone(),
    }))
    .expect("recall receipt after approval");
    assert_eq!(recalled["count"], 1);
    assert_eq!(recalled["hidden"], 0);
    assert_eq!(recalled["recallable"][0]["id"], id);
    assert_eq!(recalled["recallable"][0]["content"], "keep this one");
}

#[test]
fn approval_is_refused_for_an_unknown_draft() {
    let mut drafts = Vec::new();
    propose(&mut drafts, "only draft");
    let before = drafts.clone();

    let error = approve(&mut drafts, "dream/9999").expect_err("no such draft id");
    assert!(error.to_string().contains("no draft with id dream/9999"));
    assert_eq!(drafts, before, "a refused approval changes nothing");

    let args = json!({
        "action": "approve",
        "id": "dream/9999",
        "drafts": [{"id": "dream/0001", "content": "only draft", "approved": false}],
    });
    let run_error = run(&args).expect_err("run refuses the same unknown id");
    assert!(run_error.to_string().contains("approval refused"));

    assert!(
        run(&json!({"action": "erase", "drafts": []})).is_err(),
        "an unknown action is refused, not guessed"
    );
    assert!(
        run(&json!({"action": "recall"})).is_err(),
        "a missing drafts array is refused"
    );
}
