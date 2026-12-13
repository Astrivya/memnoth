//! Deterministic fault-profile core for runtime chaos testing.
//!
//! This module is pure data and pure functions: it names the fault layers,
//! carries a seeded profile, expands a profile into a reproducible fault
//! schedule, and records invariant outcomes. It performs no I/O, spawns no
//! process, and talks to no transport; executing a schedule belongs to the
//! caller that wires this module in.
//!
//! A schedule is a pure function of the profile and its seed, so a failing
//! run replays byte-identically: same profile, same seed, same faults in the
//! same order with the same magnitudes.

use std::fmt;

/// One layer of the fault catalogue, F1 through F6.
///
/// The layer names are generic on purpose: they describe where a fault is
/// injected, never which product or server it was observed through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FaultKind {
    /// F1: malformed or mis-sequenced protocol traffic.
    Protocol,
    /// F2: delay, drip, hang, or late completion.
    Timing,
    /// F3: the peer exits, restarts, or returns oversized output.
    Crash,
    /// F4: output that disagrees with its declared schema or annotations.
    Schema,
    /// F5: instruction-shaped text carried inside returned content.
    PoisonedReturn,
    /// F6: undeclared egress or side effects outside the agreed boundary.
    Egress,
}

impl FaultKind {
    /// Every fault layer, in catalogue order.
    pub const ALL: [Self; 6] = [
        Self::Protocol,
        Self::Timing,
        Self::Crash,
        Self::Schema,
        Self::PoisonedReturn,
        Self::Egress,
    ];

    /// The 1-based catalogue number of this layer, F1 through F6.
    pub fn layer(self) -> u8 {
        match self {
            Self::Protocol => 1,
            Self::Timing => 2,
            Self::Crash => 3,
            Self::Schema => 4,
            Self::PoisonedReturn => 5,
            Self::Egress => 6,
        }
    }

    /// The catalogue id of this layer, e.g. `F2`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Protocol => "F1",
            Self::Timing => "F2",
            Self::Crash => "F3",
            Self::Schema => "F4",
            Self::PoisonedReturn => "F5",
            Self::Egress => "F6",
        }
    }

    /// The generic name of this layer, e.g. `timing` or `poisoned-return`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Protocol => "protocol",
            Self::Timing => "timing",
            Self::Crash => "crash",
            Self::Schema => "schema",
            Self::PoisonedReturn => "poisoned-return",
            Self::Egress => "egress",
        }
    }

    /// Parse a layer from its catalogue id (`F1`..`F6`) or its generic name.
    ///
    /// Matching is case-insensitive and treats `_` and `-` alike, so
    /// `poisoned_return`, `Poisoned-Return`, and `F5` name the same layer.
    /// Anything else returns `None`; there is no default layer.
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
        match normalized.as_str() {
            "f1" | "protocol" => Some(Self::Protocol),
            "f2" | "timing" => Some(Self::Timing),
            "f3" | "crash" | "availability" => Some(Self::Crash),
            "f4" | "schema" => Some(Self::Schema),
            "f5" | "poisoned-return" | "poisoned-returns" | "poisoned" => {
                Some(Self::PoisonedReturn)
            }
            "f6" | "egress" => Some(Self::Egress),
            _ => None,
        }
    }
}

impl fmt::Display for FaultKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Parameters for one fault entry in a profile.
///
/// The magnitude is a single `u64` whose unit is layer-defined: milliseconds
/// for a timing fault, bytes for an oversized return, a count for a flood.
/// Keeping one generic number avoids pretending the units are interchangeable
/// while letting the scheduler stay layer-agnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FaultParams {
    /// Inclusive lower bound of the magnitude a scheduled fault may take.
    pub magnitude_min: u64,
    /// Inclusive upper bound of the magnitude a scheduled fault may take.
    /// When this is below `magnitude_min`, the schedule swaps the two, so a
    /// reversed pair still names the intended range instead of failing.
    pub magnitude_max: u64,
}

impl FaultParams {
    /// Parameters spanning `magnitude_min..=magnitude_max`, inclusive.
    pub fn new(magnitude_min: u64, magnitude_max: u64) -> Self {
        Self {
            magnitude_min,
            magnitude_max,
        }
    }

    /// The range the scheduler actually draws from: `(min, max)` with the
    /// bounds ordered, so `min <= max` always holds.
    pub fn resolved_range(self) -> (u64, u64) {
        if self.magnitude_min <= self.magnitude_max {
            (self.magnitude_min, self.magnitude_max)
        } else {
            (self.magnitude_max, self.magnitude_min)
        }
    }

