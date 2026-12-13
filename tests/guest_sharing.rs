//! F147 — receipt checks for guest / contractor scoped sharing.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the exact one-line
//! wiring diff is reported separately for the parent session. Every test reads
//! the receipt returned by `run`, because the receipt is the contract a caller
//! actually sees.

#[path = "../src/guest_sharing.rs"]
mod guest_sharing;

use guest_sharing::{Decision, GuestGrant, SCHEMA, admit, run};
use serde_json::{Value, json};

fn args(scope: &str, expires_at_ms: u64, now_ms: u64) -> Value {
    json!({
        "grant": {
            "scope": scope,
            "expires_at_ms": expires_at_ms,
        },
        "now_ms": now_ms,
    })
}

/// A live, in-scope guest grant admits the guest: the decision is `Admitted`
/// and the receipt reports `status: admitted` with the scope and deadline kept.
#[test]
fn receipt_valid_guest_is_admitted() {
    let grant = GuestGrant {
        scope: "guest".to_string(),
        expires_at_ms: 2_000,
    };
    let decision = admit(&grant, 1_000);
    match &decision {
        Decision::Admitted {
            grant: kept,
            reason,
        } => {
            assert_eq!(kept, &grant);
            assert!(reason.contains("live"));
        }
        other => panic!("expected an admitted decision, got {other:?}"),
    }
    assert!(decision.admits());
    assert!(!decision.denies());
    assert_eq!(decision.status(), "admitted");
    assert_eq!(decision.reason_code(), "admitted");

    let receipt = run(&args("guest", 2_000, 1_000)).expect("live guest must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("admitted"));
    assert_eq!(receipt["admitted"], json!(true));
    assert_eq!(receipt["reason_code"], json!("admitted"));
    assert_eq!(receipt["scope"], json!("guest"));
    assert_eq!(receipt["expires_at_ms"], json!(2_000_u64));

    // The JSON-string convenience entry point yields the very same receipt.
    let json_text = args("guest", 2_000, 1_000).to_string();
    let from_text = guest_sharing::run_json(&json_text).expect("run_json receipt");
    assert_eq!(from_text, receipt);
}

/// An expired grant is denied even though the grant record is present. The
/// expiry instant itself is already expired, and the receipt still names the
/// grant and its deadline so the refusal is auditable rather than silent.
#[test]
fn receipt_expired_guest_is_denied_with_grant_present() {
    let grant = GuestGrant {
        scope: "guest".to_string(),
        expires_at_ms: 1_000,
    };
    let decision = admit(&grant, 1_000);
    match &decision {
        Decision::Denied {
            reason_code,
            reason,
            grant: kept,
        } => {
            assert_eq!(*reason_code, "expired");
            assert!(reason.contains("expired"));
            assert_eq!(kept, &grant);
        }
        other => panic!("expected a denied decision, got {other:?}"),
    }
    assert!(decision.denies());
    assert!(!decision.admits());
    assert_eq!(decision.status(), "denied");
    assert_eq!(decision.reason_code(), "expired");

    let receipt = run(&args("guest", 1_000, 1_000)).expect("expired guest must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("denied"));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["reason_code"], json!("expired"));
    // The grant is present in the receipt, not dropped in silence.
    assert_eq!(receipt["scope"], json!("guest"));
    assert_eq!(receipt["expires_at_ms"], json!(1_000_u64));
    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(!reason.is_empty());
    assert!(reason.contains("expired"));
}

/// Scope is enforced: a live grant whose scope is not guest/contractor is
/// denied with `out_of_scope`, while an in-scope contractor grant is admitted.
#[test]
fn receipt_scope_is_enforced() {
    let out_of_scope = GuestGrant {
        scope: "admin".to_string(),
        expires_at_ms: 9_000,
    };
    let decision = admit(&out_of_scope, 1_000);
    assert!(decision.denies());
    assert_eq!(decision.reason_code(), "out_of_scope");

    let receipt =
        run(&args("admin", 9_000, 1_000)).expect("out-of-scope guest must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("denied"));
    assert_eq!(receipt["admitted"], json!(false));
    assert_eq!(receipt["reason_code"], json!("out_of_scope"));
    assert_eq!(receipt["scope"], json!("admin"));

    // The empty and padded forms are out of scope too: no fuzzy matching.
    for scope in ["", " guest", "Guest", "owner"] {
        let receipt = run(&args(scope, 9_000, 1_000)).expect("receipt");
        assert_eq!(receipt["admitted"], json!(false), "scope {scope:?}");
        assert_eq!(
            receipt["reason_code"],
            json!("out_of_scope"),
            "scope {scope:?}"
        );
    }

    // A contractor is an in-scope guest identity.
    let contractor = run(&args("contractor", 9_000, 1_000)).expect("contractor receipt");
    assert_eq!(contractor["status"], json!("admitted"));
    assert_eq!(contractor["scope"], json!("contractor"));
}
