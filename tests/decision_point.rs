//! HA-17 receipts: the tier-by-autonomy matrix is exact, `T3` is never
//! waived, and an unknown tier or autonomy word fails closed to `deny`.
//!
//! The module is included by source path, so these tests compile both
//! with a plain `rustc --test` and under `cargo test`; no existing crate
//! file is changed. Each receipt is asserted field by field rather than
//! trusting the module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/decision_point.rs"]
mod decision_point;

use decision_point::{SCHEMA, Value, decide, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{}' in {:?}", key, value)),
        _ => panic!("expected an object, got {:?}", value),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {:?}", value),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {:?}", value),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {:?}", value),
    }
}

/// One decision-point call in the wire shape [`run`] reads.
fn call(tier: u64, autonomy: &str) -> Value {
    Value::Obj(vec![
        ("tier".to_owned(), Value::Num(tier)),
        ("autonomy".to_owned(), Value::Str(autonomy.to_owned())),
    ])
}

#[test]
fn matrix_rows_t0_to_t3_by_autonomy_are_exact() {
    // Every tier crossed with every stored autonomy word, plus the bare
    // `accept` spelling of `accept-edits`: T0 always denies, T1 always
    // allows, T2 asks only at `ask`, and T3 always asks.
    let cases: &[(u8, &str, &str)] = &[
        (0, "ask", "deny"),
        (0, "accept-edits", "deny"),
        (0, "accept", "deny"),
        (0, "auto", "deny"),
        (1, "ask", "allow"),
        (1, "accept-edits", "allow"),
        (1, "accept", "allow"),
        (1, "auto", "allow"),
        (2, "ask", "ask"),
        (2, "accept-edits", "allow"),
        (2, "accept", "allow"),
        (2, "auto", "allow"),
        (3, "ask", "ask"),
        (3, "accept-edits", "ask"),
        (3, "accept", "ask"),
        (3, "auto", "ask"),
    ];
    for &(tier, autonomy, expected) in cases {
        assert_eq!(
            decide(tier, autonomy),
            expected,
            "T{tier} at autonomy {autonomy:?}"
        );
    }

    // The same answer, as a receipt: a waived T2 records the tier and
    // autonomy it decided on, with `waived` set and `valid` true.
    let receipt = run(&call(2, "auto")).expect("waived T2 receipt");
    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-decision-point/1");
    assert_eq!(as_num(field(&receipt, "tier")), 2);
    assert_eq!(as_str(field(&receipt, "autonomy")), "auto");
    assert_eq!(as_str(field(&receipt, "decision")), "allow");
    assert!(as_bool(field(&receipt, "waived")));
    assert!(as_bool(field(&receipt, "valid")));
    assert!(
        receipt
            .to_json_string()
            .contains("\"schema\":\"mn-decision-point/1\"")
    );
}

#[test]
fn t3_is_never_waived() {
    for autonomy in ["ask", "accept-edits", "accept", "auto"] {
        assert_eq!(decide(3, autonomy), "ask", "T3 at {autonomy:?} still asks");

        let receipt = run(&call(3, autonomy)).expect("T3 receipt");
        assert_eq!(as_str(field(&receipt, "decision")), "ask");
        assert!(
            !as_bool(field(&receipt, "waived")),
            "T3 at {autonomy:?} is not waived"
        );
        assert!(as_bool(field(&receipt, "valid")));
    }
}

#[test]
fn invalid_tier_or_autonomy_fails_closed() {
    // An unknown tier denies at every autonomy, and an unknown autonomy
    // word denies even at T1, where a recognised word allows: validation
    // comes before the tier rules, so a typo cannot ride in unasked.
    assert_eq!(decide(4, "auto"), "deny");
    assert_eq!(decide(u8::MAX, "ask"), "deny");
    assert_eq!(decide(1, "bogus"), "deny");
    assert_eq!(decide(2, "sometimes"), "deny");
    assert_eq!(decide(3, ""), "deny");

    // Through `run`, a well-formed call naming an unknown word still
    // leaves a receipt — decision `deny`, `valid` false — so the refusal
    // is on the record.
    let receipt = run(&call(1, "bogus")).expect("fail-closed receipt");
    assert_eq!(as_str(field(&receipt, "decision")), "deny");
    assert!(!as_bool(field(&receipt, "valid")));
    assert!(!as_bool(field(&receipt, "waived")));

    // A malformed call — a field missing — emits no receipt at all.
    let missing_tier = Value::Obj(vec![("autonomy".to_owned(), Value::Str("auto".to_owned()))]);
    assert!(run(&missing_tier).is_err(), "a missing tier refuses");
}
