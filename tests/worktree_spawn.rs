//! HA-20 — receipt tests for fleet worktree spawn honesty.
//!
//! The module is included by path so this suite compiles without any
//! `lib.rs` wiring; the exact one-line wiring diff is reported separately
//! for the parent session. Each test inspects the receipt returned by
//! [`run`] / [`spawn`], because the receipt is the contract a caller sees:
//! claimed only when the worktree was really created, refused by name
//! when it was not, and the same claim id for a duplicate spawn.

#[path = "../src/worktree_spawn.rs"]
mod worktree_spawn;

use serde_json::{Value, json};
use worktree_spawn::{SCHEMA, SpawnReq, run, spawn};

fn req(worker: &str, path: &str, create_ok: bool) -> SpawnReq {
    SpawnReq {
        worker: worker.to_owned(),
        path: path.to_owned(),
        create_ok,
    }
}

/// A really-created worktree is claimed, with a stable claim id.
#[test]
fn receipt_success_claims_with_stable_id() {
    let receipt = spawn(&req(
        "worker-alpha",
        ".memnoth/worktrees/worker-alpha",
        true,
    ));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["worker"], json!("worker-alpha"));
    assert_eq!(receipt["path"], json!(".memnoth/worktrees/worker-alpha"));
    assert_eq!(receipt["create_ok"], json!(true));
    assert_eq!(receipt["claimed"], json!(true));
    assert_eq!(receipt["status"], json!("claimed"));
    assert_eq!(receipt["error"], Value::Null);

    let claim_id = receipt["claim_id"]
        .as_str()
        .expect("a claimed spawn must carry a claim_id");
    assert!(
        claim_id.starts_with("mn-worktree-spawn/1:"),
        "claim_id carries the schema prefix: {claim_id}"
    );
    let suffix = claim_id.rsplit(':').next().expect("claim_id has a suffix");
    assert_eq!(suffix.len(), 16, "claim_id suffix is a 16-digit hash");
    assert!(
        suffix.chars().all(|c| c.is_ascii_hexdigit()),
        "claim_id suffix is hexadecimal: {suffix}"
    );

    // The JSON entry point produces the identical receipt.
    let via_run = run(&json!({
        "worker": "worker-alpha",
        "path": ".memnoth/worktrees/worker-alpha",
        "create_ok": true,
    }))
    .expect("a well-formed spawn must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// A failed creation is refused by name and never claims success.
#[test]
fn receipt_failure_refuses_without_claim() {
    let receipt = spawn(&req(
        "worker-alpha",
        ".memnoth/worktrees/worker-alpha",
        false,
    ));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["create_ok"], json!(false));
    assert_eq!(receipt["claimed"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(
        receipt["claim_id"],
        Value::Null,
        "a refused spawn must not carry a claim_id"
    );
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(
        reason.contains("worktree creation failed"),
        "the refusal must name the failure: {reason}"
    );
    assert_eq!(receipt["error"], json!("worktree creation failed"));

    // The JSON entry point agrees, and a missing create_ok fails closed.
    let via_run = run(&json!({
        "worker": "worker-alpha",
        "path": ".memnoth/worktrees/worker-alpha",
        "create_ok": false,
    }))
    .expect("a failed spawn still produces a receipt");
    assert_eq!(via_run, receipt);
    let missing_flag = run(&json!({
        "worker": "worker-alpha",
        "path": ".memnoth/worktrees/worker-alpha",
    }))
    .expect("a missing create_ok still produces a receipt");
    assert_eq!(missing_flag["claimed"], json!(false));
    assert_eq!(missing_flag["claim_id"], Value::Null);
}

/// A duplicate spawn of the same worker and path reuses the same claim id.
#[test]
fn receipt_duplicate_spawn_same_id() {
    let request = req("worker-beta", ".memnoth/worktrees/worker-beta", true);
    let first = spawn(&request);
    let second = spawn(&request);
    assert_eq!(
        first, second,
        "the same input must produce the identical receipt"
    );
    assert_eq!(first["claimed"], json!(true));
    assert_eq!(
        first["claim_id"], second["claim_id"],
        "a duplicate spawn is the same claim, not a second one"
    );

    let via_run = run(&json!({
        "worker": "worker-beta",
        "path": ".memnoth/worktrees/worker-beta",
        "create_ok": true,
    }))
    .expect("a duplicate spawn via run must produce a receipt");
    assert_eq!(via_run["claim_id"], first["claim_id"]);

    // A different worker or path is a different claim.
    let other_worker = spawn(&req("worker-gamma", ".memnoth/worktrees/worker-beta", true));
    let other_path = spawn(&req("worker-beta", ".memnoth/worktrees/worker-gamma", true));
    assert_ne!(other_worker["claim_id"], first["claim_id"]);
    assert_ne!(other_path["claim_id"], first["claim_id"]);
}
