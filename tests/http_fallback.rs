//! Receipt tests for the HTTP fallback typing core (MC-01).
//!
//! The module is included by path so this suite compiles and runs
//! standalone before the CLI wiring lands. Once `http_fallback` is
//! exported from the library, this file can switch to
//! `use memnoth::http_fallback::…` without changing a test body. Every
//! test reads the receipt returned by `entry` and by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/http_fallback.rs"]
mod http_fallback;

use http_fallback::{SCHEMA, Value, entry, run};

fn text<'a>(value: &'a Value, field: &str) -> &'a str {
    value
        .get(field)
        .and_then(Value::as_str)
        .expect("field must be a string")
}

fn flag(value: &Value, field: &str) -> bool {
    value
        .get(field)
        .and_then(Value::as_bool)
        .expect("field must be a boolean")
}

fn args(kind: &str, transport: &str, scope: &str) -> Value {
    Value::object(vec![
        ("kind".to_string(), Value::text(kind)),
        ("transport".to_string(), Value::text(transport)),
        ("scope".to_string(), Value::text(scope)),
    ])
}

/// A stdio entry is typed `stdio`, resolves in its scope, and carries
/// its kind through unchanged.
#[test]
fn stdio_transport_typed_stdio() {
    let receipt = entry("example-server", "stdio", "local").expect("a stdio entry must be typed");
    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(text(&receipt, "status"), "accepted");
    assert!(flag(&receipt, "ok"));
    assert!(flag(&receipt, "accepted"));
    assert!(!flag(&receipt, "refused"));
    assert_eq!(text(&receipt, "type"), "stdio");
    assert_eq!(text(&receipt, "transport"), "stdio");
    assert_eq!(text(&receipt, "kind"), "example-server");
    assert_eq!(text(&receipt, "scope"), "local");
    let nested = receipt.get("entry").expect("receipt carries the entry");
    assert_eq!(text(nested, "type"), "stdio");
    assert_eq!(text(nested, "scope"), "local");

    let receipt =
        run(&args("example-server", "stdio", "local")).expect("run must produce a receipt");
    assert_eq!(text(&receipt, "status"), "accepted");
    assert_eq!(text(&receipt, "type"), "stdio");
    assert_eq!(text(&receipt, "scope"), "local");
}

/// An http entry is typed `http` — the fallback form — and its kind is
/// echoed verbatim, spaces and all, because kind is data only.
#[test]
fn http_transport_typed_http() {
    let receipt = entry("example server", "http", "project").expect("an http entry must be typed");
    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(text(&receipt, "status"), "accepted");
    assert!(flag(&receipt, "ok"));
    assert!(flag(&receipt, "accepted"));
    assert!(!flag(&receipt, "refused"));
    assert_eq!(text(&receipt, "type"), "http");
    assert_eq!(text(&receipt, "transport"), "http");
    assert_eq!(text(&receipt, "kind"), "example server");
    assert_eq!(text(&receipt, "scope"), "project");
    let nested = receipt.get("entry").expect("receipt carries the entry");
    assert_eq!(text(nested, "type"), "http");
    assert_eq!(text(nested, "kind"), "example server");

    let receipt = run(&args("example server", "http", "user")).expect("run must produce a receipt");
    assert_eq!(text(&receipt, "status"), "accepted");
    assert_eq!(text(&receipt, "type"), "http");
    assert_eq!(text(&receipt, "scope"), "user");
}

/// A scope outside `local`, `project`, and `user` is refused, and the
/// refusal names the scope — in `entry`'s error and in `run`'s receipt
/// alike. An unrecognized transport is refused by name the same way.
#[test]
fn bad_scope_refused_naming_scope() {
    let error =
        entry("example-server", "stdio", "global").expect_err("an unknown scope must be refused");
    assert!(
        error.contains("global"),
        "the refusal must name the refused scope: {error}"
    );

    let receipt =
        run(&args("example-server", "stdio", "global")).expect("run must produce a receipt");
    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(text(&receipt, "status"), "refused");
    assert!(!flag(&receipt, "ok"));
    assert!(!flag(&receipt, "accepted"));
    assert!(flag(&receipt, "refused"));
    assert_eq!(text(&receipt, "scope"), "global");
    let reason = text(&receipt, "reason");
    assert!(
        reason.contains("global"),
        "the refusal must name the refused scope: {reason}"
    );

    let error = entry("example-server", "websocket", "local")
        .expect_err("an unknown transport must be refused");
    assert!(
        error.contains("websocket"),
        "the refusal must name the refused transport: {error}"
    );
}
