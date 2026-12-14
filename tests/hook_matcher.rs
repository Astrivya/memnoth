//! HA-23 — receipt tests for the hooks-extensibility matcher core.
//!
//! Three receipts: a matched hook decides, no match allows by name, and a
//! malformed verdict fails closed to deny. The module is included by path
//! so this test needs no `lib.rs` wiring and compiles on its own with plain
//! `rustc --test`; the exact one-line wiring diff is reported separately
//! for the parent session. Each test inspects the receipt JSON returned by
//! `decide`/`run`, never an internal counter.

#[path = "../src/hook_matcher.rs"]
mod hook_matcher;

use hm::{Hook, Value};
use hook_matcher as hm;

fn verdict_of(receipt: &Value) -> Option<&str> {
    receipt.get("verdict").and_then(Value::as_str)
}

fn reason_of(receipt: &Value) -> Option<&str> {
    receipt.get("reason").and_then(Value::as_str)
}

fn matched_of(receipt: &Value) -> Option<bool> {
    receipt.get("matched").and_then(Value::as_bool)
}

fn fail_closed_of(receipt: &Value) -> Option<bool> {
    receipt.get("fail_closed").and_then(Value::as_bool)
}

#[test]
fn matched_hook_decides_with_verdict_and_reason() {
    // The first matching hook decides: the earlier hook names another
    // event, and the later matching hook is never reached.
    let hooks = vec![
        Hook::new("session-end", "*", "allow:ended"),
        Hook::new("tool-call", "rm -rf", "deny:blocked destructive command"),
        Hook::new("tool-call", "*", "allow:later hook must not decide"),
    ];
    let receipt = hm::decide(&hooks, "tool-call", "run rm -rf /tmp/x");
    assert_eq!(
        receipt.get("schema").and_then(Value::as_str),
        Some("mn-hook-matcher/1")
    );
    assert_eq!(verdict_of(&receipt), Some("deny"));
    assert_eq!(reason_of(&receipt), Some("blocked destructive command"));
    assert_eq!(matched_of(&receipt), Some(true));
    assert_eq!(
        receipt.get("matcher").and_then(Value::as_str),
        Some("rm -rf")
    );
    assert_eq!(
        receipt.get("modified_payload").and_then(Value::as_str),
        Some("run rm -rf /tmp/x")
    );
    assert_eq!(fail_closed_of(&receipt), Some(false));

    // The `*` matcher matches any payload, and `modify` replaces it.
    let modifying = vec![Hook::new(
        "tool-call",
        "*",
        "modify:ls -la|rewritten by hook",
    )];
    let receipt = hm::decide(&modifying, "tool-call", "rm -rf /");
    assert_eq!(verdict_of(&receipt), Some("modify"));
    assert_eq!(reason_of(&receipt), Some("rewritten by hook"));
    assert_eq!(
        receipt.get("modified_payload").and_then(Value::as_str),
        Some("ls -la")
    );
    assert_eq!(
        receipt.get("payload").and_then(Value::as_str),
        Some("rm -rf /")
    );

    // A bare kind still carries a reason in the receipt.
    let bare = vec![Hook::new("tool-call", "*", "allow")];
    let receipt = hm::decide(&bare, "tool-call", "anything");
    assert_eq!(verdict_of(&receipt), Some("allow"));
    assert_eq!(reason_of(&receipt), Some("allow"));

    // `run` returns the identical receipt for the same inputs.
    let from_run = hm::run(&Value::obj([
        ("event", Value::Str("tool-call".to_string())),
        ("payload", Value::Str("run rm -rf /tmp/x".to_string())),
        (
            "hooks",
            Value::Arr(vec![Value::obj([
                ("event", Value::Str("tool-call".to_string())),
                ("matcher", Value::Str("rm -rf".to_string())),
                (
                    "verdict",
                    Value::Str("deny:blocked destructive command".to_string()),
                ),
            ])]),
        ),
    ]))
    .expect("a well-formed hook set must be accepted");
    assert_eq!(verdict_of(&from_run), Some("deny"));
    assert_eq!(reason_of(&from_run), Some("blocked destructive command"));
}

