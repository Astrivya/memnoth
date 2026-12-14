//! MC-22 receipt tests for the transports-deep routing-header decode core.
//!
//! The module is included by source path so these tests grade the same code
//! that will be declared in `lib.rs`, and so they run standalone with plain
//! `rustc --test`. The core requires `Mcp-Method` and `Mcp-Name`, matches
//! header keys case-insensitively, and refuses a missing or mismatched
//! header by name.

#[path = "../src/routing_headers.rs"]
#[allow(dead_code)]
mod routing_headers;

use routing_headers::{Value, decode, run};

fn headers(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect()
}

/// Matching routing headers decode to the `(method, name)` pair, with header
/// keys matched case-insensitively, and the CLI entry point returns the
/// same pair as a receipt.
#[test]
fn matching_headers_decode() {
    let pairs = headers(&[("mcp-method", "tools/call"), ("MCP-NAME", "mem_search")]);

    let decoded = decode(&pairs, "tools/call").unwrap();
    assert_eq!(
        decoded,
        ("tools/call".to_string(), "mem_search".to_string())
    );

    let args = Value::obj([
        (
            "headers",
            Value::Arr(vec![
                Value::obj([
                    ("name", Value::Str("Mcp-Method".to_string())),
                    ("value", Value::Str("tools/call".to_string())),
                ]),
                Value::obj([
                    ("name", Value::Str("Mcp-Name".to_string())),
                    ("value", Value::Str("mem_search".to_string())),
                ]),
            ]),
        ),
        ("expected_method", Value::Str("tools/call".to_string())),
    ]);
    let receipt = run(&args).unwrap();
    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-routing-headers/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("method").and_then(Value::as_str),
        Some("tools/call")
    );
    assert_eq!(
        receipt.get("expected_method").and_then(Value::as_str),
        Some("tools/call")
    );
    assert_eq!(
        receipt.get("name").and_then(Value::as_str),
        Some("mem_search")
    );
}

/// A missing routing header is refused by name — `Mcp-Name` here — rather
/// than defaulted, from both the core and the CLI entry point.
#[test]
fn missing_header_refused_by_name() {
    let pairs = headers(&[("Mcp-Method", "tools/call")]);

    let error = decode(&pairs, "tools/call").unwrap_err();
    assert!(
        error.contains("missing Mcp-Name"),
        "the refusal must name the missing header: {error}"
    );

    let args = Value::obj([
        (
            "headers",
            Value::Arr(vec![Value::Arr(vec![
                Value::Str("Mcp-Method".to_string()),
                Value::Str("tools/call".to_string()),
            ])]),
        ),
        ("expected_method", Value::Str("tools/call".to_string())),
    ]);
    let error = run(&args).unwrap_err();
    assert!(
        error.contains("missing Mcp-Name"),
        "the refusal must name the missing header: {error}"
    );
}

/// A decoded method that disagrees with the expected method is refused as a
/// named mismatch carrying both values.
#[test]
fn mismatched_method_refused() {
    let pairs = headers(&[("Mcp-Method", "tools/list"), ("Mcp-Name", "mem_search")]);

    let error = decode(&pairs, "tools/call").unwrap_err();
    assert!(
        error.contains("mismatch"),
        "the refusal must name the mismatch: {error}"
    );
    assert!(
        error.contains("tools/list") && error.contains("tools/call"),
        "the refusal must name the header and expected methods: {error}"
    );

    let args = Value::obj([
        ("Mcp-Method", Value::Str("tools/list".to_string())),
        ("Mcp-Name", Value::Str("mem_search".to_string())),
        ("expected_method", Value::Str("tools/call".to_string())),
    ]);
    let error = run(&args).unwrap_err();
    assert!(
        error.contains("mismatch"),
        "the refusal must name the mismatch: {error}"
    );
}
