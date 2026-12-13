//! Causal path claims: labelled hypotheses over a typed mechanism path.
//!
//! A claim relates a change to a failure and carries the witness chain
//! behind that relation, the confounders considered, and a tier. The tier
//! is evidence, not prose: it is recomputed from the claim's fields and
//! from intervention results, never inferred from confidence in a
//! narrative. There is deliberately no tier variant for a bare causal
//! verdict without an intervention; the strongest label,
//! [`CausalTier::CausationSupported`], requires a flipped intervention and
//! a non-flipping placebo control behind a plausible path.
//!
//! Tier contract:
//!
//! * [`CausalTier::Correlated`] — the change precedes the failure in its
//!   window; no mechanism path is shown.
//! * [`CausalTier::PlausiblePath`] — correlated, plus a typed path from
//!   the change to the failure whose every hop is witnessed, plus a
//!   completed confounder checklist (open confounders are listed, not
//!   hidden).
//! * [`CausalTier::CausationSupported`] — a plausible path plus an
//!   intervention that flipped the named outcome, with a placebo control
//!   that did not flip.
//! * [`CausalTier::Refuted`] — an intervention ran and did not flip the
//!   outcome, under a placebo control that did not flip either.
//! * [`CausalTier::Insufficient`] — identity, temporal precedence, or
//!   support is missing; the claim is refused rather than guessed.
//!
//! [`plan_intervention`] turns a plausible-path claim into an ordered
//! revert-and-retest plan: witness hops reversed, a placebo control, and
//! stop conditions where the first flip decides. It refuses claims below
//! plausible path, claims with an incomplete checklist, and claims an
//! earlier intervention already decided.

use std::fmt;

/// Strength of evidence behind a [`CausalClaim`].
///
/// Variants are listed from weakest assertion to strongest, with
/// [`CausalTier::Refuted`] and [`CausalTier::Insufficient`] kept apart
/// rather than ordered: a refuted claim is a tested negative retained
/// visibly, while an insufficient claim was never testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CausalTier {
    /// Temporal association only; no mechanism path shown.
    Correlated,
    /// A witnessed typed path exists; causation was not tested.
    PlausiblePath,
    /// A plausible path whose intervention flipped the outcome while a
    /// placebo control did not.
    CausationSupported,
    /// An intervention ran and did not flip the outcome.
    Refuted,
    /// Support is below the threshold for any assertion.
    Insufficient,
}

impl CausalTier {
    /// The stable label used on every surface, text-first.
    pub fn label(self) -> &'static str {
        match self {
            Self::Correlated => "CORRELATED",
            Self::PlausiblePath => "PLAUSIBLE-PATH",
            Self::CausationSupported => "CAUSATION-SUPPORTED",
            Self::Refuted => "REFUTED-BY-INTERVENTION",
            Self::Insufficient => "INSUFFICIENT",
        }
    }

    /// Parse a label back to a tier, accepting letter case and `-`, `_`
    /// or space separators. Unknown text is refused.
    pub fn parse_label(label: &str) -> Option<Self> {
        let normalized: String = label
            .trim()
            .chars()
            .map(|ch| {
                if ch == '_' || ch == ' ' {
                    '-'
                } else {
                    ch.to_ascii_uppercase()
                }
            })
            .collect();
        match normalized.as_str() {
            "CORRELATED" => Some(Self::Correlated),
            "PLAUSIBLE-PATH" => Some(Self::PlausiblePath),
            "CAUSATION-SUPPORTED" => Some(Self::CausationSupported),
            "REFUTED-BY-INTERVENTION" => Some(Self::Refuted),
            "INSUFFICIENT" => Some(Self::Insufficient),
            _ => None,
        }
    }

    /// Whether this tier asserts an intervention-tested flip.
    pub fn is_supported(self) -> bool {
        matches!(self, Self::CausationSupported)
    }
}

/// One witnessed hop of a mechanism path: `from_symbol` to `to_symbol`
/// over a typed edge, anchored at a file and line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathWitness {
    /// Symbol the hop starts from (the changed symbol on the first hop).
    pub from_symbol: String,
    /// Symbol the hop reaches (the failing symbol on the last hop).
    pub to_symbol: String,
    /// Typed edge kind, for example `calls` or `tests`.
    pub edge_kind: String,
    /// Workspace-relative file witnessing the hop.
    pub file: String,
    /// 1-based line witnessing the hop; `0` is not a witness.
    pub line: usize,
    /// Whether the hop resolved to a declaration at `file:line`.
    pub resolved: bool,
}

impl PathWitness {
    /// A resolved witness at `file:line` (1-based).
    pub fn new(
        from_symbol: impl Into<String>,
        to_symbol: impl Into<String>,
        edge_kind: impl Into<String>,
        file: impl Into<String>,
        line: usize,
    ) -> Self {
        Self {
            from_symbol: from_symbol.into(),
            to_symbol: to_symbol.into(),
            edge_kind: edge_kind.into(),
            file: file.into(),
            line,
            resolved: true,
        }
    }

