//! Memory dividend statements (`mn-dividend/1`): pure accounting core.
//!
//! A [`DividendStatement`] is one period's ledger document: an entry per
//! eligible cross-principal reuse, each split deterministically between
//! author, verifier, maintainer and the reusing project's pool, plus the
//! vesting state that decides whether a split has settled.
//!
//! Pure core only: no IO, no wall clock, no storage. Callers supply
//! timestamps in milliseconds (the crate's usual `i64` epoch form), the
//! policy-supplied base value for a source kind, and a freshness factor
//! already derived from the source's decay half-life. Registry verbs,
//! persistence, hashing and any pool settlement build on these types in
//! later slices.
//!
//! Accounting identities (spec §2.1, §5.2):
//! - per reuse, the four splits sum exactly to that reuse's points;
//! - `opening + issued - clawbacks - impairments == closing`;
//! - history is append-only: transitions return new entries and never
//!   mutate the entry they were handed.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Wire format identifier carried by every dividend statement.
pub const DIVIDEND_FORMAT: &str = "mn-dividend/1";

/// One day in milliseconds, the unit the vesting window is counted in.
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Vesting window in milliseconds: 30 days from issue (spec §5.2).
pub const VESTING_MS: i64 = 30 * DAY_MS;

/// Micro-points per whole point, so fractional points stay exact integers.
pub const MICRO_PER_VRP: i64 = 1_000_000;

/// Author share of a reuse's points, in basis points (100% = 10,000).
pub const AUTHOR_SHARE_BPS: i64 = 5_000;

/// Verifier share of a reuse's points, in basis points (spec §5.2 split).
pub const VERIFIER_SHARE_BPS: i64 = 2_000;

/// Maintainer/curator-of-record share, in basis points (spec §5.2 split).
pub const MAINTAINER_SHARE_BPS: i64 = 1_500;

/// Project knowledge-pool share, in basis points (spec §5.2 split).
pub const PROJECT_POOL_SHARE_BPS: i64 = 1_500;

const BPS_TOTAL: i64 = 10_000;

/// What happened to a reused source in the reusing session. The statement
/// never sums evidence tiers together; only outcome-linked reuse settles
/// at full weight (spec §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutcomeKind {
    /// The source was cited in the answer.
    #[serde(rename = "cited_in_answer")]
    CitedInAnswer,
    /// The source was touched by an edit that landed.
    #[serde(rename = "touched_by_edit")]
    TouchedByEdit,
    /// A human explicitly kept the source.
    #[serde(rename = "human_kept")]
    HumanKept,
    /// The source was admitted but no outcome link was recorded.
    #[serde(rename = "admitted_only")]
    AdmittedOnly,
    /// No outcome evidence exists for this reuse; it vests zero.
    #[serde(rename = "not_recorded")]
    NotRecorded,
}

impl OutcomeKind {
    /// The canonical wire name of this outcome.
    pub fn as_str(&self) -> &'static str {
        match self {
            OutcomeKind::CitedInAnswer => "cited_in_answer",
            OutcomeKind::TouchedByEdit => "touched_by_edit",
            OutcomeKind::HumanKept => "human_kept",
            OutcomeKind::AdmittedOnly => "admitted_only",
            OutcomeKind::NotRecorded => "not_recorded",
        }
    }

    /// Settlement weight in thousandths (spec §5.2): cited and
    /// touched-by-edit settle in full, human-kept at half, admitted-only
    /// at a tenth (recognition tier), not-recorded at zero.
    pub fn weight_milli(&self) -> i64 {
        match self {
            OutcomeKind::CitedInAnswer | OutcomeKind::TouchedByEdit => 1_000,
            OutcomeKind::HumanKept => 500,
            OutcomeKind::AdmittedOnly => 100,
            OutcomeKind::NotRecorded => 0,
        }
    }
}

/// Settlement state of one entry's points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VestingState {
    /// Issued, still inside the vesting window.
    #[serde(rename = "pending")]
    Pending,
    /// The vesting window elapsed with no supersession.
    #[serde(rename = "vested")]
    Vested,
    /// Superseded before vesting; the full amount returned to the pool.
    #[serde(rename = "clawed")]
    ClawedBack,
    /// Superseded after vesting; a capped negative entry applies.
    #[serde(rename = "impaired")]
    Impaired,
}

