//! F15 — receipt tests for the breaking-change oracle.
//!
//! A verdict is not a gate until it has an exit code and a receipt a host can
//! audit row by row. These tests assert both: a removal is breaking with exit
//! 2 and names the removed capability, additions pass with exit 0, and absent
//! or malformed evidence is unknown with exit 5 rather than a quiet pass.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/breaking_oracle.rs` as well as under `cargo test`; no
//! existing crate file is modified by this suite.

#[allow(dead_code)]
#[path = "../src/breaking_oracle.rs"]
mod breaking_oracle;

use breaking_oracle::{Value, classify, exit_code, field, run};

fn args(before: &str, after: &str) -> Value {
    Value::Obj(vec![
        ("before".to_owned(), Value::Str(before.to_owned())),
        ("after".to_owned(), Value::Str(after.to_owned())),
    ])
}

fn field_str<'a>(receipt: &'a Value, key: &str) -> &'a str {
    match field(receipt, key) {
        Some(Value::Str(value)) => value,
        other => panic!("receipt field {key} is not a string: {other:?}"),
    }
}

fn field_num(receipt: &Value, key: &str) -> u64 {
    match field(receipt, key) {
        Some(Value::Num(value)) => *value,
        other => panic!("receipt field {key} is not a number: {other:?}"),
    }
}

fn field_arr<'a>(receipt: &'a Value, key: &str) -> &'a [Value] {
    match field(receipt, key) {
        Some(Value::Arr(values)) => values,
        other => panic!("receipt field {key} is not an array: {other:?}"),
    }
}

#[test]
fn removed_capability_is_breaking() {
    let before = "vault search\nkg status:command\nmcp tools\n# ignored";
    let after = "vault search\nmcp tools\nvault export";

    assert_eq!(
        classify(before, after),
        breaking_oracle::Verdict::Breaking,
        "a public capability that disappears is a break"
    );

    let receipt = run(&args(before, after)).expect("breaking receipt");
    assert_eq!(field_str(&receipt, "verdict"), "breaking");
    assert_eq!(field_str(&receipt, "reason"), "removed_capability");
    assert_eq!(field_num(&receipt, "exit_code"), 2);

    let removed = field_arr(&receipt, "removed");
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0], Value::Str("kg status".to_owned()));
    let added = field_arr(&receipt, "added");
    assert_eq!(added.len(), 1);
    assert_eq!(added[0], Value::Str("vault export".to_owned()));
    assert!(field_arr(&receipt, "changed").is_empty());

    // A declared shape that changes is breaking too, even though the name lives.
    let reshaped = "vault search\nkg status:command";
    let reshaped_after = "vault search\nkg status:verb";
    assert_eq!(
        classify(reshaped, reshaped_after),
        breaking_oracle::Verdict::Breaking
    );
    let shaped_receipt = run(&args(reshaped, reshaped_after)).expect("shape receipt");
    assert_eq!(field_str(&shaped_receipt, "reason"), "shape_changed");
    assert_eq!(field_num(&shaped_receipt, "exit_code"), 2);
}

#[test]
fn additions_only_pass() {
    let before = "vault search\nmcp tools";
    let after = "vault search\nmcp tools\nkg status\nvault export";

    assert_eq!(
        classify(before, after),
        breaking_oracle::Verdict::NonBreaking,
        "adding capabilities cannot break an existing consumer"
    );
    assert_eq!(
        classify(before, before),
        breaking_oracle::Verdict::NonBreaking,
        "an unchanged surface passes"
    );

    let receipt = run(&args(before, after)).expect("passing receipt");
    assert_eq!(field_str(&receipt, "verdict"), "non-breaking");
    assert_eq!(field_str(&receipt, "reason"), "additions_only");
    assert_eq!(field_num(&receipt, "exit_code"), 0);
    assert!(field_arr(&receipt, "removed").is_empty());
    assert!(field_arr(&receipt, "changed").is_empty());
    let added = field_arr(&receipt, "added");
    assert_eq!(added.len(), 2);
    assert_eq!(added[0], Value::Str("kg status".to_owned()));
    assert_eq!(added[1], Value::Str("vault export".to_owned()));
}

#[test]
fn unknown_fails_closed_with_exit_five() {
    use breaking_oracle::Verdict::Unknown;

    assert_eq!(classify("", ""), Unknown, "no evidence is not a pass");
    assert_eq!(
        classify("a:b:c", "a"),
        Unknown,
        "a second colon is malformed"
    );
    assert_eq!(
        classify("a\na", "a"),
        Unknown,
        "duplicate names are ambiguous"
    );

    let receipt = run(&args("", "")).expect("an unknown change still gets a receipt");
    assert_eq!(field_str(&receipt, "verdict"), "unknown");
    assert_eq!(field_str(&receipt, "reason"), "no_evidence");
    assert_eq!(field_num(&receipt, "exit_code"), 5);
    assert_eq!(exit_code(&Unknown), 5);

    let malformed = run(&args("a:b:c", "a")).expect("malformed evidence is not an IO error");
    assert_eq!(field_str(&malformed, "verdict"), "unknown");
    assert_eq!(field_str(&malformed, "reason"), "malformed_evidence");
    assert_eq!(field_num(&malformed, "exit_code"), 5);
    assert!(
        receipt.to_json_string().contains("\"exit_code\":5"),
        "the embedded code must travel with the receipt"
    );

    // Bad argument shape is a real error, distinct from an unknown verdict.
    assert!(
        run(&Value::Obj(vec![(
            "before".to_owned(),
            Value::Str("a".to_owned())
        )]))
        .is_err(),
        "a missing after string must be an error"
    );
}
