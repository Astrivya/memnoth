//! Wave-6 F66 consent receipts: who consented to a retrieval, and the rule that a
//! revocation can never be undone by time.
//!
//! A retrieval needs a positive answer from a receipt it can name. An absent
//! receipt, an empty subject and a revoked receipt all answer "no" — the same
//! answer, because a caller must not be able to tell "never granted" from
//! "granted then withdrawn" and try again.
//!
//! # The no-resurrection rule
//!
//! [`may_retrieve`] is fail-closed and monotone in revocation. A receipt with
//! `revoked_at_ms: Some(_)` is dead *at any timestamp*, including one in the
//! future: no later clock reading re-enables it. One revoked receipt for a
//! subject vetoes every other receipt for that subject, including a grant
//! minted after the revocation — the "re-consent after withdraw" path is
//! exactly the resurrection this module refuses. [`revoke`] marks every receipt
//! for the subject and keeps the first revocation timestamp, so a repeated
//! revoke cannot move the veto forward either.
//!
//! `now_ms` is carried in both functions because the callers that use consent
//! windows supply a clock, but it is never consulted for liveness: revocation
//! has no expiry. In [`may_retrieve`] it is deliberately unused.
//!
//! # Pure core
//!
//! This module reads no files, touches no network and holds no state. Every
//! receipt and every timestamp arrives as a value. [`run`] produces a JSON
//! receipt with `serde_json` only; a revoke there is applied to a copy, so the
//! caller's `consents` are never mutated by a receipt call. Persistence,
//! command wiring and real clocks belong to the caller.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-consent-receipt/1";

/// One consent receipt: a scope a subject granted, and its revocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consent {
    /// The person or agent the consent belongs to. An empty subject never
    /// matches and is never stored as a meaningful grant.
    pub subject: String,
    /// What the consent covers. Kept verbatim and reported in receipts;
    /// retrieval matching is by subject only, so a wider scope cannot ride
    /// in on another scope's name.
    pub scope: String,
    /// When the consent was revoked, in milliseconds since the Unix epoch.
    /// `Some(_)` — at any timestamp — means revoked, permanently.
    pub revoked_at_ms: Option<u64>,
}

impl Consent {
    /// A freshly granted, unrevoked consent.
    pub fn granted(subject: impl Into<String>, scope: impl Into<String>) -> Self {
        Self {
            subject: subject.into(),
            scope: scope.into(),
            revoked_at_ms: None,
        }
    }

    /// Whether this receipt has been revoked. Any recorded revocation counts,
    /// even one timestamped in the future: fail-closed beats clock trust, and
    /// no later timestamp un-revokes it.
    pub const fn is_revoked(&self) -> bool {
        self.revoked_at_ms.is_some()
    }
}

/// Whether a retrieval for `subject` may proceed at `now_ms`.
///
/// Pure and fail-closed. `true` only when `subject` is non-blank, at least one
/// receipt names it, and *no* receipt for it is revoked. A revoked receipt for
/// the subject is a permanent veto, so a new grant added after a revoke cannot
/// bring retrieval back. `now_ms` is accepted for callers with clock-driven
/// consent windows and is deliberately ignored here: revocation has no expiry.
pub fn may_retrieve(consents: &[Consent], subject: &str, now_ms: u64) -> bool {
    if subject.trim().is_empty() {
        return false;
    }
    let mut granted = false;
    for consent in consents {
        if consent.subject != subject {
            continue;
        }
        if consent.is_revoked() {
            return false;
        }
        granted = true;
    }
    // Carried for the caller's clock, never used to undo a revocation.
    let _ = now_ms;
    granted
}

/// Revoke every consent for `subject` at `now_ms`; idempotent.
///
/// A blank subject matches nothing. Unrevoked receipts for the subject get
/// `revoked_at_ms = Some(now_ms)`; receipts already revoked keep their first
/// timestamp. Unknown subjects are a no-op. The receipts stay in the vector —
/// a revoked receipt is the evidence that a subject must not be resurrected —
/// so nothing is removed here.
pub fn revoke(consents: &mut [Consent], subject: &str, now_ms: u64) {
    let _ = revoke_counted(consents, subject, now_ms);
}

/// [`revoke`] with the count of receipts newly revoked by this call.
fn revoke_counted(consents: &mut [Consent], subject: &str, now_ms: u64) -> usize {
    if subject.trim().is_empty() {
        return 0;
    }
    let mut newly_revoked = 0;
    for consent in consents.iter_mut() {
        if consent.subject != subject || consent.is_revoked() {
            continue;
        }
        consent.revoked_at_ms = Some(now_ms);
        newly_revoked += 1;
    }
    newly_revoked
}

/// What one consent-receipt call asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentAction {
    /// Decide whether a retrieval for `subject` may proceed.
    Check,
    /// Revoke every consent for `subject` at `now_ms`.
    Revoke,
    /// Render every stored receipt without changing any.
    List,
}

