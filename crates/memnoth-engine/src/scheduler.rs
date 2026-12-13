//! Scheduled consolidation policy and planning.
//!
//! This module is the pure core of the consolidation scheduler: a
//! declarative [`ConsolidationPolicy`] (scope, cadence, watermark,
//! eligible detector kinds, autonomy) and [`plan_consolidation`], which
//! turns a policy plus candidate metadata into a [`ConsolidationPlan`].
//!
//! The planner decides *whether* and *how much* may run; it applies
//! nothing. It reads no clock, opens no store, and mutates no input, so
//! the same policy and candidates always produce the same plan. Applying
//! a plan (enqueueing proposals, running detectors) belongs to a later
//! slice that wires this module to the store.
//!
//! Two rules are enforced here, at the type and validation layer:
//!
//! * **Scope ceiling.** Wider scopes never auto-apply. A policy for the
//!   `team` or `org` scope that asks for auto-apply-deterministic
//!   resolves to propose-only (see
//!   [`ConsolidationPolicy::resolved_autonomy`]); the clamp is explicit,
//!   never silent.
//! * **Inexpressible actions.** Purge-like and promotion-like actions
//!   have no variant in [`ConsolidationKind`] and are rejected at the
//!   parsing boundary as [`ConsolidationPolicyError::InexpressibleKind`].
//!   A policy may schedule the listed detectors; it cannot express
//!   deletion or scope promotion at all.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

/// Maximum candidates selected for one run. Mirrors the consolidation
/// runner's batch bound (`CONSOLIDATION_BATCH_LIMIT`): one plan never
/// selects more than one runner batch.
pub const MAX_CANDIDATES_PER_RUN: usize = 50;

/// Maximum candidates selected for one detector kind in one run.
/// Mirrors the runner's per-call total candidate cap.
pub const MAX_CANDIDATES_PER_KIND: usize = 40;

/// Maximum candidates selected for one endpoint in one run. Mirrors the
/// runner's same-endpoint candidate cap.
pub const MAX_CANDIDATES_PER_ENDPOINT: usize = 30;

/// The scope a consolidation policy applies to, narrowest to widest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsolidationScope {
    /// A single user's vault.
    Personal,
    /// A repository/project vault.
    Project,
    /// A team's shared vault.
    Team,
    /// An organisation-wide vault.
    Org,
}

impl ConsolidationScope {
    /// Stable string form (`personal`, `project`, `team`, `org`).
    pub fn as_str(self) -> &'static str {
        match self {
            ConsolidationScope::Personal => "personal",
            ConsolidationScope::Project => "project",
            ConsolidationScope::Team => "team",
            ConsolidationScope::Org => "org",
        }
    }

    /// Parse a scope from its stable string form. `organisation` and
    /// `organization` are accepted as aliases for `org`.
    pub fn parse(value: &str) -> Result<Self, ConsolidationPolicyError> {
        match value.trim().to_ascii_lowercase().as_str() {
            "personal" => Ok(ConsolidationScope::Personal),
            "project" => Ok(ConsolidationScope::Project),
            "team" => Ok(ConsolidationScope::Team),
            "org" | "organisation" | "organization" => Ok(ConsolidationScope::Org),
            other => Err(ConsolidationPolicyError::UnknownScope(other.to_string())),
        }
    }

    /// Whether this scope may ever auto-apply deterministic actions.
    /// `team` and `org` scopes may not: their ceiling is propose-only.
    pub fn allows_auto_apply(self) -> bool {
        matches!(
            self,
            ConsolidationScope::Personal | ConsolidationScope::Project
        )
    }

    /// The strongest autonomy this scope may resolve to.
    pub fn autonomy_ceiling(self) -> ConsolidationAutonomy {
        if self.allows_auto_apply() {
            ConsolidationAutonomy::AutoApplyDeterministic
        } else {
            ConsolidationAutonomy::ProposeOnly
        }
    }
}

/// How much a consolidation run may do without a human deciding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsolidationAutonomy {
    /// Apply only reversible deterministic actions, each journalled.
    /// Resolves to propose-only at `team`/`org` scope (see
    /// [`ConsolidationScope::autonomy_ceiling`]).
    AutoApplyDeterministic,
    /// Enqueue proposals for a human to accept or decline; apply nothing.
    ProposeOnly,
}