impl VestingState {
    /// The canonical wire name of this state.
    pub fn as_str(&self) -> &'static str {
        match self {
            VestingState::Pending => "pending",
            VestingState::Vested => "vested",
            VestingState::ClawedBack => "clawed",
            VestingState::Impaired => "impaired",
        }
    }
}

/// The four-way split of one reuse's points (spec §5.2): author 50%,
/// verifier 20%, maintainer 15%, reusing project's pool 15%. A share
/// whose role is absent falls to the project pool, so the parts always
/// sum to the whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DividendSplit {
    /// Author's share, in micro-points.
    pub author_micro: i64,
    /// Verifier's share, in micro-points (zero when self-verified/absent).
    pub verifier_micro: i64,
    /// Maintainer's share, in micro-points (zero when none of record).
    pub maintainer_micro: i64,
    /// Project pool's share, in micro-points.
    pub project_pool_micro: i64,
}

impl DividendSplit {
    /// Sum of the four shares, in micro-points.
    pub fn total_micro(&self) -> i64 {
        self.author_micro
            .saturating_add(self.verifier_micro)
            .saturating_add(self.maintainer_micro)
            .saturating_add(self.project_pool_micro)
    }

    /// Whether the shares are all non-negative and sum exactly to
    /// `vrp_micro` — the per-reuse conservation identity.
    pub fn balances(&self, vrp_micro: i64) -> bool {
        self.author_micro >= 0
            && self.verifier_micro >= 0
            && self.maintainer_micro >= 0
            && self.project_pool_micro >= 0
            && self.total_micro() == vrp_micro
    }
}

/// Diminishing-returns factor for a reuse's 1-based rank among one
/// asset's reuses in a period: `1 / sqrt(rank)` (spec §5.2). The first
/// reuse counts in full, the fourth at half, the hundredth at a tenth —
/// volume alone cannot inflate one asset. Rank zero is not a reuse and
/// earns zero.
pub fn diminishing_factor(reuse_rank: u64) -> f64 {
    if reuse_rank == 0 {
        0.0
    } else {
        1.0 / (reuse_rank as f64).sqrt()
    }
}

/// [`diminishing_factor`] in thousandths, rounded: rank 1 → 1000,
/// rank 4 → 500, rank 100 → 100.
pub fn diminishing_milli(reuse_rank: u64) -> i64 {
    (diminishing_factor(reuse_rank) * 1_000.0).round() as i64
}

/// Verified Reuse Points for one eligible reuse, in micro-points
/// (spec §5.2):
/// `base × outcome_weight × freshness × diminishing(rank)`.
///
/// `base_micro` is the policy table value for the source kind;
/// `freshness_milli` is 1000 for a fresh source and 0 for one expired
/// or superseded at reuse time. Self-reuse by the author, a
/// not-recorded outcome, expired freshness, and rank zero all earn
/// zero. Pure integer arithmetic after the rounded diminishing factor,
/// so results are reproducible across runs.
pub fn verified_reuse_points_micro(
    base_micro: i64,
    outcome: OutcomeKind,
    freshness_milli: i64,
    reuse_rank: u64,
    self_reuse: bool,
) -> i64 {
    if self_reuse || base_micro <= 0 {
        return 0;
    }
    let weight = outcome.weight_milli();
    let freshness = freshness_milli.clamp(0, 1_000);
    let diminishing = diminishing_milli(reuse_rank);
    if weight == 0 || freshness == 0 || diminishing == 0 {
        return 0;
    }
    let numerator = base_micro as i128 * weight as i128 * freshness as i128 * diminishing as i128;
    let denominator: i128 = 1_000_000_000;
    ((numerator + denominator / 2) / denominator) as i64
}

