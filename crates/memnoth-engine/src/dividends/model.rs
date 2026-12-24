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
/// One cross-principal reuse handed to [`build_statement`]. Mirrors the
/// [`DividendEntry`] fields the builder needs, plus the inputs the
/// points formula requires: the policy base value for the source kind,
/// a freshness factor already derived from the source's decay, and the
/// reusing principal, from whom self-reuse is derived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DividendReuseEvent {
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
    /// Principal key that reused the source.
    pub reuser: String,
    /// Outcome evidence for this reuse.
    pub outcome: OutcomeKind,
    /// Reuse instant, in milliseconds since the epoch.
    pub at_ms: i64,
    /// Policy table base value for the source kind, in micro-points.
    pub base_micro: i64,
    /// Freshness in thousandths (1000 fresh, 0 expired/superseded).
    pub freshness_milli: i64,
    /// Whether this reuse's source is known superseded at build time.
    pub superseded: bool,
}
