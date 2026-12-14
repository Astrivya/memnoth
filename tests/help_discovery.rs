//! HA-02 — receipt tests for the help discoverability core.
//!
//! The listing contract is the receipt: a keyword search finds a verb the
//! reader could not name, the header counts reconcile with the rows offered,
//! and a hidden verb stays out of every default listing until a caller asks
//! for `--all`.
//!
//! The module is included by path so these tests compile with a plain
//! `rustc --test tests/help_discovery.rs` as well as under `cargo test`; no
//! existing crate file is modified by this suite.

#[allow(dead_code)]
#[path = "../src/help_discovery.rs"]
mod help_discovery;

use help_discovery::{HelpRow, SCHEMA, Value, field, header, run, search};

fn row(verb: &str, group: &str, hidden: bool, keywords: &[&str]) -> HelpRow {
    HelpRow {
        verb: verb.to_owned(),
        group: group.to_owned(),
        hidden,
        keywords: keywords.iter().map(|word| (*word).to_owned()).collect(),
    }
}

/// Three public verbs and two hidden ones; a hidden verb shares the
/// `backup` keyword so exclusion is observable, not incidental.
fn fixture() -> Vec<HelpRow> {
    vec![
        row("vault", "data", false, &["backup", "restore", "search"]),
        row("kg", "graph", false, &["graph", "index", "symbols"]),
        row("mcp", "integration", false, &["tools", "serve"]),
        row("vault-reindex", "data", true, &["backup", "maintenance"]),
        row("onboarding", "session", true, &["tour", "welcome"]),
    ]
}

fn row_value(row: &HelpRow) -> Value {
    Value::Obj(vec![
        ("verb".to_owned(), Value::Str(row.verb.clone())),
        ("group".to_owned(), Value::Str(row.group.clone())),
        ("hidden".to_owned(), Value::Bool(row.hidden)),
        (
            "keywords".to_owned(),
            Value::Arr(
                row.keywords
                    .iter()
                    .map(|word| Value::Str(word.clone()))
                    .collect(),
            ),
        ),
    ])
}

fn args(rows: &[HelpRow], extra: &[(&str, Value)]) -> Value {
    let mut fields = vec![(
        "rows".to_owned(),
        Value::Arr(rows.iter().map(row_value).collect()),
    )];
    for (key, value) in extra {
        fields.push(((*key).to_owned(), value.clone()));
    }
    Value::Obj(fields)
}

fn field_str<'a>(receipt: &'a Value, key: &str) -> &'a str {
    match field(receipt, key) {
        Some(Value::Str(value)) => value,
        other => panic!("receipt field {key} is not a string: {other:?}"),
    }
}

fn field_num(receipt: &Value, key: &str) -> u64 {
    match field(receipt, key) {
        Some(Value::Num(value)) => *value,
        other => panic!("receipt field {key} is not a number: {other:?}"),
    }
}

fn field_bool(receipt: &Value, key: &str) -> bool {
    match field(receipt, key) {
        Some(Value::Bool(value)) => *value,
        other => panic!("receipt field {key} is not a boolean: {other:?}"),
    }
}

fn field_arr<'a>(receipt: &'a Value, key: &str) -> &'a [Value] {
    match field(receipt, key) {
        Some(Value::Arr(values)) => values,
        other => panic!("receipt field {key} is not an array: {other:?}"),
    }
}

fn verbs(values: &[Value]) -> Vec<String> {
    values
        .iter()
        .map(|value| match value {
            Value::Str(verb) => verb.clone(),
            other => panic!("expected a verb string, got {other:?}"),
        })
        .collect()
}

/// A keyword search finds the verb by a word the reader actually typed,
/// in any case, and the receipt carries the same answer.
#[test]
fn search_finds_by_keyword_case_insensitive() {
    let rows = fixture();

    assert_eq!(search(&rows, "BACKUP"), ["vault"]);
    assert_eq!(search(&rows, "Graph"), ["kg"]);
    // Every token must match the same row, across verb, group, keywords.
    assert_eq!(search(&rows, "data backup"), ["vault"]);
    assert!(search(&rows, "no-such-word").is_empty());

    let receipt =
        run(&args(&rows, &[("q", Value::Str("BACKUP".to_owned()))])).expect("a search receipt");
    assert_eq!(field_str(&receipt, "schema"), SCHEMA);
    assert_eq!(verbs(field_arr(&receipt, "results")), ["vault"]);
}

