//! F157 — receipt checks for eval harness bundle operations.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the exact one-line
//! wiring diff is reported separately for the parent session. Every test reads
//! the receipt returned by `run` (or built by `publish`), because the receipt
//! is the contract a caller actually sees.

#[path = "../src/eval_ops.rs"]
mod eval_ops;

use eval_ops::{Bundle, SCHEMA, publish, reproduce, run};
use serde_json::json;

/// A frozen bundle, deliberately listed out of order: publishing must sort it.
fn sample_bundle() -> Bundle {
    Bundle {
        frozen: vec![
            ("case-2".to_string(), "second frozen prompt".to_string()),
            ("case-1".to_string(), "first frozen prompt".to_string()),
            ("case-3".to_string(), "third frozen prompt".to_string()),
        ],
        judge_grid: vec![
            ("helpfulness".to_string(), 0.5),
            ("accuracy".to_string(), 1.0),
        ],
        hash: String::new(),
    }
}

/// Publish then reproduce: the published receipt carries a well-formed hash
/// over the sorted contents, a rerun of the same bundle reproduces it, and
/// listing order does not change the published identity.
#[test]
fn receipt_publish_then_reproduce_roundtrip() {
    let bundle = sample_bundle();
    let receipt = publish(&bundle);
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("published"));
    let hash = receipt["hash"]
        .as_str()
        .expect("published hash is a string");
    assert_eq!(hash.len(), 64);
    assert!(hash.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(receipt["frozen_count"], json!(3_u64));
    assert_eq!(receipt["judge_count"], json!(2_u64));
    // The receipt lists the bundle in the sorted order the hash was taken over.
    let frozen_ids: Vec<&str> = receipt["frozen"]
        .as_array()
        .expect("frozen is an array")
        .iter()
        .filter_map(|case| case["id"].as_str())
        .collect();
    assert_eq!(frozen_ids, vec!["case-1", "case-2", "case-3"]);
    let judge_names: Vec<&str> = receipt["judge_grid"]
        .as_array()
        .expect("judge_grid is an array")
        .iter()
        .filter_map(|judge| judge["judge"].as_str())
        .collect();
    assert_eq!(judge_names, vec!["accuracy", "helpfulness"]);

    // The same contents, listed in a different order, publish identically.
    let mut reordered = sample_bundle();
    reordered.frozen.reverse();
    reordered.judge_grid.reverse();
    assert_eq!(publish(&reordered)["hash"], receipt["hash"]);

    // A rerun reproduces the published hash, stamped or not.
    assert!(reproduce(&bundle, hash));
    let mut stamped = bundle.clone();
    stamped.hash = hash.to_string();
    assert!(reproduce(&stamped, hash));

    // The JSON entry point publishes the same receipt, and with
    // `expected_hash` supplied it records the successful reproduction.
    let via_run = run(&json!({
        "frozen": [
            ["case-2", "second frozen prompt"],
            ["case-1", "first frozen prompt"],
            ["case-3", "third frozen prompt"],
        ],
        "judge_grid": [
            ["helpfulness", 0.5],
            { "judge": "accuracy", "weight": 1.0 },
        ],
    }))
    .expect("frozen bundle must publish through run");
    assert_eq!(via_run, receipt);

    let rerun = run(&json!({
        "frozen": [
            { "id": "case-1", "content": "first frozen prompt" },
            { "id": "case-2", "content": "second frozen prompt" },
            { "id": "case-3", "content": "third frozen prompt" },
        ],
        "judge_grid": [["accuracy", 1.0], ["helpfulness", 0.5]],
        "expected_hash": hash,
    }))
    .expect("rerun must reproduce the published bundle");
    assert_eq!(rerun["reproduced"], json!(true));
    assert_eq!(rerun["hash"], receipt["hash"]);
}

/// An empty or unfrozen bundle is refused: `publish` returns a refused receipt
/// with no hash, `reproduce` never accepts it, and `run` emits no receipt.
#[test]
fn receipt_unfrozen_bundle_refused() {
    let empty = Bundle {
        frozen: Vec::new(),
        judge_grid: vec![("accuracy".to_string(), 1.0)],
        hash: String::new(),
    };
    let refused = publish(&empty);
    assert_eq!(refused["schema"], json!(SCHEMA));
    assert_eq!(refused["status"], json!("refused"));
    assert_eq!(refused["hash"], json!(""));
    assert!(
        refused["reason"]
            .as_str()
            .is_some_and(|reason| { reason.contains("empty") })
    );
    assert!(!reproduce(&empty, "anything"));

    // A case that was never frozen — blank id, blank content, duplicate id —
    // is refused the same way.
    for unfrozen in [
        Bundle {
            frozen: vec![("".to_string(), "some content".to_string())],
            judge_grid: Vec::new(),
            hash: String::new(),
        },
        Bundle {
            frozen: vec![("case-1".to_string(), "  ".to_string())],
            judge_grid: Vec::new(),
            hash: String::new(),
        },
        Bundle {
            frozen: vec![
                ("case-1".to_string(), "first".to_string()),
                ("case-1".to_string(), "second".to_string()),
            ],
            judge_grid: Vec::new(),
            hash: String::new(),
        },
    ] {
        let receipt = publish(&unfrozen);
        assert_eq!(receipt["status"], json!("refused"), "{receipt}");
        assert_eq!(receipt["hash"], json!(""), "{receipt}");
        assert!(!reproduce(&unfrozen, &receipt["hash"].to_string()));
    }

    // `run` refuses to emit anything for an unfrozen bundle or malformed input.
    for bad_input in [
        json!({ "frozen": [] }),
        json!({ "frozen": [["case-1", ""]] }),
        json!({ "judge_grid": [["accuracy", 1.0]] }),
        json!({ "frozen": [["case-1"]] }),
        json!({ "frozen": [["case-1", "content"]], "judge_grid": [["accuracy", "high"]] }),
    ] {
        assert!(run(&bad_input).is_err(), "must be refused: {bad_input}");
    }
}

/// A tampered bundle does not reproduce the published hash: not when a frozen
/// case changes, not when a judge weight changes, and not when only the
/// stored hash is altered.
#[test]
fn receipt_tampered_bundle_mismatch() {
    let bundle = sample_bundle();
    let published = publish(&bundle);
    let hash = published["hash"].as_str().expect("published hash");

    // One frozen case edited after publication.
    let mut tampered_case = bundle.clone();
    tampered_case.frozen[1].1 = "first frozen prompt, quietly edited".to_string();
    assert!(!reproduce(&tampered_case, hash));

    // A judge weight moved after publication.
    let mut tampered_judge = bundle.clone();
    tampered_judge.judge_grid[0].1 = 0.25;
    assert!(!reproduce(&tampered_judge, hash));

    // Contents untouched, but the stored hash stamp itself altered.
    let mut tampered_stamp = bundle.clone();
    tampered_stamp.hash = "0".repeat(64);
    assert!(!reproduce(&tampered_stamp, hash));

    // A well-formed but wrong expected hash mismatches either way.
    assert!(!reproduce(&bundle, &"f".repeat(64)));
    assert!(!reproduce(&bundle, ""));

    // Through `run`, a tampered rerun is an error, not a receipt.
    let tampered = run(&json!({
        "frozen": [
            ["case-1", "first frozen prompt, quietly edited"],
            ["case-2", "second frozen prompt"],
            ["case-3", "third frozen prompt"],
        ],
        "judge_grid": [["accuracy", 1.0], ["helpfulness", 0.5]],
        "expected_hash": hash,
    }));
    assert!(tampered.is_err(), "tampered rerun must be refused");
}
