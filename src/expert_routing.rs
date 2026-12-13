//! Expert routing, slice 1: the pure offer and outcome core.
//!
//! A route is an *offer*, not an assignment: one candidate person is offered
//! a question about a subject, with the evidence references behind the
//! choice attached, and that person answers by accepting, declining with a
//! reason, or redirecting to someone else. This module holds only that
//! shape plus the two deterministic computations built on it:
//!
//! * [`learn_outcome`] turns a decided offer into signed adjustments to the
//!   routing-weight inputs of the affected `(person, subject)` pairs.
//! * [`load_demotion`] shrinks a weight for new load-sensitive offers when
//!   the candidate already carries open accepted offers.
//!
//! Everything is pure and integer-based: no clocks, no files, no network,
//! no ranking of people. The weight constants below are the published
//! parameters of this slice; changing one changes outcomes, so a change is
//! a derivation change, never a silent re-tune. A decline demotes only the
//! `(candidate, subject)` pair it was answered on — never the person
//! globally — and no type here exports a ranked list of people or any
//! per-person productivity measure.

/// The temperaments an offer can take. One offer shape, four kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RouteKind {
    /// An async question. Load-sensitive.
    Question,
    /// A review request. Load demotion never applies: a review rides its
    /// own change, not the question queue.
    Review,
    /// An incident consult. Load demotion never applies: expertise is not
    /// throttled while an incident is open.
    Incident,
    /// A design proposal. Load-sensitive.
    Design,
}

impl RouteKind {
    /// Whether load demotion may shrink this kind. Only questions and
    /// design offers are throttled by the candidate's open load.
    pub const fn load_demotion_applies(self) -> bool {
        matches!(self, Self::Question | Self::Design)
    }
}

/// The closed, blameless reasons a candidate can decline or redirect with,
/// plus an optional free-text note carried on the offer state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeclineReason {
    /// The candidate no longer holds this subject; a redirect usually
    /// names who does now.
    NoLongerOwnsThis,
    /// The candidate never knew this subject: the evidence edge itself is
    /// wrong. The strongest pair demotion in this slice.
    NeverKnewThis,
    /// Right subject, wrong kind of ask. Says nothing about the
    /// `(person, subject)` evidence pair, so it carries no pair demotion.
    WrongKind,
    /// The candidate is at capacity. A transient load signal, handled by
    /// [`load_demotion`], not by pair weight.
    AtCapacity,
    /// The question is underspecified. A signal about the ask, not about
    /// the candidate's evidence, so it carries no pair demotion.
    NeedsContext,
}

impl DeclineReason {
    /// The signed adjustment this reason applies to the declining
    /// candidate's `(person, subject)` pair. Deterministic per reason;
    /// reasons that say nothing about the pair return zero.
    pub const fn pair_weight(self) -> i32 {
        match self {
            Self::NeverKnewThis => DECLINE_NEVER_KNEW_WEIGHT,
            Self::NoLongerOwnsThis => DECLINE_NO_LONGER_OWNS_WEIGHT,
            Self::WrongKind | Self::AtCapacity | Self::NeedsContext => 0,
        }
    }
}

/// Weight an acceptance adds to its `(person, subject)` pair.
pub const ACCEPTED_WEIGHT: i32 = 40;
/// Weight a redirected-to person gains for the subject they were named for.
pub const REDIRECT_CREDIT_WEIGHT: i32 = 30;
/// Pair demotion for a `never-knew-this` decline: the evidence was wrong.
pub const DECLINE_NEVER_KNEW_WEIGHT: i32 = -60;
/// Pair demotion for a `no-longer-owns-this` decline without the redirect
/// credit landing elsewhere.
pub const DECLINE_NO_LONGER_OWNS_WEIGHT: i32 = -40;
/// Load demotion charged per open accepted offer, load-sensitive kinds only.
pub const LOAD_DEMOTION_PER_OPEN_OFFER: i32 = 10;
/// Ceiling on the total load demotion, however many offers are open.
pub const LOAD_DEMOTION_CAP: i32 = 50;

