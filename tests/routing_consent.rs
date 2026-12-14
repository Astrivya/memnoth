//! Wave-6 F42 — three receipt tests for the consent loop: accept/decline
//! recorded on a pass, a named refusal with no receipt, and an empty proposal
//! set reported honestly.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Each test asserts receipt fields rather than trusting the
//! module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/routing_consent.rs"]
mod routing_consent;

use routing_consent::{SCHEMA, Value, run};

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

fn maybe_field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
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

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

fn proposal(id: &str, candidate: &str, consent: &str) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("candidate".to_owned(), Value::Str(candidate.to_owned())),
        ("consent".to_owned(), Value::Str(consent.to_owned())),
    ])
}

fn receipt(proposals: Vec<Value>) -> Value {
    run(&Value::Obj(vec![(
        "proposals".to_owned(),
        Value::Arr(proposals),
    )]))
    .expect("routing consent receipt")
}

#[test]
fn accept_and_decline_are_recorded_without_a_leaderboard() {
    let received = receipt(vec![
        proposal("p1", "ada", "accept"),
        proposal("p2", "grace", "decline"),
        proposal("p3", "linus", "pending"),
    ]);

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-routing-consent/1");
    assert_eq!(as_num(field(&received, "proposals")), 3);
    assert_eq!(as_num(field(&received, "accepted")), 1);
    assert_eq!(as_num(field(&received, "declined")), 1);
    assert_eq!(as_num(field(&received, "pending")), 1);

    let rows = as_arr(field(&received, "decisions"));
    assert_eq!(rows.len(), 3);
    assert_eq!(as_str(field(&rows[0], "id")), "p1");
    assert_eq!(as_str(field(&rows[0], "candidate")), "ada");
    assert_eq!(as_str(field(&rows[0], "consent")), "accept");
    assert_eq!(as_str(field(&rows[1], "consent")), "decline");
    assert_eq!(as_str(field(&rows[2], "consent")), "pending");

    let scope = as_str(field(&received, "scope"));
    assert!(scope.contains("no leaderboards"), "{scope}");
    assert!(maybe_field(&received, "leaderboard").is_none());
    assert!(maybe_field(&received, "ranking").is_none());
    assert!(
        received
            .to_json_string()
            .contains("\"schema\":\"mn-routing-consent/1\"")
    );
}

#[test]
fn leaderboard_mode_and_unknown_consent_are_refused() {
    let error = run(&Value::Obj(vec![
        (
            "proposals".to_owned(),
            Value::Arr(vec![proposal("p1", "ada", "accept")]),
        ),
        ("mode".to_owned(), Value::Str("leaderboard".to_owned())),
    ]))
    .expect_err("a leaderboard request emits no receipt");
    assert!(error.contains("leaderboard"), "{error}");
    assert!(error.contains("refused"), "{error}");

    let error = run(&Value::Arr(vec![proposal("p1", "ada", "rank")]))
        .expect_err("an unrecorded consent value emits no receipt");
    assert!(error.contains("rank"), "{error}");
}

#[test]
fn empty_proposals_report_zero_without_decisions() {
    let received = receipt(vec![]);

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(as_num(field(&received, "proposals")), 0);
    assert_eq!(as_num(field(&received, "accepted")), 0);
    assert_eq!(as_num(field(&received, "declined")), 0);
    assert_eq!(as_num(field(&received, "pending")), 0);
    assert!(as_arr(field(&received, "decisions")).is_empty());
    assert!(maybe_field(&received, "leaderboard").is_none());
}
