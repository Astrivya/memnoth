//! F66: consent receipts answer one question — may this subject be retrieved?
//!
//! The guarantee under test is monotone revocation: once a subject is revoked,
//! no clock reading and no later grant brings retrieval back. A receipt that
//! has not been granted, or names a different subject, is the same "no" as a
//! revoked one, and a blank subject is refused rather than guessed at.

use memnoth::consent_receipts::{Consent, may_retrieve, revoke};

fn granted(subject: &str, scope: &str) -> Consent {
    Consent::granted(subject, scope)
}

#[test]
fn consented_subject_may_retrieve() {
    let consents = vec![granted("asha", "kg:read")];
    assert!(
        may_retrieve(&consents, "asha", 1_000),
        "a live consent for the exact subject allows retrieval"
    );
    assert!(
        !may_retrieve(&consents, " ", 1_000),
        "a blank subject is refused, not treated as a wildcard"
    );
    assert!(
        !may_retrieve(&consents, "", 1_000),
        "an empty subject is refused"
    );
    assert!(
        !may_retrieve(&consents, "someone-else", 1_000),
        "a consent names one subject and does not spill to another"
    );
    assert!(
        !may_retrieve(&[], "asha", 1_000),
        "no receipt at all is not a grant"
    );
}

#[test]
fn revoked_subject_is_not_retrieved() {
    let mut consents = vec![granted("asha", "kg:read")];
    assert!(may_retrieve(&consents, "asha", 1_000));
    revoke(&mut consents, "asha", 2_000);

    assert!(consents[0].is_revoked());
    assert_eq!(consents[0].revoked_at_ms, Some(2_000));
    assert!(
        !may_retrieve(&consents, "asha", 2_000),
        "the revocation instant itself is already revoked"
    );
    assert!(
        !may_retrieve(&consents, "asha", 2_001),
        "a later clock does not un-revoke"
    );
    assert!(
        !may_retrieve(&consents, "asha", 1_999),
        "not even a clock rewound before the revoke restores access"
    );

    revoke(&mut consents, "asha", 5_000);
    assert_eq!(
        consents[0].revoked_at_ms,
        Some(2_000),
        "revoke is idempotent and keeps the first timestamp"
    );
}

#[test]
fn no_resurrection_after_revoke() {
    let mut consents = vec![granted("asha", "kg:read")];
    assert!(may_retrieve(&consents, "asha", 1_000));

    revoke(&mut consents, "asha", 2_000);
    assert!(!may_retrieve(&consents, "asha", 2_000));

    // Re-consent after a withdrawal is the resurrection path: a fresh receipt
    // for the same subject must stay dead while the revoked one remains.
    consents.push(granted("asha", "kg:write"));
    for now in [2_000, 3_000, 10_000, u64::MAX] {
        assert!(
            !may_retrieve(&consents, "asha", now),
            "a revoked subject must never be retrieved again (t={now})"
        );
    }

    // Revoking again stamps only the still-live receipt; the original veto
    // keeps its timestamp, so the subject stays revoked for good.
    revoke(&mut consents, "asha", 9_000);
    assert_eq!(consents[0].revoked_at_ms, Some(2_000));
    assert_eq!(consents[1].revoked_at_ms, Some(9_000));
    assert!(!may_retrieve(&consents, "asha", 9_001));
}
