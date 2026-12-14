//! MC-54 — receipt checks for the per-host e2e harness core.
//!
//! Compiled with plain `rustc --test` as well as `cargo test`: the module is
//! pulled in by path so no change to `src/lib.rs` is needed to run these.
//! Every test reads the receipt returned by `run_fixtures` or `run`, because
//! the receipt is the contract a caller actually sees. Host names below are
//! fixture input data only.

#[path = "../src/host_e2e_harness.rs"]
mod host_e2e_harness;

use std::collections::BTreeMap;

use host_e2e_harness::{ASPECTS, Fixture, SCHEMA, Value, from_json, run, run_fixtures};

fn fixture(host: &str, registered: bool, tools_ok: bool, vault_ok: bool) -> Fixture {
    Fixture {
        host: host.to_owned(),
        registered,
        tools_ok,
        vault_ok,
    }
}

fn args_for(fixtures: &[Fixture]) -> Value {
    let rows = fixtures
        .iter()
        .map(|f| {
            Value::Obj(BTreeMap::from([
                ("host".to_owned(), Value::Str(f.host.clone())),
                ("registered".to_owned(), Value::Bool(f.registered)),
                ("tools_ok".to_owned(), Value::Bool(f.tools_ok)),
                ("vault_ok".to_owned(), Value::Bool(f.vault_ok)),
            ]))
        })
        .collect();
    Value::Obj(BTreeMap::from([("fixtures".to_owned(), Value::Arr(rows))]))
}

fn hosts<'a>(receipt: &'a Value) -> &'a [Value] {
    receipt
        .get("hosts")
        .and_then(Value::as_array)
        .expect("receipt carries hosts")
}

fn names(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("receipt carries a {key} list"))
        .iter()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

fn find_host<'a>(receipt: &'a Value, host: &str) -> &'a Value {
    hosts(receipt)
        .iter()
        .find(|entry| entry.get("host").and_then(Value::as_str) == Some(host))
        .unwrap_or_else(|| panic!("receipt carries a row for {host}"))
}

/// A host whose three aspects are all true is green: counted as passed,
/// named with a passing status, and absent from the failing hosts — in the
/// direct receipt and in the one built through `run`.
#[test]
fn all_pass_host_is_green() {
    let fixtures = [fixture("host-alpha", true, true, true)];

    let receipt = run_fixtures(&fixtures);
    assert_eq!(receipt.get("schema"), Some(&Value::Str(SCHEMA.to_owned())));
    assert_eq!(receipt.get("hermetic"), Some(&Value::Bool(true)));
    assert_eq!(receipt.get("total"), Some(&Value::Num(1)));
    assert_eq!(receipt.get("passed"), Some(&Value::Num(1)));
    assert_eq!(receipt.get("failed"), Some(&Value::Num(0)));
    assert!(names(&receipt, "failing_hosts").is_empty());

    let entry = find_host(&receipt, "host-alpha");
    assert_eq!(entry.get("pass"), Some(&Value::Bool(true)));
    assert_eq!(entry.get("status"), Some(&Value::Str("pass".to_owned())));
    assert_eq!(entry.get("registered"), Some(&Value::Bool(true)));
    assert_eq!(entry.get("tools_ok"), Some(&Value::Bool(true)));
    assert_eq!(entry.get("vault_ok"), Some(&Value::Bool(true)));
    assert!(names(entry, "failing").is_empty());
    assert!(
        receipt
            .to_json()
            .contains(r#""host":"host-alpha","pass":true"#),
        "the rendered receipt names the passing host"
    );

    let via_run = run(&args_for(&fixtures)).expect("one passing fixture produces a receipt");
    assert_eq!(via_run, receipt, "`run` and `run_fixtures` agree");
}

/// One false aspect fails its host and is named: the host lands in
/// `failing_hosts`, its row names the false aspect, and an aspect missing
/// from JSON args counts as false and is named the same way.
#[test]
fn one_false_aspect_names_failing_host() {
    let fixtures = [
        fixture("host-alpha", true, true, true),
        fixture("host-bravo", true, false, true),
    ];

    let receipt = run_fixtures(&fixtures);
    assert_eq!(receipt.get("total"), Some(&Value::Num(2)));
    assert_eq!(receipt.get("passed"), Some(&Value::Num(1)));
    assert_eq!(receipt.get("failed"), Some(&Value::Num(1)));
    assert_eq!(
        names(&receipt, "failing_hosts"),
        ["host-bravo".to_owned()],
        "only the failing host is named"
    );

    let entry = find_host(&receipt, "host-bravo");
    assert_eq!(entry.get("pass"), Some(&Value::Bool(false)));
    assert_eq!(entry.get("status"), Some(&Value::Str("fail".to_owned())));
    assert_eq!(ASPECTS, ["registered", "tools_ok", "vault_ok"]);
    assert_eq!(
        names(entry, "failing"),
        [ASPECTS[1].to_owned()],
        "the false aspect is named, the true ones are not"
    );
    let passing = find_host(&receipt, "host-alpha");
    assert_eq!(passing.get("pass"), Some(&Value::Bool(true)));

    let missing_aspect = Value::Obj(BTreeMap::from([(
        "fixtures".to_owned(),
        Value::Arr(vec![Value::Obj(BTreeMap::from([
            ("host".to_owned(), Value::Str("host-bravo".to_owned())),
            ("registered".to_owned(), Value::Bool(true)),
            ("tools_ok".to_owned(), Value::Bool(true)),
        ]))]),
    )]));
    let receipt = run(&missing_aspect).expect("a fixture with a missing aspect produces a receipt");
    assert_eq!(names(&receipt, "failing_hosts"), ["host-bravo".to_owned()]);
    assert_eq!(
        names(find_host(&receipt, "host-bravo"), "failing"),
        ["vault_ok".to_owned()],
        "a missing aspect reads as false and is named"
    );
}

/// An empty fixture list is an honest empty receipt: zero totals, empty
/// host and failing lists, `hermetic: true` — measured nothing, not a pass —
/// while args with no `fixtures` at all are refused instead of reading as
/// empty.
#[test]
fn empty_is_honest() {
    let receipt = run_fixtures(&[]);
    assert_eq!(receipt.get("schema"), Some(&Value::Str(SCHEMA.to_owned())));
    assert_eq!(receipt.get("hermetic"), Some(&Value::Bool(true)));
    assert_eq!(receipt.get("total"), Some(&Value::Num(0)));
    assert_eq!(receipt.get("passed"), Some(&Value::Num(0)));
    assert_eq!(receipt.get("failed"), Some(&Value::Num(0)));
    assert!(
        hosts(&receipt).is_empty(),
        "hosts group is present and empty"
    );
    assert!(
        names(&receipt, "failing_hosts").is_empty(),
        "failing_hosts is present and empty"
    );
    assert_eq!(
        run(&args_for(&[])).expect("an empty array produces a receipt"),
        receipt,
        "`run` and `run_fixtures` agree on the empty receipt"
    );
    let parsed = from_json(r#"{"fixtures":[]}"#).expect("empty args parse as JSON");
    assert_eq!(
        run(&parsed).expect("parsed empty args produce the same receipt"),
        receipt
    );

    let no_args = Value::Obj(BTreeMap::new());
    assert!(
        run(&no_args).is_err(),
        "missing fixtures is refused, not empty"
    );
}
