//! Wave-6 F89 — executing receipt tests for the memory compiler.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test` as well as under `cargo test`. No existing file is modified.
//! Every case reads a receipt, because the receipt is what a caller sees.

#[allow(dead_code)]
#[path = "../src/memory_compile.rs"]
mod memory_compile;

use memory_compile::{SCHEMA, Slot, Value, compile, run};

fn f<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt is missing field {key}"))
}

fn slot(name: &str, weight: u64, required: bool) -> Value {
    Value::Obj(vec![
        ("name".to_owned(), Value::Str(name.to_owned())),
        ("weight".to_owned(), Value::Num(weight)),
        ("required".to_owned(), Value::Bool(required)),
    ])
}

fn string_names(receipt: &Value, key: &str) -> Vec<String> {
    f(receipt, key)
        .as_array()
        .expect("array field")
        .iter()
        .map(|v| v.as_str().expect("string name").to_owned())
        .collect()
}

#[test]
fn pass_compiles_retargets_and_collapses_to_diet() {
    let slots = vec![
        Slot {
            name: "main".to_owned(),
            weight: 4,
            required: true,
        },
        Slot {
            name: "notes".to_owned(),
            weight: 3,
            required: false,
        },
        Slot {
            name: "graph".to_owned(),
            weight: 5,
            required: false,
        },
    ];
    let args = Value::Obj(vec![
        (
            "slots".to_owned(),
            Value::Arr(vec![
                slot("main", 4, true),
                slot("notes", 3, false),
                slot("graph", 5, false),
            ]),
        ),
        ("budget".to_owned(), Value::Num(12)),
        (
            "previous".to_owned(),
            Value::Arr(vec![Value::Str("graph".to_owned())]),
        ),
        ("verify".to_owned(), Value::Bool(true)),
    ]);
    let receipt = run(&args).expect("a budget that fits compiles and verifies");

    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "budget").as_u64(), Some(12));
    assert_eq!(f(&receipt, "slot_count").as_u64(), Some(3));
    assert_eq!(f(&receipt, "included_count").as_u64(), Some(3));
    assert_eq!(f(&receipt, "omitted_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "collapsed_to_diet").as_bool(), Some(false));
    assert_eq!(
        string_names(&receipt, "plan"),
        vec!["main", "notes", "graph"]
    );
    assert_eq!(
        string_names(&receipt, "missing_required"),
        Vec::<String>::new()
    );
    assert_eq!(
        receipt,
        compile(&slots, 12, Some(&["graph".to_owned()]), true)
    );

    let diff = f(&receipt, "diff");
    assert_eq!(
        diff.get("added").and_then(Value::as_array).map(|a| a.len()),
        Some(2)
    );
    assert_eq!(
        diff.get("removed")
            .and_then(Value::as_array)
            .map(|a| a.len()),
        Some(0)
    );

    // Retarget to a tight budget with verification on: the required slot no
    // longer fits, so the compiler collapses to a diet of required slots.
    let tight = Value::Obj(vec![
        (
            "slots".to_owned(),
            Value::Arr(vec![slot("main", 4, true), slot("notes", 3, false)]),
        ),
        ("budget".to_owned(), Value::Num(2)),
        ("verify".to_owned(), Value::Bool(true)),
    ]);
    let diet = run(&tight).expect("verify failure collapses to diet, not an error");
    assert_eq!(f(&diet, "collapsed_to_diet").as_bool(), Some(true));
    assert!(
        f(&diet, "diet_reason")
            .as_str()
            .map_or(false, |s| s.contains("verify failed"))
    );
    assert_eq!(string_names(&diet, "plan"), vec!["main"]);
    assert_eq!(string_names(&diet, "missing_required"), vec!["main"]);
}

#[test]
fn named_refusal_malformed_input() {
    // A string weight is refused rather than guessed at.
    let bad_weight = Value::Obj(vec![
        (
            "slots".to_owned(),
            Value::Arr(vec![Value::Obj(vec![
                ("name".to_owned(), Value::Str("main".to_owned())),
                ("weight".to_owned(), Value::Str("four".to_owned())),
            ])]),
        ),
        ("budget".to_owned(), Value::Num(12)),
    ]);
    let err = run(&bad_weight).expect_err("invalid weight must be refused");
    assert!(
        err.message().contains("compile refused"),
        "{}",
        err.message()
    );
    assert!(err.message().contains("weight"), "{}", err.message());

    // A missing budget is refused too.
    let no_budget = Value::Obj(vec![("slots".to_owned(), Value::Arr(Vec::new()))]);
    let err = run(&no_budget).expect_err("missing budget must be refused");
    assert!(
        err.message().contains("compile refused"),
        "{}",
        err.message()
    );
    assert!(err.message().contains("budget"), "{}", err.message());
}

#[test]
fn honest_empty_no_slots() {
    let receipt = run(&Value::Obj(vec![
        ("slots".to_owned(), Value::Arr(Vec::new())),
        ("budget".to_owned(), Value::Num(0)),
    ]))
    .expect("no slots is an honest empty plan, not an error");
    assert_eq!(f(&receipt, "schema").as_str(), Some(SCHEMA));
    assert_eq!(f(&receipt, "slot_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "included_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "omitted_count").as_u64(), Some(0));
    assert_eq!(f(&receipt, "collapsed_to_diet").as_bool(), Some(false));
    assert_eq!(string_names(&receipt, "plan"), Vec::<String>::new());
    assert_eq!(
        string_names(&receipt, "missing_required"),
        Vec::<String>::new()
    );
}
