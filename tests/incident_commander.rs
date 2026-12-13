//! F36 receipt tests: the incident commander's write-approval wall.
//!
//! The module is pulled in by path so this suite compiles before the CLI
//! wiring lands. Each test reads the receipt returned by `run`, because the
//! receipt — not the bare boolean — is what a caller audits, and checks the
//! same decision through `authorise`.

#[path = "../src/incident_commander.rs"]
mod incident_commander;

use incident_commander::{SCHEMA, authorise, bind_hash, run};
use serde_json::{Value, json};

const WRITE: &str = "revert a1b2c3d4 on payments-api";

fn args(write: &str, hash: &str, human_approved: bool) -> Value {
    json!({
        "write": write,
        "hash": hash,
        "human_approved": human_approved,
    })
}

/// Hash bound to the write *and* a human approval: the only admitted case.
#[test]
fn hash_and_human_are_admitted() {
    // A published SHA-256 vector proves the local digest is the real one, so a
    // caller hashing with any other SHA-256 implementation agrees with us.
    assert_eq!(
        bind_hash(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );

    let hash = bind_hash(WRITE.as_bytes());
    assert!(authorise(WRITE, &hash, true));
    let receipt = run(&args(WRITE, &hash, true)).expect("admitted write must return a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["write"], json!(WRITE));
    assert_eq!(receipt["hash"], json!(hash));
    assert_eq!(receipt["digest"], json!(hash));
    assert_eq!(receipt["hash_bound"], json!(true));
    assert_eq!(receipt["human_approved"], json!(true));
    assert_eq!(receipt["admitted"], json!(true));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("approved")),
        "an admitted write must say why it was admitted"
    );
}

/// A matching hash alone is not permission: every write still needs a person.
#[test]
fn hash_without_human_is_refused() {
    let hash = bind_hash(WRITE.as_bytes());
    assert!(!authorise(WRITE, &hash, false));
    let receipt = run(&args(WRITE, &hash, false)).expect("refusal must still return a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["digest"], json!(hash));
    assert_eq!(receipt["hash_bound"], json!(true));
    assert_eq!(receipt["human_approved"], json!(false));
    assert_eq!(receipt["admitted"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("human")),
        "the refusal must name the missing human approval"
    );
}

/// A human saying yes does not bind a drifted or missing hash to the write.
#[test]
fn human_without_hash_is_refused() {
    let drifted = bind_hash(b"a different write");
    assert!(!authorise(WRITE, &drifted, true));
    assert!(!authorise(WRITE, "", true), "no hash is not a binding");
    assert!(
        !authorise("", &bind_hash(b""), true),
        "an empty packet is not a write"
    );

    let receipt = run(&args(WRITE, &drifted, true)).expect("refusal must still return a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["hash_bound"], json!(false));
    assert_eq!(receipt["human_approved"], json!(true));
    assert_eq!(receipt["admitted"], json!(false));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("hash")),
        "the refusal must name the failed hash binding"
    );
}
