//! F01: three guarantees of the ambient-consent receipt.
//!
//! A captured consent allows retention; a revoked one stops it for good; and
//! no receipt ever emits raw retained material, even when the caller drops a
//! raw payload into the request.

use memnoth::ambient_consent::{Consent, SCHEMA, capture, may_retain, revoke, run};
use serde_json::{Value, json};

/// Render a consent in the wire shape [`run`] reads. Kept local so the tests
/// exercise the documented input contract rather than an internal type.
fn wire(consent: &Consent) -> Value {
    json!({
        "subject": consent.subject,
        "scope": consent.scope,
        "captured_at_ms": consent.captured_at_ms,
        "revoked_at_ms": consent.revoked_at_ms,
    })
}

#[test]
fn captured_consent_allows_retain() {
    let mut consents: Vec<Consent> = Vec::new();
    capture(&mut consents, "asha", "clipboard:one-shot", 1_000);

    assert!(
        may_retain(&consents, "asha"),
        "a live consent for the exact subject allows retention"
    );
    assert!(!may_retain(&consents, " "), "a blank subject is refused");
    assert!(
        !may_retain(&consents, "someone-else"),
        "a grant names one subject"
    );

    let receipt = run(&json!({
        "action": "check",
        "subject": "asha",
        "now_ms": 1_001,
        "consents": consents.iter().map(wire).collect::<Vec<_>>(),
    }))
    .expect("check receipt");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["action"], "check");
    assert_eq!(receipt["subject"], "asha");
    assert_eq!(receipt["may_retain"], true);
    assert_eq!(receipt["raw_retained"], false);
}

#[test]
fn revoked_stops_retain() {
    let mut consents: Vec<Consent> = Vec::new();
    capture(&mut consents, "asha", "screen:dev", 1_000);
    assert!(may_retain(&consents, "asha"));

    revoke(&mut consents, "asha", 2_000);
    assert!(consents[0].is_revoked());
    assert_eq!(consents[0].revoked_at_ms, Some(2_000));
    assert!(!may_retain(&consents, "asha"));

    let receipt = run(&json!({
        "action": "check",
        "subject": "asha",
        "now_ms": 2_001,
        "consents": consents.iter().map(wire).collect::<Vec<_>>(),
    }))
    .expect("check receipt");
    assert_eq!(receipt["may_retain"], false);

    // Re-consent after withdrawal is the resurrection path: a fresh capture
    // for the same subject must stay dead.
    capture(&mut consents, "asha", "screen:again", 3_000);
    assert!(!may_retain(&consents, "asha"));

    revoke(&mut consents, "asha", 9_000);
    assert_eq!(
        consents[0].revoked_at_ms,
        Some(2_000),
        "the first revocation timestamp is kept"
    );
}

#[test]
fn raw_retention_is_never_emitted() {
    let raw = "RAW-EPISODE-BODY-MUST-NOT-LEAK";

    // A caller may drop raw material into the request; no receipt echoes it.
    let captured = run(&json!({
        "action": "capture",
        "subject": "asha",
        "scope": "screen:dev",
        "now_ms": 1_000,
        "raw": raw,
        "content": raw,
        "episode": { "text": raw },
        "consents": [],
    }))
    .expect("capture receipt");
    assert_eq!(captured["schema"], SCHEMA);
    assert_eq!(captured["recorded"], true);
    assert_eq!(captured["may_retain"], true);
    assert_eq!(captured["raw_retained"], false);

    for receipt in [captured] {
        for forbidden in ["raw", "content", "episode", "text"] {
            assert!(
                receipt.get(forbidden).is_none(),
                "receipt must carry no `{forbidden}` field"
            );
        }
        assert!(
            !receipt.to_string().contains(raw),
            "raw content must never appear in a receipt"
        );
    }

    // The same content-free guarantee holds for every other action.
    for action in ["check", "revoke", "list"] {
        let receipt =
            run(&json!({ "action": action, "subject": "asha", "raw": raw })).expect("receipt");
        assert_eq!(receipt["raw_retained"], false);
        assert!(
            !receipt.to_string().contains(raw),
            "{action} receipt must not echo raw material"
        );
    }
}