impl ConsentAction {
    /// Every action, in wire order.
    pub const ALL: [ConsentAction; 3] = [
        ConsentAction::Check,
        ConsentAction::Revoke,
        ConsentAction::List,
    ];

    /// The stable wire label used in receipts.
    pub const fn as_str(self) -> &'static str {
        match self {
            ConsentAction::Check => "check",
            ConsentAction::Revoke => "revoke",
            ConsentAction::List => "list",
        }
    }

    /// Parse a wire label. An unknown label is not guessed at.
    pub fn parse(label: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|action| action.as_str() == label)
    }
}

/// Arguments to [`run`]. Pure: every time is supplied by the caller.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsentArgs {
    /// The receipts in scope for this call.
    pub consents: Vec<Consent>,
    /// What to do with them.
    pub action: ConsentAction,
    /// The retrieval subject; required by `Check` and `Revoke`.
    pub subject: String,
    /// Unix time in ms used to stamp a revoke and reported in the receipt.
    pub now_ms: u64,
}

impl Default for ConsentArgs {
    fn default() -> Self {
        Self {
            consents: Vec::new(),
            action: ConsentAction::Check,
            subject: String::new(),
            now_ms: 0,
        }
    }
}

/// Build the JSON receipt for `args`.
///
/// A revoke is applied to a clone, so the caller's receipts are unchanged; the
/// returned document says what would be true after the revoke. `Check` and
/// `Revoke` refuse a blank subject rather than answering "no" for an empty
/// name, because an empty name is a caller error, not a denied retrieval.
/// `List` changes nothing and reports every receipt's derived revocation.
pub fn run(args: &ConsentArgs) -> Result<Value> {
    match args.action {
        ConsentAction::Check => {
            if args.subject.trim().is_empty() {
                bail!("a consent check needs a subject");
            }
            let allowed = may_retrieve(&args.consents, &args.subject, args.now_ms);
            Ok(json!({
                "schema": SCHEMA,
                "action": ConsentAction::Check.as_str(),
                "subject": args.subject,
                "now_ms": args.now_ms,
                "allowed": allowed,
                "reason": if allowed { "consented" } else { "no_live_consent" },
            }))
        }
        ConsentAction::Revoke => {
            if args.subject.trim().is_empty() {
                bail!("a consent revoke needs a subject");
            }
            let mut consents = args.consents.clone();
            revoke(&mut consents, &args.subject, args.now_ms);
            let allowed_after = may_retrieve(&consents, &args.subject, args.now_ms);
            Ok(json!({
                "schema": SCHEMA,
                "action": ConsentAction::Revoke.as_str(),
                "subject": args.subject,
                "now_ms": args.now_ms,
                "allowed_after": allowed_after,
                "receipts": render_consents(&consents),
            }))
        }
        ConsentAction::List => Ok(json!({
            "schema": SCHEMA,
            "action": ConsentAction::List.as_str(),
            "now_ms": args.now_ms,
            "receipts": render_consents(&args.consents),
        })),
    }
}

/// Every receipt as JSON, in order, with revocation derived from the timestamp.
fn render_consents(consents: &[Consent]) -> Vec<Value> {
    consents
        .iter()
        .map(|consent| {
            json!({
                "subject": consent.subject,
                "scope": consent.scope,
                "revoked": consent.is_revoked(),
                "revoked_at_ms": consent.revoked_at_ms,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revoked_receipt_never_comes_back_at_a_later_clock() {
        let mut consents = vec![Consent::granted("asha", "kg:read")];
        assert!(may_retrieve(&consents, "asha", 1_000));
        revoke(&mut consents, "asha", 2_000);
        for now in [0, 1_000, 2_000, 2_001, u64::MAX] {
            assert!(!may_retrieve(&consents, "asha", now));
        }
    }

    #[test]
    fn a_new_grant_after_revoke_cannot_resurrect_the_subject() {
        let mut consents = vec![Consent::granted("asha", "kg:read")];
        revoke(&mut consents, "asha", 2_000);
        consents.push(Consent::granted("asha", "kg:write"));
        assert!(!may_retrieve(&consents, "asha", 3_000));

        revoke(&mut consents, "asha", 9_000);
        assert_eq!(
            consents[0].revoked_at_ms,
            Some(2_000),
            "the first revocation timestamp is kept"
        );
    }

    #[test]
    fn action_labels_are_stable() {
        assert_eq!(
            ConsentAction::ALL.map(|action| action.as_str()),
            ["check", "revoke", "list"]
        );
        assert_eq!(ConsentAction::parse("revoke"), Some(ConsentAction::Revoke));
        assert_eq!(ConsentAction::parse("REVOKE"), None);
    }
}
