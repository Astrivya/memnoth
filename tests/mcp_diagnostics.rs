//! Receipt tests for MC-18 mcps logs diagnostics bundle.
//!
//! The module is included by source path, so these tests grade the same code
//! the CLI will dispatch to once `src/mcp_diagnostics.rs` is declared in
//! `lib.rs`. No model, no network, no process spawn — only the pure bundle
//! functions and the JSON receipts they emit.
//!
//! Every secret-shaped string here is a synthetic placeholder invented for
//! these tests (`synthetic-…` values only); no real credential appears.

#[path = "../src/mcp_diagnostics.rs"]
mod mcp_diagnostics;

use mcp_diagnostics::{Launch, MAX_TAIL_LINES, RECEIPT_SCHEMA, REDACTED, SCHEMA, bundle, run};
use serde_json::{Value, json};

fn launch(tail: Vec<String>) -> Launch {
    Launch {
        steps: vec![
            ("spawn".to_string(), true),
            ("initialize".to_string(), true),
        ],
        tail,
        env_keys: vec!["PATH".to_string()],
    }
}

#[test]
fn tail_capped_at_twenty_lines() {
    let tail: Vec<String> = (0..25).map(|i| format!("line-{i:02}")).collect();
    let receipt = bundle(&launch(tail));

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(SCHEMA, "mn-mcp-diagnostics/1");
    assert_eq!(RECEIPT_SCHEMA, SCHEMA);
    assert_eq!(MAX_TAIL_LINES, 20);

    // Only the last 20 lines survive, in order, and the omission is named.
    let kept = receipt["tail"].as_array().expect("tail array");
    assert_eq!(kept.len(), 20, "tail not capped at 20: {receipt}");
    assert_eq!(kept.first().and_then(Value::as_str), Some("line-05"));
    assert_eq!(kept.last().and_then(Value::as_str), Some("line-24"));
    assert_eq!(receipt["tail_count"], 20);
    assert_eq!(receipt["tail_omitted"], 5);
    assert_eq!(receipt["tail_limit"], 20);

    // The host-launch steps ride along with their verdicts.
    assert_eq!(receipt["steps"][0]["step"], "spawn");
    assert_eq!(receipt["steps"][0]["ok"], true);
    assert_eq!(receipt["steps"][1]["step"], "initialize");
    assert_eq!(receipt["steps"][1]["ok"], true);
    assert_eq!(receipt["ok"], true);

    // The same cap holds on the JSON receipt path.
    let lines: Vec<Value> = (0..25).map(|i| json!(format!("line-{i:02}"))).collect();
    let receipt = run(&json!({ "tail": lines })).expect("diagnostics receipt");
    let kept = receipt["tail"].as_array().expect("tail array");
    assert_eq!(kept.len(), 20, "receipt tail not capped at 20: {receipt}");
    assert_eq!(kept.first().and_then(Value::as_str), Some("line-05"));
}

#[test]
fn secret_shapes_redacted_and_absent_from_bundle() {
    // Synthetic placeholders only — shapes, never real credentials.
    let bearer = "synthetic-bearer-token-abcdef123456";
    let token = "synthetic_token_value_1234567890";
    let api_key = "synthetic-api-key-value-1234567890";
    let password = "synthetic-password-value-1234567890";
    let pem_body = "SYNTHETICPEMDATA1234567890ABCDEF";
    let secrets = [bearer, token, api_key, password, pem_body];

    let tail = vec![
        format!("Authorization: Bearer {bearer}"),
        format!("handshake token={token} done"),
        format!("api_key: {api_key}"),
        format!("password={password}"),
        "-----BEGIN CERTIFICATE-----".to_string(),
        pem_body.to_string(),
        "-----END CERTIFICATE-----".to_string(),
        "server ready on local socket".to_string(),
    ];
    let receipt = bundle(&launch(tail.clone()));
    let serialized = serde_json::to_string(&receipt).expect("bundle serializes");

    // No synthetic secret survives anywhere in the bundle.
    for secret in secrets {
        assert!(
            !serialized.contains(secret),
            "secret {secret:?} leaked into bundle: {serialized}"
        );
    }
    assert!(
        serialized.contains(REDACTED),
        "no redaction marker: {serialized}"
    );

    // The shapes are recognised individually: the scheme word and the
    // assignment keys stay readable, only the values are replaced.
    let kept = receipt["tail"].as_array().expect("tail array");
    let kept: Vec<&str> = kept.iter().filter_map(Value::as_str).collect();
    assert!(kept[0].contains("Bearer [REDACTED]"), "{kept:?}");
    assert!(kept[1].contains("token=[REDACTED]"), "{kept:?}");
    assert!(kept[2].contains("api_key: [REDACTED]"), "{kept:?}");
    assert!(kept[3].contains("password=[REDACTED]"), "{kept:?}");
    assert_eq!(kept[4], REDACTED, "{kept:?}");
    assert_eq!(
        kept[5], REDACTED,
        "PEM body line not redacted whole: {kept:?}"
    );
    assert_eq!(kept[6], REDACTED, "{kept:?}");
    // Clean prose is copied through unchanged.
    assert_eq!(kept[7], "server ready on local socket");

    // The JSON receipt path redacts identically.
    let receipt = run(&json!({ "tail": tail })).expect("diagnostics receipt");
    let serialized = serde_json::to_string(&receipt).expect("receipt serializes");
    for secret in secrets {
        assert!(
            !serialized.contains(secret),
            "secret {secret:?} leaked into receipt: {serialized}"
        );
    }
}

#[test]
fn env_values_absent_names_only() {
    // Synthetic placeholders only — invented values, never real ones.
    let token_value = "synthetic-env-value-do-not-leak-9876";
    let path_value = "/synthetic/path/value";

    // Via `run`: an `env` object contributes its keys; its values are
    // never read into the receipt.
    let receipt = run(&json!({
        "steps": [{ "step": "spawn", "ok": true }],
        "tail": ["started"],
        "env_keys": ["HOME"],
        "env": {
            "PATH": path_value,
            "MY_TOKEN": token_value,
        },
    }))
    .expect("diagnostics receipt");
    let serialized = serde_json::to_string(&receipt).expect("receipt serializes");
    assert!(
        !serialized.contains(token_value),
        "env value leaked into receipt: {serialized}"
    );
    assert!(
        !serialized.contains(path_value),
        "env value leaked into receipt: {serialized}"
    );

    // The names are all present, and only the names.
    let keys = receipt["env_keys"].as_array().expect("env_keys array");
    let keys: Vec<&str> = keys.iter().filter_map(Value::as_str).collect();
    for name in ["HOME", "PATH", "MY_TOKEN"] {
        assert!(keys.contains(&name), "env key {name} missing: {keys:?}");
    }
    assert_eq!(receipt["env_key_count"], 3);

    // Via `bundle` directly: even a `KEY=value` string handed in as a key
    // is cut at the `=` before anything is emitted.
    let mut direct = launch(vec!["started".to_string()]);
    direct.env_keys = vec![format!("MY_TOKEN={token_value}"), "PATH".to_string()];
    let receipt = bundle(&direct);
    let serialized = serde_json::to_string(&receipt).expect("bundle serializes");
    assert!(
        !serialized.contains(token_value),
        "env value leaked into bundle: {serialized}"
    );
    assert_eq!(receipt["env_keys"], json!(["MY_TOKEN", "PATH"]));
}
