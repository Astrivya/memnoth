//! Receipt tests for Wave-6 MC-23 tools-schema-compat.
//!
//! The module is included by source path, so these tests grade the same code
//! the CLI will dispatch to once `src/schema_lint.rs` is declared in
//! `lib.rs`. No model, no network, no process spawn — only the pure lint and
//! the JSON receipts it emits.

#[path = "../src/schema_lint.rs"]
mod schema_lint;

use schema_lint::{CHECKS, EMPTY_NOTE, SCHEMA, run};
use serde_json::{Value, json};

/// A schema that satisfies the closed-input check.
fn closed_schema() -> Value {
    json!({ "type": "object", "additionalProperties": false })
}

/// Stamp a tool with the byte length of its own input schema, so the
/// advertised-bytes-truth check has a truthful value to compare against.
fn with_truthful_bytes(mut tool: Value) -> Value {
    let len = serde_json::to_string(&tool["inputSchema"])
        .expect("serialize schema")
        .len();
    tool["advertised_bytes"] = json!(len);
    tool
}

#[test]
fn valid_profiles_pass() {
    let ordinary = with_truthful_bytes(json!({
        "name": "read_tool",
        "inputSchema": closed_schema(),
        "destructiveHint": false,
    }));
    let kg_more = with_truthful_bytes(json!({
        "name": "kg_more",
        "inputSchema": {
            "type": "object",
            "additionalProperties": false,
            "properties": { "cursor": { "type": "string" } },
        },
        "args": { "cursor": "next" },
        "destructiveHint": false,
    }));
    let destructive = with_truthful_bytes(json!({
        "name": "write_tool",
        "inputSchema": closed_schema(),
        "destructiveHint": true,
    }));

    let args = json!({
        "destructive": ["write_tool"],
        "profiles": [
            { "name": "first", "tools": [ordinary, kg_more] },
            { "name": "second", "tools": [with_truthful_bytes(json!({
                "name": "read_tool",
                "inputSchema": closed_schema(),
                "destructiveHint": false,
            }))] },
            { "name": "third", "tools": [destructive] },
        ],
    });

    let receipt = run(&args).expect("pass receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "pass");
    assert_eq!(receipt["green"], true);
    assert_eq!(receipt["empty"], false);
    assert_eq!(receipt["profile_count"], 3);
    assert_eq!(receipt["tool_count"], 4);
    assert_eq!(receipt["failures"], json!([]));
    assert_eq!(receipt["checks_run"], json!(CHECKS));
    for row in receipt["profiles"].as_array().expect("profiles") {
        assert_eq!(row["failed"], false, "profile row failed on a clean lint");
    }
    assert!(
        receipt["note"]
            .as_str()
            .is_some_and(|note| note.contains("no unlisted rule is claimed")),
        "pass must not claim unseen rules: {receipt}"
    );

    // Deterministic: the same args yield the same receipt, byte for byte.
    assert_eq!(run(&args).expect("repeat receipt"), receipt);
}

#[test]
fn failing_checks_are_named() {
    let open_input = json!({
        "name": "open_tool",
        "inputSchema": { "type": "object" },
        "destructiveHint": false,
        "advertised_bytes": 0,
    });
    let bare_args = json!({
        "name": "kg_more",
        "inputSchema": closed_schema(),
        "args": "not structured",
        "destructiveHint": false,
        "advertised_bytes": 41,
    });
    let hidden_destructive = json!({
        "name": "hidden_write",
        "inputSchema": closed_schema(),
        "destructiveHint": true,
        "advertised_bytes": 41,
    });
    let wrong_bytes = json!({
        "name": "lying_tool",
        "inputSchema": closed_schema(),
        "destructiveHint": false,
        "advertised_bytes": 1,
    });
    let missing_hint = json!({
        "name": "listed_write",
        "inputSchema": closed_schema(),
        "destructiveHint": false,
        "advertised_bytes": 41,
    });

    // Everything is deliberately wired so each named check has one clear
    // failure and the receipt must report the reason, not a generic refusal.
    let receipt = run(&json!({
        "destructive": ["listed_write"],
        "profiles": [
            {
                "name": "bad",
                "tools": [open_input, bare_args, hidden_destructive, wrong_bytes, missing_hint],
            },
        ],
    }))
    .expect("refusal receipt");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["status"], "refusal");
    assert_eq!(receipt["green"], false);
    assert_eq!(receipt["empty"], false);

    let reasons: Vec<(String, String)> = receipt["failures"]
        .as_array()
        .expect("failures array")
        .iter()
        .map(|failure| {
            (
                failure["check"].as_str().expect("check name").to_string(),
                failure["reason"].as_str().expect("reason name").to_string(),
            )
        })
        .collect();
    assert!(
        reasons.contains(&("closed_inputs".into(), "input_not_closed".into())),
        "open input not named: {reasons:?}"
    );
    assert!(
        reasons.contains(&(
            "honest_destructive".into(),
            "destructive_claim_not_in_honest_set".into()
        )),
        "unlisted destructive claim not named: {reasons:?}"
    );
    assert!(
        reasons.contains(&(
            "honest_destructive".into(),
            "destructive_tool_missing_hint".into()
        )),
        "hidden destructive tool not named: {reasons:?}"
    );
    assert!(
        reasons.contains(&(
            "kg_more_args_structured".into(),
            "kg_more_args_not_structured".into()
        )),
        "bare kg_more args not named: {reasons:?}"
    );
    assert!(
        reasons.contains(&(
            "advertised_bytes_truth".into(),
            "advertised_bytes_mismatch".into()
        )),
        "untruthful byte count not named: {reasons:?}"
    );

    for row in receipt["profiles"].as_array().expect("profiles") {
        assert_eq!(row["failed"], true, "failing profile reported clean");
    }
}

#[test]
fn empty_input_is_honest() {
    for args in [
        json!({}),
        json!({ "profiles": [] }),
        json!({ "profiles": [{ "name": "empty", "tools": [] }] }),
    ] {
        let receipt = run(&args).expect("empty receipt");
        assert_eq!(receipt["schema"], SCHEMA, "{args}");
        assert_eq!(receipt["status"], "empty", "{args}");
        assert_eq!(receipt["empty"], true, "{args}");
        assert_eq!(receipt["green"], false, "{args}: empty must not look green");
        assert_eq!(receipt["tool_count"], 0, "{args}");
        assert_eq!(receipt["failures"], json!([]), "{args}");
        assert_eq!(receipt["note"], json!(EMPTY_NOTE), "{args}");
        assert!(
            receipt["note"]
                .as_str()
                .is_some_and(|note| note.contains("No tools supplied")),
            "{args}: missing honest note: {receipt}"
        );
    }

    // Malformed inputs are named errors, never empty-looking receipts.
    for args in [
        json!([]),
        json!({ "profiles": {} }),
        json!({ "destructive": "write_tool" }),
        json!({ "profiles": [{ "tools": [] }] }),
    ] {
        assert!(run(&args).is_err(), "malformed args accepted: {args}");
    }
}
