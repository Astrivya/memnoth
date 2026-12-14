//! MC-46 — receipt checks for the embed generator core.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/embed_generator.rs` is declared in
//! `lib.rs`. No I/O, no network — only specs, the configs they serialise to,
//! and the schema-hash receipt. Every test reads the receipt, because the
//! config string and its fingerprint are the contract a caller sees.

#[path = "../src/embed_generator.rs"]
mod embed_generator;

use embed_generator::{EmbedSpec, emit, run, schema_hash};
use serde_json::json;

/// A pinned `stdio` spec serialises to exactly one config string — cache
/// off, version as named — and the `run` receipt carries that string with
/// its fingerprint.
#[test]
fn pinned_stdio_receipt_is_exact_and_cache_off() {
    let spec = EmbedSpec {
        transport: "stdio".to_string(),
        version: "0.2.0".to_string(),
        pinned: true,
    };
    let config = emit(&spec).expect("pinned stdio must emit a config");
    assert_eq!(config, "transport=stdio cache=off version=0.2.0");

    let receipt = run(&json!({
        "transport": "stdio",
        "version": "0.2.0",
        "pinned": true
    }))
    .expect("pinned stdio must produce a receipt");
    assert_eq!(receipt["config"], "transport=stdio cache=off version=0.2.0");
    assert_eq!(receipt["cache"], "off");
    assert_eq!(receipt["pinned"], true);
    assert_eq!(receipt["schema_hash"], json!(schema_hash(&config)));
}

/// An unpinned `stdio` spec is refused — by `emit` and by `run` (where
/// `pinned` defaults to false) — and the refusal names the transport and
/// the pin it lacked, so no unpinned config is ever handed out.
#[test]
fn unpinned_stdio_is_refused_and_named() {
    let spec = EmbedSpec {
        transport: "stdio".to_string(),
        version: "0.2.0".to_string(),
        pinned: false,
    };
    let error = emit(&spec).expect_err("unpinned stdio must be refused");
    assert!(error.contains("stdio"), "refusal must name stdio: {error}");
    assert!(
        error.contains("pinned"),
        "refusal must name the missing pin: {error}"
    );

    let error = run(&json!({ "transport": "stdio", "version": "0.2.0" }))
        .expect_err("unpinned stdio must be refused through run");
    let message = error.to_string();
    assert!(
        message.contains("stdio"),
        "run refusal must name stdio: {message}"
    );
    assert!(
        message.contains("pinned"),
        "run refusal must name the missing pin: {message}"
    );
}

/// The schema hash is a stable core fingerprint: the same config hashes the
/// same every time (a 16-hex-digit FNV-1a digest, pinned against the empty
/// input's offset basis), and a changed config fingerprints differently.
#[test]
fn schema_hash_is_stable_for_the_same_config() {
    let spec = EmbedSpec::new("stdio", "0.2.0", true);
    let config = emit(&spec).expect("pinned stdio must emit a config");

    let first = schema_hash(&config);
    let second = schema_hash(&config);
    assert_eq!(first, second);
    assert_eq!(first.len(), 16);
    assert!(
        first
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
        "fingerprint must be lowercase hex: {first}"
    );
    assert_eq!(schema_hash(""), "cbf29ce484222325");
    assert_ne!(
        first,
        schema_hash("transport=stdio cache=off version=0.2.1")
    );
}