/// Lifecycle state of a [`RouteOffer`]. `Offered` is the only state a
/// decision can be recorded from; the other three are terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfferState {
    /// Sent to the candidate, awaiting their answer.
    Offered,
    /// The candidate accepted.
    Accepted,
    /// The candidate declined, with a closed reason and optional note.
    Declined {
        reason: DeclineReason,
        note: Option<String>,
    },
    /// The candidate redirected the offer to `to`, with the reason.
    Redirected {
        to: String,
        reason: DeclineReason,
        note: Option<String>,
    },
}

/// One offer of a subject to one candidate person, with the evidence
/// references the routing decision was based on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteOffer {
    /// Stable identifier of this offer.
    pub id: String,
    /// The subject the question is about (a topic, path or symbol name).
    pub subject: String,
    /// The candidate person the offer was made to.
    pub candidate: String,
    /// Opaque references to the evidence behind the choice, carried so
    /// the candidate can inspect the basis before answering.
    pub evidence_refs: Vec<String>,
    /// Which kind of ask this is.
    pub kind: RouteKind,
    /// Where the offer stands.
    pub state: OfferState,
}

impl RouteOffer {
    /// A fresh offer in the [`OfferState::Offered`] state.
    pub fn new(
        id: impl Into<String>,
        subject: impl Into<String>,
        candidate: impl Into<String>,
        evidence_refs: Vec<String>,
        kind: RouteKind,
    ) -> Self {
        Self {
            id: id.into(),
            subject: subject.into(),
            candidate: candidate.into(),
            evidence_refs,
            kind,
            state: OfferState::Offered,
        }
    }

    /// Whether the offer still awaits the candidate's answer.
    pub fn is_open(&self) -> bool {
        matches!(self.state, OfferState::Offered)
    }

    fn require_open(&self) -> Result<(), RoutingError> {
        if self.is_open() {
            Ok(())
        } else {
            Err(RoutingError::NotOffered)
        }
    }

    /// Record the candidate's acceptance. Only an open offer can be
    /// accepted; a decided offer keeps its first answer.
    pub fn accept(&mut self) -> Result<(), RoutingError> {
        self.require_open()?;
        self.state = OfferState::Accepted;
        Ok(())
    }

    /// Record a decline with its closed reason and optional note.
    pub fn decline(
        &mut self,
        reason: DeclineReason,
        note: Option<String>,
    ) -> Result<(), RoutingError> {
        self.require_open()?;
        self.state = OfferState::Declined { reason, note };
        Ok(())
    }

    /// Record a redirect to another person. The target must be a
    /// non-empty name other than the candidate.
    pub fn redirect(
        &mut self,
        to: impl AsRef<str>,
        reason: DeclineReason,
        note: Option<String>,
    ) -> Result<(), RoutingError> {
        self.require_open()?;
        let to = to.as_ref().trim();
        if to.is_empty() {
            return Err(RoutingError::EmptyRedirectTarget);
        }
        if to == self.candidate {
            return Err(RoutingError::RedirectToCandidate);
        }
        self.state = OfferState::Redirected {
            to: to.to_string(),
            reason,
            note,
        };
        Ok(())
    }
}

/// Why a routing transition or outcome computation was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutingError {
    /// The offer was already decided; only an open offer takes a decision.
    NotOffered,
    /// A redirect named nobody.
    EmptyRedirectTarget,
    /// A redirect named the candidate themselves.
    RedirectToCandidate,
}

impl std::fmt::Display for RoutingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotOffered => write!(f, "offer is no longer open"),
            Self::EmptyRedirectTarget => write!(f, "redirect target must not be empty"),
            Self::RedirectToCandidate => write!(f, "an offer cannot redirect to its candidate"),
        }
    }
}

impl std::error::Error for RoutingError {}

/// Which bucket of [`RoutingWeightInputs`] an adjustment lands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WeightKind {
    /// From an accepted offer.
    Accepted,
    /// Credit landing on the person a candidate redirected to.
    RedirectCredit,
    /// Demotion on the declining candidate's own pair.
    DeclineDemotion,
}

/// One signed adjustment to one `(person, subject)` pair's weight inputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightAdjustment {
    /// The person whose pair this adjusts.
    pub candidate: String,
    /// The subject the adjustment is scoped to.
    pub subject: String,
    /// Which input bucket the delta belongs to.
    pub kind: WeightKind,
    /// Signed weight delta in this slice's integer units.
    pub delta: i32,
}

