//! F168 receipts: artefact-backed programmes are counted against their
//! total, a programme with no shipped proof artefact is a named gap that
//! is never claimed, and a programme past its cadence is flagged overdue
//! at the clock reading given.
//!
//! The module is pulled in by path, so these tests compile with plain
//! `rustc --test tests/gtm_programmes.rs` as well as under `cargo test`.

#[path = "../src/gtm_programmes.rs"]
mod gtm_programmes;

use gtm_programmes::{DAY_MS, Programme, SCHEMA, Value, readiness, run, run_json};

const NOW: u64 = 100 * DAY_MS;

fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt has no '{key}': {}", receipt.to_json()))
}

fn num(receipt: &Value, key: &str) -> u64 {
    field(receipt, key)
        .as_u64()
        .unwrap_or_else(|| panic!("'{key}' is not a number: {}", receipt.to_json()))
}

fn text<'a>(receipt: &'a Value, key: &str) -> &'a str {
    field(receipt, key)
        .as_str()
        .unwrap_or_else(|| panic!("'{key}' is not a string: {}", receipt.to_json()))
}

fn flag(receipt: &Value, key: &str) -> bool {
    field(receipt, key)
        .as_bool()
        .unwrap_or_else(|| panic!("'{key}' is not a boolean: {}", receipt.to_json()))
}

fn array<'a>(receipt: &'a Value, key: &str) -> &'a [Value] {
    field(receipt, key)
        .as_array()
        .unwrap_or_else(|| panic!("'{key}' is not an array: {}", receipt.to_json()))
}

fn row<'a>(receipt: &'a Value, id: &str) -> &'a Value {
    array(receipt, "programmes")
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("receipt has no programme '{id}': {}", receipt.to_json()))
}

fn programme(id: &str, artefact: Option<&str>, cadence_days: u64, run_days_ago: u64) -> Programme {
    Programme::new(
        id,
        artefact.map(str::to_string),
        cadence_days,
        NOW - run_days_ago * DAY_MS,
    )
}

fn backed_set() -> Vec<Programme> {
    vec![
        programme("launch", Some("proofs/launch.json"), 30, 2),
        programme("pricing-review", Some("proofs/pricing-review.json"), 14, 1),
        programme("field-events", Some("proofs/field-events.json"), 7, 1),
    ]
}

