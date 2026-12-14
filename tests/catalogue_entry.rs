//! Receipt tests for the catalogue entry translation core (MC-20).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `catalogue_entry` is exported from the
//! library, this file can switch to `use memnoth::catalogue_entry::…`
//! without changing a test body. Every test reads the receipt returned by
//! `translate` and by `run`, because the receipt is the contract a caller
//! actually sees.

#[path = "../src/catalogue_entry.rs"]
mod catalogue_entry;

use catalogue_entry::{Entry, SCHEMA, run, translate};
use serde_json::json;

fn entry(name: &str, transport: &str, pinned: bool) -> Entry {
    Entry {
        name: name.to_string(),
        transport: transport.to_string(),
        pinned,
    }
}

/// A pinned npm entry carrying an exact version in its name is accepted,
/// and the receipt splits out the package and the pinned version.
#[test]
fn pinned_npm_accepted() {
    let receipt = translate(&entry("example-server@1.2.3", "npm", true));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("accepted"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["accepted"], json!(true));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["name"], json!("example-server@1.2.3"));
    assert_eq!(receipt["transport"], json!("npm"));
    assert_eq!(receipt["pinned"], json!(true));
    assert_eq!(receipt["package"], json!("example-server"));
    assert_eq!(receipt["version"], json!("1.2.3"));

    let receipt = run(&json!({
        "name": "example-server@1.2.3",
        "transport": "npm",
        "pinned": true,
    }))
    .expect("a pinned npm entry must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("accepted"));
    assert_eq!(receipt["accepted"], json!(true));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["version"], json!("1.2.3"));
}

/// An unpinned npm entry is refused, and the refusal names the entry —
/// whether the pin flag is unset or the name simply carries no version.
#[test]
fn unpinned_npm_refused() {
    let receipt = translate(&entry("example-server", "npm", false));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["accepted"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["name"], json!("example-server"));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("example-server"),
        "the refusal must name the unpinned entry: {reason}"
    );

    let receipt = run(&json!({
        "name": "example-server",
        "transport": "npm",
        "pinned": false,
    }))
    .expect("an unpinned npm entry must still produce a receipt");
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refused"], json!(true));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("example-server"),
        "the refusal must name the unpinned entry: {reason}"
    );

    // Claiming `pinned` without an exact version in the name is still unpinned.
    let receipt = translate(&entry("example-server@latest", "npm", true));
    assert_eq!(receipt["status"], json!("refused"));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("example-server@latest"),
        "the refusal must name the unpinned entry: {reason}"
    );
}

/// Any transport other than npm or http is refused by name, while an http
/// entry is accepted exactly as supplied.
#[test]
fn other_transport_refused_by_name() {
    let receipt = translate(&entry("example-server", "stdio", true));
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["accepted"], json!(false));
    assert_eq!(receipt["refused"], json!(true));
    assert_eq!(receipt["transport"], json!("stdio"));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("stdio"),
        "the refusal must name the refused transport: {reason}"
    );

    let receipt = run(&json!({
        "name": "example-server",
        "transport": "stdio",
        "pinned": true,
    }))
    .expect("an unsupported transport must still produce a receipt");
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["refused"], json!(true));
    let reason = receipt["reason"]
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("stdio"),
        "the refusal must name the refused transport: {reason}"
    );

    // By contrast, http entries are accepted as-is, pin or no pin.
    let receipt = translate(&entry("example-server", "http", false));
    assert_eq!(receipt["status"], json!("accepted"));
    assert_eq!(receipt["accepted"], json!(true));
    assert_eq!(receipt["refused"], json!(false));
    assert_eq!(receipt["name"], json!("example-server"));
    assert_eq!(receipt["transport"], json!("http"));
    assert_eq!(
        receipt["entry"],
        json!({"name": "example-server", "transport": "http", "pinned": false})
    );
}
