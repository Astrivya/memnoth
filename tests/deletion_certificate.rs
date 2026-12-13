//! F62 receipts: a deletion certificate must verify offline, fail on tampering,
//! and name every surface the erasure covered.
//!
//! These are integrity checks on the signed statement, not claims about a live
//! erasure service. The verifier needs only the certificate and the shared
//! secret: no account, no network, no clock.

use memnoth::deletion_certificate::{self, Certificate};
use serde_json::json;

fn surfaces() -> Vec<String> {
    vec![
        "vault".to_string(),
        "code-graph".to_string(),
        "backups".to_string(),
    ]
}

#[test]
fn issue_then_verify_receipt() {
    let secret = b"a-shared-verification-secret";
    let cert = deletion_certificate::issue("subject-42", &surfaces(), secret);

    assert_eq!(cert.subject, "subject-42");
    assert_eq!(cert.surfaces, surfaces());
    assert_eq!(cert.sig.len(), 64, "HMAC-SHA256 is 32 bytes, hex encoded");
    assert!(
        cert.sig
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    assert!(
        deletion_certificate::verify(&cert, secret),
        "the issued certificate must verify with the signing secret"
    );
    assert!(
        !deletion_certificate::verify(&cert, b"a-different-secret"),
        "a different secret must not verify the same certificate"
    );
}

#[test]
fn tampered_certificate_fails_receipt() {
    let secret = b"a-shared-verification-secret";
    let original = deletion_certificate::issue("subject-42", &surfaces(), secret);
    assert!(deletion_certificate::verify(&original, secret));

    let mut changed_subject = original.clone();
    changed_subject.subject = "subject-43".to_string();
    assert!(
        !deletion_certificate::verify(&changed_subject, secret),
        "changing the subject must invalidate the signature"
    );

    let mut changed_time = original.clone();
    changed_time.at_ms += 1;
    assert!(
        !deletion_certificate::verify(&changed_time, secret),
        "changing the timestamp must invalidate the signature"
    );

    let mut changed_surfaces = original.clone();
    changed_surfaces.surfaces.pop();
    assert!(
        !deletion_certificate::verify(&changed_surfaces, secret),
        "dropping a surface must invalidate the signature"
    );

    let mut changed_sig: Certificate = original.clone();
    changed_sig.sig = "00".repeat(32);
    assert!(
        !deletion_certificate::verify(&changed_sig, secret),
        "a replaced signature must not verify"
    );

    let mut malformed_sig = original;
    malformed_sig.sig = "not-hex".to_string();
    assert!(
        !deletion_certificate::verify(&malformed_sig, secret),
        "a malformed signature fails as false, not as an error"
    );
}

#[test]
fn all_surfaces_listed_receipt() {
    let args = json!({
        "op": "issue",
        "subject": "subject-42",
        "surfaces": ["vault", "code-graph", "backups"],
        "secret": "a-shared-verification-secret",
    });
    let value = deletion_certificate::run(&args).expect("issue receipt");
    let cert_value = &value["certificate"];

    for surface in ["vault", "code-graph", "backups"] {
        assert!(
            cert_value["surfaces"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row.as_str() == Some(surface))),
            "{surface} must be listed in the signed certificate"
        );
        assert!(
            value["surfaces"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row.as_str() == Some(surface))),
            "{surface} must be listed in the receipt too"
        );
    }
    assert_eq!(
        cert_value["surfaces"].as_array().map(|rows| rows.len()),
        Some(3),
        "no surface may be dropped from the claim"
    );

    // The certificate the receipt returned is the one a verifier checks.
    let verify_args = json!({
        "op": "verify",
        "certificate": cert_value,
        "secret": "a-shared-verification-secret",
    });
    let verified = deletion_certificate::run(&verify_args).expect("verify receipt");
    assert_eq!(verified["ok"], json!(true));
    assert_eq!(verified["surfaces"], cert_value["surfaces"]);
}
