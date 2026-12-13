//! Expert routing: the pure offer, outcome, inbox, and ranking core.
//!
//! A route is an *offer*, not an assignment: one candidate person is offered
//! a question about a subject, with the evidence references behind the
//! choice attached, and that person answers by accepting, declining with a
//! reason, or redirecting to someone else. This module holds only that
//! shape plus the deterministic computations built on it:
//!
//! * [`learn_outcome`] turns a decided offer into signed adjustments to the
//!   routing-weight inputs of the affected `(person, subject)` pairs.
//! * [`load_demotion`] shrinks a weight for new load-sensitive offers when
//!   the candidate already carries open accepted offers.
//! * [`RoutingInbox`] (slice 2) holds the offers, dedupes an open
//!   `(subject, candidate)` pair, applies a response through
//!   [`learn_outcome`], and snapshots the accumulated pair weights.
//! * [`rank_candidates`] and [`choose_candidate`] (slice 3) order the known
//!   candidates for one subject by effective weight and pick the top one
//!   only when its weight is positive.
//! * [`merge_snapshots`] (slice 4) combines two snapshots pair by pair,
//!   adding the weight buckets of any pair present in both.
//! * [`render_snapshot_text`] (slice 5) renders the snapshot's pairs as
//!   text lines, in stored order.
//! * [`render_open_offers_text`] (slice 6) renders every open offer,
//!   grouped by candidate.
//! * [`render_response_text`] (slice 7) renders a candidate's response as
//!   one text line, appending a note only when one is present and non-empty.
//!
//! Everything is pure and integer-based: no clocks, no files, no network.
//! The weight constants below are the published parameters of this slice;
//! changing one changes outcomes, so a change is a derivation change, never
//! a silent re-tune. A decline demotes only the `(candidate, subject)` pair
//! it was answered on — never the person globally — and ranking is scoped
//! to a single subject: it never aggregates a person's pairs across
//! subjects into a person-wide score or productivity measure.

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
    /// No offer in the inbox carries the given id.
    OfferNotFound,
}

impl std::fmt::Display for RoutingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotOffered => write!(f, "offer is no longer open"),
            Self::EmptyRedirectTarget => write!(f, "redirect target must not be empty"),
            Self::RedirectToCandidate => write!(f, "an offer cannot redirect to its candidate"),
            Self::OfferNotFound => write!(f, "unknown offer id"),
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

use std::collections::{BTreeMap, btree_map::Entry};

/// The candidate's answer to an offer in a [`RoutingInbox`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutingResponse {
    /// Accept the offer.
    Accept,
    /// Decline it, with a closed reason and an optional note.
    Decline {
        reason: DeclineReason,
        note: Option<String>,
    },
    /// Redirect it to `to`, with the closed reason and an optional note.
    Redirect {
        to: String,
        reason: DeclineReason,
        note: Option<String>,
    },
}

impl RoutingResponse {
    /// A decline with no note.
    pub fn decline(reason: DeclineReason) -> Self {
        Self::Decline { reason, note: None }
    }

    /// A redirect with no note.
    pub fn redirect(to: impl Into<String>, reason: DeclineReason) -> Self {
        Self::Redirect {
            to: to.into(),
            reason,
            note: None,
        }
    }
}

/// A point-in-time copy of every `(person, subject)` pair's accumulated
/// [`RoutingWeightInputs`], ordered by candidate then subject.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoutingWeightsSnapshot {
    pairs: Vec<RoutingWeightInputs>,
}

impl RoutingWeightsSnapshot {
    /// Every known pair's inputs, in snapshot order.
    pub fn pairs(&self) -> &[RoutingWeightInputs] {
        &self.pairs
    }

    /// The inputs for one pair, or `None` when no outcome has touched it.
    pub fn inputs_for(&self, candidate: &str, subject: &str) -> Option<&RoutingWeightInputs> {
        self.pairs
            .iter()
            .find(|pair| pair.candidate == candidate && pair.subject == subject)
    }

    /// The pair's effective weight, or zero when no outcome has touched it.
    pub fn effective_weight(&self, candidate: &str, subject: &str) -> i32 {
        self.inputs_for(candidate, subject)
            .map_or(0, RoutingWeightInputs::effective_weight)
    }
}

/// Combine two snapshots into one, pair by pair.
///
/// A pair present in only one snapshot carries over unchanged. A pair
/// present in both is summed bucket by bucket — accepted, redirect, and
/// decline weights each add separately (saturating, as elsewhere in this
/// module) — so the merged pair records *why* its weight moved, not just
/// the total. The result carries one input per pair, ordered by candidate
/// then subject, whatever order the inputs stored their pairs in, and
/// merging is commutative: swapping the arguments yields the same
/// snapshot. Merging with an empty snapshot is the identity on a snapshot
/// that already satisfies the ordering invariant.
pub fn merge_snapshots(
    a: &RoutingWeightsSnapshot,
    b: &RoutingWeightsSnapshot,
) -> RoutingWeightsSnapshot {
    let mut merged: BTreeMap<(String, String), RoutingWeightInputs> = BTreeMap::new();
    for pair in a.pairs.iter().chain(b.pairs.iter()) {
        match merged.entry((pair.candidate.clone(), pair.subject.clone())) {
            Entry::Vacant(slot) => {
                slot.insert(pair.clone());
            }
            Entry::Occupied(mut slot) => {
                let existing = slot.get_mut();
                existing.accepted_weight = existing
                    .accepted_weight
                    .saturating_add(pair.accepted_weight);
                existing.redirect_weight = existing
                    .redirect_weight
                    .saturating_add(pair.redirect_weight);
                existing.decline_weight =
                    existing.decline_weight.saturating_add(pair.decline_weight);
            }
        }
    }
    RoutingWeightsSnapshot {
        pairs: merged.into_values().collect(),
    }
}

