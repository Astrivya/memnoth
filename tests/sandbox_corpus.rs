//! HA-37 — receipt tests for the sandboxing corpus checker.
//!
//! The module is included by path so this suite compiles without any
//! `lib.rs` wiring; the exact one-line wiring diff is reported separately
//! for the parent session. Each test inspects the receipt returned by
//! `audit`/`run`, because the receipt is the contract a caller sees.

#[path = "../src/sandbox_corpus.rs"]
mod sandbox_corpus;

use sandbox_corpus::{SCHEMA, Spawn, audit, run};
use serde_json::json;

/// Every spawn confined and every environment value ordinary prose or a
/// path: the corpus is clean and the receipt says so.
#[test]
fn receipt_all_confined_is_clean() {
    let spawns = vec![
        Spawn {
            path: "tools/helper".to_owned(),
            confined: true,
            env: vec!["PATH=/usr/bin:/bin".to_owned(), "MODE=release".to_owned()],
        },
        Spawn {
            path: "tools/runner".to_owned(),
            confined: true,
            env: vec![
                "MEMNOTH_HOME=/home/example/.memnoth".to_owned(),
                "LOG_LEVEL=info".to_owned(),
            ],
        },
    ];

    let receipt = audit(&spawns);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["checked"], json!(2));
    assert_eq!(receipt["clean"], json!(true));
    assert_eq!(receipt["unconfined"], json!([]));
    assert_eq!(receipt["secret_env"], json!([]));

    // The JSON entry point produces the identical receipt.
    let via_run = run(&json!({
        "spawns": [
            {"path": "tools/helper", "confined": true,
             "env": ["PATH=/usr/bin:/bin", "MODE=release"]},
            {"path": "tools/runner", "confined": true,
             "env": ["MEMNOTH_HOME=/home/example/.memnoth", "LOG_LEVEL=info"]}
        ]
    }))
    .expect("a well-formed corpus must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// An unconfined spawn is named by index and path, so the "zero unconfined
/// spawn paths" claim fails loudly instead of by omission.
#[test]
fn receipt_unconfined_spawn_is_named() {
    let spawns = vec![
        Spawn {
            path: "tools/helper".to_owned(),
            confined: true,
            env: vec!["MODE=release".to_owned()],
        },
        Spawn {
            path: "/opt/example/helper".to_owned(),
            confined: false,
            env: vec!["MODE=release".to_owned()],
        },
    ];

    let receipt = audit(&spawns);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["checked"], json!(2));
    assert_eq!(receipt["clean"], json!(false));
    assert_eq!(
        receipt["unconfined"],
        json!([{"index": 1, "path": "/opt/example/helper"}])
    );
    assert_eq!(receipt["secret_env"], json!([]));

    // The JSON entry point produces the identical receipt.
    let via_run = run(&json!({
        "spawns": [
            {"path": "tools/helper", "confined": true, "env": ["MODE=release"]},
            {"path": "/opt/example/helper", "confined": false, "env": ["MODE=release"]}
        ]
    }))
    .expect("an unconfined corpus is still a well-formed corpus");
    assert_eq!(via_run, receipt);
}

/// A secret-shaped environment value is flagged by key only. The synthetic
/// placeholder below stands in for a real credential and must never appear
/// in the receipt — naming the key is the whole finding.
#[test]
fn receipt_secret_env_flagged_by_key_without_value() {
    let spawns = vec![Spawn {
        path: "tools/helper".to_owned(),
        confined: true,
        env: vec![
            "MODE=release".to_owned(),
            "API_TOKEN=ghp_SYNTHETICEXAMPLE1234567890".to_owned(),
            "OTHER=plain".to_owned(),
        ],
    }];

    let receipt = audit(&spawns);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["checked"], json!(1));
    assert_eq!(receipt["clean"], json!(false));
    assert_eq!(receipt["unconfined"], json!([]));
    assert_eq!(
        receipt["secret_env"],
        json!([{"index": 0, "path": "tools/helper", "key": "API_TOKEN"}])
    );

    let rendered = receipt.to_string();
    assert!(
        rendered.contains("API_TOKEN"),
        "the finding must name the key: {rendered}"
    );
    assert!(
        !rendered.contains("SYNTHETICEXAMPLE1234567890"),
        "the receipt must never echo the secret value: {rendered}"
    );
    assert!(
        !rendered.contains("ghp_"),
        "the receipt must never echo the secret value: {rendered}"
    );

    // The JSON entry point flags the same key and leaks nothing either.
    let via_run = run(&json!({
        "spawns": [
            {"path": "tools/helper", "confined": true,
             "env": ["API_TOKEN=ghp_SYNTHETICEXAMPLE1234567890"]}
        ]
    }))
    .expect("a corpus with a secret-shaped value must produce a receipt");
    assert_eq!(via_run["secret_env"], receipt["secret_env"]);
    let rendered = via_run.to_string();
    assert!(!rendered.contains("SYNTHETICEXAMPLE1234567890"));
    assert!(!rendered.contains("ghp_"));
}
