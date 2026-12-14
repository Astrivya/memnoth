//! Receipt tests for Wave-6 MC-26 — honest annotations and hints trust.
//!
//! Three cases: an honest tool passes with all four hints and a pin; a
//! destructive tool is corrected and named-refused on both admission paths,
//! and a missing hint is a named refusal; an empty batch is reported as
//! empty. Every test reads the receipt returned by `run`.
//!
//! The module is included by path so this suite also compiles and runs under
//! a plain `rustc --test` before the library wiring lands.

#[allow(dead_code)]
#[path = "../src/annotations_hints_trust.rs"]
mod annotations_hints_trust;

use annotations_hints_trust::{
    DESTRUCTIVE_EXCLUSION, HINT_KEYS, RULE_COUNTER_WRITER, RULE_NAMED_DESTRUCTIVE, SCHEMA, Value,
    run,
};

/// One tool input with its four annotations stated explicitly.
fn tool(
    name: &str,
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
) -> Value {
    Value::Obj(vec![
        ("name".to_owned(), Value::Str(name.to_owned())),
        (
            "annotations".to_owned(),
            Value::Obj(vec![
                ("readOnlyHint".to_owned(), Value::Bool(read_only)),
                ("destructiveHint".to_owned(), Value::Bool(destructive)),
                ("idempotentHint".to_owned(), Value::Bool(idempotent)),
                ("openWorldHint".to_owned(), Value::Bool(open_world)),
            ]),
        ),
    ])
}

/// Wrap tools in the batch shape `run` reads.
fn batch(tools: Vec<Value>) -> Value {
    Value::Obj(vec![("tools".to_owned(), Value::Arr(tools))])
}

#[test]
fn honest_tool_passes_with_all_four_hints_and_a_pin() {
    let receipt = run(&batch(vec![tool("vault.search", true, false, true, false)]))
        .expect("an honest tool must produce a receipt");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["count"], Value::Num(1));
    assert_eq!(receipt["excluded_count"], Value::Num(0));
    assert_eq!(receipt["corrections_count"], Value::Num(0));

    let tools = receipt["tools"].as_arr().expect("tools is an array");
    let first = &tools[0];
    assert_eq!(first["name"], "vault.search");
    assert_eq!(first["destructive"], Value::Bool(false));

    let hints = first["hints"].as_obj().expect("hints is an object");
    assert_eq!(hints.len(), HINT_KEYS.len());
    let carried: Vec<(&str, &Value)> = hints
        .iter()
        .map(|(key, value)| (key.as_str(), value))
        .collect();
    assert_eq!(
        carried,
        vec![
            ("readOnlyHint", &Value::Bool(true)),
            ("destructiveHint", &Value::Bool(false)),
            ("idempotentHint", &Value::Bool(true)),
            ("openWorldHint", &Value::Bool(false)),
        ]
    );
    assert!(
        first["corrections"]
            .as_arr()
            .expect("corrections is an array")
            .is_empty()
    );
    assert_eq!(first["exclusions"]["safe_tools"], Value::Null);
    assert_eq!(first["exclusions"]["auto_approve"], Value::Null);

    let pin = first["annotations_pin"]
        .as_str()
        .expect("annotations_pin is a string");
    assert_eq!(pin.len(), 16);
    assert!(pin.bytes().all(|byte| byte.is_ascii_hexdigit()));

    // Annotations take part in the pin: flipping one hint changes it.
    let flipped = run(&batch(vec![tool(
        "vault.search",
        false,
        false,
        true,
        false,
    )]))
    .expect("the flipped tool must produce a receipt");
    assert_ne!(
        &flipped["tools"].as_arr().expect("tools is an array")[0]["annotations_pin"],
        &first["annotations_pin"]
    );
}