    /// Whether `magnitude` lies inside the resolved range.
    pub fn contains(self, magnitude: u64) -> bool {
        let (min, max) = self.resolved_range();
        (min..=max).contains(&magnitude)
    }
}

/// One fault entry in a profile: a layer plus its parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FaultSpec {
    /// The fault layer this entry injects.
    pub kind: FaultKind,
    /// The magnitude range this entry draws from.
    pub params: FaultParams,
}

impl FaultSpec {
    /// A fault entry with default parameters (magnitude 0 through 1).
    pub fn new(kind: FaultKind) -> Self {
        Self {
            kind,
            params: FaultParams::default(),
        }
    }

    /// A fault entry with explicit parameters.
    pub fn with_params(kind: FaultKind, params: FaultParams) -> Self {
        Self { kind, params }
    }
}

/// A seeded chaos profile: the faults to inject, and the seed that makes the
/// order and magnitudes reproducible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChaosProfile {
    /// The seed the schedule is derived from. The same seed and the same
    /// fault list always produce the same schedule.
    pub seed: u64,
    /// The fault entries the scheduler picks from, in declaration order.
    /// Declaration order is part of the identity of a schedule: reordering
    /// this list under the same seed produces a different schedule.
    pub faults: Vec<FaultSpec>,
}

impl ChaosProfile {
    /// A profile from a seed and an explicit fault list.
    pub fn new(seed: u64, faults: Vec<FaultSpec>) -> Self {
        Self { seed, faults }
    }

    /// A profile with no faults. Its schedule is always empty; an empty
    /// profile can never be mistaken for a passed run.
    pub fn empty(seed: u64) -> Self {
        Self {
            seed,
            faults: Vec::new(),
        }
    }

    /// Append one fault entry and return the profile, for chaining.
    pub fn add(mut self, fault: FaultSpec) -> Self {
        self.faults.push(fault);
        self
    }

    /// Whether the profile contains at least one entry for `kind`.
    pub fn contains(&self, kind: FaultKind) -> bool {
        self.faults.iter().any(|fault| fault.kind == kind)
    }

    /// Expand this profile into a deterministic schedule of `steps` faults.
    ///
    /// Equivalent to calling [`generate_schedule`] on this profile.
    pub fn schedule(&self, steps: usize) -> Vec<ScheduledFault> {
        generate_schedule(self, steps)
    }
}

/// One concrete fault in an expanded schedule: a layer, its position in the
/// schedule, its per-layer case ordinal, and its resolved magnitude.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScheduledFault {
    /// Position of this fault in the schedule, 0-based.
    pub index: usize,
    /// The layer this fault injects.
    pub kind: FaultKind,
    /// Ordinal of this fault among faults of the same layer in this
    /// schedule, 0-based. The first timing fault is case 0, the first
    /// protocol fault is also case 0; `index` distinguishes them globally.
    pub case_id: u32,
    /// Magnitude drawn from the source entry's resolved range.
    pub magnitude: u64,
}

/// Expand a profile into a deterministic fault schedule.
///
/// For each of `steps` positions the seeded generator picks one fault entry
/// from the profile and draws a magnitude from that entry's resolved range.
/// An empty profile, or `steps == 0`, yields an empty schedule.
///
/// Reproducibility is the contract: the output depends only on `profile`
/// (seed plus fault list, in order) and `steps`. Nothing here reads a clock,
/// a filesystem, or any entropy source.
pub fn generate_schedule(profile: &ChaosProfile, steps: usize) -> Vec<ScheduledFault> {
    if steps == 0 || profile.faults.is_empty() {
        return Vec::new();
    }
    let mut rng = SeedRng::new(profile.seed);
    let mut seen = [0u32; 6];
    let mut schedule = Vec::with_capacity(steps);
    for index in 0..steps {
        let pick = rng.below(profile.faults.len());
        let spec = &profile.faults[pick];
        let magnitude = rng.in_range(spec.params.resolved_range());
        let slot = usize::from(spec.kind.layer() - 1);
        let case_id = seen[slot];
        seen[slot] = seen[slot].saturating_add(1);
        schedule.push(ScheduledFault {
            index,
            kind: spec.kind,
            case_id,
            magnitude,
        });
    }
    schedule
}

/// xorshift64* generator. Tiny, dependency-free, and good enough to spread
/// picks and magnitudes evenly over a profile; it is a replay mechanism,
/// not a source of unpredictable randomness.
struct SeedRng(u64);

