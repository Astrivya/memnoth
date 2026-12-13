//! Overnight shifts — pure contract, assignment and morning-brief core.
//!
//! A shift is one human-approved, time-boxed and budget-boxed night of
//! fleet work. A [`ShiftContract`] names the owner, the window, the spend
//! budget, the risk classes allowed tonight and the assignment cap. Work
//! happens only as [`ShiftAssignment`]s leased inside that contract, and
//! the night's single deliverable is a sealed [`MorningBrief`]: candidates
//! produced, measured spend and blockers, bound by a SHA-256 seal digest
//! over its canonical form.
//!
//! Everything here is data and predicates — no vault access, no I/O, no
//! clock reads (callers pass `now_ms`), no model calls. Persistence,
//! leasing, worker execution and the morning review surface land in later
//! slices and consume these types.
//!
//! Fail-closed rules baked into the gates:
//!
//! * [`contract_allows`] refuses anything outside the window, over the
//!   budget, in a risk class the contract does not allow, past the
//!   assignment cap, or in a terminal assignment state;
//! * no approved, valid contract means no assignment proceeds;
//! * [`merge_gate`] blocks every merge decision until a sealed, verified
//!   morning brief exists — `MergeGate::NoBrief` is blocked, never ready.
//!
//! There is deliberately no overnight merge path in this module: the
//! merge gate only says a morning decision *may* be considered once the
//! brief is sealed. Accepting a candidate stays a separate human act in
//! a later slice.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Wire-format identifier carried in the morning-brief seal preimage.
pub const MORNING_BRIEF_FORMAT: &str = "mn-morning-brief/1";

/// A risk class an overnight assignment may run under.
///
/// `R0` is read-only work, `R1` adds worktree-only writes whose results
/// stay candidate branches, and `R2` adds external-command workers under
/// user templates. There is no overnight class for merging or publishing:
/// that act exists only as the morning decision after a brief is sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RiskClass {
    /// Read-only work: no writes, no claims.
    R0,
    /// Worktree-only writes; results stay candidate branches overnight.
    R1,
    /// Worktree writes plus external-command workers under user templates.
    R2,
}

impl RiskClass {
    /// Stable string form of the risk class.
    pub fn as_str(&self) -> &'static str {
        match self {
            RiskClass::R0 => "R0",
            RiskClass::R1 => "R1",
            RiskClass::R2 => "R2",
        }
    }
}

/// Lifecycle state of one [`ShiftAssignment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShiftAssignmentState {
    /// Leased inside the contract but not yet running.
    Queued,
    /// Currently running under its lease.
    Running,
    /// Finished with a usable result.
    Done,
    /// Stopped on a blocker; will not proceed without a morning decision.
    Blocked,
}

impl ShiftAssignmentState {
    /// Stable string form of the state.
    pub fn as_str(&self) -> &'static str {
        match self {
            ShiftAssignmentState::Queued => "queued",
            ShiftAssignmentState::Running => "running",
            ShiftAssignmentState::Done => "done",
            ShiftAssignmentState::Blocked => "blocked",
        }
    }

    /// Whether the assignment can still start or continue: `Queued` may
    /// start and `Running` may continue; `Done` and `Blocked` may not.
    pub fn is_runnable(&self) -> bool {
        matches!(
            self,
            ShiftAssignmentState::Queued | ShiftAssignmentState::Running
        )
    }
}

/// One human-approved night: the contract every assignment runs inside.
///
/// `spent_micros` and `leased_assignment_count` are the coordinator's
/// counters at decision time; the gate reads them as current values and
/// never extends the window, the budget or the cap on its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShiftContract {
    /// Identifier of this shift; morning briefs carry the same id.
    pub shift_id: String,
    /// Human who approved the contract. Only the owner's act accepts or
    /// vetoes candidates in the morning.
    pub owner: String,
    /// Window start, milliseconds since the epoch (inclusive).
    pub window_start_ms: i64,
    /// Hard stop, milliseconds since the epoch (exclusive): no new work
    /// starts at or after this instant.
    pub window_end_ms: i64,
    /// Hard spend envelope for the whole shift, in micros.
    pub budget_micros: u64,
    /// Spend already booked against the budget, in micros.
    #[serde(default)]
    pub spent_micros: u64,
    /// Risk classes assignments may run under tonight. Empty is invalid.
    pub risk_classes_allowed: Vec<RiskClass>,
    /// Maximum number of assignments leased under this contract.
    pub max_assignments: u32,
    /// Assignments leased so far under this contract.
    #[serde(default)]
    pub leased_assignment_count: u32,
}

