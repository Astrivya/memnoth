//! Receipt tests for F135 local MCP scan.
//!
//! The module is included by source path, so these tests grade the same code
//! the CLI will dispatch to once `src/local_mcp_scan.rs` is declared in
//! `lib.rs`. No model, no network, no process spawn — only pure functions and
//! the JSON receipts they emit.

#[path = "../src/local_mcp_scan.rs"]
mod local_mcp_scan;

use local_mcp_scan::{
    RECEIPT_SCHEMA, RUBRIC_VERSION, SCORE_MAX, SCORE_MIN, ShadowKind, canary_receipt, run, score,
    shadow, tier,
};
use serde_json::json;

#[test]
fn score_is_deterministic_offline() {
    // A bounded score is a pure function of (name, schema_bytes): no clock,
    // no state, no I/O. Repeated calls with the same inputs agree exactly.
    let a = score("mem_add_fact", 512);
    let b = score("mem_add_fact", 512);
    assert_eq!(a, b);
    assert!((SCORE_MIN..=SCORE_MAX).contains(&a), "{a} out of bounds");
    assert_eq!(tier(a), "A", "{a} should be a passing tier");

    // A padded schema cannot buy a top grade; a missing one cannot clear the
    // floor. Both stay inside the same bounded range.
    for schema_bytes in [0, 1, 31, 32, 16_384, 16_385, usize::MAX] {
        let value = score("t", schema_bytes);
        assert!(
            (SCORE_MIN..=SCORE_MAX).contains(&value),
            "{schema_bytes} -> {value} out of bounds"
        );
    }

    // The full receipt is byte-identical across two offline runs with the same
    // arguments, and carries its rubric identity rather than a wall clock.
    let args = json!({
        "names": ["mem_add_fact", "mem_search"],
        "schema_bytes": { "mem_add_fact": 512, "mem_search": 128 },
    });
    let first = run(&args).expect("first scan receipt");
    let second = run(&args).expect("second scan receipt");
    assert_eq!(first, second);
    assert_eq!(first["schema"], RECEIPT_SCHEMA);
    assert_eq!(first["rubric_version"], RUBRIC_VERSION);
    assert_eq!(first["offline"], true);
    assert_eq!(first["deterministic"], true);
    assert!(
        first.get("observed_at").is_none(),
        "no clock field in a receipt"
    );
    assert_eq!(first["scores"][0]["tier"], tier(a));
    assert_eq!(first["scores"][0]["score"], a);

    // Non-object args are a named error, never an empty clean receipt.
    assert!(run(&json!([])).is_err());
}

#[test]
fn shadowing_is_detected_and_receipted() {
    let names = vec![
        "send_email".to_string(),
        "send_email_v2".to_string(),
        "mail__send_email__copy".to_string(),
        "mem_search".to_string(),
    ];

    let findings = shadow(&names);
    assert!(
        findings.iter().any(|finding| {
            finding.name == "send_email_v2"
                && finding.shadowed == "send_email"
                && finding.kind == ShadowKind::PrefixImpersonation
        }),
        "prefix impersonation missing: {findings:?}"
    );
    assert!(
        findings.iter().any(|finding| {
            finding.name == "mail__send_email__copy"
                && finding.shadowed == "send_email"
                && finding.kind == ShadowKind::EmbeddedName
        }),
        "embedded-name shadowing missing: {findings:?}"
    );
    // An unrelated tool is never flagged.
    assert!(
        !findings.iter().any(|finding| finding.name == "mem_search"),
        "unrelated tool flagged: {findings:?}"
    );

    // The very same finding rides on the scan receipt.
    let receipt = run(&json!({ "names": names })).expect("scan receipt");
    let rows = receipt["shadowing"].as_array().expect("shadowing array");
    assert!(
        rows.iter()
            .any(|row| { row["name"] == "send_email_v2" && row["shadowed"] == "send_email" }),
        "shadowing absent from receipt: {receipt}"
    );

    // Exact case-folded collisions are shadowing too, and the finding names
    // both spellings.
    let collisions = shadow(&["ReadFile".to_string(), "readfile".to_string()]);
    assert!(
        collisions
            .iter()
            .any(|finding| finding.kind == ShadowKind::DuplicateName),
        "case-folded collision missed: {collisions:?}"
    );
}

#[test]
fn canary_probe_is_honest_on_unknown() {
    // No canary at all: unknown, not-run, with a named reason — never clean.
    let absent = run(&json!({ "names": ["t"] })).expect("scan receipt");
    assert_eq!(absent["canary"]["verdict"], "unknown");
    assert_eq!(absent["canary"]["status"], "not-run");
    assert!(
        absent["canary"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("no canary")),
        "missing reason: {}",
        absent["canary"]
    );
    assert_ne!(absent["canary"]["verdict"], "observed-clean");

    // A target alone, with fewer than two launches, cannot rule out a sleeper.
    let single =
        run(&json!({ "canary": { "target": "mystery", "launches": 1 } })).expect("scan receipt");
    assert_eq!(single["canary"]["verdict"], "unknown");
    assert_eq!(single["canary"]["status"], "not-run");
    assert!(
        single["canary"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("two launches")),
        "missing reason: {}",
        single["canary"]
    );

    // The helper refuses an absent object outright.
    let none = canary_receipt(None);
    assert_eq!(none["verdict"], "unknown");
    assert_eq!(none["status"], "not-run");

    // A real two-launch observation with an egress finding is honest about the
    // risk; a clean verdict needs two launches with no findings.
    let risky = run(&json!({
        "canary": {
            "target": "t",
            "launches": 2,
            "findings": ["egress to undeclared host"],
        }
    }))
    .expect("scan receipt");
    assert_eq!(risky["canary"]["verdict"], "malicious-pattern");
    assert_eq!(risky["canary"]["status"], "observed");

    let clean = run(&json!({ "canary": { "target": "t", "launches": 2, "findings": [] } }))
        .expect("scan receipt");
    assert_eq!(clean["canary"]["verdict"], "observed-clean");
    assert_eq!(clean["canary"]["launches"], 2);
}