    /// Whether this hop can witness a mechanism: resolved, named at both
    /// ends, typed, and anchored at a real `file:line`.
    pub fn is_witnessed(&self) -> bool {
        self.resolved
            && !self.from_symbol.trim().is_empty()
            && !self.to_symbol.trim().is_empty()
            && !self.edge_kind.trim().is_empty()
            && !self.file.trim().is_empty()
            && self.line >= 1
    }
}

/// A kind of alternative explanation that must be considered per claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfounderKind {
    /// A feature-flag change in the window.
    FeatureFlag,
    /// A configuration change in the window.
    Config,
    /// A dependency version bump in the window.
    DependencyBump,
    /// An infrastructure or deployment change in the window.
    InfraDeploy,
    /// A data migration in the window.
    Migration,
    /// A data change in the window.
    Data,
    /// Concurrent releases travelling with the change.
    ConcurrentRelease,
    /// The change travelled in the same batch as the suspect change.
    SameBatch,
}

impl ConfounderKind {
    /// Every kind a complete checklist must consider.
    pub const REQUIRED: [Self; 8] = [
        Self::FeatureFlag,
        Self::Config,
        Self::DependencyBump,
        Self::InfraDeploy,
        Self::Migration,
        Self::Data,
        Self::ConcurrentRelease,
        Self::SameBatch,
    ];

    /// The stable label for display.
    pub fn label(self) -> &'static str {
        match self {
            Self::FeatureFlag => "flag",
            Self::Config => "config",
            Self::DependencyBump => "dep-bump",
            Self::InfraDeploy => "infra",
            Self::Migration => "migration",
            Self::Data => "data",
            Self::ConcurrentRelease => "concurrent-release",
            Self::SameBatch => "same-batch",
        }
    }
}

/// How far one confounder check got.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfounderStatus {
    /// Checked and ruled out, with the evidence reference beside it.
    RuledOut,
    /// Checked and still open; listed, never hidden.
    Open,
    /// Not checked yet. An unchecked kind blocks a plausible path.
    Unchecked,
}

/// One row of a [`ConfounderChecklist`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfounderEntry {
    /// The alternative explanation considered.
    pub kind: ConfounderKind,
    /// How far the check got.
    pub status: ConfounderStatus,
    /// Opaque pointer to the checking evidence (a ref, file, or record).
    pub evidence_ref: Option<String>,
}

/// The mandatory per-claim confounder checklist.
///
/// A checklist is complete when every kind in
/// [`ConfounderKind::REQUIRED`] has a checked entry (`RuledOut` or
/// `Open`) and no entry for a required kind is `Unchecked`. A missing
/// entry counts as unchecked: absence of a row is not evidence.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConfounderChecklist {
    /// One entry per considered kind.
    pub entries: Vec<ConfounderEntry>,
}

impl ConfounderChecklist {
    /// A checklist with every required kind present and unchecked.
    pub fn unchecked() -> Self {
        Self {
            entries: ConfounderKind::REQUIRED
                .into_iter()
                .map(|kind| ConfounderEntry {
                    kind,
                    status: ConfounderStatus::Unchecked,
                    evidence_ref: None,
                })
                .collect(),
        }
    }

    /// Record the outcome for one kind, replacing any existing row for it.
    pub fn set(
        &mut self,
        kind: ConfounderKind,
        status: ConfounderStatus,
        evidence_ref: Option<String>,
    ) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.kind == kind) {
            entry.status = status;
            entry.evidence_ref = evidence_ref;
        } else {
            self.entries.push(ConfounderEntry {
                kind,
                status,
                evidence_ref,
            });
        }
    }

    /// Mark one kind ruled out, citing its checking evidence.
    pub fn mark_ruled_out(&mut self, kind: ConfounderKind, evidence_ref: impl Into<String>) {
        self.set(kind, ConfounderStatus::RuledOut, Some(evidence_ref.into()));
    }

    /// Mark one kind checked but still open, citing what is known.
    pub fn mark_open(&mut self, kind: ConfounderKind, evidence_ref: impl Into<String>) {
        self.set(kind, ConfounderStatus::Open, Some(evidence_ref.into()));
    }

    /// Required kinds with no checked entry, or with an unchecked entry.
    pub fn missing_or_unchecked(&self) -> Vec<ConfounderKind> {
        ConfounderKind::REQUIRED
            .into_iter()
            .filter(|kind| {
                let mut rows = self.entries.iter().filter(|entry| entry.kind == *kind);
                match rows.next() {
                    // A missing row is unchecked by definition; a present
                    // unchecked row blocks even beside a checked duplicate.
                    None => true,
                    Some(_) => self
                        .entries
                        .iter()
                        .filter(|entry| entry.kind == *kind)
                        .any(|entry| entry.status == ConfounderStatus::Unchecked),
                }
            })
            .collect()
    }

    /// Whether every required kind was checked. Equivalent to
    /// `missing_or_unchecked().is_empty()`.
    pub fn is_complete(&self) -> bool {
        is_confounder_checklist_complete(self)
    }

    /// Required kinds checked so far (`RuledOut` or `Open`).
    pub fn checked_count(&self) -> usize {
        ConfounderKind::REQUIRED.len() - self.missing_or_unchecked().len()
    }

    /// Entries still open, retained visibly on the claim.
    pub fn open(&self) -> Vec<&ConfounderEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.status == ConfounderStatus::Open)
            .collect()
    }
}