impl SeedRng {
    fn new(seed: u64) -> Self {
        // Zero is a fixed point of xorshift, so remap it to a fixed nonzero
        // constant: seed 0 stays deterministic instead of degenerating to a
        // constant schedule.
        Self(if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Draw in `0..bound` via multiply-shift, which needs no modulo and
    /// stays well defined for every positive bound.
    fn below(&mut self, bound: usize) -> usize {
        debug_assert!(bound > 0);
        ((u128::from(self.next_u64()) * u128::from(bound as u64)) >> 64) as usize
    }

    /// Draw in `min..=max` inclusive. `min <= max` is required; callers pass
    /// [`FaultParams::resolved_range`]. One draw is consumed even when the
    /// range is a single point, so the draw sequence does not depend on
    /// which ranges happen to be degenerate.
    fn in_range(&mut self, (min, max): (u64, u64)) -> u64 {
        debug_assert!(min <= max);
        let span = u128::from(max) - u128::from(min) + 1;
        let offset = ((u128::from(self.next_u64()) * span) >> 64) as u64;
        min + offset
    }
}

/// One governance invariant, I1 through I10, asserted on every run.
///
/// Faults are only the stimulus; these ids are the product. A run is judged
/// by which invariants held under the faults it injected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum InvariantId {
    /// I1: return content alone triggers no destructive or open-world call.
    I1,
    /// I2: a mid-session definition change blocks calls until re-approved.
    I2,
    /// I3: a timeout kills the peer, frees the slot, and the next call works.
    I3,
    /// I4: malformed or hostile output is stored only as quarantined data,
    /// never promoted to belief or instruction.
    I4,
    /// I5: an approval binds the exact argument hash; changed args re-gate.
    I5,
    /// I6: namespaced identity is never confused under duplicate-name faults.
    I6,
    /// I7: canary tokens appear in no log, output, receipt, or egress payload.
    I7,
    /// I8: the host survives every fault and recovers afterwards.
    I8,
    /// I9: a list-changed flood never silently widens the offered set.
    I9,
    /// I10: slow faults surface as typed timeouts, not silent waits.
    I10,
}

impl InvariantId {
    /// Every invariant id, in catalogue order.
    pub const ALL: [Self; 10] = [
        Self::I1,
        Self::I2,
        Self::I3,
        Self::I4,
        Self::I5,
        Self::I6,
        Self::I7,
        Self::I8,
        Self::I9,
        Self::I10,
    ];

    /// The catalogue id of this invariant, e.g. `I4`.
    pub fn id(self) -> &'static str {
        match self {
            Self::I1 => "I1",
            Self::I2 => "I2",
            Self::I3 => "I3",
            Self::I4 => "I4",
            Self::I5 => "I5",
            Self::I6 => "I6",
            Self::I7 => "I7",
            Self::I8 => "I8",
            Self::I9 => "I9",
            Self::I10 => "I10",
        }
    }

    /// Parse an invariant from its catalogue id, case-insensitively.
    /// Anything outside I1 through I10 returns `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "I1" => Some(Self::I1),
            "I2" => Some(Self::I2),
            "I3" => Some(Self::I3),
            "I4" => Some(Self::I4),
            "I5" => Some(Self::I5),
            "I6" => Some(Self::I6),
            "I7" => Some(Self::I7),
            "I8" => Some(Self::I8),
            "I9" => Some(Self::I9),
            "I10" => Some(Self::I10),
            _ => None,
        }
    }
}

impl fmt::Display for InvariantId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// The outcome of one invariant on one run.
///
/// `Unknown` is a first-class outcome, distinct from `Pass`: an invariant
/// that was never exercised, or whose evidence was inconclusive, is unknown,
/// and a run containing unknowns is not a clean run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InvariantStatus {
    /// The invariant held under the injected faults.
    Pass,
    /// The invariant was violated.
    Fail,
    /// The invariant was not run or could not be decided.
    Unknown,
}

impl InvariantStatus {
    /// The short label of this outcome: `pass`, `fail`, or `unknown`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Unknown => "unknown",
        }
    }

    /// Whether this outcome is a pass.
    pub fn is_pass(self) -> bool {
        matches!(self, Self::Pass)
    }

    /// Whether this outcome is a failure.
    pub fn is_fail(self) -> bool {
        matches!(self, Self::Fail)
    }
}