impl ShiftContract {
    /// Build a contract with zero booked spend and no leases yet.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        shift_id: impl Into<String>,
        owner: impl Into<String>,
        window_start_ms: i64,
        window_end_ms: i64,
        budget_micros: u64,
        risk_classes_allowed: Vec<RiskClass>,
        max_assignments: u32,
    ) -> Self {
        ShiftContract {
            shift_id: shift_id.into(),
            owner: owner.into(),
            window_start_ms,
            window_end_ms,
            budget_micros,
            spent_micros: 0,
            risk_classes_allowed,
            max_assignments,
            leased_assignment_count: 0,
        }
    }

    /// Whether the contract is well-formed enough to gate anything: an
    /// identified shift and owner, a forward window, at least one risk
    /// class, and a positive assignment cap.
    pub fn is_valid(&self) -> bool {
        !self.shift_id.trim().is_empty()
            && !self.owner.trim().is_empty()
            && self.window_end_ms > self.window_start_ms
            && !self.risk_classes_allowed.is_empty()
            && self.max_assignments > 0
    }

    /// Whether `now_ms` falls inside the half-open window
    /// `[window_start_ms, window_end_ms)`.
    pub fn is_within_window(&self, now_ms: i64) -> bool {
        now_ms >= self.window_start_ms && now_ms < self.window_end_ms
    }

    /// Whether an assignment in `risk_class` may run under this contract.
    pub fn allows_risk_class(&self, risk_class: RiskClass) -> bool {
        self.risk_classes_allowed.contains(&risk_class)
    }
}

/// One tasked slice leased inside a [`ShiftContract`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShiftAssignment {
    /// Reference to the board task this assignment executes.
    pub task_ref: String,
    /// Risk class the assignment runs under; the contract must allow it.
    pub risk_class: RiskClass,
    /// Current lifecycle state.
    pub state: ShiftAssignmentState,
    /// Estimated spend of this assignment, in micros. Booked against the
    /// contract budget by the gate.
    pub estimated_cost_micros: u64,
}

impl ShiftAssignment {
    /// Build an assignment from its task reference, risk class, state and
    /// estimated cost in micros.
    pub fn new(
        task_ref: impl Into<String>,
        risk_class: RiskClass,
        state: ShiftAssignmentState,
        estimated_cost_micros: u64,
    ) -> Self {
        ShiftAssignment {
            task_ref: task_ref.into(),
            risk_class,
            state,
            estimated_cost_micros,
        }
    }

    /// Whether the assignment may start or continue on its own terms: a
    /// named task in a runnable state.
    pub fn is_runnable(&self) -> bool {
        !self.task_ref.trim().is_empty() && self.state.is_runnable()
    }
}

/// Why [`contract_allows`] refused an assignment. The first matching
/// denial in [`contract_denial`]'s precedence order wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContractDenial {
    /// The contract itself is malformed (see [`ShiftContract::is_valid`]).
    InvalidContract,
    /// `now_ms` is before the window start or at/after the hard stop.
    OutsideWindow,
    /// The assignment has no task reference, or is `Done`/`Blocked`.
    AssignmentNotRunnable,
    /// The assignment's risk class is not allowed by the contract.
    RiskClassNotAllowed,
    /// The contract's assignment cap is already reached.
    AssignmentLimitReached,
    /// Booked spend plus the assignment's estimate exceeds the budget
    /// (or overflows it).
    OverBudget,
}

impl ContractDenial {
    /// Stable string form of the denial.
    pub fn as_str(&self) -> &'static str {
        match self {
            ContractDenial::InvalidContract => "invalid_contract",
            ContractDenial::OutsideWindow => "outside_window",
            ContractDenial::AssignmentNotRunnable => "assignment_not_runnable",
            ContractDenial::RiskClassNotAllowed => "risk_class_not_allowed",
            ContractDenial::AssignmentLimitReached => "assignment_limit_reached",
            ContractDenial::OverBudget => "over_budget",
        }
    }
}

