//! Pure core of test-impact prediction: the prediction record, the
//! full-suite fallback verdict, and the shadow-audit accounting.
//!
//! This slice owns no graph traversal, no runner and no execution. It fixes
//! the shapes later slices fill in: what a prediction carries, when it must
//! fall back to the full suite (fail-closed, with the reason named), and
//! how a shadow full-suite run is scored against a stored prediction so a
//! per-repo miss rate can accumulate from receipts alone.
//!
//! Invariants:
//!
//! * `fallback_full_suite` holds exactly when a fallback reason is present.
//!   An empty prediction with no fallback states "none found", never
//!   "none exist" and never a silent full-suite run.
//! * Prediction never executes; this module spawns nothing and knows no
//!   runner command.
//! * All functions are pure: no clocks, no I/O, no iteration-order
//!   dependence (set joins go through sorted, deduplicated keys).

use std::collections::BTreeSet;
use std::fmt;

/// Predictor schema version stamped on every prediction and audit record.
///
/// Bump when the meaning of any field or the miss definition changes, so
/// receipts recorded under different definitions are never aggregated
/// together by mistake.
pub const PREDICTOR_VERSION: u32 = 1;

/// Why a prediction fell back to the full suite instead of trusting its
/// narrow target set.
///
/// The fallback is fail-closed: any of these states widens the run to the
/// full suite (or the configured broad set) with the prediction still
/// shown for the record, and a gate must not pass on the prediction alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FallbackReason {
    /// The subject name matches more than one declaration; candidates were
    /// listed rather than merged into one narrow set.
    Ambiguous,
    /// The graph snapshot predates the current working tree, so the
    /// prediction may not reflect the code being tested.
    Stale,
    /// The weakest hop behind a `breaks` verdict rests on name mention
    /// only, which cannot support a blocking narrow run.
    Lexical,
    /// The subject is too widely depended on for a narrow set to be the
    /// suite a reviewer would trust.
    Wide,
    /// Too large a fraction of predicted files could not be mapped to
    /// enumerable runner targets.
    Unmappable,
}

impl FallbackReason {
    /// The stable label used in receipts and serialised forms.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ambiguous => "ambiguous",
            Self::Stale => "stale",
            Self::Lexical => "lexical",
            Self::Wide => "wide",
            Self::Unmappable => "unmappable",
        }
    }
}

impl fmt::Display for FallbackReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// How a predicted target was matched to the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatchedOn {
    /// Reached through a typed dependency edge.
    Dependent,
    /// Matched by name mention only.
    NameMention,
}

impl MatchedOn {
    /// The stable label used in receipts and serialised forms.
    pub fn label(self) -> &'static str {
        match self {
            Self::Dependent => "dependent",
            Self::NameMention => "name_mention",
        }
    }
}

impl fmt::Display for MatchedOn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Whether the graph resolves this target or only suggests it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PredictionClass {
    /// Every hop behind the prediction is resolved.
    Exact,
    /// At least one hop is name-only or otherwise unresolved.
    Likely,
}

impl PredictionClass {
    /// The stable label used in receipts and serialised forms.
    pub fn label(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Likely => "likely",
        }
    }
}

impl fmt::Display for PredictionClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// The weakest evidence tier behind a prediction.
///
/// Ordered weakest first. A prediction inherits the tier of its weakest
/// hop; a lexical-tier `breaks` verdict forces the full-suite fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PredictionTier {
    /// Name mentions only.
    Lexical,
    /// Syntax-tree edges.
    TreeSitter,
    /// Symbol-server edges.
    Lsp,
}

impl PredictionTier {
    /// The stable label used in receipts and serialised forms.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::TreeSitter => "tree-sitter",
            Self::Lsp => "lsp",
        }
    }

    /// The weaker of two tiers: the tier a joined prediction inherits.
    pub fn weakest(self, other: Self) -> Self {
        self.min(other)
    }
}

