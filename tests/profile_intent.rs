//! Receipt tests for MC-19 mcps profile intent precedence.
//!
//! The module is included by source path, so these tests grade the same
//! code the CLI will dispatch to once `src/profile_intent.rs` is declared
//! in `lib.rs`. No model, no network, no process spawn — only the pure
//! precedence function and the JSON receipts it emits.

#[path = "../src/profile_intent.rs"]
mod profile_intent;

use profile_intent::{Layer, RECEIPT_SCHEMA, effective, run};
use serde_json::json;

fn layer(scope: &str, enabled: bool) -> Layer {
    Layer {
        scope: scope.to_string(),
        enabled,
    }
}

#[test]
fn most_specific_decides_when_no_deny() {
    // No deny anywhere: the most-specific present layer (host-project)
    // carries the decision, whatever order the layers arrive in.
    let layers = vec![
        layer("host-project", true),
        layer("default", true),
        layer("project", true),
        layer("host", true),
    ];
    assert!(effective(&layers));

    let receipt = run(&json!({
        "layers": [
            { "scope": "host-project", "enabled": true },
            { "scope": "default", "enabled": true },
            { "scope": "project", "enabled": true },
            { "scope": "host", "enabled": true },
        ],
    }))
    .expect("intent receipt");
    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["enabled"], true);
    assert_eq!(receipt["status"], "enabled");
    assert_eq!(receipt["most_specific_scope"], "host-project");
    assert_eq!(receipt["deny_wins"], false);
    assert_eq!(receipt["denying_scopes"], json!([]));
    assert_eq!(receipt["layer_count"], 4);

    // Absent layers say nothing: a lone allow at any single level is the
    // most-specific present layer and decides on its own.
    assert!(effective(&[layer("default", true)]));
    assert!(effective(&[layer("host", true)]));
    let lone =
        run(&json!({ "layers": [{ "scope": "host", "enabled": true }] })).expect("intent receipt");
    assert_eq!(lone["enabled"], true);
    assert_eq!(lone["most_specific_scope"], "host");
}

#[test]
fn wider_deny_vetoes_narrower_allow() {
    // A deny at the widest level vetoes the narrowest allow: specificity
    // never rescues an allow from a deny somewhere in the stack.
    let layers = vec![layer("default", false), layer("host-project", true)];
    assert!(!effective(&layers), "wider deny must veto narrower allow");

    let receipt = run(&json!({
        "layers": [
            { "scope": "default", "enabled": false },
            { "scope": "host-project", "enabled": true },
        ],
    }))
    .expect("intent receipt");
    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["enabled"], false);
    assert_eq!(receipt["status"], "disabled");
    assert_eq!(receipt["deny_wins"], true);
    assert_eq!(receipt["denying_scopes"], json!(["default"]));
    // The narrower allow is still the most-specific present layer; it
    // simply loses to the deny.
    assert_eq!(receipt["most_specific_scope"], "host-project");

    // The same veto one level in: project denies, host allows.
    assert!(!effective(&[layer("project", false), layer("host", true)]));
    let narrow = run(&json!({
        "layers": [
            { "scope": "project", "enabled": false },
            { "scope": "host", "enabled": true },
        ],
    }))
    .expect("intent receipt");
    assert_eq!(narrow["enabled"], false);
    assert_eq!(narrow["denying_scopes"], json!(["project"]));
}

#[test]
fn empty_disabled_fail_closed() {
    // No layers: silence is not consent, so the profile stays disabled.
    assert!(!effective(&[]));
    // Unrecognized scopes count as absent, so they fail closed too.
    assert!(!effective(&[layer("bogus", true)]));

    for args in [
        json!({}),
        json!({ "layers": [] }),
        json!({ "layers": null }),
    ] {
        let receipt = run(&args).expect("empty intent receipt");
        assert_eq!(receipt["schema"], RECEIPT_SCHEMA, "{args}");
        assert_eq!(receipt["enabled"], false, "{args}");
        assert_eq!(receipt["status"], "disabled", "{args}");
        assert_eq!(receipt["empty"], true, "{args}");
        assert_eq!(receipt["layer_count"], 0, "{args}");
        assert_eq!(
            receipt["most_specific_scope"],
            serde_json::Value::Null,
            "{args}"
        );
        assert_eq!(receipt["deny_wins"], false, "{args}");
        assert_eq!(receipt["denying_scopes"], json!([]), "{args}");
        assert!(
            receipt["note"]
                .as_str()
                .is_some_and(|note| note.contains("fail-closed")),
            "{args}: missing fail-closed note: {receipt}"
        );
    }

    // Non-object args are a named error, never an empty-looking receipt.
    assert!(run(&json!([])).is_err());
}
