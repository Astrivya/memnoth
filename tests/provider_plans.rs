//! HA-25 — receipt checks for the provider-plans consumer core.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module
//! is included by path so this test needs no `lib.rs` wiring; the exact
//! one-line wiring diff is reported separately for the parent session. Every
//! test reads the receipt returned by `run` (or the values returned by
//! `plans_for`/`usage_endpoint`), because those are the contract a caller
//! actually sees.

#[path = "../src/provider_plans.rs"]
mod provider_plans;

use provider_plans::{Plan, SCHEMA, plans_for, run, usage_endpoint};
use serde_json::json;

fn sample_plans() -> Vec<Plan> {
    vec![
        Plan {
            provider: "provider-a".to_string(),
            endpoint: "https://provider-a.example/usage".to_string(),
            allowance_calls: 1_000,
        },
        Plan {
            provider: "provider-b".to_string(),
            endpoint: "https://provider-b.example/usage".to_string(),
            allowance_calls: 500,
        },
        Plan {
            provider: "provider-a".to_string(),
            endpoint: "https://provider-a.example/usage".to_string(),
            allowance_calls: 2_000,
        },
    ]
}

fn sample_input() -> serde_json::Value {
    json!({
        "provider": "provider-a",
        "plans": [
            { "provider": "provider-a", "endpoint": "https://provider-a.example/usage", "allowance_calls": 1000 },
            { "provider": "provider-b", "endpoint": "https://provider-b.example/usage", "allowance_calls": 500 },
            { "provider": "provider-a", "endpoint": "https://provider-a.example/usage", "allowance_calls": 2000 },
        ],
    })
}

/// The exact provider's plans — and only those, in input order — come back,
/// with that provider's own usage endpoint, through both the typed helpers
/// and the `run` receipt.
#[test]
fn receipt_exact_provider_plans_returned() {
    let plans = sample_plans();
    let matched = plans_for(&plans, "provider-a");
    assert_eq!(
        matched,
        vec![
            Plan {
                provider: "provider-a".to_string(),
                endpoint: "https://provider-a.example/usage".to_string(),
                allowance_calls: 1_000,
            },
            Plan {
                provider: "provider-a".to_string(),
                endpoint: "https://provider-a.example/usage".to_string(),
                allowance_calls: 2_000,
            },
        ]
    );
    assert_eq!(
        usage_endpoint(&plans, "provider-a"),
        Some("https://provider-a.example/usage".to_string())
    );

    let receipt = run(&sample_input()).expect("provider-a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["provider"], json!("provider-a"));
    assert_eq!(receipt["count"], json!(2_u64));
    assert_eq!(
        receipt["plans"],
        json!([
            { "provider": "provider-a", "endpoint": "https://provider-a.example/usage", "allowance_calls": 1000 },
            { "provider": "provider-a", "endpoint": "https://provider-a.example/usage", "allowance_calls": 2000 },
        ])
    );
    assert_eq!(
        receipt["usage_endpoint"],
        json!("https://provider-a.example/usage")
    );
    let serialized = serde_json::to_string(&receipt).expect("receipt serializes");
    assert!(
        !serialized.contains("provider-b"),
        "another provider's plan must not appear: {serialized}"
    );
}

/// An unknown provider gets nothing: an empty plan list, a zero count and a
/// `null` usage endpoint in the receipt — never another provider's plan or
/// endpoint substituted for it.
#[test]
fn receipt_unknown_provider_empty() {
    let plans = sample_plans();
    assert!(plans_for(&plans, "provider-c").is_empty());
    assert_eq!(usage_endpoint(&plans, "provider-c"), None);

    let mut input = sample_input();
    input["provider"] = json!("provider-c");
    let receipt = run(&input).expect("unknown provider still produces a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["provider"], json!("provider-c"));
    assert_eq!(receipt["plans"], json!([]));
    assert_eq!(receipt["count"], json!(0_u64));
    assert_eq!(receipt["usage_endpoint"], serde_json::Value::Null);
    let serialized = serde_json::to_string(&receipt).expect("receipt serializes");
    for foreign in ["provider-a", "provider-b"] {
        assert!(
            !serialized.contains(foreign),
            "unknown provider must not be substituted with {foreign}: {serialized}"
        );
    }
}

/// The usage endpoint exists only for a known provider, and matching is
/// exact: case and whitespace near-misses get no endpoint and no plans.
#[test]
fn receipt_endpoint_only_for_known_provider() {
    let plans = sample_plans();
    assert_eq!(
        usage_endpoint(&plans, "provider-b"),
        Some("https://provider-b.example/usage".to_string())
    );
    for near_miss in ["Provider-A", " provider-a", "provider-a ", "provider", ""] {
        assert_eq!(
            usage_endpoint(&plans, near_miss),
            None,
            "no endpoint for near-miss {near_miss:?}"
        );
        assert!(
            plans_for(&plans, near_miss).is_empty(),
            "no plans for near-miss {near_miss:?}"
        );
    }
}
