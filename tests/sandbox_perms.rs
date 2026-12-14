//! MC-35: sandbox permission tiers translate through one table, fail closed.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `sandbox_perms` is exported from the library, this
//! file can switch to `use memnoth::sandbox_perms::…` without changing a test
//! body. Every test reads the receipt returned by `run`, because the receipt
//! is the contract a caller actually sees.

#[path = "../src/sandbox_perms.rs"]
mod sandbox_perms;

use sandbox_perms::{KNOWN_KINDS, SCHEMA, run, single_prompt, translate};
use serde_json::json;

/// Every known kind maps tiers 0-3 to deny, allow, ask, prompt-each-time.
#[test]
fn tiers_map_exact_for_known_kinds() {
    let expected = ["deny", "allow", "ask", "prompt-each-time"];
    assert!(!KNOWN_KINDS.is_empty());
    for kind in KNOWN_KINDS {
        for (tier, permission) in expected.iter().enumerate() {
            assert_eq!(
                translate(kind, tier as u8),
                *permission,
                "{kind} tier {tier}"
            );
        }
        assert_eq!(translate(kind, 4), "deny", "{kind} tier 4 must fail closed");
        let receipt =
            run(&json!({ "kind": kind, "tier": 2 })).expect("a known kind must produce a receipt");
        assert_eq!(receipt["schema"], json!(SCHEMA));
        assert_eq!(receipt["kind"], json!(kind));
        assert_eq!(receipt["known_kind"], json!(true));
        assert_eq!(receipt["tier"], json!(2));
        assert_eq!(receipt["permission"], json!("ask"));
        assert_eq!(receipt["translated"], json!("ask"));
    }
}

/// A kind the table does not name denies at every tier, never prompts allow.
#[test]
fn unknown_kind_denies_fail_closed() {
    for tier in [0_u8, 1, 2, 3, 99] {
        assert_eq!(translate("unknown-host", tier), "deny");
        assert_eq!(translate("", tier), "deny");
    }
    let receipt = run(&json!({ "kind": "unknown-host", "tier": 1 }))
        .expect("an unknown kind must produce a denial receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["kind"], json!("unknown-host"));
    assert_eq!(receipt["known_kind"], json!(false));
    assert_eq!(receipt["known"], json!(false));
    assert_eq!(receipt["permission"], json!("deny"));
    assert_eq!(receipt["translated"], json!("deny"));
    assert_eq!(receipt["single_prompt"], json!(false));

    let tier_three = run(&json!({ "kind": "unknown-host", "tier": 3 }))
        .expect("an unknown kind must produce a denial receipt");
    assert_eq!(tier_three["permission"], json!("deny"));
    assert_eq!(tier_three["known_kind"], json!(false));
}

/// Only tier 3 prompts, on each use; no other tier takes the prompt path.
#[test]
fn tier3_single_prompt_only() {
    for tier in [0_u8, 1, 2, 4, 255] {
        assert!(!single_prompt(tier), "tier {tier} must not single-prompt");
    }
    assert!(single_prompt(3));

    let kind = KNOWN_KINDS[0];
    let receipt = run(&json!({ "kind": kind, "tier": 3 })).expect("tier 3 must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["permission"], json!("prompt-each-time"));
    assert_eq!(receipt["translated"], json!("prompt-each-time"));
    assert_eq!(receipt["single_prompt"], json!(true));

    for (tier, permission) in [(0, "deny"), (1, "allow"), (2, "ask")] {
        let receipt = run(&json!({ "kind": kind, "tier": tier }))
            .expect("a known tier must produce a receipt");
        assert_eq!(receipt["permission"], json!(permission));
        assert_eq!(receipt["single_prompt"], json!(false));
    }
}