/// Completeness of a confounder checklist: complete exactly when no
/// required kind is missing or unchecked.
pub fn is_confounder_checklist_complete(checklist: &ConfounderChecklist) -> bool {
    checklist.missing_or_unchecked().is_empty()
}

/// A labelled hypothesis that `change_ref` caused `failure_ref`.
///
/// `path` is the typed mechanism witness chain and `witness_refs` carries
/// the opaque references behind the claim (commits, test runs, records).
/// `tier` is the last derived label; recompute it with
/// [`CausalClaim::derived_tier`] or [`promote_tier`] rather than trusting
/// a stored value after editing evidence fields by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CausalClaim {
    /// The change under suspicion (a commit or change reference).
    pub change_ref: String,
    /// The failure under investigation (a test, symbol, route, or alert
    /// reference).
    pub failure_ref: String,
    /// Whether the change precedes the failure inside its window.
    pub temporally_precedes: bool,
    /// Typed mechanism hops from the change to the failure.
    pub path: Vec<PathWitness>,
    /// Opaque witness references backing the claim.
    pub witness_refs: Vec<String>,
    /// Confounders considered for this claim.
    pub confounders: ConfounderChecklist,
    /// Whether an intervention on this change was run.
    pub intervention_ran: bool,
    /// Whether that intervention flipped the named outcome.
    pub intervention_flipped: bool,
    /// Whether a placebo control was run and did not flip.
    pub placebo_non_flip: bool,
    /// The tier last derived from the evidence above.
    pub tier: CausalTier,
}

impl CausalClaim {
    /// A claim with no path and an unchecked checklist: correlated when
    /// the change precedes the failure, insufficient otherwise.
    pub fn new(
        change_ref: impl Into<String>,
        failure_ref: impl Into<String>,
        temporally_precedes: bool,
    ) -> Self {
        let mut claim = Self {
            change_ref: change_ref.into(),
            failure_ref: failure_ref.into(),
            temporally_precedes,
            path: Vec::new(),
            witness_refs: Vec::new(),
            confounders: ConfounderChecklist::default(),
            intervention_ran: false,
            intervention_flipped: false,
            placebo_non_flip: false,
            tier: CausalTier::Insufficient,
        };
        claim.tier = claim.derived_tier();
        claim
    }

    /// Whether the mechanism path is present and every hop is witnessed.
    pub fn has_mechanism_path(&self) -> bool {
        !self.path.is_empty() && self.path.iter().all(PathWitness::is_witnessed)
    }

    /// The tier this claim's stored evidence supports, using its own
    /// intervention and placebo flags.
    pub fn derived_tier(&self) -> CausalTier {
        promote_tier(self, self.intervention_flipped, self.placebo_non_flip)
    }

    /// Record an intervention outcome and re-derive the tier.
    ///
    /// `intervention_flipped` reports whether reverting (or otherwise
    /// intervening on) the change flipped the named outcome;
    /// `placebo_non_flip` reports whether a same-window placebo control
    /// was run and did not flip. Both must hold, behind a plausible
    /// path, for [`CausalTier::CausationSupported`].
    pub fn apply_intervention(
        &mut self,
        intervention_flipped: bool,
        placebo_non_flip: bool,
    ) -> CausalTier {
        self.intervention_ran = true;
        self.intervention_flipped = intervention_flipped;
        self.placebo_non_flip = placebo_non_flip;
        self.tier = promote_tier(self, intervention_flipped, placebo_non_flip);
        self.tier
    }
}

