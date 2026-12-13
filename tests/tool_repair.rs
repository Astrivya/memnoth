//! F22 receipt tests for the autonomous tool-repair proposal module.
//!
//! The module is included by path so these tests run without any change to the
//! library's module list. Integrating it into the binary only adds a `pub mod`
//! line in `src/lib.rs`; the tests keep compiling either way.
//!
//! Three receipts are asserted: a proposal needs a canary before it is ready,
//! approval requires a named human and a matching hash prefix, and nothing is
//! ever auto-installed.

#[path = "../src/tool_repair.rs"]
mod tool_repair;

use serde_json::json;
use tool_repair::{HASH_PREFIX_LEN, SCHEMA, propose, run};

/// A passing sandboxed canary observation: two launches, clean verdict.
fn clean_canary() -> serde_json::Value {
    json!({ "verdict": "observed-clean", "launches": 2 })
}

#[test]
fn proposal_needs_a_canary_before_it_is_ready() {
    let proposal = propose("readFile(path)", "readFile(filePath)");
    assert_eq!(proposal["schema"], SCHEMA);
    assert_eq!(proposal["canary"]["required"], true);
    assert_eq!(proposal["canary"]["verdict"], "not-run");
    assert_eq!(proposal["canary"]["ready"], false);
    assert_eq!(proposal["approval"]["status"], "pending");

    // A bare proposal is validated but never becomes ready on its own: the
    // receipt still says not-run, and no observation can be smuggled in as a
    // field on the bare value.
    let checked = run(&proposal).expect("a bare proposal validates");
    assert_eq!(checked["canary"]["verdict"], "not-run");
    assert_eq!(checked["canary"]["ready"], false);
    assert_eq!(checked["ready"], false);

    // A single clean launch cannot rule out a sleeper, so it is not ready.
    let one_launch = run(&json!({
        "proposal": proposal,
        "canary": { "verdict": "observed-clean", "launches": 1 },
    }))
    .expect("under-launched canary still produces a receipt");
    assert_ne!(one_launch["canary"]["verdict"], "observed-clean");
    assert_eq!(one_launch["canary"]["ready"], false);
    assert_eq!(one_launch["ready"], false);

    // A failed canary is recorded as failed, never as ready.
    let failed = run(&json!({
        "proposal": proposal,
        "canary": { "verdict": "malicious-pattern", "launches": 2 },
    }))
    .expect("failed canary still produces a receipt");
    assert_eq!(failed["canary"]["verdict"], "malicious-pattern");
    assert_eq!(failed["canary"]["ready"], false);

    // Approval is refused until a canary passes.
    let hash = proposal["proposal_hash"].as_str().unwrap();
    let err = run(&json!({
        "proposal": proposal,
        "approve": { "approver": "alice", "hash_prefix": &hash[..HASH_PREFIX_LEN] },
    }))
    .expect_err("cannot approve without a canary");
    assert!(err.to_string().contains("canary"), "{err}");

    // With a passing canary the draft is verified and ready for human review.
    let verified = run(&json!({ "proposal": proposal, "canary": clean_canary() }))
        .expect("passing canary produces a receipt");
    assert_eq!(verified["canary"]["verdict"], "observed-clean");
    assert_eq!(verified["canary"]["ready"], true);
    assert_eq!(verified["ready"], true);
    assert_eq!(verified["approval"]["status"], "pending");
}

#[test]
fn approval_requires_a_named_human_and_a_matching_hash_prefix() {
    let proposal = propose("a(path)", "b(filePath)");
    let hash = proposal["proposal_hash"].as_str().unwrap().to_string();
    let prefix = &hash[..HASH_PREFIX_LEN];

    // Passing the canary alone leaves approval pending.
    let receipt =
        run(&json!({ "proposal": proposal, "canary": clean_canary() })).expect("canary verified");
    assert_eq!(receipt["approval"]["status"], "pending");

    // No approver, no prefix, a wrong prefix, a short prefix, and a machine
    // principal are all refused with an explicit human-hash requirement.
    let without_approver = json!({
        "proposal": proposal,
        "canary": clean_canary(),
        "approve": { "hash_prefix": prefix },
    });
    assert!(
        run(&without_approver)
            .expect_err("approver is required")
            .to_string()
            .contains("approver")
    );

    let without_prefix = json!({
        "proposal": proposal,
        "canary": clean_canary(),
        "approve": { "approver": "alice" },
    });
    assert!(
        run(&without_prefix)
            .expect_err("hash prefix is required")
            .to_string()
            .contains("hash_prefix")
    );

    let wrong_prefix = json!({
        "proposal": proposal,
        "canary": clean_canary(),
        "approve": { "approver": "alice", "hash_prefix": "00000000" },
    });
    let err = run(&wrong_prefix).expect_err("a wrong prefix cannot approve");
    assert!(err.to_string().contains("does not match"), "{err}");

    let short_prefix = json!({
        "proposal": proposal,
        "canary": clean_canary(),
        "approve": { "approver": "alice", "hash_prefix": &hash[..4] },
    });
    assert!(run(&short_prefix).is_err());

    for principal in ["model", "server", "agent", "auto", "system"] {
        let machine = json!({
            "proposal": proposal,
            "canary": clean_canary(),
            "approve": { "approver": principal, "hash_prefix": prefix },
        });
        let err = run(&machine).expect_err("a machine principal cannot approve");
        assert!(err.to_string().contains("named human"), "{err}");
    }

    // A named human with the correct typed prefix is accepted, and recorded.
    let approved = run(&json!({
        "proposal": proposal,
        "canary": clean_canary(),
        "approve": { "approver": "alice", "hash_prefix": prefix },
    }))
    .expect("named human with matching hash prefix approves");
    assert_eq!(approved["approval"]["status"], "approved");
    assert_eq!(approved["approval"]["approver"], "alice");
    assert_eq!(approved["approval"]["hash_prefix"], prefix);
    assert_eq!(approved["status"], "approved-pending-human-apply");
}

#[test]
fn repair_is_never_auto_installed() {
    let proposal = propose("broken", "candidate");
    assert_eq!(proposal["auto_install"], false);
    assert_eq!(proposal["applied"], false);
    assert_eq!(proposal["status"], "draft");

    let hash = proposal["proposal_hash"].as_str().unwrap().to_string();
    let approved = run(&json!({
        "proposal": proposal,
        "canary": clean_canary(),
        "approve": { "approver": "alice", "hash_prefix": &hash[..HASH_PREFIX_LEN] },
    }))
    .expect("fully approved receipt");

    // Even after both gates pass, no install or apply is claimed. The receipt
    // names the pending human action instead.
    assert_eq!(approved["auto_install"], false);
    assert_eq!(approved["applied"], false);
    assert_eq!(approved["installed"], false);
    assert_eq!(approved["status"], "approved-pending-human-apply");
    let action = approved["action"].as_str().unwrap();
    assert!(action.contains("not-installed"), "{action}");

    // The draft's own booleans are not trusted: run always overwrites them.
    let mut tampered = propose("broken", "candidate");
    tampered["auto_install"] = json!(true);
    tampered["applied"] = json!(true);
    let checked = run(&tampered).expect("tampered booleans are normalised");
    assert_eq!(checked["auto_install"], false);
    assert_eq!(checked["applied"], false);
    assert_eq!(checked["installed"], false);
}