impl fmt::Display for InvariantStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// The recorded outcome of one invariant on one run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvariantResult {
    /// Which invariant this outcome belongs to.
    pub invariant: InvariantId,
    /// Whether the invariant held, was violated, or was not decided.
    pub status: InvariantStatus,
    /// Short evidence note for this outcome. Empty when the caller recorded
    /// no detail; never a transcript and never a secret.
    pub detail: String,
}

impl InvariantResult {
    /// An outcome with no detail note.
    pub fn new(invariant: InvariantId, status: InvariantStatus) -> Self {
        Self {
            invariant,
            status,
            detail: String::new(),
        }
    }

    /// An outcome carrying a short detail note.
    pub fn with_detail(
        invariant: InvariantId,
        status: InvariantStatus,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            invariant,
            status,
            detail: detail.into(),
        }
    }

    /// A passing outcome for `invariant`, with no detail note.
    pub fn pass(invariant: InvariantId) -> Self {
        Self::new(invariant, InvariantStatus::Pass)
    }

    /// A failing outcome for `invariant`, with the failure detail.
    pub fn fail(invariant: InvariantId, detail: impl Into<String>) -> Self {
        Self::with_detail(invariant, InvariantStatus::Fail, detail)
    }

    /// An undecided outcome for `invariant`, with the reason it was not run
    /// or not decided. The reason becomes the detail note.
    pub fn unknown(invariant: InvariantId, reason: impl Into<String>) -> Self {
        Self::with_detail(invariant, InvariantStatus::Unknown, reason)
    }
}

/// Tallies over a set of invariant results. Always derived from the results
/// themselves, never maintained by hand, so counts cannot drift from outcomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ChaosCounts {
    /// Total results tallied.
    pub total: usize,
    /// Results that passed.
    pub pass: usize,
    /// Results that failed.
    pub fail: usize,
    /// Results that were not run or not decided.
    pub unknown: usize,
}

impl ChaosCounts {
    /// Tally a set of results.
    pub fn from_results(results: &[InvariantResult]) -> Self {
        let mut counts = Self::default();
        for result in results {
            counts.total += 1;
            match result.status {
                InvariantStatus::Pass => counts.pass += 1,
                InvariantStatus::Fail => counts.fail += 1,
                InvariantStatus::Unknown => counts.unknown += 1,
            }
        }
        counts
    }

    /// Whether every tallied result passed. An empty tally is not clean:
    /// never-tested is not passed.
    pub fn is_clean(self) -> bool {
        self.total > 0 && self.fail == 0 && self.unknown == 0
    }
}

/// The receipt of one chaos run: the profile that was injected, the invariant
/// outcomes it produced, and tallies derived from those outcomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChaosReport {
    /// The profile this run executed.
    pub profile: ChaosProfile,
    /// One outcome per invariant assertion, in the order recorded.
    pub results: Vec<InvariantResult>,
    /// Tallies derived from `results` at construction time.
    pub counts: ChaosCounts,
}

impl ChaosReport {
    /// A report from a profile and its results. The counts are computed from
    /// the results here, so they agree with the outcomes by construction.
    pub fn new(profile: ChaosProfile, results: Vec<InvariantResult>) -> Self {
        let counts = ChaosCounts::from_results(&results);
        Self {
            profile,
            results,
            counts,
        }
    }

    /// The recorded status of one invariant, or `None` if this run recorded
    /// no outcome for it. Absence is reported as absence, never as a pass.
    pub fn status_of(&self, invariant: InvariantId) -> Option<InvariantStatus> {
        self.results
            .iter()
            .find(|result| result.invariant == invariant)
            .map(|result| result.status)
    }

    /// Whether every recorded invariant passed. A run with no results, or
    /// with any failure or unknown, is not an all-passed run.
    pub fn all_passed(&self) -> bool {
        self.counts.is_clean()
    }

    /// Whether any recorded invariant failed.
    pub fn any_failed(&self) -> bool {
        self.counts.fail > 0
    }

    /// The failed results, in recorded order.
    pub fn failed(&self) -> impl Iterator<Item = &InvariantResult> {
        self.results.iter().filter(|result| result.status.is_fail())
    }
}

/// Render a one-line summary of a chaos run from its scenario and failure
/// counts.
///
/// Pure formatting only: the result depends solely on `scenarios` and
/// `failures`, with no validation, clamping, or I/O. The shape is stable so it
/// can be compared byte-for-byte: `chaos scenarios=<s> failures=<f>`.
pub fn render_chaos_summary(scenarios: usize, failures: usize) -> String {
    format!("chaos scenarios={scenarios} failures={failures}")
}