impl ConsolidationAutonomy {
    /// Stable string form (`auto_apply_deterministic`, `propose_only`).
    pub fn as_str(self) -> &'static str {
        match self {
            ConsolidationAutonomy::AutoApplyDeterministic => "auto_apply_deterministic",
            ConsolidationAutonomy::ProposeOnly => "propose_only",
        }
    }

    /// Parse an autonomy from a string form. Accepts the stable forms
    /// plus `auto_deterministic`, `auto-apply-deterministic`, `propose`,
    /// and `propose-only`.
    pub fn parse(value: &str) -> Result<Self, ConsolidationPolicyError> {
        let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "auto_apply_deterministic" | "auto_deterministic" => {
                Ok(ConsolidationAutonomy::AutoApplyDeterministic)
            }
            "propose_only" | "propose" => Ok(ConsolidationAutonomy::ProposeOnly),
            _ => Err(ConsolidationPolicyError::UnknownAutonomy(
                value.trim().to_string(),
            )),
        }
    }

    /// Whether this tier applies actions itself (rather than proposing).
    pub fn allows_auto_apply(self) -> bool {
        matches!(self, ConsolidationAutonomy::AutoApplyDeterministic)
    }
}

/// When a scope's consolidation may run. Scheduling itself (OS timers,
/// session-start probes) is a later slice; this type only carries the
/// cadence a policy declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsolidationCadence {
    /// No automatic cadence; runs only when explicitly invoked.
    Manual,
    /// Run on an interval of this many milliseconds. Must be positive
    /// (see [`ConsolidationCadence::validate`]).
    IntervalMs(i64),
}

impl ConsolidationCadence {
    /// Stable kind name (`manual` or `interval`).
    pub fn kind_str(self) -> &'static str {
        match self {
            ConsolidationCadence::Manual => "manual",
            ConsolidationCadence::IntervalMs(_) => "interval",
        }
    }

    /// The interval in milliseconds, or `None` for a manual cadence.
    pub fn interval_ms(self) -> Option<i64> {
        match self {
            ConsolidationCadence::Manual => None,
            ConsolidationCadence::IntervalMs(ms) => Some(ms),
        }
    }

    /// Validate the cadence: an interval must be positive.
    pub fn validate(self) -> Result<(), ConsolidationPolicyError> {
        match self {
            ConsolidationCadence::Manual => Ok(()),
            ConsolidationCadence::IntervalMs(interval_ms) if interval_ms > 0 => Ok(()),
            ConsolidationCadence::IntervalMs(interval_ms) => {
                Err(ConsolidationPolicyError::NonPositiveInterval { interval_ms })
            }
        }
    }
}

/// One detector/action kind a consolidation policy may schedule.
///
/// There is deliberately no purge, prune, delete, or scope-promotion
/// variant: those actions are not expressible in a policy. Use
/// [`ConsolidationKind::parse`] at any string boundary (config files,
/// CLI flags); it rejects such names with
/// [`ConsolidationPolicyError::InexpressibleKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsolidationKind {
    /// Merge exact duplicates (content-hash join).
    DedupeMerge,
    /// Re-check evidence anchors for anchored facts.
    VerifyExpiry,
    /// Demote below-floor retention candidates (soft, reversible).
    DecayDemote,
    /// Scan for contradicting pairs.
    ContradictionScan,
    /// Sweep for stale decisions past their review point.
    StaleDecisionSweep,
    /// Propose a synthesized reflection over clustered facts.
    ReflectionPropose,
    /// Report taxonomy drift (names/kinds no longer matching usage).
    TaxonomyDrift,
}

impl ConsolidationKind {
    /// Every kind, in declaration order.
    pub const ALL: &'static [ConsolidationKind] = &[
        ConsolidationKind::DedupeMerge,
        ConsolidationKind::VerifyExpiry,
        ConsolidationKind::DecayDemote,
        ConsolidationKind::ContradictionScan,
        ConsolidationKind::StaleDecisionSweep,
        ConsolidationKind::ReflectionPropose,
        ConsolidationKind::TaxonomyDrift,
    ];

    /// Stable string form (for example `dedupe_merge`).
    pub fn as_str(self) -> &'static str {
        match self {
            ConsolidationKind::DedupeMerge => "dedupe_merge",
            ConsolidationKind::VerifyExpiry => "verify_expiry",
            ConsolidationKind::DecayDemote => "decay_demote",
            ConsolidationKind::ContradictionScan => "contradiction_scan",
            ConsolidationKind::StaleDecisionSweep => "stale_decision_sweep",
            ConsolidationKind::ReflectionPropose => "reflection_propose",
            ConsolidationKind::TaxonomyDrift => "taxonomy_drift",
        }
    }

    /// Parse a kind from its stable string form (hyphens are accepted
    /// and treated as underscores).
    ///
    /// Purge-like and promotion-like names are rejected as
    /// [`ConsolidationPolicyError::InexpressibleKind`]; any other
    /// unrecognised name is [`ConsolidationPolicyError::UnknownKind`].
    pub fn parse(value: &str) -> Result<Self, ConsolidationPolicyError> {
        let normalized = value.trim().to_ascii_lowercase().replace('-', "_");
        if is_inexpressible_kind(&normalized) {
            return Err(ConsolidationPolicyError::InexpressibleKind(normalized));
        }
        for kind in ConsolidationKind::ALL {
            if kind.as_str() == normalized {
                return Ok(*kind);
            }
        }
        Err(ConsolidationPolicyError::UnknownKind(normalized))
    }
}

