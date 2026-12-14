//! F52 — receipt tests for the memory API pilot verdict.
//!
//! Live needs one pilot that sustains at least 10,000 calls per week
//! for at least 8 weeks, on the same pilot. These tests read the
//! receipt returned by `run` and by `verdict`: a pilot at exactly
//! both thresholds going live, a high-volume pilot that ran too
//! briefly killing while being named as the near miss, and zero
//! pilots killing honestly with no near miss invented. The module
//! is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`; no existing crate
//! file is modified.

#[allow(dead_code)]
#[path = "../src/memory_api_pilots.rs"]
mod memory_api_pilots;

use memory_api_pilots::{KILL, LIVE, MIN_CALLS_PER_WEEK, MIN_WEEKS, Pilot, SCHEMA, Value};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .get(key)
            .unwrap_or_else(|| panic!("missing field '{key}'")),
        _ => panic!("expected an object, got {value:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(n) => *n,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(s) => s,
        _ => panic!("expected a string, got {value:?}"),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn pilot_row(id: &str, calls_per_week: u64, weeks: u64) -> Value {
    Value::Obj(
        [
            ("id", Value::Str(id.to_string())),
            ("calls_per_week", Value::Num(calls_per_week)),
            ("weeks", Value::Num(weeks)),
        ]
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect(),
    )
}

fn args(rows: Vec<Value>) -> Value {
    Value::Obj(
        [("pilots".to_string(), Value::Arr(rows))]
            .into_iter()
            .collect(),
    )
}

/// A pilot at exactly both thresholds — 10,000 calls per week for
/// 8 weeks — qualifies on its own and makes the lane live, even
/// alongside a pilot that is nowhere near either threshold.
#[test]
fn qualifying_pilot_is_live() {
    let pilots = [
        Pilot::new("alpha", MIN_CALLS_PER_WEEK, MIN_WEEKS),
        Pilot::new("beta", 500, 2),
    ];
    assert_eq!(
        as_str(field(&memory_api_pilots::verdict(&pilots), "verdict")),
        LIVE
    );

    let receipt = memory_api_pilots::run(&args(vec![
        pilot_row("alpha", MIN_CALLS_PER_WEEK, MIN_WEEKS),
        pilot_row("beta", 500, 2),
    ]))
    .expect("a qualifying pilot must produce a receipt");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(as_str(field(&receipt, "verdict")), LIVE);
    assert_eq!(as_str(field(&receipt, "decision")), "live");
    assert!(as_bool(field(&receipt, "live")));
    assert_eq!(field(&receipt, "gap"), &Value::Null);
    assert_eq!(
        as_num(field(&receipt, "min_calls_per_week")),
        MIN_CALLS_PER_WEEK
    );
    assert_eq!(as_num(field(&receipt, "min_weeks")), MIN_WEEKS);
    assert_eq!(as_num(field(&receipt, "pilots")), 2);
    assert_eq!(as_num(field(&receipt, "qualifying_count")), 1);
    let qualifying_ids: Vec<&str> = as_arr(field(&receipt, "qualifying_pilot_ids"))
        .iter()
        .map(as_str)
        .collect();
    assert_eq!(qualifying_ids, ["alpha"]);
    assert_eq!(
        as_str(field(field(&receipt, "qualifying_pilot"), "id")),
        "alpha"
    );
    assert_eq!(field(&receipt, "near_miss_id"), &Value::Null);
    assert_eq!(field(&receipt, "near_miss"), &Value::Null);

    let rows = as_arr(field(&receipt, "pilot_detail"));
    assert_eq!(rows.len(), 2);
    assert_eq!(as_str(field(&rows[0], "id")), "alpha");
    assert!(as_bool(field(&rows[0], "meets_volume")));
    assert!(as_bool(field(&rows[0], "meets_duration")));
    assert!(as_bool(field(&rows[0], "qualifying")));
    assert!(!as_bool(field(&rows[1], "qualifying")));
    assert!(!as_str(field(&receipt, "receipt_hash")).is_empty());
}

/// A pilot with high weekly volume that ran too briefly does not
/// count: the lane kills on duration and names that pilot as the
/// near miss, with its measured volume and weeks on the receipt.
#[test]
fn high_volume_short_pilot_kills() {
    let receipt = memory_api_pilots::run(&args(vec![pilot_row("burst", 25_000, 3)]))
        .expect("a short high-volume pilot must still produce a receipt");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(as_str(field(&receipt, "verdict")), KILL);
    assert_eq!(as_str(field(&receipt, "decision")), "kill");
    assert!(!as_bool(field(&receipt, "live")));
    assert_eq!(as_str(field(&receipt, "gap")), "insufficient_duration");
    assert_eq!(as_num(field(&receipt, "pilots")), 1);
    assert_eq!(as_num(field(&receipt, "qualifying_count")), 0);
    assert!(as_arr(field(&receipt, "qualifying_pilot_ids")).is_empty());
    assert_eq!(field(&receipt, "qualifying_pilot"), &Value::Null);
    assert_eq!(as_str(field(&receipt, "near_miss_id")), "burst");
    let miss = field(&receipt, "near_miss");
    assert_eq!(as_str(field(miss, "id")), "burst");
    assert_eq!(as_num(field(miss, "calls_per_week")), 25_000);
    assert_eq!(as_num(field(miss, "weeks")), 3);
    assert!(as_bool(field(miss, "meets_volume")));
    assert!(!as_bool(field(miss, "meets_duration")));
    assert!(!as_bool(field(miss, "qualifying")));
    assert!(
        as_str(field(&receipt, "reason")).contains("burst"),
        "a kill must name its near-miss pilot"
    );

    let rows = as_arr(field(&receipt, "pilot_detail"));
    assert_eq!(rows.len(), 1);
    assert_eq!(as_str(field(&rows[0], "id")), "burst");
    assert!(!as_bool(field(&rows[0], "qualifying")));
}

/// Zero pilots at all: the lane kills honestly. The receipt says
/// there were no pilots and invents no near miss to name.
#[test]
fn zero_pilots_honest_kill() {
    let direct = memory_api_pilots::verdict(&[]);
    assert_eq!(as_str(field(&direct, "verdict")), KILL);
    assert!(!as_bool(field(&direct, "live")));

    let receipt =
        memory_api_pilots::run(&args(vec![])).expect("an empty pilot set must produce a receipt");

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(as_str(field(&receipt, "verdict")), KILL);
    assert_eq!(as_str(field(&receipt, "decision")), "kill");
    assert!(!as_bool(field(&receipt, "live")));
    assert_eq!(as_str(field(&receipt, "gap")), "no_pilots");
    assert_eq!(as_num(field(&receipt, "pilots")), 0);
    assert_eq!(as_num(field(&receipt, "pilot_count")), 0);
    assert_eq!(as_num(field(&receipt, "qualifying_count")), 0);
    assert_eq!(field(&receipt, "near_miss_id"), &Value::Null);
    assert_eq!(field(&receipt, "near_miss"), &Value::Null);
    assert!(as_arr(field(&receipt, "pilot_detail")).is_empty());
    assert!(
        as_str(field(&receipt, "reason")).contains("no pilots"),
        "a zero-pilot kill must say so rather than invent a near miss"
    );
    assert!(
        receipt.to_json().contains("\"verdict\":\"Kill\""),
        "the rendered receipt must carry the kill verdict"
    );
}