/// The inbox slice 2 adds over the pure offer core: it owns the offers and
/// the accumulated pair weights, dedupes open offers, and turns a
/// candidate's response into weight movement via [`learn_outcome`].
///
/// Pure and deterministic: ids are sequential (`offer-1`, `offer-2`, …),
/// there is no clock and no randomness, and the same sequence of calls
/// always yields the same offers and snapshots. Offers carry no expiry
/// field in this slice, so "open" means exactly [`OfferState::Offered`]:
/// decided offers are excluded from [`RoutingInbox::open_for`] and no
/// longer block a fresh offer for the same pair.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoutingInbox {
    offers: Vec<RouteOffer>,
    weights: BTreeMap<(String, String), RoutingWeightInputs>,
    next_id: u64,
}

impl RoutingInbox {
    /// An empty inbox: no offers, no weights.
    pub fn new() -> Self {
        Self::default()
    }

    /// Offer `subject` to `candidate`, deduped against open offers.
    ///
    /// If an open ([`OfferState::Offered`]) offer for the same
    /// `(subject, candidate)` pair already exists, that existing offer is
    /// returned unchanged — its kind and evidence win, and no new id is
    /// spent. A decided offer does not block a fresh one. The kind of a
    /// newly created offer is [`RouteKind::Question`]; use
    /// [`RoutingInbox::offer_with_kind`] for other kinds.
    pub fn offer(
        &mut self,
        subject: impl Into<String>,
        candidate: impl Into<String>,
        evidence_refs: Vec<String>,
    ) -> &RouteOffer {
        self.offer_with_kind(subject, candidate, evidence_refs, RouteKind::Question)
    }

    /// [`RoutingInbox::offer`] with an explicit [`RouteKind`] for a newly
    /// created offer. Dedupe still keys on `(subject, candidate)` alone:
    /// an open offer for the pair is returned as-is whatever kind the
    /// repeat call asked for.
    pub fn offer_with_kind(
        &mut self,
        subject: impl Into<String>,
        candidate: impl Into<String>,
        evidence_refs: Vec<String>,
        kind: RouteKind,
    ) -> &RouteOffer {
        let subject = subject.into();
        let candidate = candidate.into();
        if let Some(index) = self.offers.iter().position(|existing| {
            existing.subject == subject && existing.candidate == candidate && existing.is_open()
        }) {
            return &self.offers[index];
        }
        self.next_id = self.next_id.saturating_add(1);
        let offer = RouteOffer::new(
            format!("offer-{}", self.next_id),
            subject,
            candidate,
            evidence_refs,
            kind,
        );
        self.offers.push(offer);
        self.offers.last().expect("just pushed")
    }

    /// Every offer the inbox holds, in creation order.
    pub fn offers(&self) -> &[RouteOffer] {
        &self.offers
    }

    /// The offer with this id, whether open or decided.
    pub fn get(&self, offer_id: &str) -> Option<&RouteOffer> {
        self.offers.iter().find(|offer| offer.id == offer_id)
    }

    /// The candidate's open offers, in creation order. Decided offers
    /// are excluded; there is no expiry field to exclude by.
    pub fn open_for(&self, person: &str) -> Vec<&RouteOffer> {
        self.offers
            .iter()
            .filter(|offer| offer.candidate == person && offer.is_open())
            .collect()
    }

    /// A snapshot of every pair's accumulated weights so far, ordered by
    /// candidate then subject.
    pub fn snapshot(&self) -> RoutingWeightsSnapshot {
        RoutingWeightsSnapshot {
            pairs: self.weights.values().cloned().collect(),
        }
    }

    /// Another name for [`RoutingInbox::snapshot`]: the accumulated pair
    /// weights so far.
    pub fn weights_snapshot(&self) -> RoutingWeightsSnapshot {
        self.snapshot()
    }

    /// Record the candidate's response to an open offer, fold its
    /// [`learn_outcome`] adjustments into the accumulated weights, and
    /// return the updated weights snapshot.
    ///
    /// Only an [`OfferState::Offered`] offer takes a response: responding
    /// to a decided offer fails with [`RoutingError::NotOffered`], an
    /// unknown id with [`RoutingError::OfferNotFound`], and a refused
    /// response changes neither the offer nor the weights. A response
    /// whose reason carries no pair demotion still closes the offer; it
    /// just leaves the snapshot's weights where they were.
    pub fn respond(
        &mut self,
        offer_id: &str,
        response: RoutingResponse,
    ) -> Result<RoutingWeightsSnapshot, RoutingError> {
        let offer = self
            .offers
            .iter_mut()
            .find(|offer| offer.id == offer_id)
            .ok_or(RoutingError::OfferNotFound)?;
        match response {
            RoutingResponse::Accept => offer.accept()?,
            RoutingResponse::Decline { reason, note } => offer.decline(reason, note)?,
            RoutingResponse::Redirect { to, reason, note } => offer.redirect(to, reason, note)?,
        }
        let adjustments = match learn_outcome(offer) {
            Ok(adjustments) => adjustments,
            Err(error) => {
                // Unreachable through the transitions above, which
                // validate first; restore the open state so a refusal
                // can never leave a decided offer with no weight moved.
                offer.state = OfferState::Offered;
                return Err(error);
            }
        };
        for adjustment in &adjustments {
            let key = (adjustment.candidate.clone(), adjustment.subject.clone());
            let inputs = self.weights.entry(key).or_insert_with(|| {
                RoutingWeightInputs::new(adjustment.candidate.clone(), adjustment.subject.clone())
            });
            let updated = inputs
                .with_adjustment(adjustment)
                .expect("an adjustment names its own pair");
            *inputs = updated;
        }
        Ok(self.weights_snapshot())
    }
}