/// Split `vrp_micro` into the four shares (spec §5.2 weights). The
/// project pool receives its nominal share plus any fallen share (a
/// self-verified asset's verifier share, a missing maintainer's share)
/// plus the sub-micro rounding remainder, so the parts always sum
/// exactly to the whole. Non-positive amounts split to all zeros.
pub fn split_vrp(
    vrp_micro: i64,
    verifier_eligible: bool,
    maintainer_present: bool,
) -> DividendSplit {
    if vrp_micro <= 0 {
        return DividendSplit {
            author_micro: 0,
            verifier_micro: 0,
            maintainer_micro: 0,
            project_pool_micro: 0,
        };
    }
    let share = |bps: i64| (vrp_micro as i128 * bps as i128 / BPS_TOTAL as i128) as i64;
    let author_micro = share(AUTHOR_SHARE_BPS);
    let verifier_micro = if verifier_eligible {
        share(VERIFIER_SHARE_BPS)
    } else {
        0
    };
    let maintainer_micro = if maintainer_present {
        share(MAINTAINER_SHARE_BPS)
    } else {
        0
    };
    DividendSplit {
        author_micro,
        verifier_micro,
        maintainer_micro,
        project_pool_micro: vrp_micro - author_micro - verifier_micro - maintainer_micro,
    }
}

/// The instant an entry issued at `issued_at_ms` vests: issue time plus
/// the 30-day window, saturating at the largest representable instant.
pub fn vesting_at_ms(issued_at_ms: i64) -> i64 {
    issued_at_ms.saturating_add(VESTING_MS)
}

/// Whether an entry issued at `issued_at_ms` has vested by `at_ms`.
/// Vesting is inclusive: at exactly the vesting instant it has vested.
pub fn is_vested_at(issued_at_ms: i64, at_ms: i64) -> bool {
    at_ms >= vesting_at_ms(issued_at_ms)
}

/// Owned inputs for issuing one dividend entry. Principals and the
/// project pool are opaque keys supplied by the caller; this module
/// compares them only for equality (author/reuser, author/verifier).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DividendIssuance {
    /// Opaque asset key the reuse drew on.
    pub asset_id: String,
    /// Author principal key.
    pub author: String,
    /// Verifier principal key, when one verified the asset.
    pub verifier: Option<String>,
    /// Maintainer/curator-of-record key, when one is named.
    pub maintainer: Option<String>,
    /// Reusing project's pool key.
    pub project_pool: String,
    /// Outcome evidence for this reuse.
    pub outcome: OutcomeKind,
    /// Points for this reuse, already computed (see
    /// [`verified_reuse_points_micro`]); negative values issue as zero.
    pub vrp_micro: i64,
    /// Issue instant, in milliseconds since the epoch.
    pub issued_at_ms: i64,
}

/// One reuse's ledger row: who supplied and verified it, which project
/// pool it drew against, its split, and its vesting state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DividendEntry {
    /// Opaque asset key the reuse drew on.
    pub asset_id: String,
    /// Author principal key.
    pub author: String,
    /// Verifier principal key, when one verified the asset.
    pub verifier: Option<String>,
    /// Maintainer/curator-of-record key, when one is named.
    pub maintainer: Option<String>,
    /// Reusing project's pool key.
    pub project_pool: String,
    /// Outcome evidence for this reuse.
    pub outcome: OutcomeKind,
    /// Points issued for this reuse, in micro-points.
    pub vrp_micro: i64,
    /// The four-way split of `vrp_micro`.
    pub split: DividendSplit,
    /// Issue instant, in milliseconds since the epoch.
    pub issued_at_ms: i64,
    /// Instant at which this entry vests (`issued_at_ms + VESTING_MS`).
    pub vest_at_ms: i64,
    /// Current vesting state.
    pub state: VestingState,
    /// Points actually impaired when superseded after vesting; zero
    /// until then. Capped at the asset's lifetime vested total.
    pub impairment_micro: i64,
}

