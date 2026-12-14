//! MC-04 receipts: the emitted object carries an explicit stdio type with
//! the exact command/args shape, env references survive verbatim in
//! canonical form, and a literal secret is refused by key name.
//!
//! The module is included by source path so this suite compiles and runs
//! before any library wiring lands, and so the same file compiles inside
//! the crate. Each test inspects the emitted string or the receipt `run`
//! returns, never an internal counter.

#[path = "../src/omp_config.rs"]
mod omp_config;

use omp_config::{SCHEMA, STDIO_TYPE, Value, emit, run};

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

fn str_array(parts: &[&str]) -> Value {
    Value::Arr(strings(parts).into_iter().map(Value::Str).collect())
}

fn names(receipt: &Value, field: &str) -> Vec<String> {
    receipt
        .get(field)
        .and_then(Value::as_arr)
        .expect("receipt name array")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

#[test]
fn emit_exact_shape_with_explicit_stdio_type() {
    let emitted = emit(
        "memnoth",
        &strings(&["memnoth-mcp", "serve", "--stdio"]),
        &[],
    )
    .expect("a plain argv emits");
    assert_eq!(
        emitted,
        r#"{"memnoth":{"type":"stdio","command":"memnoth-mcp","args":["serve","--stdio"],"env":{}}}"#
    );
    assert!(emitted.contains(r#""type":"stdio""#), "{emitted}");

    let receipt = run(&Value::obj([
        ("server", Value::Str("memnoth".to_string())),
        ("argv", str_array(&["memnoth-mcp", "serve", "--stdio"])),
    ]))
    .expect("a well-formed call receipts");
    assert_eq!(receipt.get("schema").and_then(Value::as_str), Some(SCHEMA));
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(
        receipt.get("server").and_then(Value::as_str),
        Some("memnoth")
    );
    assert_eq!(
        receipt.get("type").and_then(Value::as_str),
        Some(STDIO_TYPE)
    );
    assert_eq!(
        receipt.get("command").and_then(Value::as_str),
        Some("memnoth-mcp")
    );
    assert_eq!(names(&receipt, "args"), strings(&["serve", "--stdio"]));
    assert_eq!(
        receipt.get("config").and_then(Value::as_str),
        Some(emitted.as_str())
    );
    assert!(
        receipt.to_json().contains(r#""type":"stdio""#),
        "receipt JSON must carry the explicit type: {}",
        receipt.to_json()
    );

    // A null `env_refs` means empty, so the receipt is identical.
    let from_null = run(&Value::obj([
        ("server", Value::Str("memnoth".to_string())),
        ("argv", str_array(&["memnoth-mcp", "serve", "--stdio"])),
        ("env_refs", Value::Null),
    ]))
    .expect("a null env_refs must be accepted as empty");
    assert_eq!(from_null, receipt);

    // Hand-built JSON escapes quotes, backslashes and control characters.
    let escaped = emit(
        "memnoth",
        &[
            "me\"mn".to_string(),
            "a\\b".to_string(),
            "line\nbreak".to_string(),
        ],
        &[],
    )
    .expect("escapable argv emits");
    assert_eq!(
        escaped,
        r#"{"memnoth":{"type":"stdio","command":"me\"mn","args":["a\\b","line\nbreak"],"env":{}}}"#
    );
}

#[test]
fn env_ref_preserved() {
    let env_refs = strings(&[
        "MEMNOTH_TOKEN={env:MEMNOTH_TOKEN}",
        "OTHER_KEY=${env:OTHER_VAR}",
        "BARE_VAR",
        "{env:LONE_VAR}",
    ]);
    let emitted = emit("memnoth", &strings(&["memnoth-mcp", "serve"]), &env_refs)
        .expect("ref-only env emits");
    assert_eq!(
        emitted,
        r#"{"memnoth":{"type":"stdio","command":"memnoth-mcp","args":["serve"],"env":{"MEMNOTH_TOKEN":"{env:MEMNOTH_TOKEN}","OTHER_KEY":"{env:OTHER_VAR}","BARE_VAR":"{env:BARE_VAR}","LONE_VAR":"{env:LONE_VAR}"}}}"#
    );

    let receipt = run(&Value::obj([
        ("server", Value::Str("memnoth".to_string())),
        ("argv", str_array(&["memnoth-mcp", "serve"])),
        (
            "env_refs",
            Value::Arr(env_refs.clone().into_iter().map(Value::Str).collect()),
        ),
    ]))
    .expect("ref-only env receipts");
    let env = receipt.get("env").expect("receipt env object");
    assert_eq!(
        env.get("MEMNOTH_TOKEN").and_then(Value::as_str),
        Some("{env:MEMNOTH_TOKEN}")
    );
    assert_eq!(
        env.get("OTHER_KEY").and_then(Value::as_str),
        Some("{env:OTHER_VAR}")
    );
    assert_eq!(
        names(&receipt, "env_keys"),
        strings(&["MEMNOTH_TOKEN", "OTHER_KEY", "BARE_VAR", "LONE_VAR"])
    );
    assert_eq!(
        receipt.get("config").and_then(Value::as_str),
        Some(emitted.as_str())
    );
}

#[test]
fn literal_secret_refused_by_key() {
    let error = emit(
        "memnoth",
        &strings(&["memnoth-mcp", "serve"]),
        &strings(&["API_KEY=literal-secret-value"]),
    )
    .expect_err("a literal secret env value must be refused");
    assert!(
        error.contains("API_KEY"),
        "error must name the key: {error}"
    );
    assert!(
        !error.contains("literal-secret-value"),
        "error must never carry the literal: {error}"
    );

    // The same refusal reaches `run`, and an empty literal is no loophole.
    for (entry, key) in [
        ("API_KEY=literal-secret-value", "API_KEY"),
        ("ACCESS_TOKEN=", "ACCESS_TOKEN"),
        ("TRACE=debug", "TRACE"),
    ] {
        let error = run(&Value::obj([
            ("server", Value::Str("memnoth".to_string())),
            ("argv", str_array(&["memnoth-mcp", "serve"])),
            ("env_refs", str_array(&[entry])),
        ]))
        .expect_err("a literal env value must be refused through run");
        assert!(
            error.contains(key),
            "error must name the key {key}: {error}"
        );
    }
    let error = emit(
        "memnoth",
        &strings(&["memnoth-mcp", "serve"]),
        &strings(&["TRACE=debug"]),
    )
    .expect_err("a literal env value must be refused");
    assert!(
        !error.contains("debug"),
        "error must never carry the literal: {error}"
    );
}