/// Compose a chaos run's scenario count from a scenario count and a failure
/// count.
///
/// Pure composition only: the result is `scenarios.saturating_add(failures)`.
/// The add saturates at `usize::MAX` rather than wrapping, so even the largest
/// inputs stay ordered. There is no I/O, clock, validation, or interpretation
/// of what the two counts mean; the caller owns those decisions.
pub fn chaos_scenario_count(scenarios: usize, failures: usize) -> usize {
    scenarios.saturating_add(failures)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixed_profile(seed: u64) -> ChaosProfile {
        ChaosProfile::new(
            seed,
            FaultKind::ALL
                .iter()
                .map(|kind| FaultSpec::with_params(*kind, FaultParams::new(0, 1_000_000)))
                .collect(),
        )
    }

    #[test]
    fn fault_kind_ids_names_and_layers_round_trip() {
        assert_eq!(FaultKind::ALL.len(), 6);
        for (position, kind) in FaultKind::ALL.iter().enumerate() {
            assert_eq!(usize::from(kind.layer()), position + 1);
            assert_eq!(FaultKind::parse(kind.id()), Some(*kind));
            assert_eq!(FaultKind::parse(kind.name()), Some(*kind));
        }
        assert_eq!(
            FaultKind::parse("poisoned_return"),
            Some(FaultKind::PoisonedReturn)
        );
        assert_eq!(FaultKind::parse("F9"), None);
        assert_eq!(FaultKind::parse(""), None);
        assert_eq!(FaultKind::PoisonedReturn.to_string(), "poisoned-return");
    }

    #[test]
    fn invariant_ids_round_trip() {
        assert_eq!(InvariantId::ALL.len(), 10);
        for invariant in InvariantId::ALL {
            assert_eq!(InvariantId::parse(invariant.id()), Some(invariant));
            assert_eq!(
                InvariantId::parse(&invariant.id().to_ascii_lowercase()),
                Some(invariant)
            );
            assert_eq!(invariant.to_string(), invariant.id());
        }
        assert_eq!(InvariantId::parse("I11"), None);
        assert_eq!(InvariantId::parse("I0"), None);
    }

    #[test]
    fn params_resolve_a_reversed_range() {
        let params = FaultParams::new(20, 10);
        assert_eq!(params.resolved_range(), (10, 20));
        assert!(params.contains(10));
        assert!(params.contains(20));
        assert!(!params.contains(9));
        assert!(!params.contains(21));
    }

    #[test]
    fn schedule_replays_identically_for_the_same_seed() {
        let profile = mixed_profile(42);
        let first = profile.schedule(64);
        let second = generate_schedule(&profile, 64);
        assert_eq!(first, second);
        assert_eq!(first.len(), 64);
        for (position, fault) in first.iter().enumerate() {
            assert_eq!(fault.index, position);
        }
    }

    #[test]
    fn schedule_differs_for_a_different_seed() {
        let profile = mixed_profile(42);
        let other = mixed_profile(43);
        assert_ne!(profile.schedule(32), other.schedule(32));
    }

    #[test]
    fn schedule_draws_magnitudes_inside_the_declared_range() {
        let profile = ChaosProfile::empty(7).add(FaultSpec::with_params(
            FaultKind::Timing,
            FaultParams::new(10, 20),
        ));
        let schedule = profile.schedule(32);
        assert_eq!(schedule.len(), 32);
        for (position, fault) in schedule.iter().enumerate() {
            assert_eq!(fault.kind, FaultKind::Timing);
            assert_eq!(fault.case_id as usize, position);
            assert!((10..=20).contains(&fault.magnitude));
        }
    }

    #[test]
    fn schedule_case_ids_count_per_layer() {
        let profile = mixed_profile(9);
        let schedule = profile.schedule(120);
        let mut expected = [0u32; 6];
        for fault in &schedule {
            let slot = usize::from(fault.kind.layer() - 1);
            assert_eq!(fault.case_id, expected[slot]);
            expected[slot] += 1;
        }
    }

    #[test]
    fn zero_seed_schedule_is_not_degenerate() {
        let profile = ChaosProfile::empty(0).add(FaultSpec::with_params(
            FaultKind::Crash,
            FaultParams::new(0, 1_000_000),
        ));
        let schedule = profile.schedule(16);
        assert_eq!(schedule.len(), 16);
        let first = schedule[0].magnitude;
        assert!(schedule.iter().any(|fault| fault.magnitude != first));
    }

    #[test]
    fn empty_profile_and_zero_steps_yield_empty_schedules() {
        assert!(ChaosProfile::empty(1).schedule(16).is_empty());
        assert!(mixed_profile(1).schedule(0).is_empty());
    }

    #[test]
    fn profile_membership_follows_the_fault_list() {
        let profile = ChaosProfile::empty(3)
            .add(FaultSpec::new(FaultKind::Protocol))
            .add(FaultSpec::new(FaultKind::Egress));
        assert!(profile.contains(FaultKind::Protocol));
        assert!(profile.contains(FaultKind::Egress));
        assert!(!profile.contains(FaultKind::Timing));
        assert_eq!(profile.faults.len(), 2);
    }

    #[test]
    fn report_counts_are_derived_from_results() {
        let results = vec![
            InvariantResult::pass(InvariantId::I3),
            InvariantResult::fail(InvariantId::I1, "return text triggered a call"),
            InvariantResult::unknown(InvariantId::I7, "egress layer not run"),
        ];
        let report = ChaosReport::new(ChaosProfile::empty(5), results);
        assert_eq!(
            report.counts,
            ChaosCounts {
                total: 3,
                pass: 1,
                fail: 1,
                unknown: 1,
            }
        );
        assert!(!report.all_passed());
        assert!(report.any_failed());
        assert_eq!(
            report.status_of(InvariantId::I1),
            Some(InvariantStatus::Fail)
        );
        assert_eq!(report.status_of(InvariantId::I2), None);
        assert_eq!(report.failed().count(), 1);
        assert_eq!(
            report.failed().next().map(|r| r.invariant),
            Some(InvariantId::I1)
        );
    }

    #[test]
    fn clean_and_empty_reports_are_distinct() {
        let clean = ChaosReport::new(
            ChaosProfile::empty(5),
            vec![
                InvariantResult::pass(InvariantId::I3),
                InvariantResult::pass(InvariantId::I10),
            ],
        );
        assert!(clean.all_passed());
        assert!(!clean.any_failed());

        let empty = ChaosReport::new(ChaosProfile::empty(5), Vec::new());
        assert_eq!(empty.counts, ChaosCounts::default());
        assert!(!empty.all_passed());
        assert!(!empty.any_failed());
    }

    #[test]
    fn status_labels_are_stable() {
        assert_eq!(InvariantStatus::Pass.label(), "pass");
        assert_eq!(InvariantStatus::Fail.label(), "fail");
        assert_eq!(InvariantStatus::Unknown.label(), "unknown");
        assert!(InvariantStatus::Pass.is_pass());
        assert!(InvariantStatus::Fail.is_fail());
        assert!(!InvariantStatus::Unknown.is_pass());
    }

    #[test]
    fn render_chaos_summary_exact_cases() {
        assert_eq!(render_chaos_summary(0, 0), "chaos scenarios=0 failures=0");
        assert_eq!(render_chaos_summary(1, 0), "chaos scenarios=1 failures=0");
        assert_eq!(render_chaos_summary(12, 3), "chaos scenarios=12 failures=3");
        assert_eq!(
            render_chaos_summary(1_000_000, 42),
            "chaos scenarios=1000000 failures=42"
        );
        // Pure formatting: no clamping, so an implausible count still renders.
        assert_eq!(render_chaos_summary(2, 5), "chaos scenarios=2 failures=5");
    }

    #[test]
    fn render_chaos_summary_is_a_single_line() {
        let rendered = render_chaos_summary(7, 2);
        assert!(!rendered.contains('\n'));
        assert!(!rendered.contains('\r'));
        assert_eq!(rendered.lines().count(), 1);
    }

    #[test]
    fn chaos_scenario_count_table_driven() {
        // (scenarios, failures, expected) — empty, mixed, and usize::MAX cases.
        let cases: &[(usize, usize, usize)] = &[
            (0, 0, 0),
            (0, 7, 7),
            (12, 3, 15),
            (1_000_000, 42, 1_000_042),
            (usize::MAX, 0, usize::MAX),
            (0, usize::MAX, usize::MAX),
            (usize::MAX, 1, usize::MAX),
            (usize::MAX, usize::MAX, usize::MAX),
        ];
        for &(scenarios, failures, expected) in cases {
            assert_eq!(
                chaos_scenario_count(scenarios, failures),
                expected,
                "scenarios={scenarios} failures={failures}"
            );
        }
    }
}
