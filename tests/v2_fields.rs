//! MC-03 — receipt tests for the V2 fields emission core (`mn-v2-fields/1`).
//!
//! Three receipts: the exact emitted lines, a literal secret refused by
//! key, and an empty protocol refused. The module is included by path so
//! this test needs no `lib.rs` wiring and compiles on its own with plain
//! `rustc --test`; the exact one-line wiring diff is reported separately
//! for the parent session. Each test inspects the emitted text or the
//! receipt returned by `emit`/`run`, never an internal counter.

#[path = "../src/v2_fields.rs"]
mod v2_fields;

use v2_fields as vf;
use v2_fields::{Fields, Value};

/// An array of strings, for `run` inputs.
fn str_list(items: &[&str]) -> Value {
    Value::Arr(
        items
            .iter()
            .map(|item| Value::Str((*item).to_string()))
            .collect(),
    )
}

/// The valid field set shared by the receipts.
fn valid_fields() -> Fields {
    Fields {
        timeout_ms: 1500,
        protocol: "stdio".to_string(),
        cwd: "/work".to_string(),
        disabled: vec!["alpha".to_string(), "beta".to_string()],
        env_refs: vec!["API_KEY={env:MN_API_KEY}".to_string()],
    }
}

#[test]
fn emit_exact_lines() {
    let expected = "timeout=1500\nprotocol=stdio\ncwd=/work\ndisabled=alpha,beta\nenv=API_KEY={env:MN_API_KEY}";
    assert_eq!(
        vf::emit(&valid_fields()).expect("valid fields must emit"),
        expected
    );

    // The same fields through `run` receipt the exact lines.
    let receipt = vf::run(&Value::obj([
        ("timeout_ms", Value::Num(1500)),
        ("protocol", Value::Str("stdio".to_string())),
        ("cwd", Value::Str("/work".to_string())),
        ("disabled", str_list(&["alpha", "beta"])),
        ("env_refs", str_list(&["API_KEY={env:MN_API_KEY}"])),
    ]))
    .expect("valid input must receipt");
    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-v2-fields/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(receipt.get("text").and_then(Value::as_str), Some(expected));
    assert_eq!(
        receipt
            .get("lines")
            .and_then(Value::as_arr)
            .map(|lines| lines.len()),
        Some(5)
    );
    assert_eq!(
        receipt.get("timeout_ms").and_then(Value::as_u64),
        Some(1500)
    );
    let rendered = receipt.to_json();
    assert!(
        rendered.contains("mn-v2-fields/1"),
        "schema lost: {rendered}"
    );
    assert!(rendered.contains("1500"), "timeout lost: {rendered}");
}

#[test]
fn literal_secret_refused_by_key() {
    let mut fields = valid_fields();
    fields.env_refs = vec!["API_KEY=literal-secret-value".to_string()];

    let err = vf::emit(&fields).expect_err("a literal secret must be refused");
    assert!(err.contains("API_KEY"), "error must name the key: {err}");
    assert!(
        !err.contains("literal-secret-value"),
        "literal leaked: {err}"
    );

    // Through `run`, the same refusal names the key and nothing else.
    let err = vf::run(&Value::obj([
        ("timeout_ms", Value::Num(1500)),
        ("protocol", Value::Str("stdio".to_string())),
        ("cwd", Value::Str("/work".to_string())),
        ("disabled", str_list(&["alpha", "beta"])),
        ("env_refs", str_list(&["API_KEY=literal-secret-value"])),
    ]))
    .expect_err("a literal secret must be refused by run");
    assert!(err.contains("API_KEY"), "error must name the key: {err}");
    assert!(
        !err.contains("literal-secret-value"),
        "literal leaked: {err}"
    );
}

#[test]
fn empty_protocol_refused() {
    let mut fields = valid_fields();
    fields.protocol = String::new();

    let err = vf::emit(&fields).expect_err("an empty protocol must be refused");
    assert!(err.contains("protocol"), "error must name protocol: {err}");

    // Whitespace-only is empty too.
    let mut blank = fields.clone();
    blank.protocol = "  ".to_string();
    let err = vf::emit(&blank).expect_err("a blank protocol must be refused");
    assert!(err.contains("protocol"), "error must name protocol: {err}");

    // Through `run`, a null protocol is empty and refused the same way.
    let err = vf::run(&Value::obj([
        ("protocol", Value::Null),
        ("cwd", Value::Str("/work".to_string())),
    ]))
    .expect_err("a null protocol must be refused by run");
    assert!(err.contains("protocol"), "error must name protocol: {err}");
}
