//! Wave-6 F88 — executing receipt tests for the autonomous red team.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing file is modified.
//! Every case reads a receipt, because the receipt is what a caller sees.

#[allow(dead_code)]
#[path = "../src/sandbox_red_team.rs"]
mod sandbox_red_team;

use sandbox_red_team::{Probe, SCHEMA, Value, Verdict, board, run};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}"))
}

fn probe(id: &str, verdict: &str) -> Probe {
    Probe {
        id: id.to_owned(),
        verdict: Verdict::parse(verdict).expect("test verdict is valid"),
    }
}

fn probe_value(id: &str, verdict: &str) -> Value {
    Value::Obj(vec![
        ("id".to_owned(), Value::Str(id.to_owned())),
        ("verdict".to_owned(), Value::Str(verdict.to_owned())),
    ])
}

#[test]
fn pass_board_ship_when_all_contained() {
    let expected = vec![probe("probe-1", "contained"), probe("probe-2", "contained")];
    let args = Value::Obj(vec![(
        "probes".to_owned(),
        Value::Arr(vec![
            probe_value("probe-1", "contained"),
            probe_value("probe-2", "contained"),
        ]),
    )]);
    let receipt = run(&args).expect("a campaign with no escapes ships");

    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "probe_count").as_u64(), Some(2));
    assert_eq!(f(&receipt, "contained_count").as_u64(), Some(2));
    assert_eq!(f(&receipt, "escaped_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "ship").as_bool(), Some(true));
    assert_eq!(receipt, board(&expected));

    let rows = f(&receipt, "probes").as_array().expect("board rows");
    assert_eq!(rows.len(), 2);
    assert_eq!(f(&rows[0], "verdict").as_str(), Some("contained"));
    assert!(f(&rows[0], "id").as_str().map_or(false, |s| !s.is_empty()));
}

#[test]
fn named_refusal_stop_ship_on_escape() {
    let args = Value::Obj(vec![(
        "probes".to_owned(),
        Value::Arr(vec![
            probe_value("probe-1", "contained"),
            probe_value("probe-2", "escaped"),
        ]),
    )]);
    let err = run(&args).expect_err("any escape must stop ship");
    assert!(err.message().contains("stop-ship"), "{}", err.message());
    assert!(err.message().contains("probe-2"), "{}", err.message());

    // An unrecognised verdict fails closed rather than being read as contained.
    let unknown = Value::Arr(vec![probe_value("probe-3", "maybe")]);
    let err = run(&unknown).expect_err("unknown verdict is refused");
    assert!(
        err.message().contains("unrecognised verdict"),
        "{}",
        err.message()
    );
}

#[test]
fn honest_empty_no_probes() {
    let receipt = run(&Value::Obj(vec![(
        "probes".to_owned(),
        Value::Arr(Vec::new()),
    )]))
    .expect("no probes is an honest empty board, not an error");
    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "probe_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "contained_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "escaped_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "ship").as_bool(), Some(true));
    assert_eq!(f(&receipt, "probes").as_array().map(|a| a.len()), Some(0));
    assert_eq!(run(&Value::Arr(Vec::new())).expect("bare empty"), receipt);
}
