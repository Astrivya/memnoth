//! HA-55: the remedy table core answers every failure the same way.
//!
//! A known code renders the exact `cause | fix | run` line on every
//! surface, an unknown code is refused by name with no generic fallback,
//! and a row with an empty cause, fix or run is a validation error.

#[allow(dead_code)]
#[path = "../src/remedy_table.rs"]
mod remedy_table_core;

use remedy_table_core::{
    Remedy, Value as CoreValue, lookup, lookup_required, render, run, validate,
};

fn sample_table() -> Vec<Remedy> {
    vec![
        Remedy::new(
            "MN_VAULT_LOCKED",
            "vault is locked by another process",
            "close the holding process, then retry",
            "mn vault status",
        ),
        Remedy::new(
            "MN_GRAPH_STALE",
            "graph index predates the last commit",
            "rebuild the index",
            "mn kg index",
        ),
    ]
}

fn core_obj(fields: Vec<(&str, CoreValue)>) -> CoreValue {
    CoreValue::Obj(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

fn core_get<'a>(value: &'a CoreValue, key: &str) -> Option<&'a CoreValue> {
    match value {
        CoreValue::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn core_field<'a>(value: &'a CoreValue, key: &str) -> &'a CoreValue {
    core_get(value, key).unwrap_or_else(|| panic!("missing field '{key}' in {value:?}"))
}

fn core_str(value: &CoreValue) -> &str {
    match value {
        CoreValue::Str(text) => text,
        _ => panic!("expected a string, got {value:?}"),
    }
}

fn remedy_value(row: &Remedy) -> CoreValue {
    core_obj(vec![
        ("code", CoreValue::Str(row.code.clone())),
        ("cause", CoreValue::Str(row.cause.clone())),
        ("fix", CoreValue::Str(row.fix.clone())),
        ("run", CoreValue::Str(row.run.clone())),
    ])
}

fn table_value(rows: &[Remedy]) -> CoreValue {
    CoreValue::Arr(rows.iter().map(remedy_value).collect())
}

#[test]
fn known_code_renders_exact_line() {
    let table = sample_table();
    let expected = "vault is locked by another process | close the holding process, then retry | mn vault status";

    let found = lookup(&table, "MN_VAULT_LOCKED").expect("known code is in the table");
    assert_eq!(render(&found), expected, "the direct rendering is exact");
    assert_eq!(
        found.to_line(),
        expected,
        "the row rendering is the same line"
    );
    assert!(
        !render(&found).contains('\n'),
        "the rendered remedy is a single line"
    );

    // Through the IPC entry point the receipt carries the identical line,
    // so no surface can reword what a failure means.
    let receipt = run(&core_obj(vec![
        ("code", CoreValue::Str("MN_VAULT_LOCKED".to_owned())),
        ("table", table_value(&table)),
    ]))
    .expect("known code resolves");
    assert_eq!(
        core_str(core_field(&receipt, "schema")),
        "mn-remedy-table/1"
    );
    assert_eq!(core_str(core_field(&receipt, "code")), "MN_VAULT_LOCKED");
    assert_eq!(
        core_str(core_field(&receipt, "rendered")),
        expected,
        "the receipt rendering is the identical line"
    );
}

#[test]
fn unknown_code_is_refused_by_name() {
    let table = sample_table();

    assert!(
        lookup(&table, "MN_NO_SUCH_CODE").is_none(),
        "an unknown code has no row and no generic fallback"
    );

    let direct = lookup_required(&table, "MN_NO_SUCH_CODE")
        .expect_err("an unknown code must be refused, not answered generically");
    assert!(
        direct.message().contains("MN_NO_SUCH_CODE"),
        "the refusal names the code asked for: {}",
        direct.message()
    );
    assert!(
        direct.message().contains("unknown remedy code"),
        "the refusal says what went wrong: {}",
        direct.message()
    );

    let receipt = run(&core_obj(vec![
        ("code", CoreValue::Str("MN_NO_SUCH_CODE".to_owned())),
        ("table", table_value(&table)),
    ]))
    .expect_err("an unknown code must be refused through run as well");
    assert!(
        receipt.message().contains("MN_NO_SUCH_CODE"),
        "run refuses by name too: {}",
        receipt.message()
    );
}

#[test]
fn empty_cause_fix_or_run_is_a_validation_error() {
    let valid = sample_table()[0].clone();
    validate(&valid).expect("the sample row is valid");

    for field in ["cause", "fix", "run"] {
        let mut row = valid.clone();
        match field {
            "cause" => row.cause = "  ".to_owned(),
            "fix" => row.fix = String::new(),
            "run" => row.run = "\t".to_owned(),
            _ => unreachable!(),
        }
        let error = validate(&row).expect_err("an empty cause, fix or run must not validate");
        assert!(
            error.message().contains(field),
            "the validation error names the empty field '{field}': {}",
            error.message()
        );
        assert!(
            error.message().contains("MN_VAULT_LOCKED"),
            "the validation error names the row's code: {}",
            error.message()
        );

        let receipt = run(&core_obj(vec![
            ("code", CoreValue::Str("MN_VAULT_LOCKED".to_owned())),
            ("table", table_value(&[row])),
        ]))
        .expect_err("an empty field must be refused through run as well");
        assert!(
            receipt.message().contains(field),
            "run names the empty field '{field}': {}",
            receipt.message()
        );
    }
}
