//! Receipt tests for the session-lease core (MC-52): a newer
//! generation is granted and fences the old holder, an equal
//! generation held by another session requires a fork, and a
//! duplicate `idem_key` is already-applied.
//!
//! The module is included by path so this suite compiles and runs
//! standalone before the library wiring lands. Once the module is
//! exported from the library, this file can switch to
//! `use memnoth::session_lease::…` without changing a test body.
//! Every test reads the receipt returned by `claim`/`run`, because
//! the receipt is the contract a caller actually sees.

#[path = "../src/session_lease.rs"]
mod session_lease;

use serde_json::json;
use session_lease::{Lease, SCHEMA, claim, run};

#[test]
fn newer_generation_is_granted_and_fences_current() {
    let current = Lease::from_value(
        &json!({ "session": "alpha", "generation": 2, "idem_key": "claim-alpha-2" }),
    )
    .expect("the current lease parses");
    let req = Lease::new("beta", 3, "claim-beta-3");

    let receipt = claim(Some(&current), &req);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["outcome"], json!("granted"));
    assert_eq!(receipt["granted"], json!(true));
    assert_eq!(receipt["fenced"], json!(true));
    assert_eq!(receipt["fork_required"], json!(false));
    assert_eq!(receipt["already_applied"], json!(false));
    assert_eq!(receipt["stale_generation"], json!(false));
    assert_eq!(receipt["session"], json!("beta"));
    assert_eq!(receipt["generation"], json!(3));
    assert_eq!(receipt["idem_key"], json!("claim-beta-3"));
    assert_eq!(receipt["current_session"], json!("alpha"));
    assert_eq!(receipt["current_generation"], json!(2));
    assert_eq!(receipt["fenced_session"], json!("alpha"));
    assert_eq!(receipt["fenced_generation"], json!(2));
    assert_eq!(
        receipt["effective_lease"],
        json!({ "session": "beta", "generation": 3, "idem_key": "claim-beta-3" })
    );
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("fenced"), "{reason}");
    assert!(reason.contains("alpha"), "{reason}");
    assert!(reason.contains('3'), "{reason}");

    let receipt = run(&json!({
        "current": { "session": "alpha", "generation": 2, "idem_key": "claim-alpha-2" },
        "req": { "session": "beta", "generation": 3, "idem_key": "claim-beta-3" },
    }))
    .expect("a newer-generation claim must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("claim"));
    assert_eq!(receipt["outcome"], json!("granted"));
    assert_eq!(receipt["granted"], json!(true));
    assert_eq!(receipt["fenced"], json!(true));
    assert_eq!(receipt["effective_lease"]["session"], json!("beta"));
    assert_eq!(receipt["effective_lease"]["generation"], json!(3));
}

#[test]
fn equal_generation_collision_requires_fork() {
    let current = Lease::new("alpha", 4, "claim-alpha-4");
    let req = Lease::new("beta", 4, "claim-beta-4");

    let receipt = claim(Some(&current), &req);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["outcome"], json!("fork_required"));
    assert_eq!(receipt["granted"], json!(false));
    assert_eq!(receipt["fenced"], json!(false));
    assert_eq!(receipt["fork_required"], json!(true));
    assert_eq!(receipt["already_applied"], json!(false));
    assert_eq!(receipt["stale_generation"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["session"], json!("beta"));
    assert_eq!(receipt["generation"], json!(4));
    assert_eq!(receipt["current_session"], json!("alpha"));
    assert_eq!(receipt["current_generation"], json!(4));
    assert_eq!(
        receipt["effective_lease"],
        json!({ "session": "alpha", "generation": 4, "idem_key": "claim-alpha-4" })
    );
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("fork-required"), "{reason}");
    assert!(reason.contains("alpha"), "{reason}");
    assert!(reason.contains("beta"), "{reason}");

    let receipt = run(&json!({
        "action": "claim",
        "current": { "session": "alpha", "generation": 4, "idem_key": "claim-alpha-4" },
        "req": { "session": "beta", "generation": 4, "idem_key": "claim-beta-4" },
    }))
    .expect("an equal-generation collision must produce a receipt");
    assert_eq!(receipt["outcome"], json!("fork_required"));
    assert_eq!(receipt["fork_required"], json!(true));
    assert_eq!(receipt["effective_lease"]["session"], json!("alpha"));
}

#[test]
fn duplicate_idem_key_is_already_applied() {
    let current = Lease::new("alpha", 5, "claim-alpha-5");
    let req = Lease::new("alpha", 5, "claim-alpha-5");

    let receipt = claim(Some(&current), &req);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["outcome"], json!("already_applied"));
    assert_eq!(receipt["granted"], json!(false));
    assert_eq!(receipt["already_applied"], json!(true));
    assert_eq!(receipt["fenced"], json!(false));
    assert_eq!(receipt["fork_required"], json!(false));
    assert_eq!(receipt["stale_generation"], json!(false));
    assert_eq!(receipt["idem_key"], json!("claim-alpha-5"));
    assert_eq!(receipt["current_idem_key"], json!("claim-alpha-5"));
    assert_eq!(
        receipt["effective_lease"],
        json!({ "session": "alpha", "generation": 5, "idem_key": "claim-alpha-5" })
    );
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("already-applied"), "{reason}");
    assert!(reason.contains("claim-alpha-5"), "{reason}");

    let receipt = run(&json!({
        "current": { "session": "alpha", "generation": 5, "idem_key": "claim-alpha-5" },
        "req": { "session": "alpha", "generation": 5, "idem_key": "claim-alpha-5" },
    }))
    .expect("a duplicate claim must produce a receipt");
    assert_eq!(receipt["outcome"], json!("already_applied"));
    assert_eq!(receipt["already_applied"], json!(true));
    assert_eq!(
        receipt["effective_lease"]["idem_key"],
        json!("claim-alpha-5")
    );
}