impl DividendEntry {
    /// Issue an entry from [`DividendIssuance`]: compute the split and
    /// the vesting instant. The verifier is eligible for its share only
    /// when present and distinct from the author (spec §5.2); a
    /// self-verified asset's verifier share falls to the project pool.
    pub fn issue(input: DividendIssuance) -> Self {
        let vrp_micro = input.vrp_micro.max(0);
        let verifier_eligible = input
            .verifier
            .as_deref()
            .is_some_and(|verifier| verifier != input.author);
        let maintainer_present = input.maintainer.is_some();
        DividendEntry {
            split: split_vrp(vrp_micro, verifier_eligible, maintainer_present),
            vest_at_ms: vesting_at_ms(input.issued_at_ms),
            state: VestingState::Pending,
            impairment_micro: 0,
            asset_id: input.asset_id,
            author: input.author,
            verifier: input.verifier,
            maintainer: input.maintainer,
            project_pool: input.project_pool,
            outcome: input.outcome,
            vrp_micro,
            issued_at_ms: input.issued_at_ms,
        }
    }

    /// Whether this entry's split balances against its points and its
    /// impairment stays within both zero and the issued amount.
    pub fn split_balances(&self) -> bool {
        self.split.balances(self.vrp_micro)
            && self.impairment_micro >= 0
            && self.impairment_micro <= self.vrp_micro
    }

    /// Whether this entry has vested by `at_ms` on time alone.
    pub fn is_vested_at(&self, at_ms: i64) -> bool {
        is_vested_at(self.issued_at_ms, at_ms)
    }

    /// The entry as of `at_ms`: a pending entry whose window has elapsed
    /// comes back vested; every other entry comes back unchanged. The
    /// original is never mutated.
    pub fn vest(&self, at_ms: i64) -> Self {
        let mut next = self.clone();
        if next.state == VestingState::Pending && next.is_vested_at(at_ms) {
            next.state = VestingState::Vested;
        }
        next
    }
}

/// What a supersession did to one entry: the updated entry (the
/// original untouched) and the amounts this call moved. A repeat call
/// on an already-terminal entry moves nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SupersedeOutcome {
    /// The entry after supersession.
    pub entry: DividendEntry,
    /// Points clawed back to the pool by this call (pre-vest only).
    pub clawback_micro: i64,
    /// Points impaired by this call (post-vest only), capped at the
    /// asset's lifetime vested total.
    pub impairment_micro: i64,
}

/// Apply a supersession to `entry` at `superseded_at_ms` (spec §5.2):
/// before vesting, the full amount claws back to the pool; after
/// vesting, a negative impairment applies, capped at
/// `lifetime_vested_micro` so no account goes below zero. A pending
/// entry superseded at or after its vesting instant counts as vested,
/// so the caller passes a lifetime total that includes this entry in
/// that case. Already-terminal entries pass through unchanged with
/// zero amounts. Pure: the handed entry is never mutated.
pub fn claw_back_on_supersede(
    entry: &DividendEntry,
    superseded_at_ms: i64,
    lifetime_vested_micro: i64,
) -> SupersedeOutcome {
    let mut next = entry.clone();
    if matches!(
        next.state,
        VestingState::ClawedBack | VestingState::Impaired
    ) {
        return SupersedeOutcome {
            entry: next,
            clawback_micro: 0,
            impairment_micro: 0,
        };
    }
    if next.state == VestingState::Pending && superseded_at_ms < next.vest_at_ms {
        next.state = VestingState::ClawedBack;
        return SupersedeOutcome {
            entry: next,
            clawback_micro: entry.vrp_micro.max(0),
            impairment_micro: 0,
        };
    }
    let impairment_micro = entry.vrp_micro.max(0).min(lifetime_vested_micro.max(0));
    next.state = VestingState::Impaired;
    next.impairment_micro = impairment_micro;
    SupersedeOutcome {
        entry: next,
        clawback_micro: 0,
        impairment_micro,
    }
}

/// Why a dividend statement could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DividendError {
    /// The period is not a `YYYY-MM` month.
    InvalidPeriod(String),
    /// The opening balance was negative.
    NegativeOpening(i64),
}

impl fmt::Display for DividendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DividendError::InvalidPeriod(period) => {
                write!(f, "invalid dividend period {period:?} (expected YYYY-MM)")
            }
            DividendError::NegativeOpening(opening) => {
                write!(f, "negative dividend opening balance {opening}")
            }
        }
    }
}

