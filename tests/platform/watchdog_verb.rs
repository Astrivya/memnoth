//! Receipt tests for the propose-only watchdog evaluation verb.
//!
//! The module is included by source path: these tests grade the same code a
//! `mn watchdog` dispatcher would call, without touching the CLI wiring. Each
//! test drives `run` with deterministic signals and asserts on the JSON
//! receipt — including the promise that no proposal is ever decided or
//! executed by the watchdog itself.

#[path = "../../src/integrations/watchdog.rs"]
pub mod watchdog;

#[path = "../../src/integrations/watchdog_verb.rs"]
mod watchdog_verb;

use watchdog_verb::{
    ConfidenceRank, EvidenceRef, ProposalKind, ProposalSpec, RECEIPT_SCHEMA, Signal, WatchProposal,
    WatchdogArgs, run,
};

fn signal(kind: ProposalKind, subject: &str, refs: &[(&str, &str)], at: i64) -> Signal {
    Signal::new(
        kind,
        subject,
        refs.iter()
            .map(|(reference, hash)| EvidenceRef::new("feed", *reference, *hash, at))
            .collect(),
        at,
    )
}

fn proposal(
    id: &str,
    kind: ProposalKind,
    subject: &str,
    hash: &str,
    seen_at_ms: i64,
    suggested_action: Option<String>,
) -> WatchProposal {
    WatchProposal::new(ProposalSpec {
        id: id.to_string(),
        watchdog_id: "vault-rot".to_string(),
        kind,
        subject_refs: vec![subject.to_string()],
        evidence: vec![EvidenceRef::new("feed", subject, hash, seen_at_ms)],
        confidence: ConfidenceRank::High,
        suggested_action,
        seen_at_ms,
    })
    .expect("fixture proposal builds")
}

#[test]
fn signal_proposal_receipt_respects_the_precision_bar() {
    // Two distinct evidence rows derive Medium, which meets the default floor;
    // one row derives Low and must be held back. A blank subject is invalid.
    let args = WatchdogArgs {
        watchdog_id: "vault-rot".to_string(),
        signals: vec![
            signal(
                ProposalKind::VaultRotate,
                "decision:412",
                &[("decision:412", "aaa"), ("decision:412", "bbb")],
                100,
            ),
            signal(ProposalKind::GraphDrift, "n:9", &[("n:9", "ccc")], 100),
            signal(ProposalKind::ToolFailure, "", &[("tool:x", "ddd")], 100),
        ],
        ..WatchdogArgs::default()
    };

    let receipt = run(&args).expect("sweep returns a receipt");

    assert_eq!(receipt["schema"].as_str(), Some(RECEIPT_SCHEMA));
    assert_eq!(receipt["watchdog_id"].as_str(), Some("vault-rot"));
    assert_eq!(receipt["evaluated_at_ms"].as_u64(), Some(0));
    assert_eq!(
        receipt["precision_bar"]["confidence_floor"].as_str(),
        Some("medium")
    );

    // Exactly one proposal survived the bar, and it is a proposed packet with
    // full evidence — not an action.
    assert_eq!(receipt["proposed_count"].as_u64(), Some(1));
    let created = &receipt["proposals"][0];
    assert_eq!(created["kind"].as_str(), Some("vault.rotate"));
    assert_eq!(created["state"].as_str(), Some("proposed"));
    assert_eq!(created["confidence"].as_str(), Some("medium"));
    assert_eq!(created["subject_refs"][0].as_str(), Some("decision:412"));
    assert_eq!(created["evidence"].as_array().map(Vec::len), Some(2));
    assert!(created["suggested_action"].is_null());
    assert_eq!(created["sightings"].as_u64(), Some(1));

    // Held-back and dropped signals are counted, never silently swallowed.
    assert_eq!(receipt["counters"]["created"].as_u64(), Some(1));
    assert_eq!(
        receipt["counters"]["below_confidence_floor"].as_u64(),
        Some(1)
    );
    assert_eq!(receipt["counters"]["invalid_signals"].as_u64(), Some(1));
    assert!(receipt["suspended"].as_array().expect("array").is_empty());
}

