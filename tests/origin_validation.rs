//! MC-12 — receipt tests for the Origin validation core (`mn-origin/1`).
//!
//! Three receipts: an exactly allowed loopback origin passes, a missing
//! origin is refused, and a foreign (rebinding) origin is refused by name.
//! The module is included by path so this test needs no `lib.rs` wiring and
//! compiles on its own with plain `rustc --test`; the exact one-line wiring
//! diff is reported separately for the parent session. Each test inspects
//! the receipt JSON returned by `check_origin`/`run`, never an internal
//! counter.

#[path = "../src/origin_validation.rs"]
mod origin_validation;

use origin_validation as ov;
use origin_validation::Value;

/// The exact loopback origins a server on port 8788 would pass in.
const LOOPBACK: &[&str] = &[
    "http://127.0.0.1:8788",
    "http://localhost:8788",
    "http://[::1]:8788",
];

fn allowed_value() -> Value {
    Value::Arr(
        LOOPBACK
            .iter()
            .map(|entry| Value::Str((*entry).to_string()))
            .collect(),
    )
}

#[test]
fn allowed_origin_passes() {
    // Every entry on the exact loopback list passes, byte for byte.
    for origin in LOOPBACK {
        assert_eq!(ov::check_origin(Some(origin), LOOPBACK), Ok(()), "{origin}");
    }

    let receipt = ov::run(&Value::obj([
        ("origin", Value::Str("http://127.0.0.1:8788".to_string())),
        ("allowed", allowed_value()),
    ]))
    .expect("a well-formed allowed origin must be accepted");

    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-origin/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("origin").and_then(Value::as_str),
        Some("http://127.0.0.1:8788")
    );
    assert_eq!(
        receipt.get("reason").and_then(Value::as_str),
        Some("allowed")
    );
    assert_eq!(
        receipt.get("allowed").and_then(Value::as_arr),
        Some(allowed_value().as_arr().expect("allowed array"))
    );

    // With no list supplied, the default exact loopback origins apply.
    let by_default = ov::run(&Value::obj([(
        "origin",
        Value::Str("http://localhost".to_string()),
    )]))
    .expect("a default loopback origin must be accepted");
    assert_eq!(by_default.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        by_default.get("allowed").and_then(Value::as_arr),
        Some(
            ov::DEFAULT_ALLOWED_ORIGINS
                .iter()
                .map(|entry| Value::Str((*entry).to_string()))
                .collect::<Vec<Value>>()
                .as_slice()
        )
    );
}

#[test]
fn missing_origin_refused() {
    for missing in [None, Some(""), Some("   ")] {
        let error = ov::check_origin(missing, LOOPBACK).unwrap_err();
        assert!(
            error.contains("missing_origin"),
            "expected a named missing refusal, got: {error}"
        );
    }

    // No Origin field at all, and an explicit null, are the same refusal on
    // the receipt: `ok: false`, no origin echoed, the reason named.
    for args in [
        Value::obj([("allowed", allowed_value())]),
        Value::obj([("origin", Value::Null), ("allowed", allowed_value())]),
    ] {
        let receipt = ov::run(&args).expect("a missing origin must still receipt");
        assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));
        assert_eq!(receipt.get("origin"), Some(&Value::Null));
        let reason = receipt
            .get("reason")
            .and_then(Value::as_str)
            .expect("reason string");
        assert!(
            reason.contains("missing_origin"),
            "expected a named missing refusal, got: {reason}"
        );
    }
}

#[test]
fn foreign_origin_refused_by_name() {
    let foreign = "https://evil.example";
    let error = ov::check_origin(Some(foreign), LOOPBACK).unwrap_err();
    assert!(
        error.contains("cross_origin"),
        "expected a named cross-origin refusal, got: {error}"
    );
    // Refused by name: the offending origin appears verbatim in the reason.
    assert!(
        error.contains(foreign),
        "expected the foreign origin named in: {error}"
    );

    // Near-misses of an allowed loopback origin are foreign, not allowed:
    // a suffix host, userinfo smuggling, a trailing slash, the wrong port,
    // and the opaque serialized origin all fail the exact match.
    for refused in [
        "http://127.0.0.1:8788.evil.example",
        "http://localhost:8788@evil.example",
        "http://127.0.0.1:8788/",
        "http://127.0.0.1:9999",
        "null",
    ] {
        let error = ov::check_origin(Some(refused), LOOPBACK).unwrap_err();
        assert!(
            error.contains("cross_origin"),
            "{refused}: expected a cross-origin refusal, got: {error}"
        );
        assert!(
            error.contains(refused),
            "{refused}: expected the origin named in: {error}"
        );
    }

    let receipt = ov::run(&Value::obj([
        ("origin", Value::Str(foreign.to_string())),
        ("allowed", allowed_value()),
    ]))
    .expect("a foreign origin must still receipt");
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));
    assert_eq!(receipt.get("origin").and_then(Value::as_str), Some(foreign));
    let reason = receipt
        .get("reason")
        .and_then(Value::as_str)
        .expect("reason string");
    assert!(reason.contains("cross_origin"), "{reason}");
    assert!(reason.contains(foreign), "{reason}");
    // The refusal reaches a log rendering unchanged.
    assert!(
        receipt.to_json().contains(foreign),
        "foreign origin not named in receipt"
    );
}
