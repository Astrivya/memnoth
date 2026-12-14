//! HA-19 — receipt checks for the unified delegation doors.
//!
//! The module is included by path so these tests grade the same pure core
//! the CLI will dispatch to once `src/delegation_doors.rs` is declared in
//! `lib.rs`. No I/O, no network — only the door and write tables.

#[path = "../src/delegation_doors.rs"]
mod delegation_doors;

use serde_json::json;

use delegation_doors::{delegator, run, slice_only};

#[test]
fn three_doors_resolve_to_the_same_delegator() {
    for door in ["model", "tui", "headless"] {
        assert_eq!(delegator(door), Some("session"), "{door} door");
        let receipt = run(&json!({"door": door, "write": "commit_slice"}))
            .expect("a known door on a slice write produces a receipt");
        assert_eq!(receipt["kind"], "delegation_doors");
        assert_eq!(receipt["door"], door);
        assert_eq!(receipt["delegator"], "session");
        assert_eq!(receipt["write"], "commit_slice");
        assert_eq!(receipt["slice_only"], true);
    }
    assert_eq!(delegator("model"), delegator("tui"));
    assert_eq!(delegator("tui"), delegator("headless"));
}

#[test]
fn unknown_door_has_no_delegator() {
    for door in ["", "cli", "api", "delegate", "Session", "MODEL"] {
        assert_eq!(delegator(door), None, "{door:?} must not resolve");
    }
    let error = run(&json!({"door": "side-door", "write": "commit_slice"}))
        .expect_err("an unknown door is refused, never given a second path");
    assert!(
        error.to_string().contains("unknown delegation door"),
        "{error}"
    );
    assert!(
        run(&json!({"write": "commit_slice"})).is_err(),
        "missing door"
    );
}

#[test]
fn direct_write_is_refused_slice_only() {
    assert!(slice_only("commit_slice"));
    for write in ["direct_write", "write_memory", "commit", "append", ""] {
        assert!(!slice_only(write), "{write:?} is not slice-only");
        let error =
            run(&json!({"door": "model", "write": write})).expect_err("a direct write is refused");
        assert!(
            error.to_string().contains("slice-only"),
            "{write:?}: {error}"
        );
    }
    // No write requested is not a direct write: the delegation still resolves.
    let receipt = run(&json!({"door": "headless"})).expect("a write-free delegation");
    assert_eq!(receipt["delegator"], "session");
    assert_eq!(receipt["write"], serde_json::Value::Null);
    assert_eq!(receipt["slice_only"], false);
}
