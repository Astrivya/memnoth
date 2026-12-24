//! F48 — receipt checks for customer context bundles.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the exact one-line
//! wiring diff is reported separately for the parent session. Every test reads
//! the receipt returned by `run` (or built by `bundle`), because the receipt
//! is the contract a caller actually sees.

#[path = "../../src/team/customer_bundles.rs"]
mod customer_bundles;

use customer_bundles::{SCHEMA, bundle, leak_check, run};
use serde_json::{Value, json};

fn mixed_records() -> Vec<(String, String)> {
    vec![
        ("globex".to_string(), "globex renewal pending".to_string()),
        ("acme".to_string(), "acme renewal signed".to_string()),
        ("globex".to_string(), "globex secret roadmap".to_string()),
        ("acme".to_string(), "acme support tier gold".to_string()),
        ("initech".to_string(), "initech migration notes".to_string()),
    ]
}

/// The customer's own records are present, in input order: `bundle` keeps
/// exactly the records owned by the requested customer and `run` returns the
/// same receipt from the JSON shapes.
#[test]
fn receipt_own_records_present() {
    let records = mixed_records();
    let built = bundle("acme", &records);
    assert_eq!(built["schema"], json!(SCHEMA));
    assert_eq!(built["customer"], json!("acme"));
    assert_eq!(built["count"], json!(2_u64));
    assert_eq!(
        built["records"],
        json!([
            { "customer": "acme", "value": "acme renewal signed" },
            { "customer": "acme", "value": "acme support tier gold" },
        ])
    );
    assert!(leak_check(&built, &["globex", "initech"]));

    // The pair-array JSON shape yields the identical receipt through `run`.
    let receipt = run(&json!({
        "customer": "acme",
        "records": [
            ["globex", "globex renewal pending"],
            ["acme", "acme renewal signed"],
            ["globex", "globex secret roadmap"],
            ["acme", "acme support tier gold"],
            ["initech", "initech migration notes"],
        ],
    }))
    .expect("acme bundle must produce a receipt");
    assert_eq!(receipt, built);

    // The object record shape is accepted too and yields the same receipt.
    let object_receipt = run(&json!({
        "customer": "acme",
        "records": [
            { "customer": "globex", "value": "globex secret roadmap" },
            { "customer": "acme", "value": "acme renewal signed" },
            { "customer": "acme", "value": "acme support tier gold" },
        ],
    }))
    .expect("object-shape records must produce a receipt");
    assert_eq!(object_receipt["count"], json!(2_u64));
    assert_eq!(object_receipt["records"], built["records"]);
}

/// No other customer's name or record content appears anywhere in the
/// bundle — checked on the serialized receipt, not just the record owners —
/// and the mirror bundle for the other customer is symmetric.
#[test]
fn receipt_other_customer_absent() {
    let records = mixed_records();
    let built = bundle("acme", &records);
    let serialized = serde_json::to_string(&built).expect("bundle serializes");
    for foreign in ["globex", "initech"] {
        assert!(
            !serialized.contains(foreign),
            "bundle must not mention {foreign}: {serialized}"
        );
    }
    for foreign_content in [
        "globex renewal pending",
        "globex secret roadmap",
        "initech migration notes",
    ] {
        assert!(!serialized.contains(foreign_content), "{serialized}");
    }
    let owners: Vec<&str> = built["records"]
        .as_array()
        .expect("records is an array")
        .iter()
        .filter_map(|record| record["customer"].as_str())
        .collect();
    assert_eq!(owners, vec!["acme", "acme"]);

    // The same holds through `run`, and from the other customer's side.
    let receipt = run(&json!({
        "customer": "acme",
        "records": [
            ["acme", "acme renewal signed"],
            ["globex", "globex secret roadmap"],
        ],
    }))
    .expect("acme receipt");
    let receipt_text = serde_json::to_string(&receipt).expect("receipt serializes");
    assert!(!receipt_text.contains("globex"), "{receipt_text}");
    assert!(!receipt_text.contains("globex secret roadmap"));

    let globex = bundle("globex", &records);
    assert_eq!(globex["count"], json!(2_u64));
    let globex_text = serde_json::to_string(&globex).expect("globex bundle serializes");
    assert!(!globex_text.contains("acme"), "{globex_text}");
    assert!(leak_check(&globex, &["acme", "initech"]));
}

/// The leak check fails closed: a tampered bundle, a bundle whose record
/// content merely mentions another customer, and malformed bundles are all
/// reported as leaking, and `run` refuses to emit a bundle in the same
/// situations instead of returning a partial receipt.
#[test]
fn receipt_leak_check_fails_closed() {
    let records = mixed_records();
    let clean = bundle("acme", &records);
    assert!(leak_check(&clean, &["globex", "initech"]));

    // A foreign record injected into the bundle is a leak, even though the
    // rest of the bundle is untouched.
    let mut injected = clean.clone();
    injected["records"]
        .as_array_mut()
        .expect("records array")
        .push(json!({ "customer": "globex", "value": "globex secret roadmap" }));
    assert!(!leak_check(&injected, &["globex", "initech"]));

    // Owner filtering alone is not enough: an acme-owned record whose value
    // mentions globex still fails the check.
    let mut mention = clean.clone();
    mention["records"][0]["value"] = json!("acme note forwarded from globex");
    assert!(!leak_check(&mention, &["globex", "initech"]));

    // Malformed bundles fail closed rather than passing by default.
    for malformed in [
        Value::Null,
        json!({ "customer": "acme" }),
        json!({ "schema": SCHEMA, "customer": "acme" }),
        json!({ "schema": SCHEMA, "customer": "", "records": [], "count": 0 }),
        json!({ "schema": SCHEMA, "customer": "acme", "records": {}, "count": 0 }),
        json!({ "schema": "other/9", "customer": "acme", "records": [], "count": 0 }),
        json!({
            "schema": SCHEMA, "customer": "acme",
            "records": [{ "customer": "acme", "value": 3 }], "count": 1,
        }),
    ] {
        assert!(
            !leak_check(&malformed, &["globex"]),
            "must fail closed: {malformed}"
        );
    }

    // A blank other-customer entry, or the bundle's own customer listed as
    // an "other", is a caller error and also fails closed.
    assert!(!leak_check(&clean, &[""]));
    assert!(!leak_check(&clean, &["acme"]));

    // `run` refuses to emit anything when the content carries a foreign
    // name, and on malformed input — an error, not a partial receipt.
    let mentioning = run(&json!({
        "customer": "acme",
        "records": [
            ["acme", "acme note forwarded from globex"],
            ["globex", "globex secret roadmap"],
        ],
    }));
    assert!(mentioning.is_err(), "leaking input must be refused");
    for bad_input in [
        json!({ "records": [] }),
        json!({ "customer": "", "records": [] }),
        json!({ "customer": "acme" }),
        json!({ "customer": "acme", "records": [["acme"]] }),
        json!({ "customer": "acme", "records": [{ "customer": "acme" }] }),
    ] {
        assert!(run(&bad_input).is_err(), "must be refused: {bad_input}");
    }
}