#[test]
fn destructive_tool_named_exclusion_and_bad_hint_named_refusal() {
    // A destructive tool claiming otherwise is corrected and excluded from
    // both admission paths by name.
    let receipt = run(&batch(vec![tool("forget", true, false, true, false)]))
        .expect("a corrected tool must produce a receipt");
    let first = &receipt["tools"].as_arr().expect("tools is an array")[0];

    assert_eq!(first["destructive"], Value::Bool(true));
    assert_eq!(first["hints"]["destructiveHint"], Value::Bool(true));
    let corrections = first["corrections"]
        .as_arr()
        .expect("corrections is an array");
    assert_eq!(corrections.len(), 1);
    assert_eq!(corrections[0]["hint"], "destructiveHint");
    assert_eq!(corrections[0]["from"], Value::Bool(false));
    assert_eq!(corrections[0]["to"], Value::Bool(true));
    assert_eq!(corrections[0]["rule"], RULE_NAMED_DESTRUCTIVE);
    assert_eq!(first["exclusions"]["safe_tools"], DESTRUCTIVE_EXCLUSION);
    assert_eq!(first["exclusions"]["auto_approve"], DESTRUCTIVE_EXCLUSION);
    assert_eq!(receipt["excluded_count"], Value::Num(1));

    // The counter writer's read-only claim is corrected, with no destructive
    // exclusion from this core.
    let counter = run(&batch(vec![tool(
        "access_stats",
        true,
        false,
        false,
        false,
    )]))
    .expect("a corrected counter writer must produce a receipt");
    let writer = &counter["tools"].as_arr().expect("tools is an array")[0];
    assert_eq!(writer["hints"]["readOnlyHint"], Value::Bool(false));
    let writer_corrections = writer["corrections"]
        .as_arr()
        .expect("corrections is an array");
    assert_eq!(writer_corrections[0]["rule"], RULE_COUNTER_WRITER);
    assert_eq!(writer["exclusions"]["safe_tools"], Value::Null);
    assert_eq!(counter["excluded_count"], Value::Num(0));

    // A missing hint is a named refusal, not a silent default.
    let missing = Value::Obj(vec![
        ("name".to_owned(), Value::Str("vault.store".to_owned())),
        (
            "annotations".to_owned(),
            Value::Obj(vec![
                ("readOnlyHint".to_owned(), Value::Bool(false)),
                ("destructiveHint".to_owned(), Value::Bool(false)),
                ("idempotentHint".to_owned(), Value::Bool(false)),
            ]),
        ),
    ]);
    let err = run(&batch(vec![missing])).expect_err("a missing hint must be refused");
    assert!(
        err.message().contains("openWorldHint"),
        "refusal must name the hint: {err}"
    );
    assert!(
        err.message().contains("tools[0]"),
        "refusal must name the tool: {err}"
    );

    // A wrongly typed hint is a named refusal too.
    let wrong = Value::Obj(vec![
        ("name".to_owned(), Value::Str("vault.store".to_owned())),
        (
            "annotations".to_owned(),
            Value::Obj(vec![
                ("readOnlyHint".to_owned(), Value::Bool(false)),
                ("destructiveHint".to_owned(), Value::Str("false".to_owned())),
                ("idempotentHint".to_owned(), Value::Bool(false)),
                ("openWorldHint".to_owned(), Value::Bool(false)),
            ]),
        ),
    ]);
    let err = run(&batch(vec![wrong])).expect_err("a non-boolean hint must be refused");
    assert!(
        err.message().contains("destructiveHint"),
        "refusal must name the hint: {err}"
    );
}

#[test]
fn no_tools_is_an_honest_empty_receipt() {
    let inputs = [
        Value::Obj(vec![]),
        batch(vec![]),
        Value::Obj(vec![("tools".to_owned(), Value::Null)]),
    ];

    for input in inputs {
        let receipt = run(&input).expect("an empty batch must produce a receipt");
        assert_eq!(receipt["schema"], SCHEMA);
        assert_eq!(receipt["tools"], Value::Arr(vec![]));
        assert_eq!(receipt["count"], Value::Num(0));
        assert_eq!(receipt["excluded_count"], Value::Num(0));
        assert_eq!(receipt["corrections_count"], Value::Num(0));
    }
}
