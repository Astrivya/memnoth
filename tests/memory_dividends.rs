//! F50 receipt tests: an honest dividend is reported as earned, deposits with
//! no behaviour change trip the gaming tripwire, and every report carries its
//! denominators — including an empty one.
//!
//! The module is included by path so these tests run without any change to the
//! library's module list. Integrating it into the binary only adds a `pub mod`
//! line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/memory_dividends.rs"]
mod memory_dividends;

use memory_dividends::{Dividend, GAMING_TRIPWIRE, SCHEMA, is_gaming_tripwire, report, run};
use serde_json::json;

fn dividend(contributor: &str, receipts: u64, behaviour_changes: u64) -> Dividend {
    Dividend {
        contributor: contributor.to_string(),
        receipts,
        behaviour_changes,
    }
}

#[test]
fn honest_dividend_is_reported() {
    let ds = [dividend("alice", 10, 3)];
    assert!(!is_gaming_tripwire(&ds[0]));

    let doc = report(&ds);
    assert_eq!(doc["schema"], SCHEMA);
    assert_eq!(doc["dividends"].as_array().unwrap().len(), 1);
    let row = &doc["dividends"][0];
    assert_eq!(row["contributor"], "alice");
    assert_eq!(row["receipts"], 10);
    assert_eq!(row["behaviour_changes"], 3);
    assert_eq!(row["gaming_tripwire"], false);
    assert_eq!(row["flags"], json!([]));
    assert_eq!(doc["gaming_tripwire_count"], 0);
    assert_eq!(doc["gaming_tripwires"], json!([]));
    assert_eq!(doc["total_receipts"], 10);
    assert_eq!(doc["total_behaviour_changes"], 3);

    // The CLI-shaped entry point reports the same earned dividend from JSON.
    let via_run = run(&json!({
        "dividends": [
            { "contributor": "alice", "receipts": 10, "behaviour_changes": 3 }
        ]
    }))
    .expect("well-formed dividends parse");
    assert_eq!(via_run["dividends"][0]["behaviour_changes"], 3);
    assert_eq!(via_run["dividends"][0]["gaming_tripwire"], false);
    assert_eq!(via_run["total_behaviour_changes"], 3);
}

#[test]
fn gaming_tripwire_fires_on_deposits_without_behaviour_change() {
    let ds = [dividend("bob", 12, 0), dividend("alice", 10, 3)];
    assert!(is_gaming_tripwire(&ds[0]));
    assert!(!is_gaming_tripwire(&ds[1]));

    let doc = report(&ds);
    let row = &doc["dividends"][0];
    assert_eq!(row["contributor"], "bob");
    assert_eq!(row["receipts"], 12);
    assert_eq!(row["behaviour_changes"], 0);
    assert_eq!(row["gaming_tripwire"], true);
    assert_eq!(row["flags"], json!([GAMING_TRIPWIRE]));
    assert_eq!(doc["dividends"][1]["gaming_tripwire"], false);
    assert_eq!(doc["gaming_tripwire_count"], 1);
    assert_eq!(doc["gaming_tripwires"], json!(["bob"]));

    // A bare JSON array through `run` trips the same flag.
    let via_run = run(&json!([
        { "contributor": "bob", "receipts": 12, "behaviour_changes": 0 }
    ]))
    .expect("a bare array of dividends parses");
    assert_eq!(via_run["dividends"][0]["flags"], json!([GAMING_TRIPWIRE]));
    assert_eq!(via_run["gaming_tripwires"], json!(["bob"]));
}

#[test]
fn denominators_are_present_even_when_empty() {
    let empty = report(&[]);
    assert_eq!(empty["dividends"], json!([]));
    assert_eq!(empty["contributors"], 0);
    assert_eq!(empty["total_receipts"], 0);
    assert_eq!(empty["total_behaviour_changes"], 0);
    assert_eq!(empty["gaming_tripwire_count"], 0);
    let denominators = &empty["denominators"];
    assert_eq!(denominators["contributors"], 0);
    assert_eq!(denominators["receipts"], 0);
    assert_eq!(denominators["behaviour_changes"], 0);

    let doc = report(&[dividend("alice", 10, 3), dividend("bob", 12, 0)]);
    let denominators = &doc["denominators"];
    assert_eq!(denominators["contributors"], 2);
    assert_eq!(denominators["receipts"], 22);
    assert_eq!(denominators["behaviour_changes"], 3);
    assert_eq!(denominators["receipts"], doc["total_receipts"]);
    assert_eq!(
        denominators["behaviour_changes"],
        doc["total_behaviour_changes"]
    );
}
