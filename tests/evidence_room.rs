//! F80 — receipt checks for the buyer evidence room.
//!
//! The module is included by path so these tests grade the same pure core the
//! CLI will dispatch to once `src/evidence_room.rs` is declared in `lib.rs`.
//! No I/O, no network — only values and arithmetic. Every test reads the
//! receipt returned by `run`, because the receipt is the contract a caller
//! actually sees.

#[path = "../src/evidence_room.rs"]
mod evidence_room;

use serde_json::{Value, json};

use evidence_room::{Claim, SCHEMA, resolve, run};

const NOW: u64 = 1_800_000_000_000;

fn claim(id: &str, artefact: Option<&str>, expires_at_ms: u64) -> Claim {
    Claim {
        id: id.to_owned(),
        artefact: artefact.map(str::to_owned),
        expires_at_ms,
    }
}

fn args(now_ms: u64, claims: Vec<Value>) -> Value {
    json!({ "now_ms": now_ms, "claims": claims })
}

/// A claim backed by a live artefact resolves: the receipt names the artefact,
/// reports `resolved` and `demoted: false`, and calls the room complete.
#[test]
fn receipt_resolves_a_claim_to_its_artefact() {
    let backed = claim("claim-7", Some("artefact:sha256:aaa111"), NOW + 60_000);
    let direct = resolve(std::slice::from_ref(&backed), NOW);
    assert_eq!(direct["claims"][0]["status"], "resolved");
    assert_eq!(direct["claims"][0]["demoted"], false);

    let receipt = run(&args(
        NOW,
        vec![json!({
            "id": "claim-7",
            "artefact": "artefact:sha256:aaa111",
            "expires_at_ms": NOW + 60_000
        })],
    ))
    .expect("a backed claim must produce a receipt");

    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["now_ms"], json!(NOW));
    assert_eq!(receipt["claim_count"], json!(1));
    assert_eq!(receipt["resolved_count"], json!(1));
    assert_eq!(receipt["demoted_count"], json!(0));
    assert_eq!(receipt["complete"], json!(true));

    let row = &receipt["claims"][0];
    assert_eq!(row["id"], json!("claim-7"));
    assert_eq!(row["artefact"], json!("artefact:sha256:aaa111"));
    assert_eq!(row["expires_at_ms"], json!(NOW + 60_000));
    assert_eq!(row["status"], json!("resolved"));
    assert_eq!(row["demoted"], json!(false));
    assert_eq!(row["reason_code"], json!("resolved"));
    let reason = row["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("claim-7"));
    assert!(reason.contains("artefact:sha256:aaa111"));

    // The JSON-string wrapper produces the same receipt as the Value entry point.
    let from_json = evidence_room::run_json(
        r#"{"now_ms":1800000000000,"claims":[{"id":"claim-7","artefact":"artefact:sha256:aaa111","expires_at_ms":1800000060000}]}"#,
    )
    .expect("run_json receipt");
    assert_eq!(from_json, receipt);
}

/// A claim with no artefact is demoted as `unresolved`: it keeps its id and
/// deadline in the receipt and its null artefact slot, and the room is not
/// complete. A later artefact would resolve it, so the demotion is reversible.
#[test]
fn receipt_demotes_an_unresolved_claim() {
    let unbacked = claim("claim-8", None, NOW + 60_000);
    let direct = resolve(std::slice::from_ref(&unbacked), NOW);
    assert_eq!(direct["claims"][0]["status"], "demoted");
    assert_eq!(direct["claims"][0]["reason_code"], "unresolved");

    let receipt = run(&args(
        NOW,
        vec![json!({
            "id": "claim-8",
            "artefact": null,
            "expires_at_ms": NOW + 60_000
        })],
    ))
    .expect("an unbacked claim must produce a receipt");

    assert_eq!(receipt["resolved_count"], json!(0));
    assert_eq!(receipt["demoted_count"], json!(1));
    assert_eq!(receipt["complete"], json!(false));

    let row = &receipt["claims"][0];
    assert_eq!(row["id"], json!("claim-8"));
    assert_eq!(row["artefact"], json!(null));
    assert_eq!(row["expires_at_ms"], json!(NOW + 60_000));
    assert_eq!(row["status"], json!("demoted"));
    assert_eq!(row["demoted"], json!(true));
    assert_eq!(row["reason_code"], json!("unresolved"));
    let reason = row["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("claim-8"));
    assert!(reason.contains("no artefact"));

    // Supplying the artefact later resolves the same claim without changing it.
    let repaired = resolve(
        &[claim("claim-8", Some("doc:receipt-8"), NOW + 60_000)],
        NOW,
    );
    assert_eq!(repaired["claims"][0]["status"], json!("resolved"));
}

/// A claim past its deadline is demoted as `expired` even though it still has
/// an artefact. The receipt reports the artefact and the deadline unchanged, so
/// the expiry can never be mistaken for a clean removal.
#[test]
fn receipt_demotes_an_expired_claim() {
    let deadline = NOW - 1;
    let expired = claim("claim-9", Some("artefact:sha256:bbb222"), deadline);
    let direct = resolve(std::slice::from_ref(&expired), NOW);
    assert_eq!(direct["claims"][0]["status"], "demoted");
    assert_eq!(direct["claims"][0]["reason_code"], "expired");

    let receipt = run(&args(
        NOW,
        vec![json!({
            "id": "claim-9",
            "artefact": "artefact:sha256:bbb222",
            "expires_at_ms": deadline
        })],
    ))
    .expect("an expired claim must produce a receipt");

    assert_eq!(receipt["claim_count"], json!(1));
    assert_eq!(receipt["resolved_count"], json!(0));
    assert_eq!(receipt["demoted_count"], json!(1));
    assert_eq!(receipt["complete"], json!(false));

    let row = &receipt["claims"][0];
    assert_eq!(row["id"], json!("claim-9"));
    assert_eq!(row["artefact"], json!("artefact:sha256:bbb222"));
    assert_eq!(row["expires_at_ms"], json!(deadline));
    assert_eq!(row["status"], json!("demoted"));
    assert_eq!(row["demoted"], json!(true));
    assert_eq!(row["reason_code"], json!("expired"));
    let reason = row["reason"].as_str().expect("reason is a string");
    assert!(reason.contains("claim-9"));
    assert!(reason.contains("expired"));
    assert!(reason.contains(&deadline.to_string()));
    assert!(reason.contains(&NOW.to_string()));
}