impl fmt::Display for PredictionTier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// What the change is expected to do to this target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TargetVerdict {
    /// A signature or deletion change the target depends on: expected to
    /// break compilation or behaviour.
    Breaks,
    /// A body-only change: behaviour may move, so the target should run.
    BehaviourRisk,
    /// A warning-grade association with no expected breakage.
    Warns,
}

impl TargetVerdict {
    /// The stable label used in receipts and serialised forms.
    pub fn label(self) -> &'static str {
        match self {
            Self::Breaks => "breaks",
            Self::BehaviourRisk => "behaviour-risk",
            Self::Warns => "warns",
        }
    }
}

impl fmt::Display for TargetVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// One predicted test target: the unit a runner would be asked to run.
///
/// `file` is the test file the graph matched; `target` is the enumerable
/// runner target inside it when the runner can list one, and `None` when
/// the file stays file-level (counted `unmappable` at the mapping layer,
/// never dropped silently).
#[derive(Debug, Clone, PartialEq)]
pub struct PredictedTarget {
    /// Workspace-relative test file.
    pub file: String,
    /// Runner target within `file`, when enumerable.
    pub target: Option<String>,
    /// How the file was matched to the change.
    pub matched_on: MatchedOn,
    /// Witness hops from the changed symbol to this target, as labels.
    pub via: Vec<String>,
    /// Confidence in `0.0..=1.0`; multiplies down the witness chain.
    pub confidence: f64,
    /// Resolved or merely suggested by the weakest hop.
    pub class: PredictionClass,
    /// Weakest evidence tier behind this prediction.
    pub tier: PredictionTier,
    /// Expected effect of the change on this target.
    pub verdict: TargetVerdict,
}

impl PredictedTarget {
    /// A file-level target with neutral defaults for the remaining fields;
    /// override `matched_on`, `class`, `tier` and `verdict` with struct
    /// update syntax to state what the graph actually established.
    pub fn file_level(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            target: None,
            matched_on: MatchedOn::Dependent,
            via: Vec::new(),
            confidence: 1.0,
            class: PredictionClass::Exact,
            tier: PredictionTier::TreeSitter,
            verdict: TargetVerdict::BehaviourRisk,
        }
    }

    /// A target at `file` naming the enumerable runner target inside it.
    pub fn named(file: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            target: Some(target.into()),
            ..Self::file_level(file)
        }
    }

    /// The opaque join key used to compare predictions against shadow-run
    /// outcomes: the file when file-level, else `file::target`.
    pub fn identity_key(&self) -> String {
        match &self.target {
            Some(target) => format!("{}::{target}", self.file),
            None => self.file.clone(),
        }
    }
}

/// One test-impact prediction: the affected targets, the full-suite
/// fallback verdict, and the predictor version that produced it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImpactPrediction {
    /// Predicted runner targets, in the caller's ranked order. Empty with
    /// `fallback_full_suite == false` means none found, not none exist.
    pub targets: Vec<PredictedTarget>,
    /// True when confidence is insufficient and the full suite must run
    /// (or be offered) instead of the narrow predicted set.
    pub fallback_full_suite: bool,
    /// Why the fallback fired; present exactly when
    /// `fallback_full_suite` holds.
    pub fallback_reason: Option<FallbackReason>,
    /// Schema version of the predictor that produced this record.
    pub predictor_version: u32,
}

impl ImpactPrediction {
    /// A narrow prediction at the current predictor version, no fallback.
    pub fn new(targets: Vec<PredictedTarget>) -> Self {
        Self {
            targets,
            fallback_full_suite: false,
            fallback_reason: None,
            predictor_version: PREDICTOR_VERSION,
        }
    }

    /// A prediction whose narrow set is shown for the record while the
    /// full suite takes over, for the named reason.
    pub fn with_fallback(targets: Vec<PredictedTarget>, reason: FallbackReason) -> Self {
        Self {
            targets,
            fallback_full_suite: true,
            fallback_reason: Some(reason),
            predictor_version: PREDICTOR_VERSION,
        }
    }

