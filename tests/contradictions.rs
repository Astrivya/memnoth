//! Focused receipt tests for contradiction surfacing and resolution (F131).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `contradictions` is exported from the library, this
//! file can switch to `use memnoth::contradictions::…` without changing a
//! test body. Every test reads the receipt returned by `run`, because the
//! receipt is the contract a caller actually sees.

#[path = "../src/contradictions.rs"]
mod contradictions;

use contradictions::{Claim, SCHEMA, resolve, run, surface};
use serde_json::{Value, json};

fn claim(id: &str, text: &str) -> Claim {
    Claim::new(id, text)
}

fn conflicting_claims() -> Vec<Claim> {
    vec![
        claim("c1", "the deployment is complete"),
        claim("c2", "the deployment is not complete"),
        claim("c3", "the region is eu-west"),
    ]
}

fn args(claims: &[Claim]) -> Value {
    json!({
        "claims": claims
            .iter()
            .map(Claim::to_value)
            .collect::<Vec<_>>(),
    })
}

/// A pair that differs only by negation is surfaced with both sides named
/// and left exactly as written: surfacing never merges, rewrites or drops
/// a claim, and the receipt says so.
#[test]
fn conflict_surfaced_never_merged() {
    let claims = conflicting_claims();
    let before = claims.clone();

    let pairs = surface(&claims);
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].0, before[0]);
    assert_eq!(pairs[0].1, before[1]);
    assert_eq!(claims, before, "surface borrows and changes nothing");

    let receipt = run(&args(&claims)).expect("conflicting claims must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("conflicts_found"));
    assert_eq!(receipt["merged"], json!(false));
    assert_eq!(receipt["conflict_count"], json!(1));
    assert_eq!(receipt["conflicts"][0]["left_id"], json!("c1"));
    assert_eq!(receipt["conflicts"][0]["right_id"], json!("c2"));
    assert_eq!(
        receipt["conflicts"][0]["a"],
        json!({ "id": "c1", "text": "the deployment is complete" })
    );
    assert_eq!(
        receipt["conflicts"][0]["b"],
        json!({ "id": "c2", "text": "the deployment is not complete" })
    );
    // Nothing merged away: every original claim is still in the receipt.
    assert_eq!(receipt["claims"], args(&before)["claims"]);
}

/// A human resolution is recorded against named ids while both original
/// claims stay in the list verbatim — the dropped claim is history, not
/// deleted text — and the pair is no longer surfaced. Repeating or
/// mistargeting a resolution refuses without mutating anything.
#[test]
fn human_resolve_keeps_history() {
    let mut claims = conflicting_claims();
    let originals = claims.clone();

    assert!(resolve(&mut claims, "c1", "c2"));
    assert_eq!(claims.len(), originals.len() + 1);
    assert_eq!(claims[..originals.len()], originals[..]);
    assert_eq!(claims[3].id, "resolution:c1:c2");
    assert!(surface(&claims).is_empty(), "a resolved pair is closed");

    assert!(!resolve(&mut claims, "c1", "c2"), "already recorded");
    assert!(
        !resolve(&mut claims, "c2", "c1"),
        "reverse is also recorded"
    );
    assert!(!resolve(&mut claims, "c1", "missing"));
    assert_eq!(claims.len(), originals.len() + 1, "refusals append nothing");

    let mut input = args(&originals);
    input["keep_id"] = json!("c1");
    input["drop_id"] = json!("c2");
    let receipt = run(&input).expect("a valid resolution must produce a receipt");
    assert_eq!(receipt["status"], json!("resolved"));
    assert_eq!(receipt["merged"], json!(false));
    assert_eq!(receipt["conflicts"], json!([]));
    assert_eq!(receipt["resolutions"].as_array().map(Vec::len), Some(1));
    assert_eq!(receipt["resolutions"][0]["keep_id"], json!("c1"));
    assert_eq!(receipt["resolutions"][0]["drop_id"], json!("c2"));
    // History, verbatim: the dropped claim is still there to be audited.
    assert!(
        receipt["claims"]
            .as_array()
            .is_some_and(|list| list.contains(&json!({
                "id": "c2",
                "text": "the deployment is not complete"
            })))
    );
    assert_eq!(receipt["history_count"], json!(4));
}

/// Claims that agree — including two different ways of negating the same
/// statement — surface nothing, and the receipt reports that honestly: an
/// explicit empty conflicts array and a `no_conflicts` status, never an
/// omitted field that could be mistaken for a missing check.
#[test]
fn no_conflict_honest_empty() {
    let claims = vec![
        claim("c1", "the service is not up"),
        claim("c2", "the service is never up"),
        claim("c3", "the region is eu-west"),
    ];

    assert!(surface(&claims).is_empty());

    let receipt = run(&args(&claims)).expect("agreeing claims must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["status"], json!("no_conflicts"));
    assert_eq!(receipt["merged"], json!(false));
    assert_eq!(receipt["conflict_count"], json!(0));
    assert_eq!(receipt["conflicts"], json!([]));
    assert_eq!(receipt["resolutions"], json!([]));
    assert_eq!(receipt["resolution"], Value::Null);
    assert_eq!(receipt["claims"].as_array().map(Vec::len), Some(3));
}