impl std::error::Error for DividendError {}

fn clamp_i128(value: i128) -> i64 {
    value.clamp(i64::MIN as i128, i64::MAX as i128) as i64
}

/// One period's dividend statement: the opening pool balance, every
/// entry issued in the period, and the `policy_hash` of the published
/// weights that priced them. Totals are pool totals only; entries are
/// ledger rows in issuance order, never a ranking of anyone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DividendStatement {
    /// Always [`DIVIDEND_FORMAT`] in a built statement.
    pub format: String,
    /// Statement period, `YYYY-MM`.
    pub period: String,
    /// Hash of the policy (weights, vesting, caps) that priced the rows.
    pub policy_hash: String,
    /// Pool balance carried into the period, in micro-points.
    pub opening_micro: i64,
    /// Entries issued in this period, in issuance order.
    pub entries: Vec<DividendEntry>,
}

impl DividendStatement {
    /// Build an empty statement for `period`, refusing a malformed
    /// period or a negative opening balance.
    pub fn try_new(
        period: &str,
        policy_hash: &str,
        opening_micro: i64,
    ) -> Result<Self, DividendError> {
        if !Self::is_valid_period(period) {
            return Err(DividendError::InvalidPeriod(period.to_string()));
        }
        if opening_micro < 0 {
            return Err(DividendError::NegativeOpening(opening_micro));
        }
        Ok(DividendStatement {
            format: DIVIDEND_FORMAT.to_string(),
            period: period.to_string(),
            policy_hash: policy_hash.to_string(),
            opening_micro,
            entries: Vec::new(),
        })
    }

    /// Whether `period` is a `YYYY-MM` month with month in `01..=12`.
    pub fn is_valid_period(period: &str) -> bool {
        let bytes = period.as_bytes();
        if bytes.len() != 7 || bytes[4] != b'-' {
            return false;
        }
        if !bytes[..4].iter().all(|b| b.is_ascii_digit())
            || !bytes[5..].iter().all(|b| b.is_ascii_digit())
        {
            return false;
        }
        let month = (bytes[5] - b'0') as i64 * 10 + (bytes[6] - b'0') as i64;
        (1..=12).contains(&month)
    }

    fn sum_micro(
        &self,
        keep: impl Fn(&DividendEntry) -> bool,
        amount: impl Fn(&DividendEntry) -> i64,
    ) -> i64 {
        let total: i128 = self
            .entries
            .iter()
            .filter(|entry| keep(entry))
            .map(|entry| amount(entry) as i128)
            .sum();
        clamp_i128(total)
    }

    /// Gross points issued by this period's entries, in micro-points.
    pub fn issued_micro(&self) -> i64 {
        self.sum_micro(|_| true, |entry| entry.vrp_micro)
    }

    /// Points still pending vesting, in micro-points.
    pub fn pending_micro(&self) -> i64 {
        self.sum_micro(
            |entry| entry.state == VestingState::Pending,
            |entry| entry.vrp_micro,
        )
    }

    /// Points that vested and stand, in micro-points.
    pub fn vested_micro(&self) -> i64 {
        self.sum_micro(
            |entry| entry.state == VestingState::Vested,
            |entry| entry.vrp_micro,
        )
    }

    /// Points clawed back before vesting, in micro-points.
    pub fn clawbacks_micro(&self) -> i64 {
        self.sum_micro(
            |entry| entry.state == VestingState::ClawedBack,
            |entry| entry.vrp_micro,
        )
    }

    /// Points impaired after vesting, in micro-points (the capped
    /// amounts actually applied, not the entries' full values).
    pub fn impairments_micro(&self) -> i64 {
        self.sum_micro(
            |entry| entry.state == VestingState::Impaired,
            |entry| entry.impairment_micro,
        )
    }

    /// Closing balance: `opening + issued - clawbacks - impairments`.
    pub fn closing_micro(&self) -> i64 {
        clamp_i128(
            self.opening_micro as i128 + self.issued_micro() as i128
                - self.clawbacks_micro() as i128
                - self.impairments_micro() as i128,
        )
    }

