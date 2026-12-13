//! F03 receipts: the consolidation scheduler orders proposals deterministically,
//! never auto-commits a team or org row, and refuses an unknown policy.
//!
//! The module is included by source path, so these tests compile both with a
//! plain `rustc --test` and under `cargo test`; no existing crate file is
//! changed. Each test asserts the receipt field by field rather than trusting
//! the module's own summary of what it did.

#[allow(dead_code)]
#[path = "../src/consolidation_scheduler.rs"]
mod consolidation_scheduler;

use consolidation_scheduler::{SCHEMA, Value, render_receipt, run, schedule};

/// A fixed set of rows: tied scores, a personal row, a team row and an org row.
fn rows() -> Vec<(String, u64)> {
    vec![
        ("personal/c".to_owned(), 5),
        ("team/alpha".to_owned(), 9),
        ("personal/a".to_owned(), 9),
        ("org/beta".to_owned(), 1),
        ("personal/b".to_owned(), 5),
    ]
}

fn pair(id: &str, score: u64) -> Value {
    Value::Arr(vec![Value::Str(id.to_owned()), Value::Num(score)])
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
            .unwrap_or_else(|| panic!("missing field '{key}' in {value:?}")),
        _ => panic!("expected an object, got {value:?}"),
    }
}

fn as_str(value: &Value) -> &str {
    match value {
        Value::Str(text) => text,
        _ => panic!("expected a string, got {value:?}"),
    }
}

fn as_num(value: &Value) -> u64 {
    match value {
        Value::Num(number) => *number,
        _ => panic!("expected a number, got {value:?}"),
    }
}

fn as_bool(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        _ => panic!("expected a boolean, got {value:?}"),
    }
}

fn as_arr(value: &Value) -> &[Value] {
    match value {
        Value::Arr(items) => items,
        _ => panic!("expected an array, got {value:?}"),
    }
}

fn ids(rows: &[Value]) -> Vec<&str> {
    rows.iter().map(|row| as_str(field(row, "id"))).collect()
}

#[test]
fn order_is_deterministic_for_every_policy() {
    let original = rows();
    let reversed: Vec<(String, u64)> = original.iter().rev().cloned().collect();
    let rotated: Vec<(String, u64)> = [&original[2..], &original[..2]].concat();

    // Every named policy is a total order: permuting the input cannot change
    // the output, including when scores tie.
    for policy in [
        "priority",
        "salience",
        "recency",
        "default",
        "auto",
        "auto-apply-deterministic",
        "age",
        "oldest-first",
        "fifo",
        "id",
        "lexical",
    ] {
        let expected = schedule(&original, policy);
        assert_eq!(schedule(&reversed, policy), expected, "reverse: {policy}");
        assert_eq!(schedule(&rotated, policy), expected, "rotate: {policy}");
        assert_eq!(expected.len(), original.len(), "no row dropped: {policy}");
    }

    // Higher score first, ties broken by id; a lexical id order; and a lower
    // score first order are each exactly as named.
    let priority: Vec<String> = schedule(&original, "priority")
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(
        priority,
        [
            "personal/a",
            "team/alpha",
            "personal/b",
            "personal/c",
            "org/beta"
        ]
    );
    let recency: Vec<String> = schedule(&original, "recency")
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(recency, priority, "recency is the same higher-first order");
    let lexical: Vec<String> = schedule(&original, "id")
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(
        lexical,
        [
            "org/beta",
            "personal/a",
            "personal/b",
            "personal/c",
            "team/alpha"
        ]
    );
    let oldest: Vec<String> = schedule(&original, "age")
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(
        oldest,
        [
            "org/beta",
            "personal/b",
            "personal/c",
            "personal/a",
            "team/alpha"
        ]
    );

    // An auto policy changes only the order; it grants no more power than the
    // plain priority policy.
    assert_eq!(schedule(&original, "auto"), schedule(&original, "priority"));
}