/// Whether a normalised kind name names an action a policy may never
/// express: purge-like destruction or scope promotion.
fn is_inexpressible_kind(normalized: &str) -> bool {
    normalized == "prune"
        || normalized == "pruning"
        || normalized == "delete"
        || normalized == "deletion"
        || normalized.contains("purge")
        || normalized.contains("promot")
}

/// Why a consolidation policy (or a value parsed into one) is invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsolidationPolicyError {
    /// An interval cadence must be a positive number of milliseconds.
    NonPositiveInterval {
        /// The offending interval, in milliseconds.
        interval_ms: i64,
    },
    /// The consolidation watermark must not be negative.
    NegativeWatermark {
        /// The offending watermark, in milliseconds.
        watermark_ms: i64,
    },
    /// The name asks for an action a policy cannot express (purge-like
    /// destruction or scope promotion).
    InexpressibleKind(String),
    /// The name is not a recognised consolidation kind.
    UnknownKind(String),
    /// The name is not a recognised consolidation scope.
    UnknownScope(String),
    /// The name is not a recognised consolidation autonomy.
    UnknownAutonomy(String),
}

impl fmt::Display for ConsolidationPolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConsolidationPolicyError::NonPositiveInterval { interval_ms } => write!(
                f,
                "consolidation interval must be positive, got {interval_ms}ms"
            ),
            ConsolidationPolicyError::NegativeWatermark { watermark_ms } => write!(
                f,
                "consolidation watermark must not be negative, got {watermark_ms}"
            ),
            ConsolidationPolicyError::InexpressibleKind(name) => write!(
                f,
                "consolidation kind '{name}' is not expressible in a policy \
                 (purge and scope promotion are human-only actions)"
            ),
            ConsolidationPolicyError::UnknownKind(name) => {
                write!(f, "unknown consolidation kind '{name}'")
            }
            ConsolidationPolicyError::UnknownScope(name) => {
                write!(f, "unknown consolidation scope '{name}'")
            }
            ConsolidationPolicyError::UnknownAutonomy(name) => {
                write!(f, "unknown consolidation autonomy '{name}'")
            }
        }
    }
}

impl std::error::Error for ConsolidationPolicyError {}

/// The declarative consolidation policy for one scope.
///
/// Construct via [`ConsolidationPolicy::new`] (validating, deduplicating
/// the eligible kinds) or as a struct literal followed by
/// [`ConsolidationPolicy::validate`]. An empty `eligible_kinds` is
/// valid and fail-closed: the scope schedules nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationPolicy {
    /// The scope this policy applies to.
    pub scope: ConsolidationScope,
    /// When runs for this scope may happen.
    pub cadence: ConsolidationCadence,
    /// Runner watermark in milliseconds: a candidate is behind the
    /// watermark when it was never consolidated or was consolidated
    /// strictly before this mark (the store's stale-verify rule).
    pub watermark_ms: i64,
    /// Detector kinds this policy schedules. Candidates of any other
    /// kind are not eligible and are not planned.
    pub eligible_kinds: Vec<ConsolidationKind>,
    /// What a run may do. At `team`/`org` scope this is clamped to
    /// propose-only when resolved (see
    /// [`ConsolidationPolicy::resolved_autonomy`]).
    pub autonomy: ConsolidationAutonomy,
}

impl Default for ConsolidationPolicy {
    fn default() -> Self {
        Self {
            scope: ConsolidationScope::Personal,
            cadence: ConsolidationCadence::Manual,
            watermark_ms: 0,
            eligible_kinds: ConsolidationKind::ALL.to_vec(),
            autonomy: ConsolidationAutonomy::ProposeOnly,
        }
    }
}

