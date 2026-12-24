//! F114 — receipt tests for the hardened hooks contract (`mn-hook/1`).
//!
//! Three receipts: a clean hook verifies, a secret-looking env var is
//! refused by name, and a tampered payload is refused. The module is
//! included by path so this test needs no `lib.rs` wiring and compiles on
//! its own with plain `rustc --test`; the exact one-line wiring diff is
//! reported separately for the parent session. Each test inspects the
//! receipt JSON returned by `verify`/`run`, never an internal counter.

#[path = "../../src/platform/hook_contract.rs"]
mod hook_contract;

use hc::{HookSpec, Value};
use hook_contract as hc;

/// SHA-256 of "mn-hook payload v1" (FIPS 180-4 test-vector arithmetic,
/// cross-checked outside this module).
const CLEAN_HASH: &str = "66f9b1d4ea2f6a69a77b657004d6d64bc1ec17182dcf8c3690bad55e9e0e4244";
/// SHA-256 of "mn-hook payload v1 tampered".
const TAMPERED_HASH: &str = "fed3d061275c14c570050eb444c7e137f464df49844391b4d3ddd96f92977b8b";
const PAYLOAD: &str = "mn-hook payload v1";

fn clean_spec() -> HookSpec {
    HookSpec::new(
        "pre-commit",
        vec!["PATH=/usr/bin".to_string(), "LANG=en_US.UTF-8".to_string()],
        5_000,
        CLEAN_HASH,
    )
}

#[test]
fn clean_hook_verifies() {
    assert_eq!(hc::payload_digest(PAYLOAD), CLEAN_HASH);

    let receipt = hc::verify(&clean_spec(), PAYLOAD);

    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-hook/1")
    );
    assert_eq!(
        receipt.get("name").and_then(Value::as_str),
        Some("pre-commit")
    );
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(true));
    // Verifying never runs the hook; tree-kill states the runner obligation.
    assert_eq!(
        receipt.get("executed").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        receipt.get("tree_kill").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        receipt.get("timeout_ms").and_then(Value::as_u64),
        Some(5_000)
    );
    assert_eq!(
        receipt.get("scrubbed_env").and_then(Value::as_arr),
        Some(
            vec![
                Value::Str("PATH".to_string()),
                Value::Str("LANG".to_string()),
            ]
            .as_slice()
        )
    );
    assert!(
        receipt
            .get("refused_env")
            .and_then(Value::as_arr)
            .expect("refused_env array")
            .is_empty()
    );
    assert!(
        receipt
            .get("violations")
            .and_then(Value::as_arr)
            .expect("violations array")
            .is_empty()
    );
    assert_eq!(
        receipt.get("payload_hash").and_then(Value::as_str),
        Some(CLEAN_HASH)
    );
    assert_eq!(
        receipt.get("actual_hash").and_then(Value::as_str),
        Some(CLEAN_HASH)
    );
    // Scrubbed means values never reach the receipt.
    let rendered = receipt.to_json();
    assert!(
        !rendered.contains("/usr/bin"),
        "env value leaked: {rendered}"
    );
    assert!(!rendered.contains("en_US"), "env value leaked: {rendered}");

    // The CLI-facing entry point returns the identical receipt.
    let from_run = hc::run(&Value::obj([
        ("name", Value::Str("pre-commit".to_string())),
        (
            "env",
            Value::Arr(vec![
                Value::Str("PATH=/usr/bin".to_string()),
                Value::Str("LANG=en_US.UTF-8".to_string()),
            ]),
        ),
        ("timeout_ms", Value::Num(5_000)),
        ("payload_hash", Value::Str(CLEAN_HASH.to_string())),
        ("payload", Value::Str(PAYLOAD.to_string())),
    ]))
    .expect("a well-formed clean hook must be accepted");
    assert_eq!(from_run, receipt);

    // A null env means no env at all, and still verifies clean.
    let no_env = hc::run(&Value::obj([
        ("name", Value::Str("pre-commit".to_string())),
        ("env", Value::Null),
        ("timeout_ms", Value::Num(5_000)),
        ("payload_hash", Value::Str(CLEAN_HASH.to_string())),
        ("payload", Value::Str(PAYLOAD.to_string())),
    ]))
    .expect("a null env must be accepted as empty");
    assert_eq!(no_env.get("ok").and_then(Value::as_bool), Some(true));
    assert!(
        no_env
            .get("scrubbed_env")
            .and_then(Value::as_arr)
            .expect("scrubbed_env array")
            .is_empty()
    );
}

