//! Wave-6 F109 — three receipt tests for the governed-tier decision core:
//! one defaults table yields one verdict across every surface on a pass, an
//! unknown tier or verdict is refused by name with no receipt, and an empty
//! surface set or undeclared tier is reported honestly rather than guessed.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Every test reads receipt fields directly.

#[allow(dead_code)]
#[path = "../src/approval_tiers_core.rs"]
mod approval_tiers_core;

use approval_tiers_core::{SCHEMA, Value, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}' in {value:?}")),
        _ => panic!("expected an object, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {value:?}"),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn defaults() -> Value {
    Value::Obj(vec![
        ("T0".to_owned(), text("deny")),
        ("T1".to_owned(), text("allow")),
        ("T2".to_owned(), text("ask")),
        ("T3".to_owned(), text("gated")),
    ])
}

#[test]
fn one_defaults_table_gives_one_verdict_across_surfaces() {
    let received = run(&Value::Obj(vec![
        ("tier".to_owned(), text("T2")),
        ("defaults".to_owned(), defaults()),
    ]))
    .expect("governed-tier receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-governed-tiers/1");
    assert_eq!(as_str(field(&received, "tier")), "T2");
    assert_eq!(as_str(field(&received, "verdict")), "ask");
    assert_eq!(as_num(field(&received, "surfaces_checked")), 4);
    assert!(as_bool(field(&received, "consistent")));
    assert_eq!(as_str(field(&received, "status")), "decided");

    let rows = as_arr(field(&received, "rows"));
    assert_eq!(rows.len(), 4);
    let surfaces: Vec<&str> = rows
        .iter()
        .map(|row| as_str(field(row, "surface")))
        .collect();
    assert_eq!(surfaces, ["cli", "cloud", "mcp", "tui"]);
    for row in rows {
        assert_eq!(as_str(field(row, "verdict")), "ask");
    }

    let subset = run(&Value::Obj(vec![
        ("tier".to_owned(), text("T2")),
        ("defaults".to_owned(), defaults()),
        (
            "surfaces".to_owned(),
            Value::Arr(vec![text("cloud"), text("cli")]),
        ),
    ]))
    .expect("subset receipt");
    assert_eq!(as_str(field(&subset, "verdict")), "ask");
    assert_eq!(as_num(field(&subset, "surfaces_checked")), 2);
    for row in as_arr(field(&subset, "rows")) {
        assert_eq!(as_str(field(row, "verdict")), "ask");
    }
}

#[test]
fn unknown_tier_and_verdict_are_refused_by_name() {
    let error = run(&Value::Obj(vec![("tier".to_owned(), text("T4"))]))
        .expect_err("an unknown tier emits no receipt");
    assert!(error.contains("unknown tier 'T4'"), "{error}");

    let error = run(&Value::Obj(vec![
        ("tier".to_owned(), text("T0")),
        (
            "defaults".to_owned(),
            Value::Obj(vec![("T0".to_owned(), text("maybe"))]),
        ),
    ]))
    .expect_err("an unknown verdict emits no receipt");
    assert!(error.contains("unknown verdict 'maybe'"), "{error}");

    let error = run(&Value::Obj(vec![
        ("tier".to_owned(), text("T0")),
        ("surfaces".to_owned(), Value::Arr(vec![text("browser")])),
    ]))
    .expect_err("an unknown surface emits no receipt");
    assert!(error.contains("unknown surface 'browser'"), "{error}");
}

#[test]
fn empty_surfaces_and_undeclared_tier_report_no_verdict() {
    let received = run(&Value::Obj(vec![
        ("tier".to_owned(), text("T1")),
        ("defaults".to_owned(), defaults()),
        ("surfaces".to_owned(), Value::Arr(vec![])),
    ]))
    .expect("empty-surface receipt");

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_str(field(&received, "verdict")), "allow");
    assert_eq!(as_num(field(&received, "surfaces_checked")), 0);
    assert!(as_arr(field(&received, "rows")).is_empty());
    assert_eq!(as_str(field(&received, "status")), "no surfaces");

    let unset =
        run(&Value::Obj(vec![("tier".to_owned(), text("T3"))])).expect("undeclared-tier receipt");
    assert_eq!(*field(&unset, "verdict"), Value::Null);
    assert_eq!(as_str(field(&unset, "status")), "unset");
    for row in as_arr(field(&unset, "rows")) {
        assert_eq!(*field(row, "verdict"), Value::Null);
    }
}