/// The first reason `assignment` may not proceed under `contract` at
/// `now_ms`, or `None` when it may. Precedence: invalid contract,
/// outside window, not runnable, risk class, assignment cap, budget.
pub fn contract_denial(
    contract: &ShiftContract,
    assignment: &ShiftAssignment,
    now_ms: i64,
) -> Option<ContractDenial> {
    if !contract.is_valid() {
        return Some(ContractDenial::InvalidContract);
    }
    if !contract.is_within_window(now_ms) {
        return Some(ContractDenial::OutsideWindow);
    }
    if !assignment.is_runnable() {
        return Some(ContractDenial::AssignmentNotRunnable);
    }
    if !contract.allows_risk_class(assignment.risk_class) {
        return Some(ContractDenial::RiskClassNotAllowed);
    }
    if contract.leased_assignment_count >= contract.max_assignments {
        return Some(ContractDenial::AssignmentLimitReached);
    }
    let projected = contract
        .spent_micros
        .checked_add(assignment.estimated_cost_micros);
    match projected {
        Some(total) if total <= contract.budget_micros => None,
        _ => Some(ContractDenial::OverBudget),
    }
}

/// Whether `assignment` may start or continue under `contract` at
/// `now_ms`. Fail-closed: anything outside the window, over the budget,
/// in a disallowed risk class, past the assignment cap, or not runnable
/// is refused.
pub fn contract_allows(
    contract: &ShiftContract,
    assignment: &ShiftAssignment,
    now_ms: i64,
) -> bool {
    contract_denial(contract, assignment, now_ms).is_none()
}

/// The night's single deliverable: what the shift produced, what it
/// spent, and what blocked it, sealed for morning review.
///
/// `seal_digest` is the SHA-256 (hex) of the canonical seal preimage —
/// format tag, shift id, seal time, spend, and the sorted candidates and
/// blockers with their counts. It is empty until the brief is sealed.
/// The digest is tamper evidence over the brief's own fields: anyone can
/// recompute it, so a verified seal proves "these bytes are the bytes
/// that were sealed", never that a trusted party endorsed them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MorningBrief {
    /// Identifier of the shift this brief closes.
    pub shift_id: String,
    /// Candidate task references produced overnight, in brief order.
    pub candidates_produced: Vec<String>,
    /// Total spend booked for the shift, in micros.
    pub spend_micros: u64,
    /// Blocking lines for the morning queue (failed verifies, exhausted
    /// budgets, deferred approvals), in brief order.
    pub blockers: Vec<String>,
    /// Whether the coordinator has sealed this brief at shift end.
    pub sealed: bool,
    /// When the brief was sealed, milliseconds since the epoch. `None`
    /// until sealed with a timestamp.
    #[serde(default)]
    pub sealed_at_ms: Option<i64>,
    /// SHA-256 hex seal digest; empty until sealed.
    #[serde(default)]
    pub seal_digest: String,
}

impl MorningBrief {
    /// Build an unsealed brief for `shift_id`.
    pub fn new(
        shift_id: impl Into<String>,
        candidates_produced: Vec<String>,
        spend_micros: u64,
        blockers: Vec<String>,
    ) -> Self {
        MorningBrief {
            shift_id: shift_id.into(),
            candidates_produced,
            spend_micros,
            blockers,
            sealed: false,
            sealed_at_ms: None,
            seal_digest: String::new(),
        }
    }

    /// SHA-256 (hex) of the canonical seal preimage of the current
    /// fields. Reordering candidates or blockers does not change the
    /// digest; changing any field — including a duplicate entry, via the
    /// counts — does.
    pub fn compute_seal_digest(&self) -> String {
        let mut preimage = String::from(MORNING_BRIEF_FORMAT);
        preimage.push('\n');
        push_field(&mut preimage, "shift", &self.shift_id);
        let sealed_at = match self.sealed_at_ms {
            Some(ms) => ms.to_string(),
            None => "none".to_string(),
        };
        push_field(&mut preimage, "sealed_at_ms", &sealed_at);
        push_field(
            &mut preimage,
            "spend_micros",
            &self.spend_micros.to_string(),
        );
        push_field(
            &mut preimage,
            "candidates_count",
            &self.candidates_produced.len().to_string(),
        );
        for candidate in sorted_values(&self.candidates_produced) {
            push_field(&mut preimage, "candidate", candidate);
        }
        push_field(
            &mut preimage,
            "blockers_count",
            &self.blockers.len().to_string(),
        );
        for blocker in sorted_values(&self.blockers) {
            push_field(&mut preimage, "blocker", blocker);
        }
        sha256_hex(&preimage)
    }