impl ConsolidationPolicy {
    /// Build a validated policy. Duplicate eligible kinds are removed,
    /// keeping first occurrence order.
    pub fn new(
        scope: ConsolidationScope,
        cadence: ConsolidationCadence,
        watermark_ms: i64,
        eligible_kinds: Vec<ConsolidationKind>,
        autonomy: ConsolidationAutonomy,
    ) -> Result<Self, ConsolidationPolicyError> {
        let mut seen = BTreeSet::new();
        let mut deduped = Vec::with_capacity(eligible_kinds.len());
        for kind in eligible_kinds {
            if seen.insert(kind) {
                deduped.push(kind);
            }
        }
        let policy = Self {
            scope,
            cadence,
            watermark_ms,
            eligible_kinds: deduped,
            autonomy,
        };
        policy.validate()?;
        Ok(policy)
    }

    /// Validate this policy: cadence interval positive, watermark
    /// non-negative. Scope/autonomy/kind legality is structural (see
    /// the module docs); the autonomy ceiling is applied at resolve
    /// time, not rejected here.
    pub fn validate(&self) -> Result<(), ConsolidationPolicyError> {
        self.cadence.validate()?;
        if self.watermark_ms < 0 {
            return Err(ConsolidationPolicyError::NegativeWatermark {
                watermark_ms: self.watermark_ms,
            });
        }
        Ok(())
    }

    /// The autonomy this policy effectively has after the scope
    /// ceiling is applied: `team` and `org` policies requesting
    /// auto-apply-deterministic resolve to propose-only. This is pure;
    /// the stored field is unchanged (see
    /// [`ConsolidationPolicy::clamp_to_scope_ceiling`] to rewrite it).
    pub fn resolved_autonomy(&self) -> ConsolidationAutonomy {
        if self.autonomy.allows_auto_apply() && !self.scope.allows_auto_apply() {
            ConsolidationAutonomy::ProposeOnly
        } else {
            self.autonomy
        }
    }

    /// Rewrite `autonomy` to its scope-ceilinged value. Returns `true`
    /// when a clamp was applied, so callers can name it in status
    /// output instead of clamping silently.
    pub fn clamp_to_scope_ceiling(&mut self) -> bool {
        let resolved = self.resolved_autonomy();
        let clamped = resolved != self.autonomy;
        self.autonomy = resolved;
        clamped
    }

    /// Whether a run under this policy may auto-apply: the requested
    /// autonomy allows it and the scope ceiling permits it.
    pub fn allows_auto_apply(&self) -> bool {
        self.resolved_autonomy().allows_auto_apply()
    }
}

/// Metadata about one consolidation candidate: everything the planner
/// needs, and nothing the planner must open a store to read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationCandidate {
    /// Candidate id (entity/observation id, owned by the caller).
    pub id: i64,
    /// The detector kind that produced this candidate.
    pub kind: ConsolidationKind,
    /// Endpoint the candidate belongs to (for example an entity kind);
    /// the per-endpoint cap counts candidates sharing this value.
    pub endpoint: String,
    /// When the candidate was last consolidated, in milliseconds;
    /// `None` when it never has been.
    pub consolidated_at_ms: Option<i64>,
}

impl ConsolidationCandidate {
    /// Build candidate metadata.
    pub fn new(
        id: i64,
        kind: ConsolidationKind,
        endpoint: impl Into<String>,
        consolidated_at_ms: Option<i64>,
    ) -> Self {
        Self {
            id,
            kind,
            endpoint: endpoint.into(),
            consolidated_at_ms,
        }
    }

    /// Whether this candidate is behind `watermark_ms`: never
    /// consolidated, or consolidated strictly before the mark. A
    /// candidate consolidated exactly at the watermark is current.
    pub fn is_behind_watermark(&self, watermark_ms: i64) -> bool {
        self.consolidated_at_ms.is_none_or(|t| t < watermark_ms)
    }
}

/// The result of planning one run: which candidates are selected, and
/// which eligible ones were deferred by the caps. Deferred ids are
/// listed, never silently dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsolidationPlan {
    /// Scope the plan was computed for.
    pub scope: ConsolidationScope,
    /// Autonomy after the scope ceiling is applied.
    pub autonomy: ConsolidationAutonomy,
    /// Cadence declared by the policy the plan was computed from.
    pub cadence: ConsolidationCadence,
    /// Watermark the eligibility check ran against, in milliseconds.
    pub watermark_ms: i64,
    /// Selected candidate ids, ascending. Bounded by
    /// [`MAX_CANDIDATES_PER_RUN`], [`MAX_CANDIDATES_PER_KIND`], and
    /// [`MAX_CANDIDATES_PER_ENDPOINT`].
    pub eligible_ids: Vec<i64>,
    /// Eligible candidate ids (behind the watermark, kind allowed)
    /// that the caps pushed past this run, ascending. They remain
    /// eligible for the next run.
    pub deferred_ids: Vec<i64>,
}

