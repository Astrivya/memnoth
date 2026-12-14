//! Wave-6 F158 receipts: published policies are counted against their total, an
//! unpublished policy is a named gap, and an audit past its cadence is
//! flagged overdue at the clock reading given.
//!
//! The module is pulled in by path, so these tests compile with plain
//! `rustc --test tests/community_governance.rs` as well as under `cargo test`.

#[path = "../src/community_governance.rs"]
mod community_governance;

use community_governance::{
    DAY_MS, EXPECTED_POLICIES, Policy, SCHEMA, Value, readiness, run, run_json,
};

const NOW: u64 = 100 * DAY_MS;

fn field<'a>(receipt: &'a Value, key: &str) -> &'a Value {
    receipt
        .get(key)
        .unwrap_or_else(|| panic!("receipt has no '{key}': {}", receipt.to_json()))
}

fn num(receipt: &Value, key: &str) -> u64 {
    field(receipt, key)
        .as_u64()
        .unwrap_or_else(|| panic!("'{key}' is not a number: {}", receipt.to_json()))
}

fn text<'a>(receipt: &'a Value, key: &str) -> &'a str {
    field(receipt, key)
        .as_str()
        .unwrap_or_else(|| panic!("'{key}' is not a string: {}", receipt.to_json()))
}

fn flag(receipt: &Value, key: &str) -> bool {
    field(receipt, key)
        .as_bool()
        .unwrap_or_else(|| panic!("'{key}' is not a boolean: {}", receipt.to_json()))
}

fn array<'a>(receipt: &'a Value, key: &str) -> &'a [Value] {
    field(receipt, key)
        .as_array()
        .unwrap_or_else(|| panic!("'{key}' is not an array: {}", receipt.to_json()))
}

fn row<'a>(receipt: &'a Value, id: &str) -> &'a Value {
    array(receipt, "policies")
        .iter()
        .find(|row| row.get("id").and_then(Value::as_str) == Some(id))
        .unwrap_or_else(|| panic!("receipt has no policy '{id}': {}", receipt.to_json()))
}

fn policy(id: &str, published: bool, cadence_days: u64, audited_days_ago: u64) -> Policy {
    Policy::new(id, published, cadence_days, NOW - audited_days_ago * DAY_MS)
}

fn published_set() -> Vec<Policy> {
    vec![
        policy("contributor-governance", true, 90, 10),
        policy("oss-policy", true, 30, 5),
        policy("dependency-policy", true, 30, 1),
    ]
}

#[test]
fn published_policies_are_counted_against_the_total() {
    assert_eq!(
        EXPECTED_POLICIES,
        ["contributor-governance", "oss-policy", "dependency-policy"]
    );
    let receipt = readiness(&published_set(), NOW);

    assert_eq!(text(&receipt, "schema"), SCHEMA);
    assert_eq!(num(&receipt, "total"), 3);
    assert_eq!(num(&receipt, "published"), 3);
    assert_eq!(num(&receipt, "missing"), 0);
    assert_eq!(num(&receipt, "overdue"), 0);
    assert_eq!(num(&receipt, "current"), 3);
    assert!(flag(&receipt, "ready"));
    assert_eq!(array(&receipt, "missing_policies").len(), 0);
    assert_eq!(array(&receipt, "overdue_policies").len(), 0);
    for policy in published_set() {
        let row = row(&receipt, &policy.id);
        assert!(flag(row, "published"), "{policy:?}");
        assert_eq!(text(row, "status"), "ok");
        assert!(!flag(row, "overdue"), "{policy:?}");
    }

    // The CLI-facing entry point returns the identical receipt.
    let from_run = run_json(&format!(
        r#"{{
            "now_ms": {NOW},
            "policies": [
                {{"id": "contributor-governance", "published": true, "cadence_days": 90, "last_audit_ms": {}}},
                {{"id": "oss-policy", "published": true, "cadence_days": 30, "last_audit_ms": {}}},
                {{"id": "dependency-policy", "published": true, "cadence_days": 30, "last_audit_ms": {}}}
            ]
        }}"#,
        NOW - 10 * DAY_MS,
        NOW - 5 * DAY_MS,
        NOW - 1 * DAY_MS,
    ))
    .expect("a well-formed batch must be accepted");
    assert_eq!(from_run, receipt);

    // The `Value` entry point agrees with the text one.
    let args = community_governance::from_json(&format!(r#"{{"now_ms":{NOW},"policies":[]}}"#))
        .expect("arguments parse");
    let empty = run(&args).expect("empty batch receipt");
    assert_eq!(num(&empty, "total"), 0);
    assert!(!flag(&empty, "ready"), "no policies is a gap, not a pass");
}

#[test]
fn a_missing_policy_is_a_named_gap() {
    let mut policies = published_set();
    policies[2] = policy("dependency-policy", false, 30, 1);
    let receipt = readiness(&policies, NOW);

    assert_eq!(num(&receipt, "total"), 3);
    assert_eq!(num(&receipt, "published"), 2);
    assert_eq!(num(&receipt, "missing"), 1);
    assert!(!flag(&receipt, "ready"));
    let missing = array(&receipt, "missing_policies");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].as_str(), Some("dependency-policy"));

    let dep_row = row(&receipt, "dependency-policy");
    assert!(!flag(dep_row, "published"));
    assert_eq!(text(dep_row, "status"), "missing");
    assert!(
        !flag(dep_row, "overdue"),
        "the audit is current; only publication is missing"
    );

    // The published policies keep their own clean rows: a gap on one
    // policy is not smeared across the set.
    assert_eq!(text(row(&receipt, "oss-policy"), "status"), "ok");
    assert_eq!(num(&receipt, "overdue"), 0);
    assert_eq!(num(&receipt, "current"), 3);
}

#[test]
fn an_overdue_audit_is_flagged_with_its_due_date() {
    let policies = vec![
        // Exactly at the due instant: not yet overdue.
        policy("contributor-governance", true, 90, 90),
        // Ninety-one days against a thirty-day cadence: overdue.
        policy("oss-policy", true, 30, 91),
        policy("dependency-policy", true, 30, 2),
    ];
    let receipt = readiness(&policies, NOW);

    assert_eq!(num(&receipt, "total"), 3);
    assert_eq!(num(&receipt, "published"), 3);
    assert_eq!(num(&receipt, "overdue"), 1);
    assert_eq!(num(&receipt, "current"), 2);
    assert!(!flag(&receipt, "ready"));
    let overdue = array(&receipt, "overdue_policies");
    assert_eq!(overdue.len(), 1);
    assert_eq!(overdue[0].as_str(), Some("oss-policy"));

    let oss_row = row(&receipt, "oss-policy");
    assert!(flag(oss_row, "published"));
    assert!(flag(oss_row, "overdue"));
    assert_eq!(text(oss_row, "status"), "overdue");
    assert_eq!(num(oss_row, "due_ms"), NOW - 91 * DAY_MS + 30 * DAY_MS);
    assert_eq!(num(oss_row, "last_audit_ms"), NOW - 91 * DAY_MS);

    assert!(!flag(row(&receipt, "contributor-governance"), "overdue"));
    assert_eq!(
        num(row(&receipt, "contributor-governance"), "due_ms"),
        NOW,
        "a policy audited exactly one cadence ago is due now, not overdue"
    );
}
