//! Wave-6 F69 — three receipt tests for the dead-man switch: an heir acting
//! after the deadline releases, a named refusal when the timer acts alone,
//! and an honest empty case with no heirs to claim the key.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Each test asserts receipt fields rather than trusting the
//! module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/deadman_switch.rs"]
mod deadman_switch;

use deadman_switch::{
    HEARTBEAT_EXTEND_MS, REASON_HEARTBEAT_RECORDED, REASON_HEIR_AFTER_DEADLINE, REASON_NO_HEIRS,
    REASON_TIMER_ALONE_NEVER_RELEASES, SCHEMA, Value, run,
};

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

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

fn switch(deadline_ms: u64, heirs: &[&str]) -> (String, Value) {
    (
        "switch".to_owned(),
        Value::Obj(vec![
            ("deadline_ms".to_owned(), Value::Num(deadline_ms)),
            (
                "heirs".to_owned(),
                Value::Arr(
                    heirs
                        .iter()
                        .map(|heir| Value::Str((*heir).to_owned()))
                        .collect(),
                ),
            ),
        ]),
    )
}

fn check(deadline_ms: u64, heirs: &[&str], now_ms: u64, heir_acted: bool) -> Value {
    run(&Value::Obj(vec![
        switch(deadline_ms, heirs),
        ("now_ms".to_owned(), Value::Num(now_ms)),
        ("released_by_heir".to_owned(), Value::Bool(heir_acted)),
    ]))
    .expect("release receipt")
}

#[test]
fn heir_after_deadline_releases_and_a_replay_repeats_it() {
    let received = check(1000, &["ada", "grace"], 1500, true);

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-deadman-switch/1");
    assert_eq!(field(&received, "may_release"), &Value::Bool(true));
    assert_eq!(
        as_str(field(&received, "reason_code")),
        REASON_HEIR_AFTER_DEADLINE
    );
    assert_eq!(field(&received, "deadline_reached"), &Value::Bool(true));
    assert_eq!(as_num(field(&received, "deadline_ms")), 1000);
    assert_eq!(as_num(field(&received, "heir_count")), 2);
    assert_eq!(as_arr(field(&received, "heirs")).len(), 2);

    let replay = check(1000, &["ada", "grace"], 1500, true);
    assert_eq!(received, replay);

    let extended = run(&Value::Obj(vec![
        switch(1000, &["ada"]),
        ("op".to_owned(), Value::Str("heartbeat".to_owned())),
    ]))
    .expect("heartbeat receipt");
    assert_eq!(
        as_str(field(&extended, "reason_code")),
        REASON_HEARTBEAT_RECORDED
    );
    assert_eq!(as_num(field(&extended, "previous_deadline_ms")), 1000);
    assert_eq!(
        as_num(field(&extended, "deadline_ms")),
        1000 + HEARTBEAT_EXTEND_MS
    );
    assert_eq!(as_num(field(&extended, "heartbeats")), 1);
}

#[test]
fn timer_alone_and_unknown_op_are_refused_by_name() {
    let received = check(1000, &["ada"], 1500, false);

    assert_eq!(field(&received, "may_release"), &Value::Bool(false));
    assert_eq!(
        as_str(field(&received, "reason_code")),
        REASON_TIMER_ALONE_NEVER_RELEASES
    );
    assert!(as_str(field(&received, "reason")).contains("timer alone never releases"));

    let error = run(&Value::Obj(vec![
        switch(1000, &["ada"]),
        ("op".to_owned(), Value::Str("publish".to_owned())),
        ("now_ms".to_owned(), Value::Num(1500)),
    ]))
    .expect_err("an unknown op emits no receipt");
    assert!(error.contains("unknown"), "{error}");
}

#[test]
fn no_heirs_report_an_honest_unlockable_switch() {
    let received = check(2000, &[], 2500, true);

    assert_eq!(as_str(field(&received, "schema")), SCHEMA);
    assert_eq!(field(&received, "may_release"), &Value::Bool(false));
    assert_eq!(as_str(field(&received, "reason_code")), REASON_NO_HEIRS);
    assert_eq!(as_num(field(&received, "heir_count")), 0);
    assert!(as_arr(field(&received, "heirs")).is_empty());
    assert!(as_str(field(&received, "reason")).contains("cannot be released"));
}