impl ConsolidationPlan {
    /// How many candidates this run would take.
    pub fn selected_count(&self) -> usize {
        self.eligible_ids.len()
    }

    /// How many eligible candidates this run would defer.
    pub fn deferred_count(&self) -> usize {
        self.deferred_ids.len()
    }
}

/// Plan one consolidation run. Pure: same inputs, same plan.
///
/// A candidate is eligible when its kind is in
/// `policy.eligible_kinds` and it is behind `policy.watermark_ms`
/// (never consolidated, or consolidated strictly before the mark).
/// Eligible candidates are considered in ascending id order (the
/// runner's oldest-first batch order) and selected subject to
/// [`MAX_CANDIDATES_PER_RUN`] overall, [`MAX_CANDIDATES_PER_KIND`] per
/// detector kind, and [`MAX_CANDIDATES_PER_ENDPOINT`] per endpoint.
/// Eligible candidates over a cap are reported in
/// [`ConsolidationPlan::deferred_ids`]. Duplicate candidate ids keep
/// only their first occurrence. The plan's autonomy is the policy's
/// resolved (ceiling-clamped) autonomy; `policy` itself is unchanged.
pub fn plan_consolidation(
    policy: &ConsolidationPolicy,
    candidates_metadata: &[ConsolidationCandidate],
) -> Result<ConsolidationPlan, ConsolidationPolicyError> {
    policy.validate()?;

    let eligible_kinds: BTreeSet<ConsolidationKind> =
        policy.eligible_kinds.iter().copied().collect();

    let mut pool: Vec<&ConsolidationCandidate> = candidates_metadata
        .iter()
        .filter(|c| eligible_kinds.contains(&c.kind) && c.is_behind_watermark(policy.watermark_ms))
        .collect();
    pool.sort_by_key(|c| c.id);

    let mut seen_ids = BTreeSet::new();
    pool.retain(|c| seen_ids.insert(c.id));

    let mut eligible_ids = Vec::new();
    let mut deferred_ids = Vec::new();
    let mut per_kind: BTreeMap<ConsolidationKind, usize> = BTreeMap::new();
    let mut per_endpoint: BTreeMap<&str, usize> = BTreeMap::new();

    for candidate in pool {
        let kind_count = per_kind.entry(candidate.kind).or_insert(0);
        let endpoint_count = per_endpoint.entry(candidate.endpoint.as_str()).or_insert(0);
        if eligible_ids.len() >= MAX_CANDIDATES_PER_RUN
            || *kind_count >= MAX_CANDIDATES_PER_KIND
            || *endpoint_count >= MAX_CANDIDATES_PER_ENDPOINT
        {
            deferred_ids.push(candidate.id);
            continue;
        }
        *kind_count += 1;
        *endpoint_count += 1;
        eligible_ids.push(candidate.id);
    }

    Ok(ConsolidationPlan {
        scope: policy.scope,
        autonomy: policy.resolved_autonomy(),
        cadence: policy.cadence,
        watermark_ms: policy.watermark_ms,
        eligible_ids,
        deferred_ids,
    })
}