#[test]
fn futility_suspends_a_kind_without_touching_a_proposal() {
    // Chronological decision history for cost.anomaly: an accept followed by
    // three dismissals gives a trailing streak of three — the default futility
    // threshold. graph.drift has no suggestion.
    let mut history = Vec::new();
    let mut accepted = proposal(
        "c-accept",
        ProposalKind::CostAnomaly,
        "acct:a",
        "h0",
        10,
        None,
    );
    assert!(accepted.accept());
    history.push(accepted);
    for i in 0..3 {
        let mut dismissed = proposal(
            &format!("c-dismiss-{i}"),
            ProposalKind::CostAnomaly,
            &format!("acct:{i}"),
            &format!("h{}", i + 1),
            20 + i,
            None,
        );
        assert!(dismissed.dismiss());
        history.push(dismissed);
    }

    let args = WatchdogArgs {
        watchdog_id: "vault-rot".to_string(),
        signals: vec![
            signal(
                ProposalKind::CostAnomaly,
                "acct:new",
                &[("acct:new", "aaa"), ("acct:new", "bbb")],
                100,
            ),
            signal(
                ProposalKind::GraphDrift,
                "n:1",
                &[("n:1", "ccc"), ("n:1", "ddd")],
                100,
            ),
        ],
        existing: history,
        ..WatchdogArgs::default()
    };

    let receipt = run(&args).expect("sweep returns a receipt");

    let suspended = receipt["suspended"].as_array().expect("suspended array");
    assert_eq!(suspended.len(), 1);
    assert_eq!(suspended[0]["kind"].as_str(), Some("cost.anomaly"));
    assert_eq!(
        suspended[0]["reason"].as_str(),
        Some("consecutive_dismissals")
    );
    assert_eq!(suspended[0]["detail"]["count"].as_u64(), Some(3));
    assert_eq!(suspended[0]["detail"]["threshold"].as_u64(), Some(3));
    assert_eq!(
        suspended[0]["reenable"].as_str(),
        Some("human contract edit required")
    );

    // The suspended kind emitted nothing; the healthy kind still did.
    assert_eq!(receipt["counters"]["suspended_dropped"].as_u64(), Some(1));
    assert_eq!(receipt["proposed_count"].as_u64(), Some(1));
    assert_eq!(
        receipt["proposals"][0]["kind"].as_str(),
        Some("graph.drift")
    );
    assert_eq!(receipt["auto_acted"].as_bool(), Some(false));
    assert!(receipt["executed"].as_array().expect("array").is_empty());

    // The precision leg suspends independently of a dismissal streak: ten
    // decisions at 20% acceptance, with the last two accepted so the streak is
    // zero.
    let mut precision_history: Vec<WatchProposal> = (0..8)
        .map(|i| {
            let mut packet = proposal(
                &format!("p-dismiss-{i}"),
                ProposalKind::ToolFailure,
                &format!("tool:{i}"),
                &format!("t{i}"),
                i,
                None,
            );
            assert!(packet.dismiss());
            packet
        })
        .collect();
    for i in 0..2 {
        let mut packet = proposal(
            &format!("p-accept-{i}"),
            ProposalKind::ToolFailure,
            &format!("tool:ok-{i}"),
            &format!("t-ok-{i}"),
            8 + i,
            None,
        );
        assert!(packet.accept());
        precision_history.push(packet);
    }
    let precision_args = WatchdogArgs {
        watchdog_id: "vault-rot".to_string(),
        signals: vec![signal(
            ProposalKind::ToolFailure,
            "tool:new",
            &[("tool:new", "aaa"), ("tool:new", "bbb")],
            100,
        )],
        existing: precision_history,
        ..WatchdogArgs::default()
    };
    let precision_receipt = run(&precision_args).expect("precision receipt");
    let precision_suspended = precision_receipt["suspended"]
        .as_array()
        .expect("suspended array");
    assert_eq!(precision_suspended.len(), 1);
    assert_eq!(
        precision_suspended[0]["reason"].as_str(),
        Some("precision_below_floor")
    );
    assert_eq!(
        precision_suspended[0]["detail"]["percent"].as_u64(),
        Some(20)
    );
    assert_eq!(
        precision_suspended[0]["detail"]["floor_percent"].as_u64(),
        Some(30)
    );
    assert_eq!(
        precision_suspended[0]["detail"]["decided"].as_u64(),
        Some(10)
    );
    assert_eq!(precision_receipt["proposed_count"].as_u64(), Some(0));
}

#[test]
fn no_auto_action_receipt_never_decides_or_executes() {
    // An open packet carrying a would-be action and a dismissed packet both
    // survive the sweep unchanged. `run` borrows its input and copies the pool,
    // so there is no path from a signal to an execution.
    let open = proposal(
        "p-open",
        ProposalKind::ToolFailure,
        "tool:x",
        "aaa",
        100,
        Some("shell:rotate-token".to_string()),
    );
    let mut decided = proposal(
        "p-decided",
        ProposalKind::VaultRotate,
        "decision:9",
        "ddd",
        50,
        None,
    );
    assert!(decided.dismiss());
    let existing = vec![open.clone(), decided.clone()];

    let args = WatchdogArgs {
        watchdog_id: "vault-rot".to_string(),
        signals: vec![
            signal(
                ProposalKind::ToolFailure,
                "tool:x",
                &[("tool:x", "aaa")],
                200,
            ),
            signal(
                ProposalKind::VaultRotate,
                "decision:10",
                &[("decision:10", "eee"), ("decision:10", "fff")],
                200,
            ),
        ],
        existing: existing.clone(),
        ..WatchdogArgs::default()
    };

    let receipt = run(&args).expect("sweep returns a receipt");

    // The propose-only contract is asserted by the receipt itself.
    assert_eq!(receipt["auto_acted"].as_bool(), Some(false));
    assert_eq!(receipt["accepted"].as_u64(), Some(0));
    assert_eq!(receipt["dismissed"].as_u64(), Some(0));
    assert!(receipt["executed"].as_array().expect("array").is_empty());
    assert_eq!(receipt["requires"].as_str(), Some("named human decision"));

    // A fresher sighting updates in place but stays proposed; no suggested
    // action is echoed into the receipt.
    let updated = receipt["updated_proposals"].as_array().expect("array");
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0]["id"].as_str(), Some("p-open"));
    assert_eq!(updated[0]["state"].as_str(), Some("proposed"));
    assert_eq!(updated[0]["sightings"].as_u64(), Some(2));
    assert_eq!(receipt["proposed_count"].as_u64(), Some(1));
    assert!(receipt["proposals"][0]["suggested_action"].is_null());
    assert!(receipt["suspended"].as_array().expect("array").is_empty());

    // The caller's pool is untouched, including the loaded suggested_action.
    assert_eq!(existing, vec![open, decided]);
}