    /// The empty, non-fallback prediction: nothing was found.
    pub fn empty() -> Self {
        Self::new(Vec::new())
    }

    /// Whether the full suite must run instead of the predicted set.
    pub fn is_fallback_full_suite(&self) -> bool {
        self.fallback_full_suite
    }

    /// Number of predicted targets.
    pub fn len(&self) -> usize {
        self.targets.len()
    }

    /// Whether no targets were predicted.
    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    /// Re-check the record invariants on a hand-built or deserialised
    /// value: the fallback flag and reason agree, and every target names
    /// a file with a confidence inside `0.0..=1.0`.
    pub fn validate(&self) -> Result<(), ImpactPredictionError> {
        if self.fallback_full_suite != self.fallback_reason.is_some() {
            return Err(ImpactPredictionError::FallbackFlagMismatch {
                fallback_full_suite: self.fallback_full_suite,
                has_reason: self.fallback_reason.is_some(),
            });
        }
        for target in &self.targets {
            if target.file.trim().is_empty() {
                return Err(ImpactPredictionError::EmptyTargetFile);
            }
            if !target.confidence.is_finite() || !(0.0..=1.0).contains(&target.confidence) {
                return Err(ImpactPredictionError::InvalidConfidence {
                    file: target.file.clone(),
                    confidence: target.confidence,
                });
            }
        }
        Ok(())
    }
}

/// Why a prediction or audit record is internally inconsistent.
#[derive(Debug, Clone, PartialEq)]
pub enum ImpactPredictionError {
    /// The fallback flag and the fallback reason disagree.
    FallbackFlagMismatch {
        /// The flag as carried by the record.
        fallback_full_suite: bool,
        /// Whether a reason was also carried.
        has_reason: bool,
    },
    /// A target names no file.
    EmptyTargetFile,
    /// A confidence outside `0.0..=1.0` (or not finite).
    InvalidConfidence {
        /// File carrying the bad confidence.
        file: String,
        /// The confidence as carried by the record.
        confidence: f64,
    },
    /// Misses exceed the shadow-affected total they are counted against.
    MissedExceedsShadow {
        /// Missed count as carried by the record.
        missed: usize,
        /// Shadow-affected total as carried by the record.
        shadow_affected: usize,
    },
    /// Caught exceeds the affected total, or otherwise cannot be the
    /// shadow-affected remainder after misses.
    InconsistentCounts {
        /// Predicted count as carried by the record.
        predicted: usize,
        /// Shadow-affected count as carried by the record.
        shadow_affected: usize,
        /// Caught count as carried by the record.
        caught: usize,
        /// Missed count as carried by the record.
        missed: usize,
    },
}

impl fmt::Display for ImpactPredictionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FallbackFlagMismatch {
                fallback_full_suite,
                has_reason,
            } => write!(
                f,
                "fallback flag ({fallback_full_suite}) and fallback reason (present: \
                 {has_reason}) disagree"
            ),
            Self::EmptyTargetFile => write!(f, "a predicted target names no file"),
            Self::InvalidConfidence { file, confidence } => {
                write!(
                    f,
                    "target '{file}' has confidence {confidence} outside 0.0..=1.0"
                )
            }
            Self::MissedExceedsShadow {
                missed,
                shadow_affected,
            } => write!(
                f,
                "missed {missed} exceeds the shadow-affected total {shadow_affected}"
            ),
            Self::InconsistentCounts {
                predicted,
                shadow_affected,
                caught,
                missed,
            } => write!(
                f,
                "counts do not reconcile: predicted {predicted}, shadow-affected \
                 {shadow_affected}, caught {caught}, missed {missed}"
            ),
        }
    }
}

impl std::error::Error for ImpactPredictionError {}

