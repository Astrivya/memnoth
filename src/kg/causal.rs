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
}
