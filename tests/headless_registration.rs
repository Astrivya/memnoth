//! Focused receipt tests for the standalone headless registration (MC-39).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Once `headless_registration` is exported from the
//! library, this file can switch to `use memnoth::headless_registration::…`
//! without changing a test body. Every test reads the receipt returned by
//! `register` or `run`, because the receipt is the contract a caller sees.

#[path = "../src/headless_registration.rs"]
mod headless_registration;

use headless_registration::{Entry, SCHEMA, entries_from_value, register, run};
use serde_json::{Value, json};

fn entry(host: &str, argv: &[&str]) -> Entry {
    Entry::new(host, argv.iter().map(|part| part.to_string()).collect())
}

fn desired() -> Vec<Entry> {
    vec![
        entry("ci-runner", &["mn", "mcp", "serve"]),
        entry("nightly", &["mn", "kg", "index"]),
    ]
}

/// First run adds: a new host lands in `entries` and `added`, an identical
/// host is counted unchanged, and nothing conflicts.
#[test]
fn first_run_adds_new_entries() {
    let existing = vec![entry("ci-runner", &["mn", "mcp", "serve"])];
    let receipt = register(&existing, &desired());

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["mode"], json!("headless"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["changed"], json!(true));
    assert_eq!(
        receipt["added"],
        json!([{ "host": "nightly", "argv": ["mn", "kg", "index"] }])
    );
    assert_eq!(
        receipt["unchanged"],
        json!([{ "host": "ci-runner", "argv": ["mn", "mcp", "serve"] }])
    );
    assert_eq!(receipt["conflicts"], json!([]));
    assert_eq!(receipt["counts"]["added"], json!(1));
    assert_eq!(receipt["counts"]["unchanged"], json!(1));
    assert_eq!(receipt["counts"]["conflicts"], json!(0));
    assert_eq!(receipt["counts"]["total"], json!(2));
    // Sorted by host, so the receipt diffs cleanly between runs.
    assert_eq!(
        receipt["entries"],
        json!([
            { "host": "ci-runner", "argv": ["mn", "mcp", "serve"] },
            { "host": "nightly", "argv": ["mn", "kg", "index"] },
        ])
    );

    // The JSON entry point over the same intent agrees.
    let via_run = run(&json!({
        "existing": [{ "host": "ci-runner", "argv": ["mn", "mcp", "serve"] }],
        "desired": [
            { "host": "ci-runner", "argv": ["mn", "mcp", "serve"] },
            { "host": "nightly", "argv": ["mn", "kg", "index"] },
        ],
    }))
    .expect("headless run must produce a receipt");
    assert_eq!(via_run, receipt);
}

/// Second run is identical: feeding run one's `entries` back as `existing`
/// adds nothing, changes nothing, and leaves `entries` byte-identical.
#[test]
fn second_run_is_identical_with_no_diff() {
    let first = register(&[], &desired());
    assert_eq!(first["counts"]["added"], json!(2));
    assert_eq!(first["changed"], json!(true));

    let after_first = entries_from_value(&first["entries"]).expect("entries parse back");
    let second = register(&after_first, &desired());

    assert_eq!(
        second["entries"], first["entries"],
        "second run must be identical"
    );
    assert_eq!(second["added"], json!([]), "second run adds nothing");
    assert_eq!(second["changed"], json!(false), "second run has no diff");
    assert_eq!(second["conflicts"], json!([]));
    assert_eq!(second["counts"]["added"], json!(0));
    assert_eq!(second["counts"]["unchanged"], json!(2));
    assert_eq!(second["unchanged_count"], json!(2));
    assert_eq!(second["counts"]["total"], json!(2));

    // A third run over run two's state is identical again.
    let after_second = entries_from_value(&second["entries"]).expect("entries parse back");
    let third = register(&after_second, &desired());
    assert_eq!(third["entries"], first["entries"]);
    assert_eq!(third["added"], json!([]));
    assert_eq!(third["changed"], json!(false));
}

/// A conflicting argv for a known host is named as a conflict and never
/// silently overwrites the recorded entry.
#[test]
fn conflict_is_named_and_never_overwrites() {
    let existing = vec![entry("ci-runner", &["mn", "mcp", "serve"])];
    let want = vec![
        entry("ci-runner", &["mn", "mcp", "serve", "--headless"]),
        entry("nightly", &["mn", "kg", "index"]),
    ];
    let receipt = register(&existing, &want);

    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["counts"]["conflicts"], json!(1));
    assert_eq!(receipt["conflict_count"], json!(1));
    assert_eq!(receipt["conflicts"][0]["host"], json!("ci-runner"));
    assert_eq!(
        receipt["conflicts"][0]["existing_argv"],
        json!(["mn", "mcp", "serve"])
    );
    assert_eq!(
        receipt["conflicts"][0]["desired_argv"],
        json!(["mn", "mcp", "serve", "--headless"])
    );
    assert!(
        receipt["conflicts"][0]["reason"]
            .as_str()
            .is_some_and(|text| text.contains("different argv")),
        "a conflict must say why it conflicts"
    );
    // The recorded argv is kept verbatim; only the new host was added.
    assert_eq!(
        receipt["entries"],
        json!([
            { "host": "ci-runner", "argv": ["mn", "mcp", "serve"] },
            { "host": "nightly", "argv": ["mn", "kg", "index"] },
        ])
    );
    assert_eq!(receipt["counts"]["added"], json!(1));
    assert_eq!(receipt["counts"]["unchanged"], json!(0));

    // The JSON entry point names the same conflict instead of erroring.
    let via_run: Value = run(&json!({
        "existing": [{ "host": "ci-runner", "argv": ["mn", "mcp", "serve"] }],
        "desired": [{ "host": "ci-runner", "argv": ["mn", "mcp", "serve", "--headless"] }],
    }))
    .expect("a conflicting intent is a receipt, not an error");
    assert_eq!(via_run["conflicts"], receipt["conflicts"]);
    assert_eq!(via_run["entries"][0]["argv"], json!(["mn", "mcp", "serve"]));
}
