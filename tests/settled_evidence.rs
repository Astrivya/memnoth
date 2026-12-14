//! HA-34 receipts for settled evidence capture.
//!
//! The module is included by source path, so these tests compile with a
//! plain `rustc --test` before — and independently of — the
//! `pub mod settled_evidence;` line in `lib.rs`. Three receipts:
//! 1. capture lists all three id classes verbatim with counts;
//! 2. an id `known` cannot resolve is flagged uncitable by class and
//!    position;
//! 3. an empty capture is honest: empty lists, zero counts, no
//!    fabricated ids.

#[allow(dead_code)]
#[path = "../src/settled_evidence.rs"]
mod settled_evidence;

use settled_evidence::{SCHEMA, Settled, Value, capture, resolvable, run};

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}' in {:?}", value)),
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

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {:?}", value),
    }
}

fn ids(value: &Value) -> Vec<&str> {
    as_arr(value).iter().map(as_str).collect()
}

fn fixture() -> Settled {
    Settled {
        tool_ids: vec!["tool-a".to_owned(), "tool-b".to_owned()],
        vault_ids: vec!["vault-1".to_owned()],
        dropped: vec!["tool-gone".to_owned(), "vault-gone".to_owned()],
    }
}

#[test]
fn capture_lists_all_id_classes_with_counts() {
    let receipt = capture(&fixture());

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(SCHEMA, "mn-settled-evidence/1");
    assert_eq!(as_str(field(&receipt, "basis")), "settled");
    assert!(!as_bool(field(&receipt, "recomputed")));

    assert_eq!(ids(field(&receipt, "tool_ids")), ["tool-a", "tool-b"]);
    assert_eq!(ids(field(&receipt, "vault_ids")), ["vault-1"]);
    assert_eq!(ids(field(&receipt, "dropped")), ["tool-gone", "vault-gone"]);

    let counts = field(&receipt, "counts");
    assert_eq!(as_num(field(counts, "tool_ids")), 2);
    assert_eq!(as_num(field(counts, "vault_ids")), 1);
    assert_eq!(as_num(field(counts, "dropped")), 2);
    assert_eq!(as_num(field(counts, "total")), 5);

    // The wire entry point captures the same lists, and without `known`
    // it claims nothing about resolvability.
    let wire = run(&Value::Obj(vec![
        (
            "tool_ids".to_owned(),
            Value::Arr(vec![Value::Str("tool-a".to_owned())]),
        ),
        (
            "vault_ids".to_owned(),
            Value::Arr(vec![Value::Str("vault-1".to_owned())]),
        ),
    ]))
    .expect("settled receipt");
    assert_eq!(ids(field(&wire, "tool_ids")), ["tool-a"]);
    assert_eq!(ids(field(&wire, "dropped")), Vec::<&str>::new());
    assert_eq!(as_num(field(field(&wire, "counts"), "total")), 2);
    assert!(!as_bool(field(&wire, "known_supplied")));
    assert_eq!(*field(&wire, "resolvable"), Value::Null);
}

#[test]
fn uncitable_row_is_flagged_by_class_and_position() {
    let receipt = capture(&Settled {
        tool_ids: vec!["tool-a".to_owned()],
        vault_ids: vec!["vault-1".to_owned(), "vault-ghost".to_owned()],
        dropped: vec!["tool-gone".to_owned()],
    });
    // Everything resolves except the second vault id.
    let known = vec![
        "tool-a".to_owned(),
        "vault-1".to_owned(),
        "tool-gone".to_owned(),
    ];
    let verdict = resolvable(&receipt, &known);

    assert!(!as_bool(field(&verdict, "resolvable")));
    assert_eq!(as_num(field(&verdict, "uncitable_count")), 1);
    assert_eq!(as_num(field(&verdict, "known_count")), 3);
    assert_eq!(as_num(field(&verdict, "total")), 4);

    let uncitable = as_arr(field(&verdict, "uncitable"));
    assert_eq!(uncitable.len(), 1);
    assert_eq!(as_str(field(&uncitable[0], "class")), "vault_ids");
    assert_eq!(as_num(field(&uncitable[0], "position")), 1);
    assert_eq!(as_str(field(&uncitable[0], "id")), "vault-ghost");

    // Every row is annotated, in tool/vault/dropped order, so the
    // flagged row can be located without recomputing anything.
    let rows = as_arr(field(&verdict, "rows"));
    assert_eq!(rows.len(), 4);
    assert_eq!(as_str(field(&rows[0], "class")), "tool_ids");
    assert_eq!(as_num(field(&rows[0], "position")), 0);
    assert!(as_bool(field(&rows[0], "citable")));
    assert_eq!(as_str(field(&rows[2], "id")), "vault-ghost");
    assert_eq!(as_num(field(&rows[2], "position")), 1);
    assert!(!as_bool(field(&rows[2], "citable")));
    assert!(as_bool(field(&rows[3], "citable")));

    // With the ghost supplied, the same receipt resolves cleanly.
    let mut known_with_ghost = known.clone();
    known_with_ghost.push("vault-ghost".to_owned());
    let clean = resolvable(&receipt, &known_with_ghost);
    assert!(as_bool(field(&clean, "resolvable")));
    assert_eq!(as_num(field(&clean, "uncitable_count")), 0);
    assert!(as_arr(field(&clean, "uncitable")).is_empty());
}

#[test]
fn empty_capture_is_honest() {
    let receipt = capture(&Settled::default());

    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(as_str(field(&receipt, "basis")), "settled");
    for class in ["tool_ids", "vault_ids", "dropped"] {
        assert!(
            as_arr(field(&receipt, class)).is_empty(),
            "{class} is an empty list, not a fabricated id"
        );
    }
    let counts = field(&receipt, "counts");
    for key in ["tool_ids", "vault_ids", "dropped", "total"] {
        assert_eq!(as_num(field(counts, key)), 0, "{key} count is zero");
    }
    let rendered = receipt.to_json_string();
    assert!(rendered.contains("\"tool_ids\":[]"), "{}", rendered);
    assert!(rendered.contains("\"vault_ids\":[]"), "{}", rendered);
    assert!(rendered.contains("\"dropped\":[]"), "{}", rendered);

    // No uncitable rows on an empty receipt, and the zero counts are
    // what show nothing was cited.
    let verdict = resolvable(&receipt, &[]);
    assert_eq!(as_num(field(&verdict, "uncitable_count")), 0);
    assert!(as_arr(field(&verdict, "rows")).is_empty());
    assert_eq!(as_num(field(&verdict, "total")), 0);

    // An empty wire object is the same honest empty capture.
    let wire = run(&Value::Obj(vec![])).expect("empty settled receipt");
    assert!(as_arr(field(&wire, "tool_ids")).is_empty());
    assert_eq!(as_num(field(field(&wire, "counts"), "total")), 0);
    assert!(!as_bool(field(&wire, "known_supplied")));
    assert_eq!(*field(&wire, "resolvable"), Value::Null);
}