/// The routing-weight inputs accumulated for one `(person, subject)` pair.
/// Buckets are kept separate so a caller can see *why* a pair's weight
/// moved: acceptances earned, redirects credited, declines demoted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingWeightInputs {
    /// The person this pair belongs to.
    pub candidate: String,
    /// The subject this pair is scoped to.
    pub subject: String,
    /// Accumulated weight from accepted offers.
    pub accepted_weight: i32,
    /// Accumulated weight from being the target of redirects.
    pub redirect_weight: i32,
    /// Accumulated weight from the person's own declines (zero or negative).
    pub decline_weight: i32,
}

impl RoutingWeightInputs {
    /// Zeroed inputs for one pair.
    pub fn new(candidate: impl Into<String>, subject: impl Into<String>) -> Self {
        Self {
            candidate: candidate.into(),
            subject: subject.into(),
            accepted_weight: 0,
            redirect_weight: 0,
            decline_weight: 0,
        }
    }

    /// The pair's current effective weight: the saturated sum of buckets.
    pub fn effective_weight(&self) -> i32 {
        self.accepted_weight
            .saturating_add(self.redirect_weight)
            .saturating_add(self.decline_weight)
    }

    /// A copy of these inputs with one adjustment folded into its bucket.
    /// Returns `None` when the adjustment names a different pair; an
    /// adjustment never moves weight across pairs or subjects.
    pub fn with_adjustment(&self, adjustment: &WeightAdjustment) -> Option<Self> {
        if adjustment.candidate != self.candidate || adjustment.subject != self.subject {
            return None;
        }
        let mut next = self.clone();
        match adjustment.kind {
            WeightKind::Accepted => {
                next.accepted_weight = next.accepted_weight.saturating_add(adjustment.delta);
            }
            WeightKind::RedirectCredit => {
                next.redirect_weight = next.redirect_weight.saturating_add(adjustment.delta);
            }
            WeightKind::DeclineDemotion => {
                next.decline_weight = next.decline_weight.saturating_add(adjustment.delta);
            }
        }
        Some(next)
    }
}

/// Turn a decided offer into the pair adjustments its outcome earns.
///
/// Deterministic: the same offer state always yields the same adjustments,
/// candidate adjustment first, redirect credit second. An open offer earns
/// nothing yet. An acceptance credits the candidate's pair; a decline
/// demotes only the candidate's own pair, by an amount fixed per
/// [`DeclineReason`]; a redirect additionally credits the named person's
/// pair for the same subject. Reasons that say nothing about the pair
/// (wrong kind, at capacity, needs context) yield no demotion, though a
/// redirect under such a reason still credits its target.
pub fn learn_outcome(offer: &RouteOffer) -> Result<Vec<WeightAdjustment>, RoutingError> {
    let pair = |candidate: &str, kind: WeightKind, delta: i32| WeightAdjustment {
        candidate: candidate.to_string(),
        subject: offer.subject.clone(),
        kind,
        delta,
    };
    match &offer.state {
        OfferState::Offered => Ok(Vec::new()),
        OfferState::Accepted => Ok(vec![pair(
            &offer.candidate,
            WeightKind::Accepted,
            ACCEPTED_WEIGHT,
        )]),
        OfferState::Declined { reason, .. } => Ok(decline_adjustments(
            &offer.candidate,
            *reason,
            &mut |candidate, delta| pair(candidate, WeightKind::DeclineDemotion, delta),
        )),
        OfferState::Redirected { to, reason, .. } => {
            let to = to.trim();
            if to.is_empty() {
                return Err(RoutingError::EmptyRedirectTarget);
            }
            if to == offer.candidate {
                return Err(RoutingError::RedirectToCandidate);
            }
            let mut adjustments =
                decline_adjustments(&offer.candidate, *reason, &mut |candidate, delta| {
                    pair(candidate, WeightKind::DeclineDemotion, delta)
                });
            adjustments.push(pair(to, WeightKind::RedirectCredit, REDIRECT_CREDIT_WEIGHT));
            Ok(adjustments)
        }
    }
}