#[test]
fn no_match_allows_by_name() {
    // No hooks at all.
    let receipt = hm::decide(&[], "tool-call", "anything");
    assert_eq!(verdict_of(&receipt), Some("allow"));
    assert_eq!(reason_of(&receipt), Some("no-hook"));
    assert_eq!(matched_of(&receipt), Some(false));
    assert_eq!(receipt.get("matcher"), Some(&Value::Null));
    assert_eq!(receipt.get("original_verdict"), Some(&Value::Null));
    assert_eq!(
        receipt.get("modified_payload").and_then(Value::as_str),
        Some("anything")
    );
    assert_eq!(
        receipt.to_json(),
        "{\"schema\":\"mn-hook-matcher/1\",\"event\":\"tool-call\",\
         \"verdict\":\"allow\",\"reason\":\"no-hook\",\"matched\":false,\
         \"matcher\":null,\"payload\":\"anything\",\
         \"modified_payload\":\"anything\",\"fail_closed\":false,\
         \"original_verdict\":null}"
    );

    // Hooks exist but none match: wrong event, then an absent substring.
    // An empty matcher names nothing and must not act as a wildcard.
    let hooks = vec![
        Hook::new("session-end", "*", "deny:wrong event"),
        Hook::new("tool-call", "not-in-payload", "deny:wrong substring"),
        Hook::new("tool-call", "", "deny:empty matcher"),
    ];
    let receipt = hm::decide(&hooks, "tool-call", "hello");
    assert_eq!(verdict_of(&receipt), Some("allow"));
    assert_eq!(reason_of(&receipt), Some("no-hook"));

    // Absent hooks in `run` mean the same named allow.
    let from_run = hm::run(&Value::obj([
        ("event", Value::Str("tool-call".to_string())),
        ("payload", Value::Str("hello".to_string())),
    ]))
    .expect("absent hooks must be accepted as none");
    assert_eq!(verdict_of(&from_run), Some("allow"));
    assert_eq!(reason_of(&from_run), Some("no-hook"));
}

#[test]
fn malformed_verdict_fails_closed_to_deny() {
    // Every verdict outside the one dialect is refused fail-closed: deny,
    // the named malformed reason, and the original string recorded.
    for bad in [
        "",
        "maybe",
        "Allow:mis-cased kind",
        "deny:",
        "modify:",
        "modify:|empty replacement",
        "modify:replacement|",
    ] {
        let hooks = vec![Hook::new("tool-call", "*", bad)];
        let receipt = hm::decide(&hooks, "tool-call", "payload");
        assert_eq!(verdict_of(&receipt), Some("deny"), "verdict {bad:?}");
        assert_eq!(
            reason_of(&receipt),
            Some("malformed-verdict"),
            "verdict {bad:?}"
        );
        assert_eq!(fail_closed_of(&receipt), Some(true), "verdict {bad:?}");
        assert_eq!(
            receipt.get("original_verdict").and_then(Value::as_str),
            Some(bad),
            "verdict {bad:?}"
        );
        assert_eq!(matched_of(&receipt), Some(true), "verdict {bad:?}");
        assert_eq!(
            receipt.get("modified_payload").and_then(Value::as_str),
            Some("payload"),
            "verdict {bad:?}"
        );
    }

    // Through `run`, a malformed verdict is still an Ok deny receipt, while
    // a wrongly typed field shape is an error rather than a guess.
    let from_run = hm::run(&Value::obj([
        ("event", Value::Str("tool-call".to_string())),
        ("payload", Value::Str("payload".to_string())),
        (
            "hooks",
            Value::Arr(vec![Value::obj([
                ("event", Value::Str("tool-call".to_string())),
                ("matcher", Value::Str("*".to_string())),
                ("verdict", Value::Str("sometimes".to_string())),
            ])]),
        ),
    ]))
    .expect("a malformed verdict must receipt as deny, not an error");
    assert_eq!(verdict_of(&from_run), Some("deny"));
    assert_eq!(reason_of(&from_run), Some("malformed-verdict"));

    let wrong_shape = hm::run(&Value::obj([
        ("event", Value::Num(7)),
        ("payload", Value::Str("payload".to_string())),
    ]));
    assert!(wrong_shape.is_err(), "a non-string event must be refused");
}
