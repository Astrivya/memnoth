//! HA-07 -- receipt tests for the focus contract core.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing crate file is
//! modified, and every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[allow(dead_code)]
#[path = "../src/focus_contract.rs"]
mod focus_contract;

use focus_contract::{MIN_FOCUS_WIDTH, SCHEMA, Value, focusable, footer, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("missing field {key} in {value:?}"))
}

fn as_str(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("expected string, got {value:?}"))
}

fn as_bool(value: &Value) -> bool {
    value
        .as_bool()
        .unwrap_or_else(|| panic!("expected boolean, got {value:?}"))
}

fn as_num(value: &Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("expected number, got {value:?}"))
}

fn as_arr(value: &Value) -> &[Value] {
    value
        .as_arr()
        .unwrap_or_else(|| panic!("expected array, got {value:?}"))
}

fn entry(key: &str, label: &str, works: bool) -> Value {
    Value::Obj(vec![
        ("key".to_owned(), Value::Str(key.to_owned())),
        ("label".to_owned(), Value::Str(label.to_owned())),
        ("works".to_owned(), Value::Bool(works)),
    ])
}

fn receipt(width: u64, footers: &[Value]) -> Value {
    let input = Value::Obj(vec![
        ("width".to_owned(), Value::Num(width)),
        ("footers".to_owned(), Value::Arr(footers.to_vec())),
    ]);
    run(&input).expect("well-formed focus contract request")
}

#[test]
fn width_88_is_focusable() {
    assert_eq!(MIN_FOCUS_WIDTH, 88);
    assert!(focusable(88), "88 columns draws the rail");
    assert!(focusable(200));

    let report = receipt(88, &[entry("tab", "tab pane", true)]);
    assert_eq!(as_str(field(&report, "schema")), SCHEMA);
    assert_eq!(as_num(field(&report, "width")), 88);
    assert_eq!(
        as_num(field(&report, "min_focus_width")),
        MIN_FOCUS_WIDTH as u64
    );
    assert!(as_bool(field(&report, "focusable")));
    assert!(!as_bool(field(&report, "invisible_focus")));
    assert!(as_bool(field(&report, "honest")));
    assert!(as_arr(field(&report, "dishonest_footers")).is_empty());
    assert!(as_bool(field(&report, "contract_holds")));

    let judged = &as_arr(field(&report, "footers"))[0];
    assert!(as_bool(field(judged, "honest")));
    assert!(!as_bool(field(judged, "dishonest")));
}

#[test]
fn width_87_is_not_focusable() {
    assert!(!focusable(87), "87 columns draws no rail to focus");
    assert!(!focusable(0));

    // Even an honest footer cannot rescue a width with no rail: the
    // contract fails on focus, by name, in the receipt.
    let report = receipt(87, &[entry("tab", "tab pane", true)]);
    assert_eq!(as_num(field(&report, "width")), 87);
    assert!(!as_bool(field(&report, "focusable")));
    assert!(as_bool(field(&report, "invisible_focus")));
    assert!(as_bool(field(&report, "honest")));
    assert!(
        !as_bool(field(&report, "contract_holds")),
        "no invisible focus: 87 columns must not hold rail focus"
    );
}

#[test]
fn dishonest_footer_is_flagged_by_name() {
    // Directly: the label promises `esc` returns to the transcript, but the
    // key does not work -- flagged, with the label as its name.
    let judged = footer("esc", "esc transcript", false);
    assert!(as_bool(field(&judged, "claims_key")));
    assert!(!as_bool(field(&judged, "works")));
    assert!(as_bool(field(&judged, "dishonest")));
    assert!(!as_bool(field(&judged, "honest")));
    assert_eq!(as_str(field(&judged, "flag")), "esc transcript");
    assert!(
        as_str(field(&judged, "reason")).contains("esc transcript"),
        "the reason names the broken promise"
    );

    // Controls: a working claim is honest, and a label that never names the
    // key makes no claim to break.
    let working = footer("tab", "tab pane", true);
    assert!(as_bool(field(&working, "honest")));
    assert_eq!(field(&working, "flag"), &Value::Null);
    let unclaimed = footer("esc", "transcript", false);
    assert!(!as_bool(field(&unclaimed, "claims_key")));
    assert!(as_bool(field(&unclaimed, "honest")));

    // In the receipt, only the dishonest label is listed -- by name -- and
    // the contract fails on honesty even at a focusable width.
    let report = receipt(
        88,
        &[
            entry("tab", "tab pane", true),
            entry("esc", "esc transcript", false),
            entry("alt+m", "alt+m models", true),
        ],
    );
    assert!(as_bool(field(&report, "focusable")));
    assert!(!as_bool(field(&report, "honest")));
    assert!(!as_bool(field(&report, "contract_holds")));
    let flagged = as_arr(field(&report, "dishonest_footers"));
    assert_eq!(flagged.len(), 1);
    assert_eq!(as_str(&flagged[0]), "esc transcript");
    let entries = as_arr(field(&report, "footers"));
    assert_eq!(as_str(field(&entries[1], "flag")), "esc transcript");
    assert!(as_bool(field(&entries[0], "honest")));
    assert!(as_bool(field(&entries[2], "honest")));
}