    /// Seal the brief at `sealed_at_ms`: records the seal time, marks the
    /// brief sealed and stamps the seal digest over the sealed fields.
    /// Re-sealing after a change re-stamps the digest; that is an
    /// explicit coordinator act, never a silent rewrite.
    pub fn seal_at(&mut self, sealed_at_ms: i64) {
        self.sealed_at_ms = Some(sealed_at_ms);
        self.sealed = true;
        self.seal_digest = self.compute_seal_digest();
    }

    /// Seal the brief without recording a seal time.
    pub fn seal(&mut self) {
        self.sealed = true;
        self.seal_digest = self.compute_seal_digest();
    }

    /// Whether the brief is sealed and its stored digest still matches
    /// the recomputed digest of its current fields.
    pub fn verify_seal(&self) -> bool {
        self.sealed
            && !self.seal_digest.is_empty()
            && self.seal_digest == self.compute_seal_digest()
    }
}

/// Result of the merge gate: whether a merge decision may be considered
/// at all. Only `Ready` permits proceeding — to the morning human's
/// accept act, which lives in a later slice. Every other variant is
/// blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeGate {
    /// No morning brief exists for the shift. Blocked.
    NoBrief,
    /// A brief exists but the coordinator has not sealed it. Blocked.
    BriefNotSealed,
    /// The brief is sealed but its digest no longer matches its fields.
    /// Blocked.
    BriefDigestMismatch,
    /// The brief belongs to a different shift than the decision's.
    /// Blocked.
    ShiftMismatch,
    /// A sealed, verified brief exists; a merge decision may proceed to
    /// the human accept act.
    Ready,
}

impl MergeGate {
    /// Stable string form of the gate result.
    pub fn as_str(&self) -> &'static str {
        match self {
            MergeGate::NoBrief => "no_brief",
            MergeGate::BriefNotSealed => "brief_not_sealed",
            MergeGate::BriefDigestMismatch => "brief_digest_mismatch",
            MergeGate::ShiftMismatch => "shift_mismatch",
            MergeGate::Ready => "ready",
        }
    }

    /// Whether a merge decision may proceed to the human accept act.
    pub fn is_ready(&self) -> bool {
        matches!(self, MergeGate::Ready)
    }

    /// Whether the merge decision is blocked. Everything except `Ready`
    /// blocks, including `NoBrief`.
    pub fn is_blocked(&self) -> bool {
        !self.is_ready()
    }
}

/// Gate a merge decision on the brief alone: no brief, an unsealed
/// brief, or a brief whose seal no longer verifies all block.
pub fn merge_gate(brief: Option<&MorningBrief>) -> MergeGate {
    match brief {
        None => MergeGate::NoBrief,
        Some(brief) if !brief.sealed => MergeGate::BriefNotSealed,
        Some(brief) if !brief.verify_seal() => MergeGate::BriefDigestMismatch,
        Some(_) => MergeGate::Ready,
    }
}

/// Gate a merge decision on brief existence, seal state and shift
/// identity: the brief must be the sealed brief of `expected_shift_id`.
pub fn merge_gate_for_shift(expected_shift_id: &str, brief: Option<&MorningBrief>) -> MergeGate {
    match brief {
        None => MergeGate::NoBrief,
        Some(brief) => {
            if brief.shift_id != expected_shift_id {
                return MergeGate::ShiftMismatch;
            }
            merge_gate(Some(brief))
        }
    }
}

/// Render a one-line summary of `brief` for human review: the shift id,
/// candidate count, spend in micros, blocker count and seal state.
/// Pure — it reads only the brief's fields and never mutates it.
pub fn render_morning_brief(brief: &MorningBrief) -> String {
    format!(
        "shift {} candidates={} spend={} blockers={} sealed={}",
        brief.shift_id,
        brief.candidates_produced.len(),
        brief.spend_micros,
        brief.blockers.len(),
        brief.sealed,
    )
}

fn sha256_hex(preimage: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(preimage.as_bytes());
    hex::encode(hasher.finalize())
}

