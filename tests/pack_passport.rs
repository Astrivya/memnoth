//! F95 — receipt checks for the pack passport exit drill.
//!
//! Pure, in-process checks: no network, no model, no filesystem. The module is
//! included by path so this test needs no `lib.rs` wiring; the exact wiring
//! diff is reported separately for the parent session. Every test reads a
//! receipt, because the receipt is the contract a caller actually sees.

#[path = "../src/pack_passport.rs"]
mod pack_passport;

use pack_passport::{
    Passport, REASON_CANCEL_REVOKES_ALL, REASON_ISSUED_SURVIVES, SCHEMA, exit_drill, run,
};
use serde_json::{Value, json};

const GRANTS: [&str; 3] = ["rules.core", "skills.review", "memory.fact"];

fn sample_passport() -> Passport {
    Passport {
        pack: "release-review".to_string(),
        grants: GRANTS.iter().map(|grant| grant.to_string()).collect(),
    }
}

fn issued_grants() -> Value {
    json!(GRANTS)
}

fn args(cancelled: bool) -> Value {
    json!({
        "passport": {
            "pack": "release-review",
            "grants": issued_grants()
        },
        "cancelled": cancelled
    })
}

/// A passport issued with grants exits intact: every grant survives and none
/// is revoked, with a reason code that says so explicitly.
#[test]
fn receipt_passport_issued_with_grants() {
    let passport = sample_passport();
    let receipt = exit_drill(&passport, false);

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["event"], "exit_drill");
    assert_eq!(receipt["pack"], "release-review");
    assert_eq!(receipt["cancelled"], json!(false));
    assert_eq!(receipt["status"], "issued");
    assert_eq!(receipt["reason_code"], REASON_ISSUED_SURVIVES);
    assert_eq!(receipt["grant_count"], json!(3));
    assert_eq!(receipt["surviving_count"], json!(3));
    assert_eq!(receipt["revoked_count"], json!(0));
    assert_eq!(receipt["surviving"], issued_grants());
    assert_eq!(receipt["revoked"], json!([]));

    // The CLI-shaped entry point reaches the same receipt from a nested object,
    // from flat arguments, and when the cancel flag is simply absent.
    assert_eq!(run(&args(false)).expect("issued receipt"), receipt);
    assert_eq!(
        run(&json!({
            "pack": "release-review",
            "grants": issued_grants()
        }))
        .expect("flat issued receipt"),
        receipt
    );
    assert_eq!(
        run(&json!({
            "passport": {
                "pack": "release-review",
                "grants": issued_grants()
            }
        }))
        .expect("exit without a cancel flag"),
        receipt
    );
}

/// A simulated cancel revokes every issued grant: the revoked list is the full
/// grant list, the survivor list is empty, and the counts agree.
#[test]
fn receipt_cancel_revokes_all_grants() {
    let passport = sample_passport();
    let receipt = run(&args(true)).expect("cancelled receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["pack"], "release-review");
    assert_eq!(receipt["cancelled"], json!(true));
    assert_eq!(receipt["status"], "cancelled");
    assert_eq!(receipt["reason_code"], REASON_CANCEL_REVOKES_ALL);
    assert_eq!(receipt["grant_count"], json!(3));
    assert_eq!(receipt["surviving_count"], json!(0));
    assert_eq!(receipt["revoked_count"], json!(3));
    assert_eq!(receipt["surviving"], json!([]));
    assert_eq!(receipt["revoked"], issued_grants());
    assert_eq!(receipt, exit_drill(&passport, true));

    // A non-boolean flag is refused rather than read as truthy.
    assert!(
        run(&json!({
            "pack": "release-review",
            "grants": issued_grants(),
            "cancelled": "true"
        }))
        .is_err()
    );
}

/// Cancellation is reported, not silent: every issued grant is named as
/// revoked, the accounting closes, and a reason says that none survive. The
/// empty-grant case is equally explicit.
#[test]
fn receipt_no_grant_survives_silently() {
    let receipt = run(&args(true)).expect("cancelled receipt");
    let object = receipt.as_object().expect("receipt is a JSON object");
    for field in [
        "schema",
        "pack",
        "cancelled",
        "status",
        "reason_code",
        "reason",
        "grant_count",
        "surviving_count",
        "revoked_count",
        "surviving",
        "revoked",
    ] {
        assert!(object.contains_key(field), "receipt must report '{field}'");
    }

    let survivors = receipt["surviving"]
        .as_array()
        .expect("surviving is an array");
    let revoked = receipt["revoked"].as_array().expect("revoked is an array");
    assert!(survivors.is_empty(), "a cancel leaves no grant in force");
    assert_eq!(
        revoked.len(),
        GRANTS.len(),
        "every grant is named as revoked"
    );

    let grant_count = receipt["grant_count"].as_u64().expect("grant_count") as usize;
    let surviving_count = receipt["surviving_count"]
        .as_u64()
        .expect("surviving_count") as usize;
    let revoked_count = receipt["revoked_count"].as_u64().expect("revoked_count") as usize;
    assert_eq!(grant_count, surviving_count + revoked_count);
    assert_eq!(surviving_count, survivors.len());
    assert_eq!(revoked_count, revoked.len());
    for grant in GRANTS {
        assert!(
            revoked.iter().any(|value| value.as_str() == Some(grant)),
            "revoked list must name grant '{grant}'"
        );
    }

    let reason = receipt["reason"].as_str().expect("reason is a string");
    assert!(
        !reason.is_empty(),
        "a cancelled receipt must say what happened"
    );
    assert!(reason.contains("release-review"));
    assert!(
        reason.contains("none survive"),
        "the receipt must state that no grant survives: {reason}"
    );

    // Even a passport with no grants reports the empty outcome with a reason,
    // so an empty survivor list is never mistaken for a drill that did not run.
    let empty = exit_drill(
        &Passport {
            pack: "empty".to_string(),
            grants: Vec::new(),
        },
        true,
    );
    assert_eq!(empty["surviving"], json!([]));
    assert_eq!(empty["revoked"], json!([]));
    assert!(
        empty["reason"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
}