/// One shadow-audit record: a stored prediction scored against the
/// affected set a full-suite run actually showed.
///
/// A *miss* is a target affected in the shadow run but not predicted.
/// Counts are the receipt-grade record; `missed_targets` carries the keys
/// when the audit joined by name, and stays empty for counts-only records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    /// Targets the prediction named.
    pub predicted: usize,
    /// Targets the shadow full-suite run showed affected.
    pub shadow_affected: usize,
    /// Affected targets the prediction also named.
    pub caught: usize,
    /// Affected targets the prediction missed.
    pub missed: usize,
    /// Join keys of the missed targets, sorted; empty on counts-only
    /// records.
    pub missed_targets: Vec<String>,
    /// Whether the audited prediction fell back to the full suite. A
    /// fallback prediction predicts nothing narrow, so its misses are
    /// read alongside this flag, never silently averaged in.
    pub fallback_full_suite: bool,
    /// Predictor schema version the audited prediction was made under.
    pub predictor_version: u32,
}

impl Default for AuditRecord {
    fn default() -> Self {
        Self {
            predicted: 0,
            shadow_affected: 0,
            caught: 0,
            missed: 0,
            missed_targets: Vec::new(),
            fallback_full_suite: false,
            predictor_version: PREDICTOR_VERSION,
        }
    }
}

impl AuditRecord {
    /// A counts-only record: `caught` is the shadow-affected remainder
    /// after misses. Call [`AuditRecord::validate`] on values assembled
    /// from untrusted parts before trusting the arithmetic.
    pub fn new(predicted: usize, shadow_affected: usize, missed: usize) -> Self {
        Self {
            predicted,
            shadow_affected,
            caught: shadow_affected.saturating_sub(missed),
            missed,
            missed_targets: Vec::new(),
            fallback_full_suite: false,
            predictor_version: PREDICTOR_VERSION,
        }
    }

    /// Score one prediction against the affected keys a shadow full-suite
    /// run showed. Both sides are deduplicated before joining, so a
    /// duplicated key on either side is counted once; misses come out
    /// sorted by key.
    pub fn from_sets<S: AsRef<str>>(predicted: &[S], shadow_affected: &[S]) -> Self {
        let predicted_set: BTreeSet<&str> = predicted.iter().map(|key| key.as_ref()).collect();
        let shadow_set: BTreeSet<&str> = shadow_affected.iter().map(|key| key.as_ref()).collect();
        let missed_targets: Vec<String> = shadow_set
            .difference(&predicted_set)
            .map(|key| (*key).to_string())
            .collect();
        let caught = shadow_set.len() - missed_targets.len();
        Self {
            predicted: predicted_set.len(),
            shadow_affected: shadow_set.len(),
            caught,
            missed: missed_targets.len(),
            missed_targets,
            fallback_full_suite: false,
            predictor_version: PREDICTOR_VERSION,
        }
    }

    /// Score a stored [`ImpactPrediction`] against shadow-run keys,
    /// carrying over its fallback flag and predictor version.
    pub fn from_prediction(prediction: &ImpactPrediction, shadow_affected_keys: &[String]) -> Self {
        let predicted_keys: Vec<String> = prediction
            .targets
            .iter()
            .map(PredictedTarget::identity_key)
            .collect();
        let mut record = Self::from_sets(&predicted_keys, shadow_affected_keys);
        record.fallback_full_suite = prediction.fallback_full_suite;
        record.predictor_version = prediction.predictor_version;
        record
    }

    /// Targets the prediction named.
    pub fn predicted_count(&self) -> usize {
        self.predicted
    }

    /// Targets the shadow run showed affected.
    pub fn shadow_affected_count(&self) -> usize {
        self.shadow_affected
    }

    /// Affected targets the prediction missed.
    pub fn missed_count(&self) -> usize {
        self.missed
    }

    /// This record's miss rate: misses over shadow-affected targets.
    /// `None` when the shadow run affected nothing, where the rate is
    /// undefined rather than zero.
    pub fn miss_rate(&self) -> Option<f64> {
        miss_rate(self.missed, self.shadow_affected)
    }