fn push_field(out: &mut String, label: &str, value: &str) {
    out.push_str(label);
    out.push('=');
    out.push_str(&serde_json::to_string(value).unwrap_or_default());
    out.push('\n');
}

fn sorted_values(values: &[String]) -> Vec<&str> {
    let mut sorted: Vec<&str> = values.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    sorted
}

#[cfg(test)]
mod tests {
    use super::*;

    const START_MS: i64 = 1_700_000_000_000;
    const END_MS: i64 = START_MS + 28_800_000;

    fn strings(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn contract() -> ShiftContract {
        ShiftContract::new(
            "shift-1",
            "owner-1",
            START_MS,
            END_MS,
            10_000,
            vec![RiskClass::R0, RiskClass::R1],
            4,
        )
    }

    fn assignment() -> ShiftAssignment {
        ShiftAssignment::new("task-1", RiskClass::R1, ShiftAssignmentState::Queued, 500)
    }

    fn sealed_brief() -> MorningBrief {
        let mut brief = MorningBrief::new(
            "shift-1",
            strings(&["task-2", "task-1"]),
            2_500,
            strings(&["task-3 verify_failed"]),
        );
        brief.seal_at(END_MS);
        brief
    }

    #[test]
    fn contract_allows_inside_window_with_allowed_risk_and_budget() {
        assert!(contract_allows(&contract(), &assignment(), START_MS));
        assert!(contract_allows(&contract(), &assignment(), END_MS - 1));

        let mut running = assignment();
        running.state = ShiftAssignmentState::Running;
        assert!(contract_allows(&contract(), &running, START_MS));
    }

    #[test]
    fn contract_fails_closed_outside_the_window() {
        let denied = contract_denial(&contract(), &assignment(), START_MS - 1);
        assert_eq!(denied, Some(ContractDenial::OutsideWindow));

        let at_hard_stop = contract_denial(&contract(), &assignment(), END_MS);
        assert_eq!(at_hard_stop, Some(ContractDenial::OutsideWindow));
        assert!(!contract_allows(&contract(), &assignment(), END_MS));
    }

    #[test]
    fn contract_fails_closed_over_budget() {
        let mut over = assignment();
        over.estimated_cost_micros = 10_001;
        assert_eq!(
            contract_denial(&contract(), &over, START_MS),
            Some(ContractDenial::OverBudget)
        );

        let mut spent_contract = contract();
        spent_contract.spent_micros = 9_800;
        assert_eq!(
            contract_denial(&spent_contract, &assignment(), START_MS),
            Some(ContractDenial::OverBudget)
        );

        spent_contract.spent_micros = 9_500;
        assert!(contract_allows(&spent_contract, &assignment(), START_MS));

        let mut overflowing = contract();
        overflowing.spent_micros = u64::MAX;
        assert_eq!(
            contract_denial(&overflowing, &assignment(), START_MS),
            Some(ContractDenial::OverBudget)
        );
    }

    #[test]
    fn contract_fails_closed_on_disallowed_risk_class() {
        let mut assignment = assignment();
        assignment.risk_class = RiskClass::R2;
        assert_eq!(
            contract_denial(&contract(), &assignment, START_MS),
            Some(ContractDenial::RiskClassNotAllowed)
        );
        assert!(!contract().allows_risk_class(RiskClass::R2));
        assert!(contract().allows_risk_class(RiskClass::R1));
    }

    #[test]
    fn contract_fails_closed_at_assignment_cap_and_when_not_runnable() {
        let mut capped = contract();
        capped.leased_assignment_count = capped.max_assignments;
        assert_eq!(
            contract_denial(&capped, &assignment(), START_MS),
            Some(ContractDenial::AssignmentLimitReached)
        );

        for state in [ShiftAssignmentState::Done, ShiftAssignmentState::Blocked] {
            let terminal = ShiftAssignment::new("task-1", RiskClass::R1, state, 500);
            assert_eq!(
                contract_denial(&contract(), &terminal, START_MS),
                Some(ContractDenial::AssignmentNotRunnable)
            );
        }

        let unnamed = ShiftAssignment::new(" ", RiskClass::R1, ShiftAssignmentState::Queued, 0);
        assert_eq!(
            contract_denial(&contract(), &unnamed, START_MS),
            Some(ContractDenial::AssignmentNotRunnable)
        );
    }

    #[test]
    fn contract_fails_closed_when_invalid() {
        let mut backward = contract();
        backward.window_end_ms = backward.window_start_ms;
        assert!(!backward.is_valid());
        assert_eq!(
            contract_denial(&backward, &assignment(), START_MS),
            Some(ContractDenial::InvalidContract)
        );

        let mut ownerless = contract();
        ownerless.owner = String::new();
        assert_eq!(
            contract_denial(&ownerless, &assignment(), START_MS),
            Some(ContractDenial::InvalidContract)
        );

        let mut no_risk = contract();
        no_risk.risk_classes_allowed.clear();
        assert_eq!(
            contract_denial(&no_risk, &assignment(), START_MS),
            Some(ContractDenial::InvalidContract)
        );
    }

    #[test]
    fn brief_seal_digest_is_order_insensitive_and_detects_tampering() {
        let mut brief = sealed_brief();
        assert!(brief.verify_seal());
        assert!(!brief.seal_digest.is_empty());

        let mut reordered = brief.clone();
        reordered.candidates_produced.reverse();
        reordered.blockers.reverse();
        assert_eq!(reordered.compute_seal_digest(), brief.compute_seal_digest());
        assert!(reordered.verify_seal());

        brief.spend_micros += 1;
        assert!(!brief.verify_seal());

        let mut extra_blocker = sealed_brief();
        extra_blocker.blockers.push("late blocker".to_string());
        assert!(!extra_blocker.verify_seal());

        let mut extra_candidate = sealed_brief();
        extra_candidate
            .candidates_produced
            .push("task-2".to_string());
        assert!(!extra_candidate.verify_seal());
    }

    #[test]
    fn unsealed_brief_never_verifies() {
        let brief = MorningBrief::new("shift-1", strings(&["task-1"]), 500, vec![]);
        assert!(!brief.sealed);
        assert!(brief.seal_digest.is_empty());
        assert!(!brief.verify_seal());
    }

    #[test]
    fn merge_gate_blocks_without_a_brief() {
        assert_eq!(merge_gate(None), MergeGate::NoBrief);
        assert!(merge_gate(None).is_blocked());
        assert!(!merge_gate(None).is_ready());
        assert_eq!(merge_gate_for_shift("shift-1", None), MergeGate::NoBrief);
    }

    #[test]
    fn merge_gate_blocks_unsealed_and_tampered_briefs() {
        let unsealed = MorningBrief::new("shift-1", strings(&["task-1"]), 500, vec![]);
        assert_eq!(merge_gate(Some(&unsealed)), MergeGate::BriefNotSealed);

        let mut tampered = sealed_brief();
        tampered.spend_micros += 1;
        assert_eq!(merge_gate(Some(&tampered)), MergeGate::BriefDigestMismatch);
    }

    #[test]
    fn merge_gate_ready_only_for_sealed_verified_brief_of_the_shift() {
        let brief = sealed_brief();
        assert_eq!(merge_gate(Some(&brief)), MergeGate::Ready);
        assert!(merge_gate(Some(&brief)).is_ready());
        assert_eq!(
            merge_gate_for_shift("shift-1", Some(&brief)),
            MergeGate::Ready
        );
        assert_eq!(
            merge_gate_for_shift("shift-2", Some(&brief)),
            MergeGate::ShiftMismatch
        );
    }

    #[test]
    fn render_morning_brief_is_a_single_exact_line() {
        let brief = sealed_brief();
        assert_eq!(
            render_morning_brief(&brief),
            "shift shift-1 candidates=2 spend=2500 blockers=1 sealed=true"
        );

        let mut other = MorningBrief::new("shift-2", strings(&[]), 0, strings(&[]));
        other.spend_micros = 7;
        other.sealed = true;
        assert_eq!(
            render_morning_brief(&other),
            "shift shift-2 candidates=0 spend=7 blockers=0 sealed=true"
        );
    }

    #[test]
    fn render_morning_brief_handles_an_empty_ish_brief() {
        let empty = MorningBrief::new("", strings(&[]), 0, strings(&[]));
        assert_eq!(
            render_morning_brief(&empty),
            "shift  candidates=0 spend=0 blockers=0 sealed=false"
        );
    }
}