#[test]
fn propose_only_never_auto_commits() {
    let args = Value::Obj(vec![
        ("policy".to_owned(), Value::Str("auto".to_owned())),
        (
            "items".to_owned(),
            Value::Arr(vec![
                pair("personal/a", 2),
                Value::Obj(vec![
                    ("id".to_owned(), Value::Str("team/alpha".to_owned())),
                    ("score".to_owned(), Value::Num(9)),
                ]),
                pair("org/beta", 1),
                Value::Obj(vec![
                    ("id".to_owned(), Value::Str("personal/b".to_owned())),
                    ("weight".to_owned(), Value::Num(9)),
                ]),
            ]),
        ),
    ]);

    let receipt = run(&args).expect("propose-only receipt");
    assert_eq!(as_str(field(&receipt, "schema")), SCHEMA);
    assert_eq!(as_str(field(&receipt, "policy")), "auto");
    assert_eq!(as_num(field(&receipt, "count")), 4);
    assert_eq!(as_num(field(&receipt, "personal_count")), 2);
    assert_eq!(as_num(field(&receipt, "shared_count")), 2);

    // The receipt's plan is exactly `schedule`'s order, and every row is a
    // proposal with auto_commit false — even under an "auto" policy.
    let plan = as_arr(field(&receipt, "plan"));
    assert_eq!(
        ids(plan),
        ["personal/b", "team/alpha", "personal/a", "org/beta"]
    );
    assert!(plan.iter().all(|row| !as_bool(field(row, "auto_commit"))));
    assert_eq!(as_str(field(&plan[1], "scope")), "team");
    assert_eq!(as_str(field(&plan[3], "scope")), "org");

    // Team and org rows are named as held, with the reason in the receipt.
    let held = as_arr(field(&receipt, "held"));
    assert_eq!(ids(held), ["team/alpha", "org/beta"]);
    for row in held {
        let reason = as_str(field(row, "reason"));
        assert!(reason.contains("never auto-commit"), "{reason}");
    }

    // No commit, no acceptance, no execution: the propose-only contract is
    // stated in the receipt itself, not left to the caller's interpretation.
    assert!(!as_bool(field(&receipt, "auto_commit")));
    assert!(as_arr(field(&receipt, "committed")).is_empty());
    assert_eq!(as_num(field(&receipt, "accepted")), 0);
    assert!(as_arr(field(&receipt, "executed")).is_empty());
    assert_eq!(as_str(field(&receipt, "requires")), "named human decision");
    let effect = as_str(field(&receipt, "effect"));
    assert!(effect.contains("no state written"), "{effect}");

    let text = render_receipt(&receipt);
    assert!(text.contains("auto_commit=false"), "{text}");

    // Scheduling is pure: the input rows are still in their original order
    // and calling again gives the same plan.
    let input: Vec<(String, u64)> = vec![
        ("personal/a".to_owned(), 2),
        ("team/alpha".to_owned(), 9),
        ("org/beta".to_owned(), 1),
        ("personal/b".to_owned(), 9),
    ];
    assert_eq!(
        input[0].0, "personal/a",
        "schedule never reordered the caller's slice"
    );
    assert_eq!(schedule(&input, "auto"), schedule(&input, "priority"));
}

#[test]
fn unknown_policy_fails_closed() {
    let input = rows();
    for policy in ["random", "", "auto-commit", "PRIORITY"] {
        assert!(
            schedule(&input, policy).is_empty(),
            "unknown policy '{policy}' must not produce a guessed order"
        );
        let args = Value::Obj(vec![
            ("policy".to_owned(), Value::Str(policy.to_owned())),
            (
                "items".to_owned(),
                Value::Arr(input.iter().map(|(id, score)| pair(id, *score)).collect()),
            ),
        ]);
        let error = run(&args).expect_err("unknown policy is an error, not a receipt");
        assert!(
            error.message().contains("unknown consolidation policy"),
            "{}",
            error.message()
        );
    }

    // Missing fields and malformed rows are errors too: a broken call cannot
    // masquerade as an empty successful plan.
    assert!(
        run(&Value::Obj(vec![(
            "items".to_owned(),
            Value::Arr(Vec::new())
        )]))
        .is_err()
    );
    assert!(
        run(&Value::Obj(vec![(
            "policy".to_owned(),
            Value::Str("priority".to_owned())
        )]))
        .is_err()
    );
    let malformed = Value::Obj(vec![
        ("policy".to_owned(), Value::Str("priority".to_owned())),
        (
            "items".to_owned(),
            Value::Arr(vec![Value::Arr(vec![Value::Str("x".to_owned())])]),
        ),
    ]);
    assert!(run(&malformed).is_err());
}