#[test]
fn secret_env_refused_by_name() {
    let mut spec = clean_spec();
    spec.env = vec![
        "PATH=/usr/bin".to_string(),
        "API_TOKEN=hunter2-value".to_string(),
        "MY_SECRET_KEY=another-value".to_string(),
        "HOME=/home/someone".to_string(),
    ];
    let receipt = hc::verify(&spec, PAYLOAD);

    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));

    // Refused by name, in input order: both secret-looking names, then the
    // non-allowlisted HOME. PATH alone passes the scrub.
    assert_eq!(
        receipt.get("refused_env").and_then(Value::as_arr),
        Some(
            vec![
                Value::Str("API_TOKEN".to_string()),
                Value::Str("MY_SECRET_KEY".to_string()),
                Value::Str("HOME".to_string()),
            ]
            .as_slice()
        )
    );
    assert_eq!(
        receipt.get("scrubbed_env").and_then(Value::as_arr),
        Some(vec![Value::Str("PATH".to_string())].as_slice())
    );

    let violations = receipt
        .get("violations")
        .and_then(Value::as_arr)
        .expect("violations array");
    assert_eq!(violations.len(), 3);
    assert_eq!(
        violations[0].get("kind").and_then(Value::as_str),
        Some("secret_env")
    );
    assert_eq!(
        violations[0].get("name").and_then(Value::as_str),
        Some("API_TOKEN")
    );
    assert_eq!(
        violations[1].get("kind").and_then(Value::as_str),
        Some("secret_env")
    );
    assert_eq!(
        violations[1].get("name").and_then(Value::as_str),
        Some("MY_SECRET_KEY")
    );
    assert_eq!(
        violations[2].get("kind").and_then(Value::as_str),
        Some("env_not_allowlisted")
    );
    assert_eq!(
        violations[2].get("name").and_then(Value::as_str),
        Some("HOME")
    );

    // Neutralised: the secret values themselves appear nowhere.
    let rendered = receipt.to_json();
    assert!(
        !rendered.contains("hunter2"),
        "secret value leaked: {rendered}"
    );
    assert!(
        !rendered.contains("another-value"),
        "secret value leaked: {rendered}"
    );
}

#[test]
fn tampered_payload_refused() {
    let receipt = hc::verify(&clean_spec(), "mn-hook payload v1 tampered");

    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));
    assert_eq!(
        receipt.get("actual_hash").and_then(Value::as_str),
        Some(TAMPERED_HASH)
    );
    let violations = receipt
        .get("violations")
        .and_then(Value::as_arr)
        .expect("violations array");
    assert_eq!(violations.len(), 1);
    assert_eq!(
        violations[0].get("kind").and_then(Value::as_str),
        Some("payload_hash")
    );
    assert_eq!(
        violations[0].get("expected").and_then(Value::as_str),
        Some(CLEAN_HASH)
    );
    assert_eq!(
        violations[0].get("actual").and_then(Value::as_str),
        Some(TAMPERED_HASH)
    );

    // A zero timeout is refused on the same terms: it can never finish.
    let mut no_timeout = clean_spec();
    no_timeout.timeout_ms = 0;
    let receipt = hc::verify(&no_timeout, PAYLOAD);
    assert_eq!(receipt.get("ok").and_then(Value::as_bool), Some(false));
    let violations = receipt
        .get("violations")
        .and_then(Value::as_arr)
        .expect("violations array");
    assert_eq!(violations.len(), 1);
    assert_eq!(
        violations[0].get("kind").and_then(Value::as_str),
        Some("timeout")
    );
}
