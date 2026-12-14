//! F60 — receipt tests for the governance add-on pack.
//!
//! The attach rate is measured in our own Team pilots only and never
//! borrowed: the rate divides exactly the pilot teams handed in, the
//! denominator is always present, and with no pilot teams the rate is
//! an honest `null`. These tests read the receipt row by row. The
//! module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`; no existing crate
//! file is modified.

#[allow(dead_code)]
#[path = "../src/governance_addon.rs"]
mod governance_addon;

use governance_addon::{PilotTeam, Value};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .get(key)
            .unwrap_or_else(|| panic!("missing field '{key}'")),
        _ => panic!("expected an object, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    value.as_str().expect("expected a string field")
}

fn as_num(value: &Value) -> u64 {
    value.as_u64().expect("expected an unsigned integer field")
}

fn as_rate(value: &Value) -> f64 {
    value
        .as_f64()
        .expect("a non-zero denominator must yield a numeric rate")
}

fn team_row(id: &str, attached: bool) -> Value {
    Value::Obj(
        [
            ("id", Value::Str(id.to_string())),
            ("attached", Value::Bool(attached)),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect(),
    )
}

fn args(rows: Vec<Value>) -> Value {
    Value::Obj(
        [("teams".to_string(), Value::Arr(rows))]
            .into_iter()
            .collect(),
    )
}

/// The rate divides exactly the pilot teams handed in — 3 of 4 own
/// pilots attached gives 0.75 — and a different pilot set gives its
/// own rate, so nothing is borrowed: the counted teams are the ones
/// named on the receipt, and the basis says where they came from.
#[test]
fn rate_computed_from_own_pilots_only() {
    let teams = [
        PilotTeam::new("alpha", true),
        PilotTeam::new("beta", true),
        PilotTeam::new("gamma", false),
        PilotTeam::new("delta", true),
    ];
    let receipt = governance_addon::attach_rate(&teams);

    assert_eq!(as_str(field(&receipt, "schema")), "mn-governance-addon/1");
    assert_eq!(
        as_str(field(&receipt, "basis")),
        "own-pilot-teams",
        "the rate must be measured in own pilots, never borrowed"
    );
    assert_eq!(as_num(field(&receipt, "attached")), 3);
    assert_eq!(as_num(field(&receipt, "denominator")), 4);
    let rate = as_rate(field(&receipt, "rate"));
    assert!((rate - 0.75).abs() < 1e-12, "expected 3/4, got {rate}");
    assert!((as_rate(field(&receipt, "attach_rate")) - 0.75).abs() < 1e-12);

    let rows = field(&receipt, "teams")
        .as_array()
        .expect("receipt must list the counted teams");
    assert_eq!(rows.len(), 4);
    for (row, team) in rows.iter().zip(&teams) {
        assert_eq!(as_str(field(row, "id")), team.id);
        assert_eq!(field(row, "attached"), &Value::Bool(team.attached));
    }

    // A different pilot set measures differently: only the teams
    // handed in enter the calculation.
    let receipt =
        governance_addon::run(&args(vec![team_row("alpha", true), team_row("beta", true)]))
            .expect("own pilot teams must produce a receipt");
    assert_eq!(as_num(field(&receipt, "attached")), 2);
    assert_eq!(as_num(field(&receipt, "denominator")), 2);
    assert!((as_rate(field(&receipt, "rate")) - 1.0).abs() < 1e-12);
}

/// With no pilot teams there is nothing to measure: the denominator
/// is present and zero, and the rate is an honest `null` — never a
/// borrowed or assumed number — through both entry points.
#[test]
fn zero_pilots_honest_null() {
    let receipt = governance_addon::attach_rate(&[]);
    assert_eq!(as_num(field(&receipt, "attached")), 0);
    assert_eq!(as_num(field(&receipt, "denominator")), 0);
    assert_eq!(field(&receipt, "rate"), &Value::Null);
    assert_eq!(field(&receipt, "attach_rate"), &Value::Null);
    assert!(
        receipt.to_json().contains("\"rate\":null"),
        "the rendered receipt must say null where there is no rate"
    );

    let via_run =
        governance_addon::run(&args(vec![])).expect("empty pilots must produce a receipt");
    assert_eq!(field(&via_run, "rate"), &Value::Null);
    assert_eq!(as_num(field(&via_run, "denominator")), 0);
}

/// Every receipt carries its denominator, so a rate can never be read
/// without the pilot count behind it: 2 of 5 own pilots attached is
/// reported as attached 2, denominator 5, rate 0.4.
#[test]
fn denominator_present() {
    let receipt = governance_addon::run(&args(vec![
        team_row("alpha", true),
        team_row("beta", false),
        team_row("gamma", true),
        team_row("delta", false),
        team_row("epsilon", false),
    ]))
    .expect("pilot teams must produce a receipt");

    assert!(
        field(&receipt, "denominator").as_u64().is_some(),
        "the denominator field must be present on every receipt"
    );
    assert_eq!(as_num(field(&receipt, "denominator")), 5);
    assert_eq!(as_num(field(&receipt, "total")), 5);
    assert_eq!(as_num(field(&receipt, "attached")), 2);
    let rate = as_rate(field(&receipt, "rate"));
    assert!((rate - 0.4).abs() < 1e-12, "expected 2/5, got {rate}");
}
