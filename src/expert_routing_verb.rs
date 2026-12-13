//! Consent-aware wiring for the expert-routing core.
//!
//! [`crate::expert_routing`] is a pure offer/outcome core: it knows offers,
//! blameless declines, open load and accumulated `(person, subject)` weights,
//! but it is not reachable from a command. This module is that real path. It
//! turns a question and a set of candidate experts into a route plus receipts:
//!
//! * a candidate is disclosed as a route target only when they consented;
//! * the consent decision is recorded as an accept or decline receipt;
//! * a decline is blameless (`NeedsContext`), so it moves no pair weight;
//! * no ranking is computed or emitted — a person-wide leaderboard is exactly
//!   what this surface refuses to produce.
//!
//! Pure and deterministic: no clock, no files, no network, no model. The only
//! state is the [`RoutingInbox`] built inside one [`run`] call.

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::expert_routing::{
    DeclineReason, RouteKind, RoutingInbox, RoutingResponse, render_open_offers_text,
    render_response_text,
};

/// Whether a candidate consented to being disclosed as a route target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// Disclose the candidate and leave their routing offer open.
    Accept,
    /// Refuse disclosure: the candidate is excluded and carries no weight.
    Decline,
}

/// One candidate expert supplied to a route, with their disclosure consent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpertCandidate {
    /// Stable person id.
    pub name: String,
    /// Opaque references to the evidence behind naming this person for the
    /// subject, carried so the candidate can inspect the basis before answering.
    pub evidence_refs: Vec<String>,
    /// Consent to being disclosed as a route target.
    pub consent: Consent,
}

/// Arguments to [`run`]: a question, its subject, and the candidate experts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpertRoutingArgs {
    /// The question being routed.
    pub question: String,
    /// The subject the question is about. Scopes every pair; it is never a
    /// person-wide score.
    pub subject: String,
    /// Candidate experts and their consent to disclosure.
    pub candidates: Vec<ExpertCandidate>,
}

/// Route `args.question` to the consented experts for `args.subject`.
///
/// For every named candidate the core opens a [`RouteKind::Question`] offer:
///
/// * consented candidates stay open and are returned as route candidates, with
///   an accept receipt (consent granted) and their evidence references;
/// * declined candidates are closed through the core with a blameless
///   [`DeclineReason::NeedsContext`] response — a decline receipt that says
///   nothing about their expertise, so [`crate::expert_routing::learn_outcome`]
///   moves no weight for them — and are excluded from the candidate list.
///
/// [`crate::expert_routing::rank_candidates`] is deliberately not called: it
/// would order people into a leaderboard, and this surface never emits one.
pub fn run(args: &ExpertRoutingArgs) -> Result<Value> {
    let subject = args.subject.trim();
    if subject.is_empty() {
        bail!("expert routing needs a non-empty subject");
    }
    if args.question.trim().is_empty() {
        bail!("expert routing needs a non-empty question");
    }

    let mut inbox = RoutingInbox::new();
    let mut candidates = Vec::new();
    let mut receipts = Vec::new();

    for expert in &args.candidates {
        let name = expert.name.trim();
        if name.is_empty() {
            // An unnamed row is not a candidate and earns no receipt.
            continue;
        }

        let offer = inbox.offer_with_kind(
            subject,
            name,
            expert.evidence_refs.clone(),
            RouteKind::Question,
        );
        let id = offer.id.clone();

        // The receipt records the consent decision, not a judgement of skill.
        let consent_response = match expert.consent {
            Consent::Accept => RoutingResponse::Accept,
            Consent::Decline => RoutingResponse::Decline {
                reason: DeclineReason::NeedsContext,
                note: None,
            },
        };
        let (decision, disclosed) = match expert.consent {
            Consent::Accept => ("accept", true),
            Consent::Decline => ("decline", false),
        };

        if expert.consent == Consent::Decline {
            // Closing a declined offer folds the blameless outcome (zero
            // weight) into the inbox snapshot. A consent refusal never
            // demotes a person or credits anybody else.
            inbox.respond(&id, consent_response.clone())?;
        }

        receipts.push(json!({
            "offer_id": id,
            "candidate": name,
            "decision": decision,
            "disclosed": disclosed,
            "text": render_response_text(&id, &consent_response),
        }));

        if disclosed {
            candidates.push(json!({
                "id": name,
                "offer_id": id,
                "subject": subject,
                "evidence_refs": expert.evidence_refs,
                "disclosure": "consented",
            }));
        }
    }

    Ok(json!({
        "command": "expert-routing",
        "question": args.question,
        "subject": subject,
        "disclosure": "consent-aware",
        "candidates": candidates,
        "receipts": receipts,
        // Only consented candidates remain open: consent-aware disclosure.
        "open_offers": render_open_offers_text(&inbox),
    }))
}