/// The header names both counts, and they reconcile with the rows offered
/// and with the grouped listing the receipt carries.
#[test]
fn header_counts_match_rows() {
    let rows = fixture();

    assert_eq!(header(&rows), "3 shown, 2 hidden — help --all lists all");
    assert_eq!(header(&[]), "0 shown, 0 hidden — help --all lists all");

    let receipt = run(&args(&rows, &[])).expect("a listing receipt");
    assert_eq!(
        field_str(&receipt, "header"),
        "3 shown, 2 hidden — help --all lists all"
    );
    assert_eq!(field_num(&receipt, "shown"), 3);
    assert_eq!(field_num(&receipt, "hidden"), 2);
    assert_eq!(field_num(&receipt, "total"), 5);
    assert_eq!(
        field_num(&receipt, "shown") + field_num(&receipt, "hidden"),
        field_num(&receipt, "total"),
        "every offered row is either shown or hidden"
    );

    // The default listing groups exactly the shown verbs, nothing hidden.
    let groups = match field(&receipt, "groups") {
        Some(Value::Obj(groups)) => groups.clone(),
        other => panic!("receipt field groups is not an object: {other:?}"),
    };
    let listed: Vec<String> = groups
        .iter()
        .flat_map(|(_, group_verbs)| match group_verbs {
            Value::Arr(verbs) => verbs.clone(),
            other => panic!("group is not an array: {other:?}"),
        })
        .map(|verb| match verb {
            Value::Str(verb) => verb,
            other => panic!("expected a verb string, got {other:?}"),
        })
        .collect();
    assert_eq!(listed.len() as u64, field_num(&receipt, "shown"));
    assert!(!listed.iter().any(|verb| verb == "vault-reindex"));
    assert_eq!(
        verbs(field_arr(&receipt, "results")),
        ["vault", "kg", "mcp"],
        "no query means the default listing, in row order"
    );
}

/// A hidden verb whose keyword matches stays out of the default search and
/// listing, and appears only when the caller asks for `--all`.
#[test]
fn hidden_excluded_from_default_unless_asked() {
    let rows = fixture();

    // Default: the hidden `backup` row is invisible to search and listing.
    assert_eq!(search(&rows, "backup"), ["vault"]);
    assert_eq!(search(&rows, ""), ["vault", "kg", "mcp"]);

    let default = run(&args(&rows, &[("q", Value::Str("backup".to_owned()))]))
        .expect("default search receipt");
    assert!(!field_bool(&default, "include_hidden"));
    assert_eq!(verbs(field_arr(&default, "results")), ["vault"]);

    // Asked, by query token: the same search now reaches the hidden row.
    assert_eq!(search(&rows, "backup --all"), ["vault", "vault-reindex"]);
    assert_eq!(search(&rows, "--all").len(), 5);

    // Asked, by flag: results and groups both include the hidden rows,
    // while the header still reports them as hidden.
    let all = run(&args(
        &rows,
        &[
            ("q", Value::Str("backup".to_owned())),
            ("all", Value::Bool(true)),
        ],
    ))
    .expect("all search receipt");
    assert!(field_bool(&all, "include_hidden"));
    assert_eq!(
        verbs(field_arr(&all, "results")),
        ["vault", "vault-reindex"]
    );
    assert_eq!(
        field_str(&all, "header"),
        "3 shown, 2 hidden — help --all lists all"
    );
    let data_group = match field(&all, "groups") {
        Some(Value::Obj(groups)) => groups
            .iter()
            .find(|(name, _)| name == "data")
            .map(|(_, verbs)| verbs.clone()),
        other => panic!("receipt field groups is not an object: {other:?}"),
    }
    .expect("data group present");
    match &data_group {
        Value::Arr(verbs) => assert_eq!(
            verbs
                .iter()
                .map(|verb| match verb {
                    Value::Str(verb) => verb.as_str(),
                    other => panic!("expected a verb string, got {other:?}"),
                })
                .collect::<Vec<_>>(),
            ["vault", "vault-reindex"]
        ),
        other => panic!("data group is not an array: {other:?}"),
    }
}