    /// Re-check the count arithmetic: misses and caught partition the
    /// shadow-affected total, and caught cannot exceed what was
    /// predicted.
    pub fn validate(&self) -> Result<(), ImpactPredictionError> {
        if self.missed > self.shadow_affected {
            return Err(ImpactPredictionError::MissedExceedsShadow {
                missed: self.missed,
                shadow_affected: self.shadow_affected,
            });
        }
        let remainder_ok = self.caught + self.missed == self.shadow_affected;
        if !remainder_ok || self.caught > self.predicted {
            return Err(ImpactPredictionError::InconsistentCounts {
                predicted: self.predicted,
                shadow_affected: self.shadow_affected,
                caught: self.caught,
                missed: self.missed,
            });
        }
        Ok(())
    }
}

/// The miss rate of one shadow comparison: missed over shadow-affected.
///
/// `None` when `shadow_affected` is zero — with nothing affected there is
/// nothing to miss, and reporting `0.0` would fabricate a perfect score.
pub fn miss_rate(missed: usize, shadow_affected: usize) -> Option<f64> {
    if shadow_affected == 0 {
        return None;
    }
    Some(missed as f64 / shadow_affected as f64)
}

/// The rolling miss rate over many audit records: total misses over total
/// shadow-affected targets. `None` when no record affected anything.
pub fn aggregate_miss_rate(records: &[AuditRecord]) -> Option<f64> {
    let missed: usize = records.iter().map(|record| record.missed).sum();
    let shadow_affected: usize = records.iter().map(|record| record.shadow_affected).sum();
    miss_rate(missed, shadow_affected)
}

