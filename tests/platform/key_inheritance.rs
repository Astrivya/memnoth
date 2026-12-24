//! F69 receipts: the timer alone never releases a key, an heir acting at the
//! deadline may, and a heartbeat extends the deadline.
//!
//! The module is included by path so this suite compiles and runs before the
//! library wiring lands. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../../src/team/key_inheritance.rs"]
mod key_inheritance;

use key_inheritance::{
    HEARTBEAT_EXTEND_MS, REASON_DEADLINE_NOT_REACHED, REASON_HEARTBEAT_RECORDED,
    REASON_HEIR_AFTER_DEADLINE, REASON_TIMER_ALONE_NEVER_RELEASES, SCHEMA, Switch, heartbeat,
    may_release, run,
};
use serde_json::{Value, json};

const DEADLINE_MS: u64 = 1_800_000_000_000;

fn sample_switch() -> Switch {
    Switch {
        deadline_ms: DEADLINE_MS,
        heirs: vec!["heir-1".to_string(), "heir-2".to_string()],
        heartbeats: 0,
    }
}

fn check_args(now_ms: u64, released_by_heir: bool, switch: &Switch) -> Value {
    json!({
        "op": "check",
        "switch": {
            "deadline_ms": switch.deadline_ms,
            "heirs": switch.heirs,
            "heartbeats": switch.heartbeats,
        },
        "now_ms": now_ms,
        "released_by_heir": released_by_heir,
    })
}

/// The deadline passing on its own releases nothing: with no heir action the
/// verdict stays refused however far past the deadline the clock has run.
#[test]
fn timer_alone_refused_receipt() {
    let switch = sample_switch();

    assert!(
        !may_release(&switch, DEADLINE_MS, false),
        "at the deadline, no heir action means no release"
    );
    assert!(
        !may_release(&switch, DEADLINE_MS + 86_400_000, false),
        "well past the deadline, the timer alone still never releases"
    );

    let receipt = run(&check_args(DEADLINE_MS + 86_400_000, false, &switch))
        .expect("a timer-alone check must still produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["op"], json!("check"));
    assert_eq!(receipt["may_release"], json!(false));
    assert_eq!(receipt["released_by_heir"], json!(false));
    assert_eq!(receipt["deadline_reached"], json!(true));
    assert_eq!(receipt["deadline_ms"], json!(DEADLINE_MS));
    assert_eq!(receipt["heirs"], json!(["heir-1", "heir-2"]));
    assert_eq!(receipt["heartbeats"], json!(0));
    assert_eq!(
        receipt["reason_code"],
        json!(REASON_TIMER_ALONE_NEVER_RELEASES)
    );
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("timer alone never releases"), "{reason}");
}

/// An heir acting at the deadline is allowed: both halves of the rule hold.
/// Acting even one millisecond early is still refused.
#[test]
fn heir_at_deadline_allowed_receipt() {
    let switch = sample_switch();

    assert!(
        may_release(&switch, DEADLINE_MS, true),
        "an heir acting at the deadline may release"
    );
    assert!(
        !may_release(&switch, DEADLINE_MS - 1, true),
        "an heir acting before the deadline may not release"
    );

    let receipt = run(&check_args(DEADLINE_MS, true, &switch))
        .expect("an heir-at-deadline check must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["may_release"], json!(true));
    assert_eq!(receipt["released_by_heir"], json!(true));
    assert_eq!(receipt["now_ms"], json!(DEADLINE_MS));
    assert_eq!(receipt["deadline_ms"], json!(DEADLINE_MS));
    assert_eq!(receipt["deadline_reached"], json!(true));
    assert_eq!(receipt["reason_code"], json!(REASON_HEIR_AFTER_DEADLINE));

    let early = run(&check_args(DEADLINE_MS - 1, true, &switch))
        .expect("an early heir check must produce a receipt");
    assert_eq!(early["may_release"], json!(false));
    assert_eq!(early["deadline_reached"], json!(false));
    assert_eq!(early["reason_code"], json!(REASON_DEADLINE_NOT_REACHED));
}

/// A heartbeat records liveness and extends the deadline: the moment that was
/// claimable before the heartbeat is no longer claimable after it.
#[test]
fn heartbeat_extends_receipt() {
    let mut switch = sample_switch();
    assert!(may_release(&switch, DEADLINE_MS, true));

    heartbeat(&mut switch);
    assert_eq!(switch.heartbeats, 1);
    assert_eq!(switch.deadline_ms, DEADLINE_MS + HEARTBEAT_EXTEND_MS);
    assert!(
        !may_release(&switch, DEADLINE_MS, true),
        "the original deadline no longer releases after a heartbeat"
    );
    assert!(
        may_release(&switch, DEADLINE_MS + HEARTBEAT_EXTEND_MS, true),
        "the extended deadline releases when an heir acts there"
    );

    let receipt = run(&json!({
        "op": "heartbeat",
        "switch": {
            "deadline_ms": DEADLINE_MS,
            "heirs": ["heir-1", "heir-2"],
            "heartbeats": 0,
        },
    }))
    .expect("a heartbeat must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["op"], json!("heartbeat"));
    assert_eq!(receipt["heartbeats"], json!(1));
    assert_eq!(receipt["previous_deadline_ms"], json!(DEADLINE_MS));
    assert_eq!(
        receipt["deadline_ms"],
        json!(DEADLINE_MS + HEARTBEAT_EXTEND_MS)
    );
    assert_eq!(receipt["heartbeat_extend_ms"], json!(HEARTBEAT_EXTEND_MS));
    assert_eq!(receipt["reason_code"], json!(REASON_HEARTBEAT_RECORDED));

    // The extended switch from the receipt refuses at the old deadline.
    let updated = Switch {
        deadline_ms: receipt["deadline_ms"].as_u64().expect("deadline is a u64"),
        heirs: vec!["heir-1".to_string(), "heir-2".to_string()],
        heartbeats: receipt["heartbeats"].as_u64().expect("heartbeats is a u64"),
    };
    let check = run(&check_args(DEADLINE_MS, true, &updated))
        .expect("a check against the extended switch must produce a receipt");
    assert_eq!(check["may_release"], json!(false));
    assert_eq!(check["reason_code"], json!(REASON_DEADLINE_NOT_REACHED));
}
