//! Receipt tests for the consent-aware expert-routing wiring.
//!
//! Both modules are included by source path so these tests compile the exact
//! files a future `lib.rs` wiring will use, without touching any existing
//! file. No model, no network, no vault — only the pure routing core and its
//! verb, so the receipts are deterministic.

#[path = "../../src/features/expert_routing.rs"]
mod expert_routing;
#[path = "../../src/features/expert_routing_verb.rs"]
mod expert_routing_verb;

use expert_routing_verb::{Consent, ExpertCandidate, ExpertRoutingArgs, run};
use serde_json::Value;

fn candidate(name: &str, consent: Consent, evidence: &[&str]) -> ExpertCandidate {
    ExpertCandidate {
        name: name.to_string(),
        evidence_refs: evidence.iter().map(|s| s.to_string()).collect(),
        consent,
    }
}

/// Two consented experts and one who declined disclosure.
fn route() -> Value {
    run(&ExpertRoutingArgs {
        question: "How should we retry failed webhooks?".to_string(),
        subject: "retry-backoff".to_string(),
        candidates: vec![
            candidate("a.okafor", Consent::Accept, &["commit:abc", "decision:141"]),
            candidate("m.rivera", Consent::Decline, &["commit:def"]),
            candidate("k.zhou", Consent::Accept, &["commit:ghi"]),
        ],
    })
    .expect("route runs")
}

fn ids(out: &Value) -> Vec<&str> {
    out["candidates"]
        .as_array()
        .expect("candidates array")
        .iter()
        .map(|row| row["id"].as_str().expect("candidate id"))
        .collect()
}

#[test]
fn route_returns_consented_candidates() {
    let out = route();
    assert_eq!(out["command"], "expert-routing");
    assert_eq!(out["subject"], "retry-backoff");
    assert_eq!(out["question"], "How should we retry failed webhooks?");
    assert_eq!(out["disclosure"], "consent-aware");
    assert_eq!(ids(&out), vec!["a.okafor", "k.zhou"]);

    let rows = out["candidates"].as_array().expect("candidates");
    assert_eq!(rows[0]["offer_id"], "offer-1");
    assert_eq!(rows[0]["evidence_refs"][0], "commit:abc");
    assert_eq!(rows[0]["disclosure"], "consented");
    assert_eq!(rows[1]["offer_id"], "offer-3");

    // One accept receipt per consented candidate and one decline receipt.
    let receipts = out["receipts"].as_array().expect("receipts");
    assert_eq!(receipts.len(), 3);
    assert_eq!(receipts[0]["decision"], "accept");
    assert_eq!(receipts[0]["text"], "offer-1 accept");
    assert_eq!(receipts[1]["decision"], "decline");
    assert_eq!(receipts[2]["decision"], "accept");
}

#[test]
fn a_declined_expert_is_excluded_from_the_route() {
    let out = route();
    assert!(
        !ids(&out).contains(&"m.rivera"),
        "a declined expert is not a route target"
    );

    let receipts = out["receipts"].as_array().expect("receipts");
    let declined = receipts
        .iter()
        .find(|row| row["candidate"] == "m.rivera")
        .expect("the decline is still receipted");
    assert_eq!(declined["decision"], "decline");
    assert_eq!(declined["disclosed"], false);
    // The blameless decline says nothing about skill: NeedsContext, no demotion.
    assert_eq!(declined["text"], "offer-2 decline NeedsContext");

    // The open offers are the consented candidates only.
    let open = out["open_offers"].as_str().expect("open offers text");
    assert!(open.contains("candidate=a.okafor"));
    assert!(open.contains("candidate=k.zhou"));
    assert!(!open.contains("m.rivera"));
}

#[test]
fn no_leaderboard_is_emitted() {
    let out = route();
    let obj = out.as_object().expect("an object");
    let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "candidates",
            "command",
            "disclosure",
            "open_offers",
            "question",
            "receipts",
            "subject",
        ]
    );

    // No ranking, score or weight field at any level.
    for key in [
        "leaderboard",
        "ranking",
        "rank",
        "score",
        "weight",
        "effective_weight",
    ] {
        assert!(obj.get(key).is_none(), "{key} must not be emitted");
    }
    for row in out["candidates"].as_array().expect("candidates") {
        for key in ["score", "weight", "effective_weight", "rank"] {
            assert!(row.get(key).is_none(), "candidate rows must carry no {key}");
        }
    }

    // Candidates stay in input order; nobody is ranked above anybody else.
    assert_eq!(ids(&out), vec!["a.okafor", "k.zhou"]);
    assert!(
        out["open_offers"]
            .as_str()
            .expect("open offers")
            .contains("offer-1")
    );
}