/// Render a list of scheduled items as a stable, line-oriented string.
///
/// The first line is `scheduled=<n>` with the item count; each item then
/// follows on its own line in input order. An empty list renders as just
/// `scheduled=0`. Pure: no clock, no store, and the input is left untouched.
pub fn render_schedule(items: &[String]) -> String {
    let mut out = format!("scheduled={}", items.len());
    for item in items {
        out.push('\n');
        out.push_str(item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(scope: ConsolidationScope, autonomy: ConsolidationAutonomy) -> ConsolidationPolicy {
        ConsolidationPolicy::new(
            scope,
            ConsolidationCadence::Manual,
            1_000,
            ConsolidationKind::ALL.to_vec(),
            autonomy,
        )
        .unwrap()
    }

    fn candidate(
        id: i64,
        kind: ConsolidationKind,
        endpoint: &str,
        consolidated_at_ms: Option<i64>,
    ) -> ConsolidationCandidate {
        ConsolidationCandidate::new(id, kind, endpoint, consolidated_at_ms)
    }

    #[test]
    fn scope_strings_round_trip() {
        for scope in [
            ConsolidationScope::Personal,
            ConsolidationScope::Project,
            ConsolidationScope::Team,
            ConsolidationScope::Org,
        ] {
            assert_eq!(ConsolidationScope::parse(scope.as_str()).unwrap(), scope);
        }
        assert_eq!(
            ConsolidationScope::parse("organisation").unwrap(),
            ConsolidationScope::Org
        );
        assert_eq!(
            ConsolidationScope::parse(" Organization ").unwrap(),
            ConsolidationScope::Org
        );
        assert!(matches!(
            ConsolidationScope::parse("universe"),
            Err(ConsolidationPolicyError::UnknownScope(_))
        ));
    }

    #[test]
    fn team_and_org_clamp_to_propose_only() {
        for scope in [ConsolidationScope::Team, ConsolidationScope::Org] {
            let p = policy(scope, ConsolidationAutonomy::AutoApplyDeterministic);
            assert_eq!(p.resolved_autonomy(), ConsolidationAutonomy::ProposeOnly);
            assert!(!p.allows_auto_apply());
            // Resolving is pure: the stored request is untouched.
            assert_eq!(p.autonomy, ConsolidationAutonomy::AutoApplyDeterministic);
        }
        // Narrower scopes keep an explicit auto-apply opt-in.
        for scope in [ConsolidationScope::Personal, ConsolidationScope::Project] {
            let p = policy(scope, ConsolidationAutonomy::AutoApplyDeterministic);
            assert_eq!(
                p.resolved_autonomy(),
                ConsolidationAutonomy::AutoApplyDeterministic
            );
            assert!(p.allows_auto_apply());
        }
        // Propose-only is never widened by a narrower scope.
        let p = policy(
            ConsolidationScope::Personal,
            ConsolidationAutonomy::ProposeOnly,
        );
        assert_eq!(p.resolved_autonomy(), ConsolidationAutonomy::ProposeOnly);
    }

    #[test]
    fn clamp_to_scope_ceiling_rewrites_and_reports() {
        let mut team = policy(
            ConsolidationScope::Team,
            ConsolidationAutonomy::AutoApplyDeterministic,
        );
        assert!(team.clamp_to_scope_ceiling());
        assert_eq!(team.autonomy, ConsolidationAutonomy::ProposeOnly);
        assert!(!team.clamp_to_scope_ceiling());

        let mut personal = policy(
            ConsolidationScope::Personal,
            ConsolidationAutonomy::AutoApplyDeterministic,
        );
        assert!(!personal.clamp_to_scope_ceiling());
        assert_eq!(
            personal.autonomy,
            ConsolidationAutonomy::AutoApplyDeterministic
        );
    }

    #[test]
    fn autonomy_parse_accepts_aliases_and_rejects_unknown() {
        for value in [
            "auto_apply_deterministic",
            "auto_deterministic",
            "auto-apply-deterministic",
        ] {
            assert_eq!(
                ConsolidationAutonomy::parse(value).unwrap(),
                ConsolidationAutonomy::AutoApplyDeterministic
            );
        }
        for value in ["propose_only", "propose", "propose-only"] {
            assert_eq!(
                ConsolidationAutonomy::parse(value).unwrap(),
                ConsolidationAutonomy::ProposeOnly
            );
        }
        assert!(matches!(
            ConsolidationAutonomy::parse("auto"),
            Err(ConsolidationPolicyError::UnknownAutonomy(_))
        ));
    }

    #[test]
    fn non_positive_interval_is_rejected() {
        for interval_ms in [0, -1, -86_400_000] {
            let cadence = ConsolidationCadence::IntervalMs(interval_ms);
            assert_eq!(
                cadence.validate(),
                Err(ConsolidationPolicyError::NonPositiveInterval { interval_ms })
            );
            assert!(
                ConsolidationPolicy::new(
                    ConsolidationScope::Personal,
                    cadence,
                    0,
                    vec![ConsolidationKind::DedupeMerge],
                    ConsolidationAutonomy::ProposeOnly,
                )
                .is_err()
            );
        }
        assert!(ConsolidationCadence::Manual.validate().is_ok());
        assert!(ConsolidationCadence::IntervalMs(60_000).validate().is_ok());
        assert_eq!(ConsolidationCadence::Manual.kind_str(), "manual");
        assert_eq!(
            ConsolidationCadence::IntervalMs(60_000).kind_str(),
            "interval"
        );
        assert_eq!(ConsolidationCadence::Manual.interval_ms(), None);
        assert_eq!(
            ConsolidationCadence::IntervalMs(60_000).interval_ms(),
            Some(60_000)
        );
    }

    #[test]
    fn negative_watermark_is_rejected() {
        assert!(matches!(
            ConsolidationPolicy::new(
                ConsolidationScope::Personal,
                ConsolidationCadence::Manual,
                -1,
                vec![ConsolidationKind::DedupeMerge],
                ConsolidationAutonomy::ProposeOnly,
            ),
            Err(ConsolidationPolicyError::NegativeWatermark { watermark_ms: -1 })
        ));
    }

    #[test]
    fn kind_strings_round_trip() {
        for kind in ConsolidationKind::ALL {
            assert_eq!(ConsolidationKind::parse(kind.as_str()).unwrap(), *kind);
        }
        assert_eq!(
            ConsolidationKind::parse("dedupe-merge").unwrap(),
            ConsolidationKind::DedupeMerge
        );
    }

    #[test]
    fn purge_and_promotion_kinds_are_inexpressible() {
        for value in [
            "purge",
            "purge_delete",
            "prune",
            "delete",
            "promote",
            "promotion",
            "scope_promote",
            "scope_promotion",
        ] {
            assert!(
                matches!(
                    ConsolidationKind::parse(value),
                    Err(ConsolidationPolicyError::InexpressibleKind(_))
                ),
                "{value} must be inexpressible"
            );
        }
        assert!(matches!(
            ConsolidationKind::parse("bogus"),
            Err(ConsolidationPolicyError::UnknownKind(_))
        ));
    }

    #[test]
    fn new_deduplicates_eligible_kinds() {
        let p = ConsolidationPolicy::new(
            ConsolidationScope::Personal,
            ConsolidationCadence::Manual,
            0,
            vec![
                ConsolidationKind::VerifyExpiry,
                ConsolidationKind::DedupeMerge,
                ConsolidationKind::VerifyExpiry,
            ],
            ConsolidationAutonomy::ProposeOnly,
        )
        .unwrap();
        assert_eq!(
            p.eligible_kinds,
            vec![
                ConsolidationKind::VerifyExpiry,
                ConsolidationKind::DedupeMerge
            ]
        );
    }

    #[test]
    fn default_policy_is_valid_and_propose_only() {
        let p = ConsolidationPolicy::default();
        assert!(p.validate().is_ok());
        assert_eq!(p.autonomy, ConsolidationAutonomy::ProposeOnly);
        assert_eq!(p.resolved_autonomy(), ConsolidationAutonomy::ProposeOnly);
    }

    #[test]
    fn plan_selects_only_behind_watermark_candidates() {
        let p = policy(
            ConsolidationScope::Personal,
            ConsolidationAutonomy::ProposeOnly,
        );
        let plan = plan_consolidation(
            &p,
            &[
                candidate(1, ConsolidationKind::DedupeMerge, "concept", None),
                candidate(2, ConsolidationKind::DedupeMerge, "concept", Some(999)),
                // Consolidated exactly at the watermark: current.
                candidate(3, ConsolidationKind::DedupeMerge, "concept", Some(1_000)),
                candidate(4, ConsolidationKind::DedupeMerge, "concept", Some(1_001)),
            ],
        )
        .unwrap();
        assert_eq!(plan.eligible_ids, vec![1, 2]);
        assert!(plan.deferred_ids.is_empty());
        assert_eq!(plan.selected_count(), 2);
        assert_eq!(plan.deferred_count(), 0);
    }

    #[test]
    fn plan_filters_by_eligible_kinds() {
        let p = ConsolidationPolicy::new(
            ConsolidationScope::Personal,
            ConsolidationCadence::Manual,
            1_000,
            vec![ConsolidationKind::VerifyExpiry],
            ConsolidationAutonomy::ProposeOnly,
        )
        .unwrap();
        let plan = plan_consolidation(
            &p,
            &[
                candidate(1, ConsolidationKind::DedupeMerge, "concept", None),
                candidate(2, ConsolidationKind::VerifyExpiry, "concept", None),
            ],
        )
        .unwrap();
        assert_eq!(plan.eligible_ids, vec![2]);
        assert!(plan.deferred_ids.is_empty());
    }

    #[test]
    fn plan_with_no_eligible_kinds_selects_nothing() {
        let p = ConsolidationPolicy::new(
            ConsolidationScope::Personal,
            ConsolidationCadence::Manual,
            1_000,
            Vec::new(),
            ConsolidationAutonomy::ProposeOnly,
        )
        .unwrap();
        let plan = plan_consolidation(
            &p,
            &[candidate(
                1,
                ConsolidationKind::DedupeMerge,
                "concept",
                None,
            )],
        )
        .unwrap();
        assert!(plan.eligible_ids.is_empty());
        assert!(plan.deferred_ids.is_empty());
    }

    #[test]
    fn plan_is_order_independent_and_deduplicates_ids() {
        let p = policy(
            ConsolidationScope::Personal,
            ConsolidationAutonomy::ProposeOnly,
        );
        let forward = vec![
            candidate(3, ConsolidationKind::DedupeMerge, "concept", None),
            candidate(1, ConsolidationKind::DedupeMerge, "concept", None),
            candidate(2, ConsolidationKind::VerifyExpiry, "person", None),
            candidate(2, ConsolidationKind::VerifyExpiry, "person", None),
        ];
        let mut reversed = forward.clone();
        reversed.reverse();
        let a = plan_consolidation(&p, &forward).unwrap();
        let b = plan_consolidation(&p, &reversed).unwrap();
        assert_eq!(a, b);
        assert_eq!(a.eligible_ids, vec![1, 2, 3]);
    }

    #[test]
    fn plan_caps_total_per_run_and_lists_overflow() {
        let p = policy(
            ConsolidationScope::Personal,
            ConsolidationAutonomy::ProposeOnly,
        );
        let candidates: Vec<ConsolidationCandidate> = (0..60)
            .map(|i| {
                candidate(
                    i,
                    ConsolidationKind::ALL[(i as usize) % ConsolidationKind::ALL.len()],
                    &format!("endpoint-{i}"),
                    None,
                )
            })
            .collect();
        let plan = plan_consolidation(&p, &candidates).unwrap();
        assert_eq!(plan.selected_count(), MAX_CANDIDATES_PER_RUN);
        assert_eq!(plan.eligible_ids, (0..50).collect::<Vec<_>>());
        assert_eq!(plan.deferred_ids, (50..60).collect::<Vec<_>>());
    }

    #[test]
    fn plan_caps_per_kind() {
        let p = policy(
            ConsolidationScope::Personal,
            ConsolidationAutonomy::ProposeOnly,
        );
        let candidates: Vec<ConsolidationCandidate> = (0..45)
            .map(|i| {
                candidate(
                    i,
                    ConsolidationKind::DedupeMerge,
                    &format!("endpoint-{i}"),
                    None,
                )
            })
            .collect();
        let plan = plan_consolidation(&p, &candidates).unwrap();
        assert_eq!(plan.selected_count(), MAX_CANDIDATES_PER_KIND);
        assert_eq!(plan.deferred_ids, (40..45).collect::<Vec<_>>());
    }

    #[test]
    fn plan_caps_per_endpoint() {
        let p = policy(
            ConsolidationScope::Personal,
            ConsolidationAutonomy::ProposeOnly,
        );
        let candidates: Vec<ConsolidationCandidate> = (0..35)
            .map(|i| {
                candidate(
                    100 + i,
                    ConsolidationKind::ALL[(i as usize) % ConsolidationKind::ALL.len()],
                    "shared-endpoint",
                    None,
                )
            })
            .collect();
        let plan = plan_consolidation(&p, &candidates).unwrap();
        assert_eq!(plan.selected_count(), MAX_CANDIDATES_PER_ENDPOINT);
        assert_eq!(plan.deferred_ids, (130..135).collect::<Vec<_>>());
    }

    #[test]
    fn plan_resolves_team_autonomy_without_mutating_policy() {
        let p = policy(
            ConsolidationScope::Team,
            ConsolidationAutonomy::AutoApplyDeterministic,
        );
        let plan = plan_consolidation(
            &p,
            &[candidate(
                1,
                ConsolidationKind::DedupeMerge,
                "concept",
                None,
            )],
        )
        .unwrap();
        assert_eq!(plan.scope, ConsolidationScope::Team);
        assert_eq!(plan.autonomy, ConsolidationAutonomy::ProposeOnly);
        assert_eq!(plan.watermark_ms, 1_000);
        assert_eq!(p.autonomy, ConsolidationAutonomy::AutoApplyDeterministic);
    }

    #[test]
    fn plan_rejects_invalid_policy() {
        // Directly-constructed policies bypass `new`; planning re-validates.
        let p = ConsolidationPolicy {
            scope: ConsolidationScope::Personal,
            cadence: ConsolidationCadence::IntervalMs(0),
            watermark_ms: 0,
            eligible_kinds: vec![ConsolidationKind::DedupeMerge],
            autonomy: ConsolidationAutonomy::ProposeOnly,
        };
        assert!(matches!(
            plan_consolidation(&p, &[]),
            Err(ConsolidationPolicyError::NonPositiveInterval { interval_ms: 0 })
        ));
    }

    #[test]
    fn render_schedule_renders_mixed_items_in_order() {
        let items = vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()];
        assert_eq!(render_schedule(&items), "scheduled=3\nalpha\nbeta\ngamma");
    }

    #[test]
    fn render_schedule_renders_empty_as_zero() {
        assert_eq!(render_schedule(&[]), "scheduled=0");
    }
}
