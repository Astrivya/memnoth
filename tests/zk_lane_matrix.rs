//! F61 receipt tests for the zero-knowledge per-lane claim matrix.
//!
//! The module is included by source path so these tests grade the same code
//! that will be declared in `lib.rs`, and so they run standalone with plain
//! `rustc --test`. This is the gate checker core, not zero-knowledge
//! cryptography: no lane bytes, no encryption, only the claim matrix.

#[path = "../src/zk_lane_matrix.rs"]
#[allow(dead_code)]
mod zk_lane_matrix;

use zk_lane_matrix::{Lane, Value, check, run};

fn lane(name: &str, plaintext: bool, claimed_private: bool) -> Lane {
    Lane {
        name: name.to_string(),
        plaintext,
        claimed_private,
    }
}

fn lane_obj(name: &str, plaintext: bool, claimed_private: bool) -> Value {
    Value::obj([
        ("name", Value::Str(name.to_string())),
        ("plaintext", Value::Bool(plaintext)),
        ("claimed_private", Value::Bool(claimed_private)),
    ])
}

/// Every claimed-private lane is non-plaintext, so the claim holds and no
/// lane is named as violating.
#[test]
fn all_private_lanes_hold_the_claim() {
    let lanes = vec![
        lane("vault", false, true),
        lane("sync", false, true),
        lane("search-index", false, true),
    ];
    let receipt = check(&lanes);

    assert_eq!(
        receipt.get("claim_holds").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        receipt
            .get("violating_lanes")
            .and_then(Value::as_arr)
            .map(<[Value]>::len),
        Some(0)
    );
    assert_eq!(
        receipt.get("lanes_checked").and_then(Value::as_u64),
        Some(3)
    );
    assert_eq!(
        receipt.get("claimed_private_count").and_then(Value::as_u64),
        Some(3)
    );
    assert_eq!(
        receipt
            .get("lanes")
            .and_then(Value::as_arr)
            .map(<[Value]>::len),
        Some(3)
    );

    // The CLI entry point agrees with the checker for the same matrix.
    let args = Value::obj([(
        "lanes",
        Value::Arr(vec![
            lane_obj("vault", false, true),
            lane_obj("sync", false, true),
            lane_obj("search-index", false, true),
        ]),
    )]);
    assert_eq!(run(&args).unwrap(), receipt);
}

/// One claimed-private lane in plaintext kills the whole claim, and the
/// receipt names that lane rather than hiding behind a bare boolean.
#[test]
fn plaintext_claimed_lane_kills_the_claim_by_name() {
    let lanes = vec![
        lane("vault", false, true),
        lane("telemetry", true, true),
        lane("sync", false, true),
    ];
    let receipt = check(&lanes);

    assert_eq!(
        receipt.get("claim_holds").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        receipt.get("violating_lanes"),
        Some(&Value::Arr(vec![Value::Str("telemetry".to_string())]))
    );
    let reason = receipt.get("reason").and_then(Value::as_str).unwrap();
    assert!(
        reason.contains("telemetry"),
        "the human reason must name the violating lane: {reason}"
    );
    // Every lane checked is still listed, violator included.
    let rows = receipt.get("lanes").and_then(Value::as_arr).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[1].get("name").and_then(Value::as_str),
        Some("telemetry")
    );
    assert_eq!(
        rows[1].get("plaintext").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        rows[1].get("claimed_private").and_then(Value::as_bool),
        Some(true)
    );
}

/// A plaintext lane nobody claimed was private does not affect the
/// verdict: only claimed-private plaintext lanes kill the claim.
#[test]
fn unclaimed_plaintext_lane_does_not_affect_the_verdict() {
    let lanes = vec![
        lane("vault", false, true),
        lane("public-metrics", true, false),
        lane("scratch", false, false),
    ];
    let receipt = check(&lanes);

    assert_eq!(
        receipt.get("claim_holds").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        receipt
            .get("violating_lanes")
            .and_then(Value::as_arr)
            .map(<[Value]>::len),
        Some(0)
    );
    assert_eq!(
        receipt.get("lanes_checked").and_then(Value::as_u64),
        Some(3)
    );
    assert_eq!(
        receipt.get("claimed_private_count").and_then(Value::as_u64),
        Some(1)
    );

    // The CLI entry point agrees, reading the lane matrix from an object.
    let args = Value::obj([(
        "lanes",
        Value::Arr(vec![
            lane_obj("vault", false, true),
            lane_obj("public-metrics", true, false),
            lane_obj("scratch", false, false),
        ]),
    )]);
    assert_eq!(run(&args).unwrap(), receipt);
}