    /// Whether every entry's split balances (per-reuse conservation).
    pub fn splits_balance(&self) -> bool {
        self.entries.iter().all(DividendEntry::split_balances)
    }

    /// Whether the statement reconciles: every split balances, the
    /// opening is non-negative, and the closing balance equals
    /// `opening + issued - clawbacks - impairments` exactly.
    pub fn reconciles(&self) -> bool {
        self.opening_micro >= 0
            && self.splits_balance()
            && self.closing_micro() as i128
                == self.opening_micro as i128 + self.issued_micro() as i128
                    - self.clawbacks_micro() as i128
                    - self.impairments_micro() as i128
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_800_000_000_000;
    const VRP: i64 = 5 * MICRO_PER_VRP;

    fn issuance(vrp_micro: i64, issued_at_ms: i64) -> DividendIssuance {
        DividendIssuance {
            asset_id: "asset-1".to_string(),
            author: "author-a".to_string(),
            verifier: Some("verifier-b".to_string()),
            maintainer: Some("maintainer-c".to_string()),
            project_pool: "project-pool-1".to_string(),
            outcome: OutcomeKind::CitedInAnswer,
            vrp_micro,
            issued_at_ms,
        }
    }

    fn entry(vrp_micro: i64) -> DividendEntry {
        DividendEntry::issue(issuance(vrp_micro, T0))
    }

    #[test]
    fn worked_example_matches_spec_arithmetic() {
        // Base 10 points, cited (1.0), fresh (1.0), fourth reuse this
        // period (1/sqrt(4) = 0.5) -> 5 points, split 2.5 / 1.0 / 0.75 / 0.75.
        let vrp = verified_reuse_points_micro(
            10 * MICRO_PER_VRP,
            OutcomeKind::CitedInAnswer,
            1_000,
            4,
            false,
        );
        assert_eq!(vrp, VRP);
        let split = split_vrp(vrp, true, true);
        assert_eq!(split.author_micro, 2_500_000);
        assert_eq!(split.verifier_micro, 1_000_000);
        assert_eq!(split.maintainer_micro, 750_000);
        assert_eq!(split.project_pool_micro, 750_000);
        assert!(split.balances(vrp));
    }

    #[test]
    fn diminishing_and_outcome_weights() {
        assert!((diminishing_factor(1) - 1.0).abs() < 1e-12);
        assert!((diminishing_factor(4) - 0.5).abs() < 1e-12);
        assert!((diminishing_factor(100) - 0.1).abs() < 1e-12);
        assert_eq!(diminishing_factor(0), 0.0);
        assert_eq!(diminishing_milli(1), 1_000);
        assert_eq!(diminishing_milli(4), 500);
        assert_eq!(diminishing_milli(100), 100);
        assert_eq!(diminishing_milli(0), 0);

        for (outcome, expected_points) in [
            (OutcomeKind::CitedInAnswer, 10),
            (OutcomeKind::TouchedByEdit, 10),
            (OutcomeKind::HumanKept, 5),
            (OutcomeKind::AdmittedOnly, 1),
            (OutcomeKind::NotRecorded, 0),
        ] {
            assert_eq!(
                verified_reuse_points_micro(10 * MICRO_PER_VRP, outcome, 1_000, 1, false,),
                expected_points * MICRO_PER_VRP,
                "{}",
                outcome.as_str()
            );
        }
        // Rank zero, expired freshness, and a negative base earn nothing;
        // freshness above fresh clamps to full weight.
        assert_eq!(
            verified_reuse_points_micro(
                10 * MICRO_PER_VRP,
                OutcomeKind::CitedInAnswer,
                1_000,
                0,
                false
            ),
            0
        );
        assert_eq!(
            verified_reuse_points_micro(
                10 * MICRO_PER_VRP,
                OutcomeKind::CitedInAnswer,
                0,
                1,
                false
            ),
            0
        );
        assert_eq!(
            verified_reuse_points_micro(-10, OutcomeKind::CitedInAnswer, 1_000, 1, false),
            0
        );
        assert_eq!(
            verified_reuse_points_micro(
                10 * MICRO_PER_VRP,
                OutcomeKind::CitedInAnswer,
                2_000,
                1,
                false
            ),
            10 * MICRO_PER_VRP
        );
    }

    #[test]
    fn t2_self_reuse_vests_zero() {
        assert_eq!(
            verified_reuse_points_micro(
                10 * MICRO_PER_VRP,
                OutcomeKind::CitedInAnswer,
                1_000,
                1,
                true
            ),
            0
        );
        let earned = verified_reuse_points_micro(
            10 * MICRO_PER_VRP,
            OutcomeKind::CitedInAnswer,
            1_000,
            1,
            true,
        );
        let issued = DividendEntry::issue(issuance(earned, T0));
        assert_eq!(issued.vrp_micro, 0);
        assert_eq!(issued.split.total_micro(), 0);
        assert!(issued.split_balances());
    }

    #[test]
    fn absent_roles_fall_to_project_pool_and_splits_always_balance() {
        // Self-verified: verifier is the author, so the verifier share
        // falls to the project pool instead of vanishing.
        let mut self_verified = issuance(VRP, T0);
        self_verified.verifier = Some("author-a".to_string());
        let issued = DividendEntry::issue(self_verified);
        assert_eq!(issued.split.verifier_micro, 0);
        assert_eq!(issued.split.author_micro, 2_500_000);
        assert_eq!(issued.split.maintainer_micro, 750_000);
        assert_eq!(issued.split.project_pool_micro, 1_750_000);
        assert!(issued.split_balances());

        // No maintainer of record: that share falls to the pool too.
        let no_maintainer = split_vrp(VRP, true, false);
        assert_eq!(no_maintainer.maintainer_micro, 0);
        assert_eq!(no_maintainer.project_pool_micro, 1_500_000);
        assert!(no_maintainer.balances(VRP));

        // Odd amounts still conserve exactly; the pool absorbs the rest.
        for amount in [1_i64, 7, 999_983, VRP] {
            assert!(split_vrp(amount, true, true).balances(amount), "{amount}");
            assert!(split_vrp(amount, false, false).balances(amount), "{amount}");
        }
        assert_eq!(split_vrp(1, true, true).project_pool_micro, 1);
        assert_eq!(split_vrp(-5, true, true).total_micro(), 0);
    }

    #[test]
    fn vesting_boundary_is_thirty_days_inclusive() {
        let issued = entry(VRP);
        assert_eq!(VESTING_MS, 30 * DAY_MS);
        assert_eq!(issued.vest_at_ms, T0 + VESTING_MS);
        assert!(!issued.is_vested_at(issued.vest_at_ms - 1));
        assert!(issued.is_vested_at(issued.vest_at_ms));
        assert_eq!(
            issued.vest(issued.vest_at_ms - 1).state,
            VestingState::Pending
        );
        assert_eq!(issued.vest(issued.vest_at_ms).state, VestingState::Vested);
        // The handed entry is never mutated.
        assert_eq!(issued.state, VestingState::Pending);
    }

    #[test]
    fn t4_supersede_before_vest_claws_back_in_full() {
        let issued = entry(VRP);
        let outcome = claw_back_on_supersede(&issued, T0 + 10 * DAY_MS, VRP);
        assert_eq!(outcome.entry.state, VestingState::ClawedBack);
        assert_eq!(outcome.clawback_micro, VRP);
        assert_eq!(outcome.impairment_micro, 0);
        assert_eq!(issued.state, VestingState::Pending);

        // Re-applying to the terminal entry moves nothing.
        let again = claw_back_on_supersede(&outcome.entry, T0 + 11 * DAY_MS, VRP);
        assert_eq!(again.entry.state, VestingState::ClawedBack);
        assert_eq!(again.clawback_micro, 0);
        assert_eq!(again.impairment_micro, 0);

        // At exactly the vesting instant the entry counts as vested:
        // impairment, not clawback.
        let at_vest = claw_back_on_supersede(&issued, issued.vest_at_ms, VRP);
        assert_eq!(at_vest.entry.state, VestingState::Impaired);
        assert_eq!(at_vest.clawback_micro, 0);
        assert_eq!(at_vest.impairment_micro, VRP);
    }

    #[test]
    fn supersede_after_vest_impairs_capped_at_lifetime_vested() {
        let vested = entry(VRP).vest(T0 + VESTING_MS);
        assert_eq!(vested.state, VestingState::Vested);

        let outcome = claw_back_on_supersede(&vested, T0 + 40 * DAY_MS, 10 * MICRO_PER_VRP);
        assert_eq!(outcome.entry.state, VestingState::Impaired);
        assert_eq!(outcome.clawback_micro, 0);
        assert_eq!(outcome.impairment_micro, VRP);
        assert_eq!(outcome.entry.impairment_micro, VRP);
        assert!(outcome.entry.split_balances());

        // The cap binds: impairment never exceeds the lifetime vested
        // total, and a negative lifetime total impairs nothing.
        let capped = claw_back_on_supersede(&vested, T0 + 40 * DAY_MS, 2 * MICRO_PER_VRP);
        assert_eq!(capped.impairment_micro, 2 * MICRO_PER_VRP);
        let floored = claw_back_on_supersede(&vested, T0 + 40 * DAY_MS, -5);
        assert_eq!(floored.entry.state, VestingState::Impaired);
        assert_eq!(floored.impairment_micro, 0);

        // The handed vested entry is untouched.
        assert_eq!(vested.state, VestingState::Vested);
        assert_eq!(vested.impairment_micro, 0);
    }

    #[test]
    fn t1_statement_reconciles_opening_to_closing() {
        let opening = 7 * MICRO_PER_VRP;
        let mut statement =
            DividendStatement::try_new("2026-12", "policy-hash-1", opening).unwrap();
        assert_eq!(statement.format, DIVIDEND_FORMAT);
        assert_eq!(statement.period, "2026-12");

        let vested = entry(VRP).vest(T0 + VESTING_MS);
        let pending = entry(3 * MICRO_PER_VRP);
        let clawed = claw_back_on_supersede(&entry(4 * MICRO_PER_VRP), T0 + DAY_MS, 0).entry;
        let impaired = claw_back_on_supersede(
            &entry(6 * MICRO_PER_VRP).vest(T0 + VESTING_MS),
            T0 + 40 * DAY_MS,
            6 * MICRO_PER_VRP,
        )
        .entry;
        statement.entries = vec![vested, pending, clawed, impaired];

        assert_eq!(statement.issued_micro(), 18 * MICRO_PER_VRP);
        assert_eq!(statement.vested_micro(), VRP);
        assert_eq!(statement.pending_micro(), 3 * MICRO_PER_VRP);
        assert_eq!(statement.clawbacks_micro(), 4 * MICRO_PER_VRP);
        assert_eq!(statement.impairments_micro(), 6 * MICRO_PER_VRP);
        assert_eq!(statement.closing_micro(), 15 * MICRO_PER_VRP);
        assert!(statement.splits_balance());
        assert!(statement.reconciles());

        // A tampered split breaks both conservation and reconciliation.
        statement.entries[0].split.author_micro += 1;
        assert!(!statement.splits_balance());
        assert!(!statement.reconciles());
    }

    #[test]
    fn period_validation_and_empty_statement() {
        assert!(DividendStatement::is_valid_period("2026-12"));
        assert!(DividendStatement::is_valid_period("1999-01"));
        for bad in [
            "2026-13",
            "2026-00",
            "2026-1",
            "202612",
            "abcd-ef",
            "2026-12-01",
            "",
        ] {
            assert!(!DividendStatement::is_valid_period(bad), "{bad}");
            assert!(matches!(
                DividendStatement::try_new(bad, "policy-hash-1", 0),
                Err(DividendError::InvalidPeriod(_))
            ));
        }
        assert_eq!(
            DividendStatement::try_new("2026-12", "policy-hash-1", -1),
            Err(DividendError::NegativeOpening(-1))
        );

        let empty = DividendStatement::try_new("2026-12", "policy-hash-1", 42).unwrap();
        assert!(empty.entries.is_empty());
        assert_eq!(empty.closing_micro(), 42);
        assert!(empty.reconciles());
    }
}