/// One candidate's standing for a single subject in a
/// [`RoutingWeightsSnapshot`]: the candidate's id and the pair's effective
/// weight.
///
/// Carries no evidence count: [`RoutingWeightInputs`] stores weighted
/// buckets, not a per-pair evidence count, so there is no count field to
/// report here in this slice.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RankedCandidate {
    /// The candidate person this row ranks.
    pub id: String,
    /// The `(candidate, subject)` pair's effective weight.
    pub effective_weight: i32,
}

/// Rank every candidate known for `subject` in `snapshot`, by effective
/// weight descending, then candidate id ascending.
///
/// Deterministic: the same snapshot and subject always yield the same
/// order, whatever order the snapshot stored the pairs in. Only pairs for
/// `subject` appear — a candidate's weight on any other subject neither
/// ranks them here nor lifts them — and every known pair for the subject
/// is listed, including zero and negative weights, so a caller can see the
/// whole standing before deciding whether to act on it. A subject no pair
/// names yields an empty list. Relies on the snapshot invariant of one
/// input per `(candidate, subject)` pair, as built by [`RoutingInbox`].
pub fn rank_candidates(snapshot: &RoutingWeightsSnapshot, subject: &str) -> Vec<RankedCandidate> {
    let mut ranked: Vec<RankedCandidate> = snapshot
        .pairs()
        .iter()
        .filter(|pair| pair.subject == subject)
        .map(|pair| RankedCandidate {
            id: pair.candidate.clone(),
            effective_weight: pair.effective_weight(),
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.effective_weight
            .cmp(&a.effective_weight)
            .then_with(|| a.id.cmp(&b.id))
    });
    ranked
}

/// Choose the candidate to offer `subject` to: the top of
/// [`rank_candidates`], but only when its effective weight is positive.
///
/// Abstains — returns `None` — when no candidate is known for the subject
/// or when the top weight is zero or negative. Abstaining makes no offer
/// rather than routing a question to somebody the accumulated outcomes do
/// not support for this subject.
pub fn choose_candidate(snapshot: &RoutingWeightsSnapshot, subject: &str) -> Option<String> {
    let top = rank_candidates(snapshot, subject).into_iter().next()?;
    if top.effective_weight > 0 {
        Some(top.id)
    } else {
        None
    }
}