/// Alias for [`aggregate_miss_rate`] under the name receipts accumulate
/// by: the per-repo rolling rate over its audit history.
pub fn rolling_miss_rate(records: &[AuditRecord]) -> Option<f64> {
    aggregate_miss_rate(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(file: &str, tier: PredictionTier) -> PredictedTarget {
        PredictedTarget {
            tier,
            ..PredictedTarget::file_level(file)
        }
    }

    #[test]
    fn new_prediction_carries_current_version_and_no_fallback() {
        let prediction = ImpactPrediction::new(vec![
            target("tests/a.rs", PredictionTier::TreeSitter),
            PredictedTarget::named("tests/b.rs", "b::escapes"),
        ]);
        assert_eq!(prediction.predictor_version, PREDICTOR_VERSION);
        assert!(!prediction.fallback_full_suite);
        assert!(!prediction.is_fallback_full_suite());
        assert_eq!(prediction.fallback_reason, None);
        assert_eq!(prediction.len(), 2);
        assert!(!prediction.is_empty());
        assert!(prediction.validate().is_ok());
        // The named target joins audits by file and target; the
        // file-level one by file alone.
        assert_eq!(
            prediction.targets[1].identity_key(),
            "tests/b.rs::b::escapes"
        );
        assert_eq!(prediction.targets[0].identity_key(), "tests/a.rs");
    }

    #[test]
    fn every_fallback_reason_sets_flag_reason_and_label() {
        let cases = [
            (FallbackReason::Ambiguous, "ambiguous"),
            (FallbackReason::Stale, "stale"),
            (FallbackReason::Lexical, "lexical"),
            (FallbackReason::Wide, "wide"),
            (FallbackReason::Unmappable, "unmappable"),
        ];
        for (reason, label) in cases {
            let prediction = ImpactPrediction::with_fallback(
                vec![target("tests/a.rs", PredictionTier::Lexical)],
                reason,
            );
            assert!(prediction.fallback_full_suite, "{label}");
            assert_eq!(prediction.fallback_reason, Some(reason), "{label}");
            assert_eq!(reason.label(), label);
            assert_eq!(reason.to_string(), label);
            // The narrow set is still shown for the record.
            assert_eq!(prediction.len(), 1, "{label}");
            assert!(prediction.validate().is_ok(), "{label}");
        }
    }

    #[test]
    fn empty_prediction_is_none_found_not_a_fallback() {
        let prediction = ImpactPrediction::empty();
        assert!(prediction.is_empty());
        assert!(!prediction.fallback_full_suite);
        assert_eq!(prediction.fallback_reason, None);
        assert!(prediction.validate().is_ok());
    }

    #[test]
    fn validate_rejects_flag_reason_disagreement_and_bad_targets() {
        // Flag without a reason.
        let flag_only = ImpactPrediction {
            fallback_full_suite: true,
            fallback_reason: None,
            ..ImpactPrediction::empty()
        };
        assert!(matches!(
            flag_only.validate(),
            Err(ImpactPredictionError::FallbackFlagMismatch {
                fallback_full_suite: true,
                has_reason: false,
            })
        ));

        // Reason without the flag.
        let reason_only = ImpactPrediction {
            fallback_full_suite: false,
            fallback_reason: Some(FallbackReason::Stale),
            ..ImpactPrediction::empty()
        };
        assert!(matches!(
            reason_only.validate(),
            Err(ImpactPredictionError::FallbackFlagMismatch {
                fallback_full_suite: false,
                has_reason: true,
            })
        ));

        // Confidence outside the unit interval, and NaN.
        for confidence in [1.5, -0.25, f64::NAN, f64::INFINITY] {
            let mut bad = target("tests/a.rs", PredictionTier::Lexical);
            bad.confidence = confidence;
            let prediction = ImpactPrediction::new(vec![bad]);
            assert!(
                matches!(
                    prediction.validate(),
                    Err(ImpactPredictionError::InvalidConfidence { .. })
                ),
                "confidence {confidence}"
            );
        }

        // Boundary confidences are legal.
        for confidence in [0.0, 0.5, 1.0] {
            let mut ok = target("tests/a.rs", PredictionTier::Lexical);
            ok.confidence = confidence;
            assert!(ImpactPrediction::new(vec![ok]).validate().is_ok());
        }

        // A target naming no file.
        let prediction = ImpactPrediction::new(vec![target("   ", PredictionTier::Lexical)]);
        assert_eq!(
            prediction.validate(),
            Err(ImpactPredictionError::EmptyTargetFile)
        );
    }

    #[test]
    fn tier_orders_weakest_first_and_labels_are_stable() {
        assert!(PredictionTier::Lexical < PredictionTier::TreeSitter);
        assert!(PredictionTier::TreeSitter < PredictionTier::Lsp);
        assert_eq!(
            PredictionTier::Lexical.weakest(PredictionTier::Lsp),
            PredictionTier::Lexical
        );
        assert_eq!(
            PredictionTier::TreeSitter.weakest(PredictionTier::Lsp),
            PredictionTier::TreeSitter
        );
        assert_eq!(PredictionTier::Lexical.label(), "lexical");
        assert_eq!(PredictionTier::TreeSitter.label(), "tree-sitter");
        assert_eq!(PredictionTier::Lsp.label(), "lsp");

        assert_eq!(MatchedOn::Dependent.label(), "dependent");
        assert_eq!(MatchedOn::NameMention.label(), "name_mention");
        assert_eq!(PredictionClass::Exact.label(), "exact");
        assert_eq!(PredictionClass::Likely.label(), "likely");
        assert_eq!(TargetVerdict::Breaks.label(), "breaks");
        assert_eq!(TargetVerdict::BehaviourRisk.label(), "behaviour-risk");
        assert_eq!(TargetVerdict::Warns.label(), "warns");
    }

    #[test]
    fn miss_rate_is_undefined_when_nothing_was_affected() {
        assert_eq!(miss_rate(0, 0), None);
        assert_eq!(miss_rate(3, 0), None);
        assert_eq!(miss_rate(0, 4), Some(0.0));
        assert_eq!(miss_rate(1, 4), Some(0.25));
        assert_eq!(miss_rate(4, 4), Some(1.0));
        assert_eq!(miss_rate(1, 3), Some(1.0 / 3.0));
    }

    #[test]
    fn from_sets_deduplicates_and_names_the_misses_sorted() {
        // Duplicates on both sides join once; input order cannot leak.
        let record = AuditRecord::from_sets(
            &["tests/b.rs", "tests/a.rs", "tests/a.rs", "tests/extra.rs"],
            &["tests/c.rs", "tests/a.rs", "tests/c.rs", "tests/b.rs"],
        );
        assert_eq!(record.predicted, 3);
        assert_eq!(record.shadow_affected, 3);
        assert_eq!(record.caught, 2);
        assert_eq!(record.missed, 1);
        assert_eq!(record.missed_targets, ["tests/c.rs"]);
        assert_eq!(record.predictor_version, PREDICTOR_VERSION);
        assert!(!record.fallback_full_suite);
        assert_eq!(record.miss_rate(), Some(1.0 / 3.0));
        assert!(record.validate().is_ok());
    }

    #[test]
    fn from_prediction_carries_fallback_and_version_into_the_audit() {
        let prediction = ImpactPrediction::with_fallback(
            vec![PredictedTarget::named("tests/a.rs", "a::escapes")],
            FallbackReason::Wide,
        );
        let record = AuditRecord::from_prediction(
            &prediction,
            &[
                "tests/a.rs::a::escapes".to_string(),
                "tests/z.rs".to_string(),
            ],
        );
        assert_eq!(record.predicted, 1);
        assert_eq!(record.shadow_affected, 2);
        assert_eq!(record.caught, 1);
        assert_eq!(record.missed, 1);
        assert_eq!(record.missed_targets, ["tests/z.rs"]);
        assert!(record.fallback_full_suite);
        assert_eq!(record.predictor_version, prediction.predictor_version);
        assert!(record.validate().is_ok());
    }

    #[test]
    fn counts_only_records_validate_and_aggregate() {
        let perfect = AuditRecord::new(10, 4, 0);
        let sloppy = AuditRecord::new(5, 4, 1);
        assert_eq!(perfect.caught, 4);
        assert_eq!(sloppy.caught, 3);
        assert!(perfect.validate().is_ok());
        assert!(sloppy.validate().is_ok());
        assert!(perfect.missed_targets.is_empty());

        // Rolling rate pools misses and affected totals, it does not
        // average the per-record rates.
        let records = vec![perfect, sloppy];
        assert_eq!(aggregate_miss_rate(&records), Some(1.0 / 8.0));
        assert_eq!(rolling_miss_rate(&records), Some(1.0 / 8.0));

        // No affected targets anywhere: undefined, not zero.
        assert_eq!(aggregate_miss_rate(&[]), None);
        assert_eq!(aggregate_miss_rate(&[AuditRecord::default()]), None);
        assert_eq!(AuditRecord::default().miss_rate(), None);
    }

    #[test]
    fn validate_rejects_counts_that_cannot_reconcile() {
        // Misses beyond the affected total.
        let record = AuditRecord {
            missed: 5,
            ..AuditRecord::new(1, 4, 0)
        };
        assert!(matches!(
            record.validate(),
            Err(ImpactPredictionError::MissedExceedsShadow {
                missed: 5,
                shadow_affected: 4,
            })
        ));

        // Caught plus missed short of the shadow-affected total.
        let record = AuditRecord {
            missed: 1,
            caught: 1,
            ..AuditRecord::new(9, 4, 0)
        };
        assert!(matches!(
            record.validate(),
            Err(ImpactPredictionError::InconsistentCounts { .. })
        ));

        // Caught beyond what was ever predicted.
        let record = AuditRecord {
            predicted: 1,
            caught: 4,
            missed: 0,
            ..AuditRecord::new(1, 4, 0)
        };
        assert!(matches!(
            record.validate(),
            Err(ImpactPredictionError::InconsistentCounts { .. })
        ));
    }
}
