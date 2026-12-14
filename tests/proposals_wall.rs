//! Focused receipt tests for the proposals wall (HA-32).
//!
//! The module is included by path so this suite compiles and runs standalone
//! with rustc before the CLI wiring lands. Once the module is exported from
//! the library, this file can switch to `use memnoth::proposals_wall::…`
//! without changing a test body. Every test reads the receipt returned by
//! `run`, because the receipt is the contract a caller actually sees.

#[path = "../src/proposals_wall.rs"]
mod proposals_wall;

use proposals_wall::{Path, SCHEMA, admit, dedupe, run, run_json};
use serde_json::{Value, json};

fn fact(text: &str, expiry: u64) -> (String, u64) {
    (text.to_string(), expiry)
}

/// A direct assert never crosses the wall: `admit` refuses it and the
/// receipt reports the refusal explicitly, carrying no admitted facts.
#[test]
fn direct_assert_is_refused() {
    assert!(!admit(Path::Direct));

    let receipt = run(&json!({
        "path": "direct",
        "facts": [{ "text": "the sky is blue", "expiry": 100 }]
    }))
    .expect("a direct assert must produce a refusal receipt, not silence");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["path"], json!("direct"));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["status"], json!("refused"));
    assert_eq!(receipt["reason_code"], json!("direct_assert_refused"));
    assert!(
        receipt["reason"]
            .as_str()
            .is_some_and(|text| text.contains("direct assert refused")),
        "the receipt must say why the write was refused"
    );
    assert_eq!(receipt["input_count"], json!(1));
    assert_eq!(receipt["count"], json!(0));
    assert_eq!(receipt["facts"], json!([]));
    assert_eq!(receipt["entries"], json!([]));
}

/// A proposed write is the one admitted path: `admit` accepts it and the
/// receipt reports admission with the fact carried through.
#[test]
fn proposed_write_is_admitted() {
    assert!(admit(Path::Proposed));

    let args: Value = json!({
        "path": "proposed",
        "facts": [{ "text": "the sky is blue", "expiry": 100 }]
    });
    let receipt = run(&args).expect("a proposed write must produce an admission receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["path"], json!("proposed"));
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["status"], json!("admitted"));
    assert_eq!(receipt["reason_code"], json!("proposed_path"));
    assert_eq!(receipt["input_count"], json!(1));
    assert_eq!(receipt["count"], json!(1));
    assert_eq!(receipt["facts"], json!(["the sky is blue"]));
    assert_eq!(
        receipt["entries"],
        json!([{ "text": "the sky is blue", "expiry": 100 }])
    );

    // The string entry point produces the same receipt as the Value entry point.
    let receipt_from_string = run_json(&args.to_string()).expect("string args");
    assert_eq!(receipt_from_string, receipt);
}

/// Dedupe is expiry-first: the duplicate with the earliest expiry wins, and
/// survivors come back ordered earliest-expiry first. Here `beta` first
/// arrives at expiry 300 and again at 100; keeping the earliest expiry puts
/// it ahead of `alpha` (200), where keeping the first-seen copy would leave
/// it last.
#[test]
fn dedupe_keeps_the_earliest_expiry() {
    let facts = vec![
        fact("beta", 300),
        fact("alpha", 200),
        fact("beta", 100),
        fact("gamma", 50),
    ];
    assert_eq!(dedupe(&facts), vec!["gamma", "beta", "alpha"]);

    let receipt = run(&json!({
        "path": "proposed",
        "facts": [
            { "text": "beta", "expiry": 300 },
            { "text": "alpha", "expiry": 200 },
            { "text": "beta", "expiry": 100 },
            { "text": "gamma", "expiry": 50 }
        ]
    }))
    .expect("a proposed write must produce a receipt");
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["input_count"], json!(4));
    assert_eq!(receipt["count"], json!(3));
    assert_eq!(receipt["facts"], json!(["gamma", "beta", "alpha"]));
    assert_eq!(
        receipt["entries"],
        json!([
            { "text": "gamma", "expiry": 50 },
            { "text": "beta", "expiry": 100 },
            { "text": "alpha", "expiry": 200 }
        ])
    );
}