/// Derive the tier for `claim` from an intervention result.
///
/// Promotion rules, in order:
///
/// 1. A blank change or failure reference is
///    [`CausalTier::Insufficient`], whatever the booleans say.
/// 2. An intervention that ran, did not flip, and was placebo-controlled
///    is [`CausalTier::Refuted`]; a placebo that also flipped makes the
///    run inconclusive and never promotes or refutes.
/// 3. Without temporal precedence the claim is
///    [`CausalTier::Insufficient`].
/// 4. A witnessed path behind a complete confounder checklist is
///    [`CausalTier::PlausiblePath`]; anything less is
///    [`CausalTier::Correlated`].
/// 5. [`CausalTier::CausationSupported`] additionally requires
///    `intervention_flipped && placebo_non_flip`. Either boolean alone,
///    and both without a plausible path, leave the base tier unchanged.
pub fn promote_tier(
    claim: &CausalClaim,
    intervention_flipped: bool,
    placebo_non_flip: bool,
) -> CausalTier {
    if claim.change_ref.trim().is_empty() || claim.failure_ref.trim().is_empty() {
        return CausalTier::Insufficient;
    }
    if claim.intervention_ran && !intervention_flipped && placebo_non_flip {
        return CausalTier::Refuted;
    }
    if !claim.temporally_precedes {
        return CausalTier::Insufficient;
    }
    let base = if claim.has_mechanism_path() && claim.confounders.is_complete() {
        CausalTier::PlausiblePath
    } else {
        CausalTier::Correlated
    };
    if base == CausalTier::PlausiblePath && intervention_flipped && placebo_non_flip {
        CausalTier::CausationSupported
    } else {
        base
    }
}

/// Prefix marking the placebo slot of an [`InterventionPlan`] before an
/// executor binds it to a concrete unrelated change. The prefixed text is
/// a slot marker, never a real change reference.
pub const PLACEBO_CHANGE_REF_PREFIX: &str = "placebo:unrelated-to:";

/// Whether one planned step reverts part of the suspect path or serves
/// as the placebo control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InterventionStepKind {
    /// Revert one witness hop's segment on the suspect path, then retest.
    Revert,
    /// Control: apply an unrelated same-window change and retest. The
    /// outcome is expected not to flip.
    Placebo,
}

impl InterventionStepKind {
    /// The stable label for display.
    pub fn label(self) -> &'static str {
        match self {
            Self::Revert => "revert",
            Self::Placebo => "placebo",
        }
    }
}

/// One revert-and-retest step of an [`InterventionPlan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionStep {
    /// Whether this step reverts the suspect path or runs the control.
    pub kind: InterventionStepKind,
    /// Reference acted on at this step. A revert step names the origin
    /// symbol of the witness hop it undoes; the placebo step carries the
    /// [`PLACEBO_CHANGE_REF_PREFIX`] slot marker until an executor binds
    /// a concrete unrelated change.
    pub change_ref: String,
    /// The outcome the claim predicts for this step: reverting a path
    /// segment should flip the failure, the placebo control should not.
    pub expected_flip: bool,
    /// The witness hop this step undoes; `None` for the placebo control.
    pub witness: Option<PathWitness>,
}

/// When an intervention run stops, and what a stop means.
///
/// The variants mirror the promotion rules in [`promote_tier`]: a flip
/// counts only behind a placebo that did not flip, and a placebo flip
/// makes the whole run inconclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StopCondition {
    /// The first revert step that flips the outcome decides the revert
    /// sequence; no later revert step is attempted.
    FirstFlipDecides,
    /// If the placebo control flips, the run is inconclusive whatever
    /// the revert steps did, and the sequence stops.
    PlaceboFlipInvalidates,
    /// Every revert step ran without a flip; with a non-flipping
    /// placebo that is refuting evidence, not a partial success.
    NoFlipThroughLastStep,
}

impl StopCondition {
    /// The stable label for display.
    pub fn label(self) -> &'static str {
        match self {
            Self::FirstFlipDecides => "first-flip-decides",
            Self::PlaceboFlipInvalidates => "placebo-flip-invalidates",
            Self::NoFlipThroughLastStep => "no-flip-through-last-step",
        }
    }
}

/// An ordered revert-and-retest plan derived from one [`CausalClaim`].
///
/// `steps` undoes the claim's witness hops in reverse path order,
/// nearest the failure first, so the changed symbol's own hop is the
/// last revert attempted. `placebo` is the unrelated-change control
/// whose result gates interpretation of the sequence. Execution stops
/// at the first condition in `stop_conditions` that fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterventionPlan {
    /// The suspect change under test (the claim's `change_ref`).
    pub change_ref: String,
    /// The failure the retests watch (the claim's `failure_ref`).
    pub failure_ref: String,
    /// Revert steps in execution order: witness hops reversed.
    pub steps: Vec<InterventionStep>,
    /// The placebo control step, expected not to flip.
    pub placebo: InterventionStep,
    /// Conditions that stop the run, in the order they are checked.
    pub stop_conditions: Vec<StopCondition>,
}

/// Why [`plan_intervention`] refused to plan a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterventionPlanRefusal {
    /// The recomputed tier is below [`CausalTier::PlausiblePath`]: the
    /// claim at most shows correlation, so there is no witnessed path
    /// worth reverting.
    TierTooLow {
        /// The tier recomputed from the claim's evidence.
        tier: CausalTier,
    },
    /// Required confounder kinds were never checked; a plan built on an
    /// unexamined window would test the wrong change.
    ChecklistIncomplete {
        /// Required kinds missing a checked entry.
        missing: Vec<ConfounderKind>,
    },
    /// An earlier intervention already decided this claim, supported or
    /// refuted; replanning would re-litigate a settled result.
    AlreadyTested {
        /// The deciding tier recomputed from the claim's evidence.
        tier: CausalTier,
    },
}

