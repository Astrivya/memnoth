//! Wave-6 F155 — receipt tests for the per-call figure grounding core.
//!
//! Compiled with plain `rustc --test` as well as under `cargo test`: the module
//! is pulled in by path, so no change to `src/lib.rs` is needed to run these.
//! Each test inspects the receipt returned by `run` and by the direct `check`
//! entry, because the receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../src/cost_grounding.rs"]
mod cost_grounding;

use std::collections::BTreeMap;

use cost_grounding::{COUNTER_SOURCE, Error, Figure, SCHEMA, Value, check, run};

fn figures(entries: &[(&str, &str, u64, u64)]) -> Vec<Figure> {
    entries
        .iter()
        .map(|(id, source, calls, units)| Figure::new(*id, *source, *calls, *units))
        .collect()
}

fn args(entries: &[(&str, &str, u64, u64)]) -> Value {
    Value::Obj(BTreeMap::from([(
        "figures".to_string(),
        Value::Arr(
            entries
                .iter()
                .map(|(id, source, calls, units)| {
                    Value::Obj(BTreeMap::from([
                        ("id".to_string(), Value::Str((*id).to_string())),
                        ("source".to_string(), Value::Str((*source).to_string())),
                        ("calls".to_string(), Value::Num(*calls)),
                        ("total_units".to_string(), Value::Num(*units)),
                    ]))
                })
                .collect(),
        ),
    )]))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing `{key}`"))
}

/// Counter-sourced figures pass with per-call values derived from the supplied
/// denominators, and `run` and `check` return the same receipt.
#[test]
fn counter_grounded_figures_pass() {
    let entries: [(&str, &str, u64, u64); 2] = [
        ("lane-a", COUNTER_SOURCE, 4, 100),
        ("lane-b", COUNTER_SOURCE, 2, 7),
    ];
    let direct = check(&figures(&entries));
    let receipt = run(&args(&entries)).expect("counter-sourced figures produce a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "figure_count"), &Value::Num(2));
    assert_eq!(field(&receipt, "refused"), &Value::Null);
    assert_eq!(field(&receipt, "passed"), &Value::Bool(true));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(true));
    assert_eq!(field(&receipt, "status"), &Value::Str("pass".to_string()));

    let grounded = field(&receipt, "grounded")
        .as_array()
        .expect("a pass lists grounded figures");
    assert_eq!(grounded.len(), 2);
    assert_eq!(
        grounded[0].get("id"),
        Some(&Value::Str("lane-a".to_string()))
    );
    assert_eq!(grounded[0].get("calls"), Some(&Value::Num(4)));
    assert_eq!(grounded[0].get("total_units"), Some(&Value::Num(100)));
    assert_eq!(grounded[0].get("units_per_call"), Some(&Value::Num(25)));
    assert_eq!(grounded[1].get("units_per_call"), Some(&Value::Num(3)));

    let reason = field(&receipt, "reason")
        .as_str()
        .expect("a pass names its reason");
    assert!(
        reason.contains("2"),
        "reason names the denominator: {reason}"
    );
}

/// An estimate source, a missing denominator, and a repeated id are each
/// named refusals; structurally malformed input is an indexed error.
#[test]
fn ungrounded_figures_are_named_refusals() {
    let estimate =
        run(&args(&[("lane-a", "estimate", 4, 100)])).expect("a refusal is still a receipt");
    assert_eq!(estimate, check(&figures(&[("lane-a", "estimate", 4, 100)])));
    assert_eq!(
        field(&estimate, "status"),
        &Value::Str("refused".to_string())
    );
    assert_eq!(field(&estimate, "passed"), &Value::Bool(false));
    assert_eq!(field(&estimate, "grounded"), &Value::Arr(Vec::new()));
    let refused = field(&estimate, "refused");
    assert_eq!(refused.get("id"), Some(&Value::Str("lane-a".to_string())));
    assert_eq!(
        refused.get("source"),
        Some(&Value::Str("estimate".to_string()))
    );
    let reason = field(&estimate, "reason")
        .as_str()
        .expect("a refusal names its reason");
    assert!(
        reason.contains("estimate"),
        "reason names the source: {reason}"
    );
    assert!(
        reason.contains("counter"),
        "reason names the requirement: {reason}"
    );

    let no_denominator = check(&figures(&[("lane-a", COUNTER_SOURCE, 0, 100)]));
    assert_eq!(
        field(&no_denominator, "status"),
        &Value::Str("refused".to_string())
    );
    assert!(
        field(&no_denominator, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("denominator"))
    );

    let duplicates = check(&figures(&[
        ("lane-a", COUNTER_SOURCE, 4, 100),
        ("lane-a", COUNTER_SOURCE, 2, 50),
    ]));
    assert_eq!(
        field(&duplicates, "status"),
        &Value::Str("refused".to_string())
    );
    assert!(
        field(&duplicates, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("duplicate"))
    );

    let malformed = Value::Obj(BTreeMap::from([(
        "figures".to_string(),
        Value::Arr(vec![Value::Obj(BTreeMap::from([(
            "id".to_string(),
            Value::Str("lane-a".to_string()),
        )]))]),
    )]));
    let error: Error = run(&malformed).expect_err("missing provenance is refused, not defaulted");
    assert!(
        error.message().contains('0'),
        "error names the index: {error}"
    );
    assert!(
        error.message().contains("source"),
        "error names the field: {error}"
    );
}

/// No figures ground nothing: the receipt is honest unverifiability with an
/// empty grounded list, never an empty success.
#[test]
fn empty_figures_are_honest_unverified() {
    let direct = check(&[]);
    let receipt = run(&args(&[])).expect("empty evidence still gets a receipt");
    assert_eq!(direct, receipt, "run and check agree exactly");

    assert_eq!(field(&receipt, "schema"), &Value::Str(SCHEMA.to_string()));
    assert_eq!(field(&receipt, "figure_count"), &Value::Num(0));
    assert_eq!(field(&receipt, "grounded"), &Value::Arr(Vec::new()));
    assert_eq!(field(&receipt, "refused"), &Value::Null);
    assert_eq!(field(&receipt, "passed"), &Value::Bool(false));
    assert_eq!(field(&receipt, "verified"), &Value::Bool(false));
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("unverified".to_string())
    );
    assert!(
        field(&receipt, "reason")
            .as_str()
            .is_some_and(|reason| reason.contains("unverified"))
    );

    let missing = Value::Obj(BTreeMap::new());
    let receipt = run(&missing).expect("a missing array is honest empty evidence");
    assert_eq!(
        field(&receipt, "status"),
        &Value::Str("unverified".to_string())
    );
}
