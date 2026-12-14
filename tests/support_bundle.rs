//! Focused receipt tests for the standalone support bundle (MC-58).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `support_bundle` is exported from the library,
//! this file can switch to `use memnoth::support_bundle::…` without changing
//! a test body. Every secret-shaped value below is a synthetic placeholder
//! invented for this file — no real credential material appears anywhere in
//! it.

#[path = "../src/support_bundle.rs"]
mod support_bundle;

use serde_json::json;
use support_bundle::{MAX_TAIL_LINES, SCHEMA, bundle, redact, run};

/// Synthetic placeholder standing in for a credential value. It has the
/// shape of a token and is not one.
const SYNTHETIC_TOKEN: &str = "synthetic-placeholder-token-0001";

/// Synthetic placeholder standing in for an environment value. It is
/// invented text, not a configuration value.
const SYNTHETIC_ENV_VALUE: &str = "synthetic-placeholder-env-value-0002";

/// The tail is capped at the last 20 lines: earlier lines are absent from
/// the bundle, the kept window ends at the final input line, and the steps
/// survive in input order.
#[test]
fn bundle_caps_tail_at_twenty_lines() {
    let tail: Vec<String> = (0..35).map(|i| format!("sync line {i:02}")).collect();
    let out = bundle(&[("probe", true), ("push", false)], &tail, &[]);
    assert_eq!(out["schema"], json!(SCHEMA));
    assert_eq!(MAX_TAIL_LINES, 20);
    let kept = out["tail"].as_array().expect("tail must be an array");
    assert_eq!(kept.len(), MAX_TAIL_LINES);
    assert_eq!(kept[0], json!("sync line 15"));
    assert_eq!(kept[MAX_TAIL_LINES - 1], json!("sync line 34"));
    assert!(
        !out.to_string().contains("sync line 00"),
        "lines before the cap window leaked: {}",
        out["tail"]
    );
    assert_eq!(out["steps"][0]["name"], json!("probe"));
    assert_eq!(out["steps"][0]["ok"], json!(true));
    assert_eq!(out["steps"][1]["name"], json!("push"));
    assert_eq!(out["steps"][1]["ok"], json!(false));
}

/// Secret shapes are redacted and absent from the output: a `Bearer` scheme
/// value, a `token=` assignment, and an `api_key:` assignment all collapse
/// to `[REDACTED]`, the synthetic value appears in neither the direct bundle
/// nor the `run` receipt, and clean prose survives.
#[test]
fn secret_shapes_are_redacted_and_absent_from_the_bundle() {
    let tail = vec![
        format!("Authorization: Bearer {SYNTHETIC_TOKEN}"),
        format!("token={SYNTHETIC_TOKEN}"),
        format!("api_key: {SYNTHETIC_TOKEN}"),
        "sync finished cleanly".to_string(),
    ];
    let out = bundle(&[("push", true)], &tail, &[]);
    let shown = out.to_string();
    assert!(shown.contains("[REDACTED]"), "placeholder missing: {shown}");
    assert!(
        !shown.contains(SYNTHETIC_TOKEN),
        "synthetic secret value leaked: {shown}"
    );
    assert!(
        shown.contains("sync finished cleanly"),
        "clean line was redacted away: {shown}"
    );

    let receipt = run(&json!({
        "steps": [{ "name": "push", "ok": true }],
        "tail": tail,
        "env_keys": [],
    }))
    .expect("a well-formed call must produce a bundle");
    let receipt_shown = receipt.to_string();
    assert!(
        receipt_shown.contains("[REDACTED]"),
        "placeholder missing from receipt: {receipt_shown}"
    );
    assert!(
        !receipt_shown.contains(SYNTHETIC_TOKEN),
        "receipt leaked the synthetic secret value: {receipt_shown}"
    );

    let direct = redact(&format!("Authorization: Bearer {SYNTHETIC_TOKEN}"));
    assert!(
        direct.contains("[REDACTED]"),
        "direct redaction placeholder missing: {direct}"
    );
    assert!(
        !direct.contains(SYNTHETIC_TOKEN),
        "direct redaction leaked the synthetic secret value: {direct}"
    );
    assert_eq!(redact("sync finished cleanly"), "sync finished cleanly");
}

/// Environment values never appear, names only: the direct `bundle` call
/// lists the supplied names, a `run` call whose `env` object carries values
/// emits only its (sorted) keys, and a `NAME=value` entry contributes only
/// the name — the synthetic values are absent from every output.
#[test]
fn env_values_never_present_only_names() {
    let env_keys = vec!["MEMNOTH_TOKEN".to_string(), "EXAMPLE_MODE".to_string()];
    let out = bundle(&[("probe", true)], &["clean".to_string()], &env_keys);
    assert_eq!(out["env_keys"], json!(["MEMNOTH_TOKEN", "EXAMPLE_MODE"]));
    assert!(!out.to_string().contains(SYNTHETIC_ENV_VALUE));

    let receipt = run(&json!({
        "steps": [["probe", true]],
        "tail": ["clean"],
        "env": {
            "MEMNOTH_TOKEN": SYNTHETIC_ENV_VALUE,
            "EXAMPLE_MODE": "synthetic-placeholder-mode",
        },
    }))
    .expect("an env-object call must produce a bundle");
    assert_eq!(
        receipt["env_keys"],
        json!(["EXAMPLE_MODE", "MEMNOTH_TOKEN"])
    );
    let shown = receipt.to_string();
    assert!(
        !shown.contains(SYNTHETIC_ENV_VALUE),
        "env value leaked into the bundle: {shown}"
    );
    assert!(
        !shown.contains("synthetic-placeholder-mode"),
        "env value leaked into the bundle: {shown}"
    );

    let stripped = run(&json!({
        "steps": [],
        "tail": [],
        "env_keys": [format!("MEMNOTH_TOKEN={SYNTHETIC_ENV_VALUE}")],
    }))
    .expect("a NAME=value call must produce a bundle");
    assert_eq!(stripped["env_keys"], json!(["MEMNOTH_TOKEN"]));
    assert!(
        !stripped.to_string().contains(SYNTHETIC_ENV_VALUE),
        "NAME=value entry leaked its value: {stripped}"
    );
}