impl fmt::Display for InterventionPlanRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TierTooLow { tier } => write!(
                f,
                "intervention plan refused: tier {} is below {}",
                tier.label(),
                CausalTier::PlausiblePath.label()
            ),
            Self::ChecklistIncomplete { missing } => {
                let labels: Vec<&str> = missing.iter().map(|kind| kind.label()).collect();
                write!(
                    f,
                    "intervention plan refused: unchecked confounders: {}",
                    labels.join(", ")
                )
            }
            Self::AlreadyTested { tier } => write!(
                f,
                "intervention plan refused: claim already tested ({})",
                tier.label()
            ),
        }
    }
}

impl std::error::Error for InterventionPlanRefusal {}

/// Build the revert-and-retest plan for a plausible-path claim.
///
/// Gates, in order:
///
/// 1. A claim an earlier intervention already decided
///    ([`CausalTier::CausationSupported`] or [`CausalTier::Refuted`],
///    recomputed from its flags) is refused as
///    [`InterventionPlanRefusal::AlreadyTested`].
/// 2. An incomplete confounder checklist is refused as
///    [`InterventionPlanRefusal::ChecklistIncomplete`], naming the
///    unchecked kinds.
/// 3. Any other tier below [`CausalTier::PlausiblePath`] is refused as
///    [`InterventionPlanRefusal::TierTooLow`].
///
/// The tier is always recomputed with [`CausalClaim::derived_tier`]; a
/// stored `tier` field edited by hand never unlocks a plan. A planned
/// run needs exactly a plausible path: witnessed hops behind a complete
/// checklist, not yet intervened on.
///
/// The plan's revert steps undo the witness hops in reverse order, each
/// predicted to flip the failure under the claim. The placebo step is
/// an unrelated-change control predicted not to flip. The first flip
/// stops the revert sequence; a placebo flip invalidates the run.
pub fn plan_intervention(claim: &CausalClaim) -> Result<InterventionPlan, InterventionPlanRefusal> {
    let tier = claim.derived_tier();
    if matches!(tier, CausalTier::CausationSupported | CausalTier::Refuted) {
        return Err(InterventionPlanRefusal::AlreadyTested { tier });
    }
    let missing = claim.confounders.missing_or_unchecked();
    if !missing.is_empty() {
        return Err(InterventionPlanRefusal::ChecklistIncomplete { missing });
    }
    if tier != CausalTier::PlausiblePath {
        return Err(InterventionPlanRefusal::TierTooLow { tier });
    }

    let steps = claim
        .path
        .iter()
        .rev()
        .map(|hop| InterventionStep {
            kind: InterventionStepKind::Revert,
            change_ref: hop.from_symbol.clone(),
            expected_flip: true,
            witness: Some(hop.clone()),
        })
        .collect();
    let placebo = InterventionStep {
        kind: InterventionStepKind::Placebo,
        change_ref: format!("{PLACEBO_CHANGE_REF_PREFIX}{}", claim.change_ref),
        expected_flip: false,
        witness: None,
    };

    Ok(InterventionPlan {
        change_ref: claim.change_ref.clone(),
        failure_ref: claim.failure_ref.clone(),
        steps,
        placebo,
        stop_conditions: vec![
            StopCondition::FirstFlipDecides,
            StopCondition::PlaceboFlipInvalidates,
            StopCondition::NoFlipThroughLastStep,
        ],
    })
}