/// The candidate-side demotion for a decline-like outcome, if the reason
/// carries one.
fn decline_adjustments(
    candidate: &str,
    reason: DeclineReason,
    make: &mut dyn FnMut(&str, i32) -> WeightAdjustment,
) -> Vec<WeightAdjustment> {
    let delta = reason.pair_weight();
    if delta == 0 {
        Vec::new()
    } else {
        vec![make(candidate, delta)]
    }
}

/// The load demotion for a new offer of `kind` to a candidate who already
/// carries `open_accepted_offers` accepted offers not yet discharged.
///
/// Returns a non-negative magnitude to subtract from the candidate's pair
/// weight *within its evidence band* — it never moves a candidate across
/// bands. Questions and design offers are demoted; reviews and incident
/// consults never are, however large the load.
pub fn load_demotion(kind: RouteKind, open_accepted_offers: u32) -> i32 {
    if !kind.load_demotion_applies() {
        return 0;
    }
    let steps_cap = (LOAD_DEMOTION_CAP / LOAD_DEMOTION_PER_OPEN_OFFER) as u32;
    open_accepted_offers.min(steps_cap) as i32 * LOAD_DEMOTION_PER_OPEN_OFFER
}

/// A pair weight with the load demotion for `kind` subtracted. Saturates
/// instead of overflowing; the result is an ordering input within a band.
pub fn load_adjusted_weight(kind: RouteKind, weight: i32, open_accepted_offers: u32) -> i32 {
    weight.saturating_sub(load_demotion(kind, open_accepted_offers))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered() -> RouteOffer {
        RouteOffer::new(
            "offer-1",
            "retry-backoff",
            "a.okafor",
            vec!["commit:abc".to_string(), "decision:141".to_string()],
            RouteKind::Question,
        )
    }

    #[test]
    fn new_offer_is_open_with_basis_and_kind() {
        let offer = offered();
        assert!(offer.is_open());
        assert_eq!(offer.state, OfferState::Offered);
        assert_eq!(offer.evidence_refs.len(), 2);
        assert_eq!(offer.kind, RouteKind::Question);
    }

    #[test]
    fn only_an_open_offer_takes_a_decision_and_keeps_it() {
        let mut offer = offered();
        offer.accept().expect("first decision lands");
        assert_eq!(offer.state, OfferState::Accepted);
        assert_eq!(
            offer.decline(DeclineReason::AtCapacity, None),
            Err(RoutingError::NotOffered)
        );
        assert_eq!(offer.state, OfferState::Accepted);
    }

    #[test]
    fn redirect_validates_its_target() {
        let mut offer = offered();
        assert_eq!(
            offer.redirect("  ", DeclineReason::NoLongerOwnsThis, None),
            Err(RoutingError::EmptyRedirectTarget)
        );
        assert_eq!(
            offer.redirect("a.okafor", DeclineReason::NoLongerOwnsThis, None),
            Err(RoutingError::RedirectToCandidate)
        );
        assert!(offer.is_open());
        offer
            .redirect("m.rivera", DeclineReason::NoLongerOwnsThis, None)
            .expect("a named colleague is a valid target");
        assert!(matches!(offer.state, OfferState::Redirected { .. }));
    }

    #[test]
    fn open_offer_learns_nothing() {
        assert_eq!(learn_outcome(&offered()), Ok(Vec::new()));
    }

    #[test]
    fn acceptance_credits_only_the_candidate_pair() {
        let mut offer = offered();
        offer.accept().expect("accept lands");
        let adjustments = learn_outcome(&offer).expect("acceptance learns");
        assert_eq!(adjustments.len(), 1);
        let mut inputs = RoutingWeightInputs::new("a.okafor", "retry-backoff");
        inputs = inputs
            .with_adjustment(&adjustments[0])
            .expect("adjustment names this pair");
        assert_eq!(inputs.accepted_weight, ACCEPTED_WEIGHT);
        assert_eq!(inputs.effective_weight(), ACCEPTED_WEIGHT);
        // The same adjustment touching any other pair is refused.
        let other_subject = RoutingWeightInputs::new("a.okafor", "webhooks");
        assert_eq!(other_subject.with_adjustment(&adjustments[0]), None);
        let other_person = RoutingWeightInputs::new("m.rivera", "retry-backoff");
        assert_eq!(other_person.with_adjustment(&adjustments[0]), None);
    }

    #[test]
    fn never_knew_this_demotes_the_pair_strongest() {
        let mut offer = offered();
        offer
            .decline(
                DeclineReason::NeverKnewThis,
                Some("not my area".to_string()),
            )
            .expect("decline lands");
        let adjustments = learn_outcome(&offer).expect("decline learns");
        assert_eq!(
            adjustments,
            vec![WeightAdjustment {
                candidate: "a.okafor".to_string(),
                subject: "retry-backoff".to_string(),
                kind: WeightKind::DeclineDemotion,
                delta: DECLINE_NEVER_KNEW_WEIGHT,
            }]
        );
    }

    #[test]
    fn blameless_reasons_carry_no_pair_demotion() {
        for reason in [
            DeclineReason::WrongKind,
            DeclineReason::AtCapacity,
            DeclineReason::NeedsContext,
        ] {
            let mut offer = offered();
            offer.decline(reason, None).expect("decline lands");
            assert_eq!(
                learn_outcome(&offer),
                Ok(Vec::new()),
                "{reason:?} demotes nothing"
            );
        }
    }

    #[test]
    fn redirect_demotes_candidate_and_credits_the_named_person() {
        let mut offer = offered();
        offer
            .redirect("m.rivera", DeclineReason::NoLongerOwnsThis, None)
            .expect("redirect lands");
        let adjustments = learn_outcome(&offer).expect("redirect learns");
        assert_eq!(adjustments.len(), 2);
        assert_eq!(adjustments[0].candidate, "a.okafor");
        assert_eq!(adjustments[0].kind, WeightKind::DeclineDemotion);
        assert_eq!(adjustments[0].delta, DECLINE_NO_LONGER_OWNS_WEIGHT);
        assert_eq!(adjustments[1].candidate, "m.rivera");
        assert_eq!(adjustments[1].subject, "retry-backoff");
        assert_eq!(adjustments[1].kind, WeightKind::RedirectCredit);
        assert_eq!(adjustments[1].delta, REDIRECT_CREDIT_WEIGHT);
        // Learning is deterministic: the same offer learns the same twice.
        assert_eq!(learn_outcome(&offer), Ok(adjustments.clone()));
        // The credit lands on the target's pair for the same subject.
        let target = RoutingWeightInputs::new("m.rivera", "retry-backoff")
            .with_adjustment(&adjustments[1])
            .expect("credit names this pair");
        assert_eq!(target.effective_weight(), REDIRECT_CREDIT_WEIGHT);
    }

    #[test]
    fn a_literal_self_redirect_refuses_to_learn() {
        let mut offer = offered();
        offer.state = OfferState::Redirected {
            to: "a.okafor".to_string(),
            reason: DeclineReason::NoLongerOwnsThis,
            note: None,
        };
        assert_eq!(
            learn_outcome(&offer),
            Err(RoutingError::RedirectToCandidate)
        );
    }

    #[test]
    fn load_demotion_applies_to_questions_and_design_only() {
        assert_eq!(load_demotion(RouteKind::Question, 3), 30);
        assert_eq!(load_demotion(RouteKind::Design, 3), 30);
        assert_eq!(load_demotion(RouteKind::Review, 99), 0);
        assert_eq!(load_demotion(RouteKind::Incident, 99), 0);
        assert_eq!(load_demotion(RouteKind::Question, 0), 0);
    }

    #[test]
    fn load_demotion_is_capped_and_adjusted_weight_saturates() {
        assert_eq!(load_demotion(RouteKind::Question, 99), LOAD_DEMOTION_CAP);
        assert_eq!(load_adjusted_weight(RouteKind::Question, 100, 3), 70);
        assert_eq!(load_adjusted_weight(RouteKind::Incident, 100, 99), 100);
        assert_eq!(
            load_adjusted_weight(RouteKind::Question, i32::MIN, 99),
            i32::MIN
        );
    }
}
