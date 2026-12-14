//! HA-52 — receipt tests for the LSP tools callable core.
//!
//! Three receipts: diagnostics are filtered to the error rows, a
//! definition is found by exact name (and honestly absent when no row
//! carries that name), and an unknown method is refused by name. The
//! module is included by path so this test needs no `lib.rs` wiring and
//! compiles on its own with plain `rustc --test`.

#[path = "../src/lsp_tools.rs"]
mod lsp_tools;

use lsp_tools::Value;

fn rows_arg(rows: &[&str]) -> Value {
    Value::Arr(
        rows.iter()
            .map(|row| Value::Str((*row).to_string()))
            .collect(),
    )
}

fn symbols_arg(symbols: &[(&str, &str, &str)]) -> Value {
    Value::Arr(
        symbols
            .iter()
            .map(|(name, kind, detail)| {
                Value::Arr(vec![
                    Value::Str((*name).to_string()),
                    Value::Str((*kind).to_string()),
                    Value::Str((*detail).to_string()),
                ])
            })
            .collect(),
    )
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_arr)
        .expect("rows array")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[test]
fn diagnostics_filtered_to_error_rows() {
    let rows: Vec<String> = [
        "error: missing value",
        "warning: unused import",
        "Error: bad shape",
        "note: all quiet",
    ]
    .iter()
    .map(|row| (*row).to_string())
    .collect();
    assert_eq!(
        lsp_tools::diagnostics(&rows),
        vec![
            "error: missing value".to_string(),
            "Error: bad shape".to_string()
        ]
    );

    // The same filter through `run`, over plain string rows.
    let receipt = lsp_tools::run(&Value::obj([
        ("method", Value::Str("diagnostics".to_string())),
        ("rows", rows_arg(&["error: one", "warning: two", "ok"])),
    ]))
    .expect("diagnostics receipts");
    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-lsp-tools/1")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("method").and_then(Value::as_str),
        Some("diagnostics")
    );
    assert_eq!(strings(receipt.get("rows")), vec!["error: one".to_string()]);
    assert_eq!(receipt.get("count").and_then(Value::as_u64), Some(1));

    // Through `call`, the error-kind symbol rows only.
    let symbols: Vec<(String, String, String)> = [
        ("parse_config", "error", "src/config.rs:10 missing value"),
        ("unused_import", "warning", "src/config.rs:3 unused"),
        ("main", "function", "src/main.rs:5"),
    ]
    .iter()
    .map(|(name, kind, detail)| {
        (
            (*name).to_string(),
            (*kind).to_string(),
            (*detail).to_string(),
        )
    })
    .collect();
    let receipt = lsp_tools::call("diagnostics", &symbols);
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        strings(receipt.get("rows")),
        vec!["parse_config: src/config.rs:10 missing value".to_string()]
    );
}

#[test]
fn definition_found_first_exact_match() {
    let pairs: Vec<(String, String)> = [
        ("parse_config", "src/config.rs:10"),
        ("parse_config", "src/config.rs:99"),
        ("parse_partial", "src/config.rs:20"),
    ]
    .iter()
    .map(|(name, detail)| ((*name).to_string(), (*detail).to_string()))
    .collect();
    assert_eq!(
        lsp_tools::definition(&pairs, "parse_config"),
        Some("src/config.rs:10".to_string()),
        "the first exact-name row wins"
    );
    assert_eq!(
        lsp_tools::definition(&pairs, "parse"),
        None,
        "a prefix is not an exact name"
    );
    assert_eq!(lsp_tools::definition(&pairs, "missing"), None);

    // The same answer through `run`, with the term as a separate field.
    let receipt = lsp_tools::run(&Value::obj([
        ("method", Value::Str("definition".to_string())),
        ("term", Value::Str("parse_config".to_string())),
        (
            "symbols",
            symbols_arg(&[
                ("parse_config", "function", "src/config.rs:10"),
                ("main", "function", "src/main.rs:5"),
            ]),
        ),
    ]))
    .expect("definition receipts");
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("definition").and_then(Value::as_str),
        Some("src/config.rs:10")
    );
    assert_eq!(
        strings(receipt.get("rows")),
        vec!["src/config.rs:10".to_string()]
    );

    // No exact-name row: an honest none, not an error and not a hit.
    let receipt = lsp_tools::run(&Value::obj([
        ("method", Value::Str("definition".to_string())),
        ("term", Value::Str("missing".to_string())),
        (
            "symbols",
            symbols_arg(&[("parse_config", "function", "src/config.rs:10")]),
        ),
    ]))
    .expect("a missing definition still receipts");
    assert_eq!(receipt.get("definition"), Some(&Value::Null));
    assert!(strings(receipt.get("rows")).is_empty());
    assert_eq!(receipt.get("count").and_then(Value::as_u64), Some(0));
}

#[test]
fn unknown_method_refused_by_name() {
    let error = lsp_tools::run(&Value::obj([
        ("method", Value::Str("hover".to_string())),
        ("rows", rows_arg(&["error: one"])),
    ]))
    .expect_err("an unknown method must be refused");
    assert!(
        error.contains("hover"),
        "the refusal names the method: {}",
        error
    );

    // `call` has no `Err` channel, so it encodes the same refusal.
    let symbols: Vec<(String, String, String)> = vec![(
        "main".to_string(),
        "function".to_string(),
        "src/main.rs:5".to_string(),
    )];
    let receipt = lsp_tools::call("hover", &symbols);
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));
    assert_eq!(receipt.get("method").and_then(Value::as_str), Some("hover"));
    let error = receipt
        .get("error")
        .and_then(Value::as_str)
        .expect("error string");
    assert!(error.contains("hover"), "the refusal names it: {}", error);
    assert!(
        receipt.to_json().contains("hover"),
        "the refusal is in the rendered receipt"
    );
    assert!(strings(receipt.get("rows")).is_empty());

    // A missing method is refused too, naming the missing field.
    let error = lsp_tools::run(&Value::obj([("rows", rows_arg(&["error: one"]))]))
        .expect_err("a method-less call must be refused");
    assert!(error.contains("method"), "{}", error);
}
