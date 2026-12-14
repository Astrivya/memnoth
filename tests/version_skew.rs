//! MC-38 — receipt checks for post-update version-skew re-verification.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/version_skew.rs` is declared in `lib.rs`. No
//! I/O, no network — only registrations, current triples, and the drift
//! receipt they produce. Every test reads the receipt, because the receipt is
//! the contract a caller sees.

#[path = "../src/version_skew.rs"]
mod version_skew;

use serde_json::json;
use version_skew::{Registration, SCHEMA, reverify, run};

/// When every registration matches its current triple, the receipt is clean:
/// no host is stale or missing.
#[test]
fn all_current_registrations_are_clean() {
    let receipt = run(&json!({
        "registrations": [
            { "host": "host-alpha", "version": "0.2.9", "schema_hash": "aaa111" },
            { "host": "host-beta", "version": "0.2.9", "schema_hash": "bbb222" }
        ],
        "current": [
            { "host": "host-alpha", "version": "0.2.9", "schema_hash": "aaa111" },
            { "host": "host-beta", "version": "0.2.9", "schema_hash": "bbb222" }
        ]
    }))
    .expect("matching registrations must produce a receipt");

    assert_eq!(receipt["kind"], "version_skew");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], "clean");
    assert_eq!(receipt["clean"], true);
    assert_eq!(receipt["total"], 2);
    assert_eq!(receipt["ok"], 2);
    assert_eq!(receipt["stale"], 0);
    assert_eq!(receipt["missing"], 0);
    assert_eq!(receipt["stale_hosts"], json!([]));
    assert_eq!(receipt["missing_hosts"], json!([]));
    assert_eq!(receipt["ok_hosts"], json!(["host-alpha", "host-beta"]));

    for host in receipt["hosts"].as_array().expect("host entries") {
        assert_eq!(host["status"], "ok");
        assert_eq!(
            host["registered_version"], host["current_version"],
            "a clean host must match the current version"
        );
        assert_eq!(
            host["registered_schema_hash"], host["current_schema_hash"],
            "a clean host must match the current schema hash"
        );
    }
}

/// A registration written for an older version than the current triple is
/// named stale in the receipt, with both versions recorded.
#[test]
fn stale_version_is_named_in_the_receipt() {
    let regs = [
        Registration::new("host-alpha", "0.2.9", "aaa111"),
        Registration::new("host-beta", "0.2.8", "bbb222"),
    ];
    let current = [
        (
            "host-alpha".to_string(),
            "0.2.9".to_string(),
            "aaa111".to_string(),
        ),
        (
            "host-beta".to_string(),
            "0.2.9".to_string(),
            "bbb222".to_string(),
        ),
    ];

    let receipt = reverify(&regs, &current);

    assert_eq!(receipt["status"], "drift");
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["total"], 2);
    assert_eq!(receipt["ok"], 1);
    assert_eq!(receipt["stale"], 1);
    assert_eq!(receipt["missing"], 0);
    assert_eq!(receipt["stale_hosts"], json!(["host-beta"]));
    assert_eq!(receipt["ok_hosts"], json!(["host-alpha"]));

    let stale = &receipt["hosts"][1];
    assert_eq!(stale["host"], "host-beta");
    assert_eq!(stale["status"], "stale");
    assert_eq!(stale["registered_version"], "0.2.8");
    assert_eq!(stale["current_version"], "0.2.9");
}

/// A registered host with no current triple is named missing in the receipt,
/// so no registration disappears undetected after an update.
#[test]
fn missing_host_is_named_in_the_receipt() {
    let receipt = run(&json!({
        "registrations": [
            { "host": "host-alpha", "version": "0.2.9", "schema_hash": "aaa111" },
            { "host": "host-gamma", "version": "0.2.9", "schema_hash": "ccc333" }
        ],
        "current": [
            ["host-alpha", "0.2.9", "aaa111"]
        ]
    }))
    .expect("a missing current triple must still produce a receipt");

    assert_eq!(receipt["status"], "drift");
    assert_eq!(receipt["clean"], false);
    assert_eq!(receipt["total"], 2);
    assert_eq!(receipt["ok"], 1);
    assert_eq!(receipt["stale"], 0);
    assert_eq!(receipt["missing"], 1);
    assert_eq!(receipt["missing_hosts"], json!(["host-gamma"]));
    assert_eq!(receipt["ok_hosts"], json!(["host-alpha"]));

    let missing = &receipt["hosts"][1];
    assert_eq!(missing["host"], "host-gamma");
    assert_eq!(missing["status"], "missing");
    assert_eq!(missing["registered_version"], "0.2.9");
    assert!(missing["current_version"].is_null());
    assert!(missing["current_schema_hash"].is_null());
}