/// Render a snapshot as text: one line per pair, in the snapshot's stored
/// order.
///
/// Each line is `<candidate> <subject> weight=<effective weight>`, where
/// the weight is the pair's [`RoutingWeightInputs::effective_weight`] —
/// the signed sum of its buckets, so a zero or negative pair renders as
/// `weight=0` or with a leading `-` rather than being dropped. Lines are
/// joined by `\n` with no trailing newline, and the stored order is kept
/// as-is (rendering never re-sorts), so an empty snapshot renders as the
/// empty string.
pub fn render_snapshot_text(snapshot: &RoutingWeightsSnapshot) -> String {
    snapshot
        .pairs()
        .iter()
        .map(|pair| {
            format!(
                "{} {} weight={}",
                pair.candidate,
                pair.subject,
                pair.effective_weight()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render every open offer in `inbox` as text, grouped by candidate.
///
/// Candidate ids are taken from every offer the inbox holds, deduplicated
/// and sorted ascending. Each candidate's still-open offers are then listed
/// in creation order, as [`RoutingInbox::open_for`] returns them. One line
/// is rendered per open offer: `<offer_id> candidate=<candidate>
/// subject=<subject>`. A candidate whose offers are all decided contributes
/// no lines. Lines are joined by `\n` with no trailing newline, and an
/// inbox with no open offers at all renders as the single line
/// `no open offers`.
pub fn render_open_offers_text(inbox: &RoutingInbox) -> String {
    let mut candidates: Vec<&str> = inbox
        .offers()
        .iter()
        .map(|offer| offer.candidate.as_str())
        .collect();
    candidates.sort_unstable();
    candidates.dedup();
    let lines: Vec<String> = candidates
        .into_iter()
        .flat_map(|candidate| {
            inbox.open_for(candidate).into_iter().map(|offer| {
                format!(
                    "{} candidate={} subject={}",
                    offer.id, offer.candidate, offer.subject
                )
            })
        })
        .collect();
    if lines.is_empty() {
        "no open offers".to_string()
    } else {
        lines.join("\n")
    }
}

/// Render one candidate response as text: a single line with no trailing
/// newline.
///
/// The three variants render as `<id> accept`, `<id> decline <reason>`, and
/// `<id> redirect <to> <reason>`, where `<reason>` is the [`DeclineReason`]
/// variant name. Accept carries no note field. Decline and redirect carry an
/// optional note, appended as a trailing space-separated token only when the
/// field holds a non-empty string: an absent or empty note adds no token and
/// leaves the base form unchanged. Rendering is pure and deterministic: the
/// same id and response always yield the same text, and nothing about the
/// offer, receiver, or accumulated weights enters it.
pub fn render_response_text(id: &str, response: &RoutingResponse) -> String {
    match response {
        RoutingResponse::Accept => format!("{id} accept"),
        RoutingResponse::Decline { reason, note } => {
            let mut text = format!("{id} decline {reason:?}");
            if let Some(note) = response_note(note) {
                text.push(' ');
                text.push_str(note);
            }
            text
        }
        RoutingResponse::Redirect { to, reason, note } => {
            let mut text = format!("{id} redirect {to} {reason:?}");
            if let Some(note) = response_note(note) {
                text.push(' ');
                text.push_str(note);
            }
            text
        }
    }
}

/// The note on a decline or redirect, only when it holds actual text.
fn response_note(note: &Option<String>) -> Option<&str> {
    note.as_deref().filter(|note| !note.is_empty())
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

    fn inbox_offer() -> (RoutingInbox, String) {
        let mut inbox = RoutingInbox::new();
        let id = inbox
            .offer("retry-backoff", "a.okafor", vec!["commit:abc".to_string()])
            .id
            .clone();
        (inbox, id)
    }

    #[test]
    fn offer_dedupes_an_open_subject_candidate_pair() {
        let mut inbox = RoutingInbox::new();
        let first = inbox
            .offer("retry-backoff", "a.okafor", vec!["commit:abc".to_string()])
            .id
            .clone();
        // Same pair while still open: the existing offer comes back,
        // whatever evidence or kind the repeat call carries.
        let again = inbox
            .offer_with_kind(
                "retry-backoff",
                "a.okafor",
                vec!["commit:xyz".to_string()],
                RouteKind::Review,
            )
            .id
            .clone();
        assert_eq!(again, first);
        assert_eq!(inbox.offers().len(), 1);
        assert_eq!(
            inbox.get(&first).expect("offer kept").evidence_refs.len(),
            1
        );
        // A different candidate or a different subject is a new offer,
        // and the dedupe hit above spent no id.
        let other_person = inbox.offer("retry-backoff", "m.rivera", vec![]).id.clone();
        assert_ne!(other_person, first);
        let other_subject = inbox.offer("webhooks", "a.okafor", vec![]).id.clone();
        assert_eq!(other_subject, "offer-3");
        // Once decided, the pair no longer dedupes: a fresh offer is made.
        inbox
            .respond(&first, RoutingResponse::Accept)
            .expect("accept lands");
        let fresh = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
        assert_ne!(fresh, first);
        assert_eq!(inbox.offers().len(), 4);
    }

    #[test]
    fn accept_through_the_inbox_updates_the_pair_weights() {
        let (mut inbox, id) = inbox_offer();
        let snapshot = inbox
            .respond(&id, RoutingResponse::Accept)
            .expect("accept lands");
        let inputs = snapshot
            .inputs_for("a.okafor", "retry-backoff")
            .expect("acceptance created the pair");
        assert_eq!(inputs.accepted_weight, ACCEPTED_WEIGHT);
        assert_eq!(inputs.effective_weight(), ACCEPTED_WEIGHT);
        assert_eq!(
            snapshot.effective_weight("a.okafor", "retry-backoff"),
            ACCEPTED_WEIGHT
        );
        assert_eq!(snapshot.effective_weight("m.rivera", "retry-backoff"), 0);
        assert!(inbox.open_for("a.okafor").is_empty());
        assert_eq!(
            inbox.get(&id).expect("offer kept").state,
            OfferState::Accepted
        );
        // A second acceptance on the same pair accumulates, not replaces.
        let second = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
        let snapshot = inbox
            .respond(&second, RoutingResponse::Accept)
            .expect("second accept lands");
        assert_eq!(
            snapshot.effective_weight("a.okafor", "retry-backoff"),
            ACCEPTED_WEIGHT * 2
        );
    }

    #[test]
    fn redirect_through_the_inbox_credits_the_target_pair() {
        let (mut inbox, id) = inbox_offer();
        let snapshot = inbox
            .respond(
                &id,
                RoutingResponse::redirect("m.rivera", DeclineReason::NoLongerOwnsThis),
            )
            .expect("redirect lands");
        let target = snapshot
            .inputs_for("m.rivera", "retry-backoff")
            .expect("redirect created the target pair");
        assert_eq!(target.redirect_weight, REDIRECT_CREDIT_WEIGHT);
        assert_eq!(target.effective_weight(), REDIRECT_CREDIT_WEIGHT);
        let candidate = snapshot
            .inputs_for("a.okafor", "retry-backoff")
            .expect("redirect demoted the candidate pair");
        assert_eq!(candidate.decline_weight, DECLINE_NO_LONGER_OWNS_WEIGHT);
        assert_eq!(candidate.effective_weight(), DECLINE_NO_LONGER_OWNS_WEIGHT);
        assert!(matches!(
            inbox.get(&id).expect("offer kept").state,
            OfferState::Redirected { .. }
        ));
    }

    #[test]
    fn decline_through_the_inbox_demotes_only_by_its_reason() {
        let (mut inbox, id) = inbox_offer();
        let snapshot = inbox
            .respond(
                &id,
                RoutingResponse::Decline {
                    reason: DeclineReason::NeverKnewThis,
                    note: Some("not my area".to_string()),
                },
            )
            .expect("decline lands");
        assert_eq!(
            snapshot.effective_weight("a.okafor", "retry-backoff"),
            DECLINE_NEVER_KNEW_WEIGHT
        );
        // A blameless decline still closes the offer and moves nothing.
        let (mut inbox, id) = inbox_offer();
        let snapshot = inbox
            .respond(&id, RoutingResponse::decline(DeclineReason::AtCapacity))
            .expect("blameless decline lands");
        assert!(snapshot.pairs().is_empty());
        assert!(inbox.open_for("a.okafor").is_empty());
    }

    #[test]
    fn only_an_open_offer_takes_a_response() {
        let (mut inbox, id) = inbox_offer();
        let snapshot = inbox
            .respond(&id, RoutingResponse::Accept)
            .expect("first response lands");
        assert_eq!(
            inbox.respond(&id, RoutingResponse::decline(DeclineReason::AtCapacity)),
            Err(RoutingError::NotOffered)
        );
        // The refused second response moved no weight and kept the first answer.
        assert_eq!(inbox.weights_snapshot(), snapshot);
        assert_eq!(
            inbox.get(&id).expect("offer kept").state,
            OfferState::Accepted
        );
    }

    #[test]
    fn responding_to_an_unknown_offer_refuses_and_moves_nothing() {
        let (mut inbox, id) = inbox_offer();
        assert_eq!(
            inbox.respond("offer-99", RoutingResponse::Accept),
            Err(RoutingError::OfferNotFound)
        );
        assert!(inbox.weights_snapshot().pairs().is_empty());
        assert_eq!(inbox.open_for("a.okafor").len(), 1);
        assert_eq!(
            inbox.get(&id).expect("offer kept").state,
            OfferState::Offered
        );
    }

    #[test]
    fn a_refused_redirect_keeps_the_offer_open_and_weights_untouched() {
        let (mut inbox, id) = inbox_offer();
        assert_eq!(
            inbox.respond(
                &id,
                RoutingResponse::redirect("  ", DeclineReason::NoLongerOwnsThis),
            ),
            Err(RoutingError::EmptyRedirectTarget)
        );
        assert_eq!(
            inbox.respond(
                &id,
                RoutingResponse::redirect("a.okafor", DeclineReason::NoLongerOwnsThis),
            ),
            Err(RoutingError::RedirectToCandidate)
        );
        assert!(inbox.get(&id).expect("offer kept").is_open());
        assert!(inbox.weights_snapshot().pairs().is_empty());
    }

    #[test]
    fn open_for_lists_only_that_persons_open_offers() {
        let mut inbox = RoutingInbox::new();
        let first = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
        let second = inbox.offer("webhooks", "a.okafor", vec![]).id.clone();
        let theirs = inbox.offer("retry-backoff", "m.rivera", vec![]).id.clone();
        inbox
            .respond(&first, RoutingResponse::Accept)
            .expect("accept lands");
        let open: Vec<&str> = inbox
            .open_for("a.okafor")
            .iter()
            .map(|offer| offer.id.as_str())
            .collect();
        assert_eq!(open, vec![second.as_str()]);
        let open_for_other: Vec<&str> = inbox
            .open_for("m.rivera")
            .iter()
            .map(|offer| offer.id.as_str())
            .collect();
        assert_eq!(open_for_other, vec![theirs.as_str()]);
        assert!(inbox.open_for("nobody").is_empty());
    }

    fn pair_with_weights(
        candidate: &str,
        subject: &str,
        accepted_weight: i32,
        redirect_weight: i32,
        decline_weight: i32,
    ) -> RoutingWeightInputs {
        let mut pair = RoutingWeightInputs::new(candidate, subject);
        pair.accepted_weight = accepted_weight;
        pair.redirect_weight = redirect_weight;
        pair.decline_weight = decline_weight;
        pair
    }

    fn snapshot_with(pairs: Vec<RoutingWeightInputs>) -> RoutingWeightsSnapshot {
        RoutingWeightsSnapshot { pairs }
    }

    #[test]
    fn rank_orders_by_weight_descending_for_one_subject_only() {
        // Stored out of order on purpose: the ranking, not the storage
        // order, decides placement. A heavy pair on another subject and
        // for the same person must not leak into this subject's ranking.
        let snapshot = snapshot_with(vec![
            pair_with_weights("n.low", "retry-backoff", 0, 0, DECLINE_NEVER_KNEW_WEIGHT),
            pair_with_weights("a.top", "retry-backoff", ACCEPTED_WEIGHT * 2, 0, 0),
            pair_with_weights("m.mid", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
            pair_with_weights("a.top", "webhooks", ACCEPTED_WEIGHT * 9, 0, 0),
            pair_with_weights("z.unrelated", "webhooks", ACCEPTED_WEIGHT * 9, 0, 0),
        ]);
        let ranked = rank_candidates(&snapshot, "retry-backoff");
        assert_eq!(
            ranked,
            vec![
                RankedCandidate {
                    id: "a.top".to_string(),
                    effective_weight: ACCEPTED_WEIGHT * 2,
                },
                RankedCandidate {
                    id: "m.mid".to_string(),
                    effective_weight: ACCEPTED_WEIGHT,
                },
                RankedCandidate {
                    id: "n.low".to_string(),
                    effective_weight: DECLINE_NEVER_KNEW_WEIGHT,
                },
            ]
        );
        assert_eq!(
            choose_candidate(&snapshot, "retry-backoff"),
            Some("a.top".to_string())
        );
        // Ranking is deterministic: the same snapshot ranks the same twice.
        assert_eq!(rank_candidates(&snapshot, "retry-backoff"), ranked);
    }

    #[test]
    fn rank_breaks_weight_ties_by_candidate_id_ascending() {
        let snapshot = snapshot_with(vec![
            pair_with_weights("m.rivera", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
            pair_with_weights("a.okafor", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
            pair_with_weights("k.zhou", "retry-backoff", 0, ACCEPTED_WEIGHT, 0),
        ]);
        let ranked = rank_candidates(&snapshot, "retry-backoff");
        let ids: Vec<&str> = ranked.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec!["a.okafor", "k.zhou", "m.rivera"]);
        assert!(
            ranked
                .iter()
                .all(|row| row.effective_weight == ACCEPTED_WEIGHT)
        );
        assert_eq!(
            choose_candidate(&snapshot, "retry-backoff"),
            Some("a.okafor".to_string())
        );
    }

    #[test]
    fn choose_abstains_when_the_top_weight_is_zero_or_negative() {
        // Zero: a pair exists but no outcome has moved it.
        let zero = snapshot_with(vec![pair_with_weights(
            "a.okafor",
            "retry-backoff",
            0,
            0,
            0,
        )]);
        assert_eq!(
            rank_candidates(&zero, "retry-backoff"),
            vec![RankedCandidate {
                id: "a.okafor".to_string(),
                effective_weight: 0,
            }]
        );
        assert_eq!(choose_candidate(&zero, "retry-backoff"), None);
        // Negative: every known candidate sits at or below zero, so the
        // top row still sorts first but no choice is made.
        let negative = snapshot_with(vec![
            pair_with_weights(
                "a.okafor",
                "retry-backoff",
                0,
                0,
                DECLINE_NO_LONGER_OWNS_WEIGHT,
            ),
            pair_with_weights("m.rivera", "retry-backoff", 0, 0, DECLINE_NEVER_KNEW_WEIGHT),
        ]);
        let ranked = rank_candidates(&negative, "retry-backoff");
        assert_eq!(ranked[0].id, "a.okafor");
        assert_eq!(ranked[0].effective_weight, DECLINE_NO_LONGER_OWNS_WEIGHT);
        assert_eq!(choose_candidate(&negative, "retry-backoff"), None);
        // Buckets can cancel to exactly zero; that abstains too.
        let cancelled = snapshot_with(vec![pair_with_weights(
            "a.okafor",
            "retry-backoff",
            ACCEPTED_WEIGHT,
            0,
            -ACCEPTED_WEIGHT,
        )]);
        assert_eq!(choose_candidate(&cancelled, "retry-backoff"), None);
    }

    #[test]
    fn unknown_subject_ranks_nobody_and_abstains() {
        let snapshot = snapshot_with(vec![pair_with_weights(
            "a.okafor",
            "retry-backoff",
            ACCEPTED_WEIGHT,
            0,
            0,
        )]);
        assert!(rank_candidates(&snapshot, "webhooks").is_empty());
        assert_eq!(choose_candidate(&snapshot, "webhooks"), None);
        let empty = RoutingWeightsSnapshot::default();
        assert!(rank_candidates(&empty, "retry-backoff").is_empty());
        assert_eq!(choose_candidate(&empty, "retry-backoff"), None);
    }

    #[test]
    fn an_accept_through_the_inbox_raises_the_candidates_rank() {
        let mut inbox = RoutingInbox::new();
        // Before any outcome, nobody is supported for the subject.
        assert_eq!(
            choose_candidate(&inbox.weights_snapshot(), "retry-backoff"),
            None
        );
        let first = inbox.offer("retry-backoff", "b.second", vec![]).id.clone();
        inbox
            .respond(&first, RoutingResponse::Accept)
            .expect("first accept lands");
        let lead = inbox.weights_snapshot();
        assert_eq!(
            choose_candidate(&lead, "retry-backoff"),
            Some("b.second".to_string())
        );
        // Two acceptances lift a.okafor above b.second's single one.
        for _ in 0..2 {
            let offer = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
            inbox
                .respond(&offer, RoutingResponse::Accept)
                .expect("accept lands");
        }
        let snapshot = inbox.weights_snapshot();
        assert_eq!(
            rank_candidates(&snapshot, "retry-backoff"),
            vec![
                RankedCandidate {
                    id: "a.okafor".to_string(),
                    effective_weight: ACCEPTED_WEIGHT * 2,
                },
                RankedCandidate {
                    id: "b.second".to_string(),
                    effective_weight: ACCEPTED_WEIGHT,
                },
            ]
        );
        assert_eq!(
            choose_candidate(&snapshot, "retry-backoff"),
            Some("a.okafor".to_string())
        );
    }

    #[test]
    fn merge_snapshots_unions_disjoint_pairs_in_sorted_order() {
        // Stored out of order on purpose: the merged snapshot, not the
        // inputs' storage order, decides placement. A zero pair present
        // in only one input carries over rather than being dropped.
        let a = snapshot_with(vec![
            pair_with_weights("m.rivera", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
            pair_with_weights("a.okafor", "webhooks", 0, REDIRECT_CREDIT_WEIGHT, 0),
        ]);
        let b = snapshot_with(vec![
            pair_with_weights("a.okafor", "retry-backoff", 0, 0, DECLINE_NEVER_KNEW_WEIGHT),
            pair_with_weights("k.zhou", "retry-backoff", 0, 0, 0),
        ]);
        let merged = merge_snapshots(&a, &b);
        let expected = vec![
            pair_with_weights("a.okafor", "retry-backoff", 0, 0, DECLINE_NEVER_KNEW_WEIGHT),
            pair_with_weights("a.okafor", "webhooks", 0, REDIRECT_CREDIT_WEIGHT, 0),
            pair_with_weights("k.zhou", "retry-backoff", 0, 0, 0),
            pair_with_weights("m.rivera", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
        ];
        assert_eq!(merged.pairs(), expected.as_slice());
        // Argument order does not change the merged snapshot.
        assert_eq!(merge_snapshots(&b, &a), merged);
    }

    #[test]
    fn merge_snapshots_sums_overlapping_pairs_bucket_by_bucket() {
        let a = snapshot_with(vec![
            pair_with_weights("a.okafor", "retry-backoff", ACCEPTED_WEIGHT, 30, -10),
            pair_with_weights("m.rivera", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
        ]);
        let b = snapshot_with(vec![
            pair_with_weights(
                "a.okafor",
                "retry-backoff",
                10,
                5,
                DECLINE_NO_LONGER_OWNS_WEIGHT,
            ),
            pair_with_weights("a.okafor", "webhooks", ACCEPTED_WEIGHT, 0, 0),
        ]);
        let merged = merge_snapshots(&a, &b);
        // The overlapping pair sums each bucket separately, so the
        // merged inputs still show why the weight moved.
        let inputs = merged
            .inputs_for("a.okafor", "retry-backoff")
            .expect("overlapping pair survives the merge");
        assert_eq!(inputs.accepted_weight, ACCEPTED_WEIGHT + 10);
        assert_eq!(inputs.redirect_weight, 35);
        assert_eq!(inputs.decline_weight, -10 + DECLINE_NO_LONGER_OWNS_WEIGHT);
        assert_eq!(inputs.effective_weight(), 35);
        assert_eq!(merged.effective_weight("a.okafor", "retry-backoff"), 35);
        // Pairs present in only one input carry over unchanged.
        assert_eq!(
            merged.effective_weight("m.rivera", "retry-backoff"),
            ACCEPTED_WEIGHT
        );
        assert_eq!(
            merged.effective_weight("a.okafor", "webhooks"),
            ACCEPTED_WEIGHT
        );
        assert_eq!(merged.pairs().len(), 3);
        assert_eq!(merge_snapshots(&b, &a), merged);
    }

    #[test]
    fn merge_snapshots_with_empty_is_the_identity() {
        let snapshot = snapshot_with(vec![
            pair_with_weights("a.okafor", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
            pair_with_weights("a.okafor", "webhooks", 0, REDIRECT_CREDIT_WEIGHT, 0),
            pair_with_weights(
                "m.rivera",
                "retry-backoff",
                0,
                0,
                DECLINE_NO_LONGER_OWNS_WEIGHT,
            ),
        ]);
        let empty = RoutingWeightsSnapshot::default();
        assert_eq!(merge_snapshots(&snapshot, &empty), snapshot);
        assert_eq!(merge_snapshots(&empty, &snapshot), snapshot);
        assert_eq!(merge_snapshots(&empty, &empty), empty);
    }

    #[test]
    fn render_snapshot_text_lists_pairs_in_stored_order_with_effective_weights() {
        // Stored out of order on purpose: rendering keeps the snapshot's
        // stored order rather than re-sorting, and each line carries the
        // pair's effective weight (the sum of its buckets), including a
        // negative one.
        let snapshot = snapshot_with(vec![
            pair_with_weights("m.rivera", "retry-backoff", ACCEPTED_WEIGHT, 0, 0),
            pair_with_weights("a.okafor", "webhooks", 0, REDIRECT_CREDIT_WEIGHT, 0),
            pair_with_weights(
                "a.okafor",
                "retry-backoff",
                ACCEPTED_WEIGHT,
                0,
                DECLINE_NEVER_KNEW_WEIGHT,
            ),
        ]);
        assert_eq!(
            render_snapshot_text(&snapshot),
            "m.rivera retry-backoff weight=40\n\
             a.okafor webhooks weight=30\n\
             a.okafor retry-backoff weight=-20"
        );
    }

    #[test]
    fn render_snapshot_text_renders_a_zero_weight_pair() {
        let snapshot = snapshot_with(vec![pair_with_weights(
            "a.okafor",
            "retry-backoff",
            0,
            0,
            0,
        )]);
        assert_eq!(
            render_snapshot_text(&snapshot),
            "a.okafor retry-backoff weight=0"
        );
    }

    #[test]
    fn render_snapshot_text_of_an_empty_snapshot_is_empty() {
        assert_eq!(render_snapshot_text(&RoutingWeightsSnapshot::default()), "");
        assert_eq!(render_snapshot_text(&snapshot_with(vec![])), "");
    }

    #[test]
    fn render_open_offers_text_groups_open_offers_by_sorted_candidate() {
        let mut inbox = RoutingInbox::new();
        let a1 = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
        let m1 = inbox.offer("webhooks", "m.rivera", vec![]).id.clone();
        let a2 = inbox.offer("webhooks", "a.okafor", vec![]).id.clone();
        let m2 = inbox.offer("retry-backoff", "m.rivera", vec![]).id.clone();
        // Decide one of m.rivera's two offers: decided offers are excluded,
        // while the candidate still contributes its other open offer.
        inbox
            .respond(&m1, RoutingResponse::Accept)
            .expect("accept lands");
        // Candidates sort ascending (a.okafor before m.rivera); each
        // candidate's open offers stay in creation order, and ids are spent
        // in creation order even though the decided offer leaves no line.
        assert_eq!(
            render_open_offers_text(&inbox),
            "offer-1 candidate=a.okafor subject=retry-backoff\n\
             offer-3 candidate=a.okafor subject=webhooks\n\
             offer-4 candidate=m.rivera subject=retry-backoff"
        );
        // Rendering is deterministic: the same inbox renders the same twice.
        assert_eq!(
            render_open_offers_text(&inbox),
            render_open_offers_text(&inbox)
        );
        // The ids we captured are the ones rendered, in that order.
        assert_eq!(a1, "offer-1");
        assert_eq!(m1, "offer-2");
        assert_eq!(a2, "offer-3");
        assert_eq!(m2, "offer-4");
    }

    #[test]
    fn render_open_offers_text_of_an_inbox_with_no_open_offers_is_the_sentinel() {
        assert_eq!(
            render_open_offers_text(&RoutingInbox::new()),
            "no open offers"
        );
        // An inbox whose offers are all decided has no open offers either.
        let mut inbox = RoutingInbox::new();
        let id = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
        inbox
            .respond(&id, RoutingResponse::Accept)
            .expect("accept lands");
        assert_eq!(render_open_offers_text(&inbox), "no open offers");
    }

    #[test]
    fn render_response_text_renders_each_variant_exactly() {
        assert_eq!(
            render_response_text("offer-1", &RoutingResponse::Accept),
            "offer-1 accept"
        );
        assert_eq!(
            render_response_text(
                "offer-1",
                &RoutingResponse::decline(DeclineReason::NoLongerOwnsThis),
            ),
            "offer-1 decline NoLongerOwnsThis"
        );
        assert_eq!(
            render_response_text(
                "offer-1",
                &RoutingResponse::redirect("m.rivera", DeclineReason::WrongKind),
            ),
            "offer-1 redirect m.rivera WrongKind"
        );
        // Every closed reason renders by its variant name, not by its weight.
        assert_eq!(
            render_response_text(
                "offer-1",
                &RoutingResponse::decline(DeclineReason::NeverKnewThis),
            ),
            "offer-1 decline NeverKnewThis"
        );
    }

    #[test]
    fn render_response_text_appends_a_note_only_when_present_and_non_empty() {
        // Accept has no note field at all.
        assert_eq!(
            render_response_text("offer-2", &RoutingResponse::Accept),
            "offer-2 accept"
        );
        // Absent and empty notes add no token to either note-bearing variant.
        assert_eq!(
            render_response_text(
                "offer-2",
                &RoutingResponse::Decline {
                    reason: DeclineReason::AtCapacity,
                    note: None,
                },
            ),
            "offer-2 decline AtCapacity"
        );
        assert_eq!(
            render_response_text(
                "offer-2",
                &RoutingResponse::Decline {
                    reason: DeclineReason::AtCapacity,
                    note: Some(String::new()),
                },
            ),
            "offer-2 decline AtCapacity"
        );
        assert_eq!(
            render_response_text(
                "offer-2",
                &RoutingResponse::Redirect {
                    to: "m.rivera".to_string(),
                    reason: DeclineReason::NoLongerOwnsThis,
                    note: None,
                },
            ),
            "offer-2 redirect m.rivera NoLongerOwnsThis"
        );
        // A present, non-empty note is appended as a trailing token.
        assert_eq!(
            render_response_text(
                "offer-2",
                &RoutingResponse::Decline {
                    reason: DeclineReason::NeedsContext,
                    note: Some("more detail please".to_string()),
                },
            ),
            "offer-2 decline NeedsContext more detail please"
        );
        assert_eq!(
            render_response_text(
                "offer-2",
                &RoutingResponse::Redirect {
                    to: "m.rivera".to_string(),
                    reason: DeclineReason::NoLongerOwnsThis,
                    note: Some("ask priya instead".to_string()),
                },
            ),
            "offer-2 redirect m.rivera NoLongerOwnsThis ask priya instead"
        );
        // Rendering is deterministic: the same input renders the same twice.
        let response = RoutingResponse::decline(DeclineReason::WrongKind);
        assert_eq!(
            render_response_text("offer-2", &response),
            render_response_text("offer-2", &response)
        );
    }

    #[test]
    fn inbox_snapshot_reflects_accepts() {
        let mut inbox = RoutingInbox::new();
        assert!(inbox.snapshot().pairs().is_empty());
        let first = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
        inbox
            .respond(&first, RoutingResponse::Accept)
            .expect("first accept lands");
        assert_eq!(
            inbox
                .snapshot()
                .effective_weight("a.okafor", "retry-backoff"),
            ACCEPTED_WEIGHT
        );
        // A second acceptance accumulates in the snapshot, not replaces.
        let second = inbox.offer("retry-backoff", "a.okafor", vec![]).id.clone();
        inbox
            .respond(&second, RoutingResponse::Accept)
            .expect("second accept lands");
        let snapshot = inbox.snapshot();
        let inputs = snapshot
            .inputs_for("a.okafor", "retry-backoff")
            .expect("acceptances created the pair");
        assert_eq!(inputs.accepted_weight, ACCEPTED_WEIGHT * 2);
        assert_eq!(inputs.effective_weight(), ACCEPTED_WEIGHT * 2);
        // `weights_snapshot` remains another name for the same snapshot.
        assert_eq!(snapshot, inbox.weights_snapshot());
    }
}
