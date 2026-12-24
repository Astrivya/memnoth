//! F63: a presentation reveals named claims and commits to the rest.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once the module is exported from the library, this file
//! can switch to `use memnoth::selective_disclosure::{present, verify}`
//! without changing a test body. Every test reads the presented JSON, because
//! the presentation is the contract a verifier actually sees.

#[path = "../../src/evidence/selective_disclosure.rs"]
mod selective_disclosure;

use selective_disclosure::{SCHEMA, present, verify};
use serde_json::{Value, json};

fn claims() -> Vec<(String, String)> {
    vec![
        ("display_name".to_string(), "Asha Reader".to_string()),
        (
            "secret_identity".to_string(),
            "denied-subject-4711".to_string(),
        ),
        ("membership".to_string(), "gold".to_string()),
    ]
}

fn reveal() -> Vec<String> {
    vec!["display_name".to_string(), "membership".to_string()]
}

fn proof() -> Value {
    present(&claims(), &reveal())
}

fn claim_named<'a>(presentation: &'a Value, name: &str) -> &'a Value {
    presentation["claims"]
        .as_array()
        .expect("claims must be an array")
        .iter()
        .find(|entry| entry["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("claim {name} must be listed"))
}

/// A claim named in `reveal` is presented with its value.
#[test]
fn revealed_claim_is_present() {
    let presentation = proof();
    assert_eq!(presentation["schema"].as_str(), Some(SCHEMA));

    let shown = claim_named(&presentation, "display_name");
    assert_eq!(shown["state"].as_str(), Some("revealed"));
    assert_eq!(shown["value"].as_str(), Some("Asha Reader"));

    let membership = claim_named(&presentation, "membership");
    assert_eq!(membership["state"].as_str(), Some("revealed"));
    assert_eq!(membership["value"].as_str(), Some("gold"));
}

/// A claim not named in `reveal` is presented as a hash only: its value never
/// reaches the document, under any key or in any entry.
#[test]
fn hidden_claim_is_hash_only() {
    let presentation = proof();
    let text = presentation.to_string();
    assert!(
        !text.contains("denied-subject-4711"),
        "the hidden value must not appear anywhere in the presentation"
    );

    let hidden = claim_named(&presentation, "secret_identity");
    assert_eq!(hidden["state"].as_str(), Some("hidden"));
    assert!(
        hidden.get("value").is_none(),
        "a hidden claim carries no value field"
    );
    let hash = hidden["hash"]
        .as_str()
        .expect("a hidden claim must carry its hash commitment");
    assert_eq!(hash.len(), 64, "the commitment is a SHA-256 hex digest");
    assert!(hash.chars().all(|ch| ch.is_ascii_hexdigit()));

    for entry in presentation["claims"].as_array().expect("claims array") {
        assert_ne!(
            entry.get("value").and_then(Value::as_str),
            Some("denied-subject-4711"),
            "no entry may carry the hidden value"
        );
    }
}

/// A freshly presented proof verifies, and tampering with a revealed value, a
/// hidden claim or the root breaks verification.
#[test]
fn verify_passes_and_rejects_tampering() {
    let presentation = proof();
    assert!(verify(&presentation), "a presented proof must verify");

    let mut tampered = presentation.clone();
    for entry in tampered["claims"].as_array_mut().expect("claims array") {
        if entry["name"].as_str() == Some("display_name") {
            entry["value"] = json!("Mallory Reader");
        }
    }
    assert!(
        !verify(&tampered),
        "a changed revealed value no longer matches its commitment"
    );

    let mut smuggled = presentation.clone();
    for entry in smuggled["claims"].as_array_mut().expect("claims array") {
        if entry["name"].as_str() == Some("secret_identity") {
            entry["value"] = json!("denied-subject-4711");
        }
    }
    assert!(
        !verify(&smuggled),
        "a hidden claim carrying a value is not a valid presentation"
    );

    let mut rerooted = presentation;
    rerooted["root"] = json!("0".repeat(64));
    assert!(
        !verify(&rerooted),
        "a root that does not bind the listed hashes must fail"
    );
}
