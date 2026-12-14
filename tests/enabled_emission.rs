//! MC-10 — receipt tests for the enabled/timeout emission core.
//!
//! Three receipts: a direct kind emits the exact plain lines, a disabled
//! kind is honoured as `enabled: false`, and a snippet-only kind is
//! labelled `snippet-only:` on every line. The module is included by
//! path so this suite compiles and runs on its own with plain `rustc`;
//! the exact one-line `lib.rs` wiring diff is reported separately for
//! the parent session. Each test inspects the emitted text and the
//! receipt returned by `emit`/`run`, never an internal counter.

#[path = "../src/enabled_emission.rs"]
mod enabled_emission;

use enabled_emission::{Emit, SCHEMA, Value, emit, run};

fn request(kind: &str, enabled: bool, timeout_ms: u64, direct: bool) -> Emit {
    Emit {
        kind: kind.to_string(),
        enabled,
        timeout_ms,
        direct,
    }
}

/// A direct kind emits the exact plain lines: `enabled: true`, then
/// `timeout: <ms>`. An empty `kind` is refused by name first.
#[test]
fn direct_emit_exact() {
    let empty = emit(&request("", true, 45_000, true)).expect_err("an empty kind must be refused");
    assert!(
        empty.contains("kind"),
        "the refusal must name kind: {empty}"
    );

    let emitted =
        emit(&request("timer", true, 45_000, true)).expect("a direct emit must produce its lines");
    assert_eq!(emitted, "enabled: true\ntimeout: 45000\n");

    let receipt = run(&Value::obj([
        ("kind", Value::Str("timer".to_string())),
        ("enabled", Value::Bool(true)),
        ("timeout_ms", Value::Num(45_000)),
        ("direct", Value::Bool(true)),
    ]))
    .expect("a direct run must produce a receipt");
    assert_eq!(receipt.get("schema").and_then(Value::as_str), Some(SCHEMA));
    assert_eq!(receipt.get("kind").and_then(Value::as_str), Some("timer"));
    assert_eq!(receipt.get("enabled").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("timeout_ms").and_then(Value::as_u64),
        Some(45_000)
    );
    assert_eq!(receipt.get("direct").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("snippet_only").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        receipt.get("emitted").and_then(Value::as_str),
        Some("enabled: true\ntimeout: 45000\n")
    );
}

/// A disabled kind is honoured: `enabled: false` is emitted as `false`
/// and the timeout line still appears, never coerced or dropped.
#[test]
fn disabled_honoured_false() {
    let emitted = emit(&request("timer", false, 12_000, true))
        .expect("a disabled direct emit must produce its lines");
    assert_eq!(emitted, "enabled: false\ntimeout: 12000\n");

    let receipt = run(&Value::obj([
        ("kind", Value::Str("timer".to_string())),
        ("enabled", Value::Bool(false)),
        ("timeout_ms", Value::Num(12_000)),
        ("direct", Value::Bool(true)),
    ]))
    .expect("a disabled run must produce a receipt");
    assert_eq!(receipt.get("enabled").and_then(Value::as_bool), Some(false));
    assert_eq!(
        receipt.get("emitted").and_then(Value::as_str),
        Some("enabled: false\ntimeout: 12000\n")
    );
}

/// A snippet-only kind is labelled: every emitted line carries the
/// `snippet-only:` prefix, so the text can never be mistaken for a
/// direct registration.
#[test]
fn snippet_only_labelled() {
    let emitted = emit(&request("timer", true, 8_000, false))
        .expect("a snippet-only emit must produce its lines");
    assert_eq!(
        emitted,
        "snippet-only: enabled: true\nsnippet-only: timeout: 8000\n"
    );

    let receipt = run(&Value::obj([
        ("kind", Value::Str("timer".to_string())),
        ("enabled", Value::Bool(true)),
        ("timeout_ms", Value::Num(8_000)),
        ("direct", Value::Bool(false)),
    ]))
    .expect("a snippet-only run must produce a receipt");
    assert_eq!(receipt.get("direct").and_then(Value::as_bool), Some(false));
    assert_eq!(
        receipt.get("snippet_only").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        receipt.get("emitted").and_then(Value::as_str),
        Some("snippet-only: enabled: true\nsnippet-only: timeout: 8000\n")
    );
    let rendered = receipt.to_json();
    assert!(
        rendered.contains("\"snippet_only\":true"),
        "rendered receipt must label the snippet: {rendered}"
    );
}