#[test]
fn receipt_artefact_backed_programmes_are_counted() {
    let receipt = readiness(&backed_set(), NOW);

    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(num(&receipt, "total"), 3);
    assert_eq!(num(&receipt, "artefact_backed"), 3);
    assert_eq!(num(&receipt, "claimed"), 3);
    assert_eq!(num(&receipt, "gaps"), 0);
    assert_eq!(num(&receipt, "overdue"), 0);
    assert_eq!(num(&receipt, "current"), 3);
    assert!(flag(&receipt, "ready"));
    assert_eq!(array(&receipt, "gap_programmes").len(), 0);
    assert_eq!(array(&receipt, "overdue_programmes").len(), 0);
    for programme in backed_set() {
        let row = row(&receipt, &programme.id);
        assert!(flag(row, "artefact_backed"), "{programme:?}");
        assert!(flag(row, "claimed"), "{programme:?}");
        assert!(!flag(row, "overdue"), "{programme:?}");
        assert_eq!(text(row, "status"), "ok");
        assert_eq!(
            text(row, "artefact"),
            programme
                .artefact
                .as_deref()
                .expect("backed programme has an artefact")
        );
    }

    // The CLI-facing entry points return the identical receipt.
    let from_run = run_json(&format!(
        r#"{{
            "now_ms": {NOW},
            "programmes": [
                {{"id": "launch", "artefact": "proofs/launch.json", "cadence_days": 30, "last_run_ms": {}}},
                {{"id": "pricing-review", "artefact": "proofs/pricing-review.json", "cadence_days": 14, "last_run_ms": {}}},
                {{"id": "field-events", "artefact": "proofs/field-events.json", "cadence_days": 7, "last_run_ms": {}}}
            ]
        }}"#,
        NOW - 2 * DAY_MS,
        NOW - 1 * DAY_MS,
        NOW - 1 * DAY_MS,
    ))
    .expect("a well-formed batch must be accepted");
    assert_eq!(from_run, receipt);

    // The `Value` entry point agrees with the text one.
    let args = gtm_programmes::from_json(&format!(r#"{{"now_ms":{NOW},"programmes":[]}}"#))
        .expect("arguments parse");
    let empty = run(&args).expect("empty batch receipt");
    assert_eq!(num(&empty, "total"), 0);
    assert!(!flag(&empty, "ready"), "no programmes is a gap, not a pass");
}

#[test]
fn receipt_missing_artefact_is_a_gap() {
    let programmes = vec![
        programme("launch", Some("proofs/launch.json"), 30, 2),
        // No artefact shipped: a gap, however recent the run.
        programme("pricing-review", None, 14, 1),
        // A blank artefact names nothing shipped, so it is a gap too.
        programme("field-events", Some("   "), 7, 1),
    ];
    let receipt = readiness(&programmes, NOW);

    assert_eq!(num(&receipt, "total"), 3);
    assert_eq!(num(&receipt, "artefact_backed"), 1);
    assert_eq!(num(&receipt, "claimed"), 1);
    assert_eq!(num(&receipt, "gaps"), 2);
    assert_eq!(num(&receipt, "overdue"), 0);
    assert!(!flag(&receipt, "ready"));
    let gaps = array(&receipt, "gap_programmes");
    assert_eq!(gaps.len(), 2);
    assert_eq!(gaps[0].as_str(), Some("pricing-review"));
    assert_eq!(gaps[1].as_str(), Some("field-events"));

    // A gap is never claimed, in its own row either.
    let pricing_row = row(&receipt, "pricing-review");
    assert!(!flag(pricing_row, "artefact_backed"));
    assert!(!flag(pricing_row, "claimed"));
    assert_eq!(text(pricing_row, "status"), "gap");
    assert_eq!(pricing_row.get("artefact"), Some(&Value::Null));
    assert!(
        !flag(pricing_row, "overdue"),
        "the run is recent; only the artefact is missing"
    );

    let field_row = row(&receipt, "field-events");
    assert!(!flag(field_row, "artefact_backed"));
    assert!(!flag(field_row, "claimed"));
    assert_eq!(text(field_row, "status"), "gap");
    assert_eq!(text(field_row, "artefact"), "   ");

    // The one backed programme keeps its own clean row: a gap on the
    // others is not smeared across the set.
    let launch_row = row(&receipt, "launch");
    assert!(flag(launch_row, "artefact_backed"));
    assert!(flag(launch_row, "claimed"));
    assert_eq!(text(launch_row, "status"), "ok");

    // The same gap is reported through `run`, not dropped from the count.
    let from_run = run_json(&format!(
        r#"{{"now_ms": {NOW}, "programmes": [{{"id": "pricing-review", "artefact": null, "cadence_days": 14, "last_run_ms": {}}}]}}"#,
        NOW - 1 * DAY_MS,
    ))
    .expect("a batch with a missing artefact still receipts");
    assert_eq!(num(&from_run, "total"), 1);
    assert_eq!(num(&from_run, "artefact_backed"), 0);
    assert_eq!(num(&from_run, "claimed"), 0);
    assert_eq!(
        array(&from_run, "gap_programmes")[0].as_str(),
        Some("pricing-review")
    );
}

#[test]
fn receipt_overdue_programme_is_flagged() {
    let programmes = vec![
        // Exactly at the due instant: not yet overdue.
        programme("launch", Some("proofs/launch.json"), 30, 30),
        // Forty-five days against a fourteen-day cadence: overdue.
        programme("pricing-review", Some("proofs/pricing-review.json"), 14, 45),
        programme("field-events", Some("proofs/field-events.json"), 7, 1),
    ];
    let receipt = readiness(&programmes, NOW);

    assert_eq!(num(&receipt, "total"), 3);
    assert_eq!(num(&receipt, "artefact_backed"), 3);
    assert_eq!(num(&receipt, "gaps"), 0);
    assert_eq!(num(&receipt, "overdue"), 1);
    assert_eq!(num(&receipt, "current"), 2);
    assert!(!flag(&receipt, "ready"));
    let overdue = array(&receipt, "overdue_programmes");
    assert_eq!(overdue.len(), 1);
    assert_eq!(overdue[0].as_str(), Some("pricing-review"));

    let pricing_row = row(&receipt, "pricing-review");
    assert!(flag(pricing_row, "artefact_backed"));
    assert!(flag(pricing_row, "claimed"), "backed, but past cadence");
    assert!(flag(pricing_row, "overdue"));
    assert_eq!(text(pricing_row, "status"), "overdue");
    assert_eq!(num(pricing_row, "due_ms"), NOW - 45 * DAY_MS + 14 * DAY_MS);
    assert_eq!(num(pricing_row, "last_run_ms"), NOW - 45 * DAY_MS);

    assert!(!flag(row(&receipt, "launch"), "overdue"));
    assert_eq!(
        num(row(&receipt, "launch"), "due_ms"),
        NOW,
        "a programme run exactly one cadence ago is due now, not overdue"
    );
}