/// Render an [`InterventionPlan`] as stable, text-first lines.
///
/// The first line names the change under test. Each step follows in stored
/// execution order as `<kind> <change_ref> flip=<true|false>`, with the
/// placebo control step included after the revert steps. The final line
/// lists the stop conditions by label, comma-separated, in the order they
/// are checked. Rendering is pure: it reads the plan and changes nothing.
pub fn render_intervention_text(plan: &InterventionPlan) -> String {
    let mut lines = Vec::new();
    lines.push(format!("intervention {}", plan.change_ref));
    for step in plan.steps.iter().chain(std::iter::once(&plan.placebo)) {
        lines.push(format!(
            "{} {} flip={}",
            step.kind.label(),
            step.change_ref,
            step.expected_flip
        ));
    }
    let stop_labels: Vec<&str> = plan
        .stop_conditions
        .iter()
        .map(|stop| stop.label())
        .collect();
    lines.push(format!("stops: {}", stop_labels.join(", ")));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked_checklist() -> ConfounderChecklist {
        let mut checklist = ConfounderChecklist::unchecked();
        for kind in ConfounderKind::REQUIRED {
            checklist.mark_ruled_out(kind, "evidence");
        }
        checklist
    }

    fn hop() -> PathWitness {
        PathWitness::new(
            "pricing::apply",
            "checkout::total",
            "calls",
            "src/pricing.rs",
            88,
        )
    }

    fn plausible_claim() -> CausalClaim {
        let mut claim = CausalClaim::new("a1b2c3d", "tests/checkout::test_refund", true);
        claim.path = vec![hop()];
        claim.witness_refs = vec!["src/pricing.rs:88".to_string()];
        claim.confounders = checked_checklist();
        claim.tier = claim.derived_tier();
        claim
    }

    #[test]
    fn temporal_only_is_correlated() {
        let claim = CausalClaim::new("a1b2c3d", "tests/checkout::test_refund", true);
        assert_eq!(claim.tier, CausalTier::Correlated);
        assert_eq!(promote_tier(&claim, false, false), CausalTier::Correlated);
    }

    #[test]
    fn missing_precedence_or_identity_is_insufficient() {
        let late = CausalClaim::new("a1b2c3d", "tests/checkout::test_refund", false);
        assert_eq!(late.tier, CausalTier::Insufficient);
        assert_eq!(promote_tier(&late, true, true), CausalTier::Insufficient);

        let mut blank = plausible_claim();
        blank.change_ref = "  ".to_string();
        assert_eq!(promote_tier(&blank, true, true), CausalTier::Insufficient);
    }

    #[test]
    fn plausible_needs_witnessed_path_and_complete_checklist() {
        assert_eq!(plausible_claim().derived_tier(), CausalTier::PlausiblePath);

        // Open confounders are checked and listed; they do not block.
        let mut open = plausible_claim();
        open.confounders
            .mark_open(ConfounderKind::FeatureFlag, "flag at 14:00");
        assert!(open.confounders.is_complete());
        assert_eq!(open.confounders.open().len(), 1);
        assert_eq!(open.derived_tier(), CausalTier::PlausiblePath);

        // An unchecked kind or a missing row caps the claim at correlated.
        let mut unchecked = plausible_claim();
        unchecked
            .confounders
            .mark_open(ConfounderKind::Data, "open");
        unchecked
            .confounders
            .set(ConfounderKind::Data, ConfounderStatus::Unchecked, None);
        assert!(!unchecked.confounders.is_complete());
        assert_eq!(unchecked.derived_tier(), CausalTier::Correlated);

        let mut missing = plausible_claim();
        missing
            .confounders
            .entries
            .retain(|entry| entry.kind != ConfounderKind::Migration);
        assert_eq!(
            missing.confounders.missing_or_unchecked(),
            vec![ConfounderKind::Migration]
        );
        assert_eq!(missing.derived_tier(), CausalTier::Correlated);
    }

    #[test]
    fn unwitnessed_hop_blocks_plausible_path() {
        for spoil in [
            |hop: &mut PathWitness| hop.resolved = false,
            |hop: &mut PathWitness| hop.line = 0,
            |hop: &mut PathWitness| hop.file = " ".to_string(),
            |hop: &mut PathWitness| hop.edge_kind.clear(),
        ] {
            let mut claim = plausible_claim();
            spoil(&mut claim.path[0]);
            assert!(!claim.has_mechanism_path());
            assert_eq!(claim.derived_tier(), CausalTier::Correlated);
        }
    }

    #[test]
    fn supported_requires_flip_and_placebo_behind_plausible_path() {
        let claim = plausible_claim();
        assert_eq!(
            promote_tier(&claim, true, true),
            CausalTier::CausationSupported
        );
        // Either boolean alone never promotes.
        assert_eq!(promote_tier(&claim, true, false), CausalTier::PlausiblePath);
        assert_eq!(promote_tier(&claim, false, true), CausalTier::PlausiblePath);

        // Both booleans without a complete checklist or path never promote.
        let bare = CausalClaim::new("a1b2c3d", "tests/checkout::test_refund", true);
        assert_eq!(promote_tier(&bare, true, true), CausalTier::Correlated);

        let mut applied = plausible_claim();
        assert_eq!(
            applied.apply_intervention(true, true),
            CausalTier::CausationSupported
        );
        assert!(applied.tier.is_supported());
        assert!(applied.intervention_ran && applied.intervention_flipped);
        assert!(applied.placebo_non_flip);
    }

    #[test]
    fn ran_no_flip_is_refuted_only_with_placebo_control() {
        let mut claim = plausible_claim();
        claim.intervention_ran = true;
        assert_eq!(promote_tier(&claim, false, true), CausalTier::Refuted);
        // A placebo that flips makes the run inconclusive: base tier stands.
        assert_eq!(
            promote_tier(&claim, false, false),
            CausalTier::PlausiblePath
        );

        let mut applied = plausible_claim();
        assert_eq!(applied.apply_intervention(false, true), CausalTier::Refuted);
        assert_eq!(applied.tier, CausalTier::Refuted);
    }

    #[test]
    fn labels_round_trip_and_refuse_unknown_text() {
        for tier in [
            CausalTier::Correlated,
            CausalTier::PlausiblePath,
            CausalTier::CausationSupported,
            CausalTier::Refuted,
            CausalTier::Insufficient,
        ] {
            assert_eq!(CausalTier::parse_label(tier.label()), Some(tier));
        }
        assert_eq!(
            CausalTier::parse_label("plausible_path"),
            Some(CausalTier::PlausiblePath)
        );
        assert_eq!(
            CausalTier::parse_label("causation supported"),
            Some(CausalTier::CausationSupported)
        );
        assert_eq!(CausalTier::parse_label("guessed"), None);
        assert_eq!(CausalTier::Correlated.label(), "CORRELATED");
        assert_eq!(
            CausalTier::CausationSupported.label(),
            "CAUSATION-SUPPORTED"
        );
    }

    #[test]
    fn checklist_starts_unchecked_and_counts_checked_kinds() {
        let checklist = ConfounderChecklist::unchecked();
        assert!(!checklist.is_complete());
        assert_eq!(checklist.checked_count(), 0);
        assert_eq!(
            checklist.missing_or_unchecked().len(),
            ConfounderKind::REQUIRED.len()
        );
        assert!(is_confounder_checklist_complete(&checked_checklist()));
        assert_eq!(
            checked_checklist().checked_count(),
            ConfounderKind::REQUIRED.len()
        );
    }

    fn multi_hop_claim() -> CausalClaim {
        let mut claim = plausible_claim();
        claim.path = vec![
            PathWitness::new("pricing::apply", "cart::add", "calls", "src/pricing.rs", 88),
            PathWitness::new("cart::add", "checkout::total", "calls", "src/cart.rs", 41),
            PathWitness::new(
                "checkout::total",
                "tests/checkout::test_refund",
                "tests",
                "tests/checkout.rs",
                12,
            ),
        ];
        claim.tier = claim.derived_tier();
        claim
    }

    #[test]
    fn plan_reverses_witness_hops_and_predicts_flips() {
        let claim = multi_hop_claim();
        assert_eq!(claim.tier, CausalTier::PlausiblePath);
        let plan = plan_intervention(&claim).expect("plausible claim plans");

        assert_eq!(plan.change_ref, "a1b2c3d");
        assert_eq!(plan.failure_ref, "tests/checkout::test_refund");
        // Nearest the failure first; the changed symbol's hop comes last.
        let refs: Vec<&str> = plan.steps.iter().map(|s| s.change_ref.as_str()).collect();
        assert_eq!(refs, vec!["checkout::total", "cart::add", "pricing::apply"]);
        let witnessed: Vec<&str> = plan
            .steps
            .iter()
            .map(|s| {
                s.witness
                    .as_ref()
                    .expect("revert step carries its hop")
                    .to_symbol
                    .as_str()
            })
            .collect();
        assert_eq!(
            witnessed,
            vec![
                "tests/checkout::test_refund",
                "checkout::total",
                "cart::add"
            ]
        );
        assert!(
            plan.steps
                .iter()
                .all(|s| s.kind == InterventionStepKind::Revert && s.expected_flip)
        );
        assert_eq!(
            plan.steps[0].witness.as_ref().unwrap().file,
            "tests/checkout.rs"
        );
    }

    #[test]
    fn plan_placebo_is_an_unrelated_control_expecting_no_flip() {
        let claim = multi_hop_claim();
        let plan = plan_intervention(&claim).expect("plausible claim plans");

        assert_eq!(plan.placebo.kind, InterventionStepKind::Placebo);
        assert!(!plan.placebo.expected_flip);
        assert!(plan.placebo.witness.is_none());
        assert!(
            plan.placebo
                .change_ref
                .starts_with(PLACEBO_CHANGE_REF_PREFIX)
        );
        assert_ne!(plan.placebo.change_ref, claim.change_ref);
        for hop in &claim.path {
            assert_ne!(plan.placebo.change_ref, hop.from_symbol);
            assert_ne!(plan.placebo.change_ref, hop.to_symbol);
        }
    }

    #[test]
    fn plan_stop_conditions_stop_at_first_flip() {
        let plan = plan_intervention(&plausible_claim()).expect("plausible claim plans");
        assert_eq!(
            plan.stop_conditions,
            vec![
                StopCondition::FirstFlipDecides,
                StopCondition::PlaceboFlipInvalidates,
                StopCondition::NoFlipThroughLastStep,
            ]
        );
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].change_ref, "pricing::apply");
        assert!(plan.steps[0].expected_flip);
    }

    #[test]
    fn plan_refuses_claims_below_plausible_path() {
        // Complete checklist but no witnessed path: merely correlated.
        let mut correlated = CausalClaim::new("a1b2c3d", "tests/checkout::test_refund", true);
        correlated.confounders = checked_checklist();
        correlated.tier = correlated.derived_tier();
        assert_eq!(
            plan_intervention(&correlated),
            Err(InterventionPlanRefusal::TierTooLow {
                tier: CausalTier::Correlated
            })
        );

        // No temporal precedence caps the claim at insufficient.
        let mut late = plausible_claim();
        late.temporally_precedes = false;
        late.tier = late.derived_tier();
        assert_eq!(
            plan_intervention(&late),
            Err(InterventionPlanRefusal::TierTooLow {
                tier: CausalTier::Insufficient
            })
        );
    }

    #[test]
    fn plan_refuses_incomplete_checklist_naming_missing_kinds() {
        let mut claim = plausible_claim();
        claim
            .confounders
            .set(ConfounderKind::Data, ConfounderStatus::Unchecked, None);
        assert_eq!(
            plan_intervention(&claim),
            Err(InterventionPlanRefusal::ChecklistIncomplete {
                missing: vec![ConfounderKind::Data]
            })
        );

        // A bare claim has every required kind unchecked.
        let bare = CausalClaim::new("a1b2c3d", "tests/checkout::test_refund", true);
        match plan_intervention(&bare) {
            Err(InterventionPlanRefusal::ChecklistIncomplete { missing }) => {
                assert_eq!(missing.len(), ConfounderKind::REQUIRED.len());
            }
            other => panic!("expected checklist refusal, got {other:?}"),
        }
    }

    #[test]
    fn plan_refuses_already_decided_claims() {
        let mut supported = plausible_claim();
        assert_eq!(
            supported.apply_intervention(true, true),
            CausalTier::CausationSupported
        );
        assert_eq!(
            plan_intervention(&supported),
            Err(InterventionPlanRefusal::AlreadyTested {
                tier: CausalTier::CausationSupported
            })
        );

        let mut refuted = plausible_claim();
        assert_eq!(refuted.apply_intervention(false, true), CausalTier::Refuted);
        assert_eq!(
            plan_intervention(&refuted),
            Err(InterventionPlanRefusal::AlreadyTested {
                tier: CausalTier::Refuted
            })
        );
    }

    #[test]
    fn plan_recomputes_tier_instead_of_trusting_the_stored_one() {
        // A hand-edited stored tier never unlocks a plan.
        let mut forged = CausalClaim::new("a1b2c3d", "tests/checkout::test_refund", true);
        forged.confounders = checked_checklist();
        forged.tier = CausalTier::PlausiblePath;
        assert_eq!(
            plan_intervention(&forged),
            Err(InterventionPlanRefusal::TierTooLow {
                tier: CausalTier::Correlated
            })
        );
    }

    #[test]
    fn refusal_display_names_the_reason() {
        let tier_refusal = InterventionPlanRefusal::TierTooLow {
            tier: CausalTier::Correlated,
        };
        assert!(tier_refusal.to_string().contains("CORRELATED"));
        assert!(tier_refusal.to_string().contains("PLAUSIBLE-PATH"));

        let checklist_refusal = InterventionPlanRefusal::ChecklistIncomplete {
            missing: vec![ConfounderKind::Data, ConfounderKind::Migration],
        };
        assert!(checklist_refusal.to_string().contains("data"));
        assert!(checklist_refusal.to_string().contains("migration"));

        let tested_refusal = InterventionPlanRefusal::AlreadyTested {
            tier: CausalTier::Refuted,
        };
        assert!(
            tested_refusal
                .to_string()
                .contains("REFUTED-BY-INTERVENTION")
        );
    }

    #[test]
    fn render_single_hop_plan_exactly() {
        let plan = plan_intervention(&plausible_claim()).expect("plausible claim plans");
        let expected = concat!(
            "intervention a1b2c3d\n",
            "revert pricing::apply flip=true\n",
            "placebo placebo:unrelated-to:a1b2c3d flip=false\n",
            "stops: first-flip-decides, placebo-flip-invalidates, no-flip-through-last-step",
        );
        assert_eq!(render_intervention_text(&plan), expected);
    }

    #[test]
    fn render_multi_hop_steps_in_stored_order() {
        let plan = plan_intervention(&multi_hop_claim()).expect("plausible claim plans");
        let expected = concat!(
            "intervention a1b2c3d\n",
            "revert checkout::total flip=true\n",
            "revert cart::add flip=true\n",
            "revert pricing::apply flip=true\n",
            "placebo placebo:unrelated-to:a1b2c3d flip=false\n",
            "stops: first-flip-decides, placebo-flip-invalidates, no-flip-through-last-step",
        );
        assert_eq!(render_intervention_text(&plan), expected);
    }

    #[test]
    fn render_follows_stored_plan_data() {
        let mut plan = plan_intervention(&plausible_claim()).expect("plausible claim plans");
        plan.steps[0].expected_flip = false;
        plan.stop_conditions = vec![StopCondition::NoFlipThroughLastStep];
        let rendered = render_intervention_text(&plan);
        assert!(rendered.contains("revert pricing::apply flip=false\n"));
        assert!(rendered.ends_with("stops: no-flip-through-last-step"));
    }
}
