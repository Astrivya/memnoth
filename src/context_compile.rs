//! Pure lowering core for compiling a task's context against a target.
//!
//! A front end resolves a task into ordered candidate pieces. This module
//! lowers those pieces, a model-agnostic task IR, and one target profile
//! into a plan: which pieces are kept, in order, at what estimated cost
//! under the caller's estimator, and which were dropped and why.
//!
//! The estimator is a parameter, never a choice made here. Token counts
//! are target-specific, so the same pieces cost differently under
//! different estimators; the plan therefore stamps the target's
//! tokenizer id beside its total, and a single plan carries counts from
//! exactly one estimator. Counts are estimates unless the supplied
//! estimator is exact; this module cannot tell the difference and does
//! not pretend to.
//!
//! Exact facts are a constraint, not a preference. Every id in
//! [`TaskIr::exact_fact_ids`] is reserved against the budget before any
//! other piece is admitted. If the exact facts alone exceed the budget,
//! compilation is refused with the overflow named — an exact fact is
//! never dropped, sliced, or summarised to make a plan fit.
//!
//! [`retarget`] re-lowers the same IR for a different target: the new
//! plan is compiled against the new target's full window under the
//! supplied estimator, and the returned [`PlanDiff`] names what changed
//! against the original plan — still kept, newly dropped, newly
//! admitted. A piece dropped under both targets appears in none of the
//! three lists.
//!
//! Scope trim, learned ranking, tool lowering, and bundle/receipt
//! writing belong to later layers. Here, `task_refs` order is the
//! candidate priority order supplied by the front end, the plan
//! preserves it, and every candidate is accounted for exactly once:
//! kept, or dropped with a reason.

use std::collections::{HashMap, HashSet};

/// Model-agnostic IR for one task's candidate context.
///
/// `task_refs` are candidate piece ids in priority order: the order a
/// front end ranked them, and the order a plan preserves. `exact_fact_ids`
/// are the subset that must survive verbatim; they may never drop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskIr {
    /// Candidate piece ids, in priority order.
    pub task_refs: Vec<String>,
    /// Ids that must be kept verbatim. Each must also appear in `task_refs`.
    pub exact_fact_ids: Vec<String>,
}

impl TaskIr {
    /// Build an IR from candidate refs and the exact-fact subset.
    pub fn new(task_refs: Vec<String>, exact_fact_ids: Vec<String>) -> Self {
        Self {
            task_refs,
            exact_fact_ids,
        }
    }

    /// Whether `piece_id` is an exact fact that may never drop.
    pub fn is_exact_fact(&self, piece_id: &str) -> bool {
        self.exact_fact_ids.iter().any(|id| id == piece_id)
    }

    /// Check the shape compile relies on: no duplicate refs, no duplicate
    /// exact ids, every exact id among the refs, no empty ids.
    pub fn validate(&self) -> Result<(), CompileError> {
        for (index, piece_ref) in self.task_refs.iter().enumerate() {
            if piece_ref.is_empty() {
                return Err(CompileError::EmptyPieceId);
            }
            if self.task_refs[..index].contains(piece_ref) {
                return Err(CompileError::DuplicatePieceRef(piece_ref.clone()));
            }
        }
        for (index, fact_id) in self.exact_fact_ids.iter().enumerate() {
            if fact_id.is_empty() {
                return Err(CompileError::EmptyPieceId);
            }
            if self.exact_fact_ids[..index].contains(fact_id) {
                return Err(CompileError::DuplicateExactFactId(fact_id.clone()));
            }
            if !self.task_refs.contains(fact_id) {
                return Err(CompileError::ExactFactNotCandidate(fact_id.clone()));
            }
        }
        Ok(())
    }
}

/// One resolved candidate piece: the body a `task_ref` points at.
///
/// Front ends supply these; the IR itself carries ids only, so the same
/// IR can be re-lowered without re-resolving its sources.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CandidatePiece {
    /// Piece id, matching one entry in [`TaskIr::task_refs`].
    pub id: String,
    /// Piece text, handed to the estimator and nothing else here.
    pub text: String,
}

impl CandidatePiece {
    /// Build a candidate piece from an id and its text.
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }
}

/// The target a task is compiled for.
///
/// `tokenizer_id` names the estimator family behind the caller's
/// estimator — an exact tokenizer id when one is available, otherwise a
/// labelled estimate id such as a ratio estimator. The plan stamps it
/// on every total so an estimate is never presented as a measurement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetProfile {
    /// Model reference this profile describes.
    pub model: String,
    /// Total context window, in tokens. A compile budget may not exceed it.
    pub window_tokens: usize,
    /// Estimator identity stamped on the plan's token total.
    pub tokenizer_id: String,
}

impl TargetProfile {
    /// Build a target profile.
    pub fn new(
        model: impl Into<String>,
        window_tokens: usize,
        tokenizer_id: impl Into<String>,
    ) -> Self {
        Self {
            model: model.into(),
            window_tokens,
            tokenizer_id: tokenizer_id.into(),
        }
    }

    /// Check the profile names a model, a positive window, and an estimator.
    pub fn validate(&self) -> Result<(), CompileError> {
        if self.model.trim().is_empty() {
            return Err(CompileError::EmptyModel);
        }
        if self.window_tokens == 0 {
            return Err(CompileError::ZeroWindow);
        }
        if self.tokenizer_id.trim().is_empty() {
            return Err(CompileError::EmptyTokenizerId);
        }
        Ok(())
    }

    /// The budget a compile may use: the requested budget, refused if it
    /// reaches past this target's window.
    pub fn effective_budget(&self, budget_tokens: usize) -> Result<usize, CompileError> {
        if budget_tokens > self.window_tokens {
            return Err(CompileError::BudgetExceedsWindow {
                budget_tokens,
                window_tokens: self.window_tokens,
            });
        }
        Ok(budget_tokens)
    }
}

/// Why a candidate piece did not make it into a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    /// The remaining budget could not hold the piece.
    OverBudget,
}

impl DropReason {
    /// Stable label for a drop reason, as written to receipts.
    pub fn label(self) -> &'static str {
        match self {
            DropReason::OverBudget => "over-budget",
        }
    }
}

/// One dropped candidate piece and why it was dropped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DroppedPiece {
    /// Piece id that was left out.
    pub piece_id: String,
    /// Why it was left out.
    pub reason: DropReason,
}

/// The result of lowering one task IR for one target: an immutable plan.
///
/// `piece_ids` is the kept set in `task_refs` order. `estimated_tokens`
/// is the kept total under the estimator supplied to [`compile`], and
/// `tokenizer_id` is that estimator's stamped identity. Kept plus
/// dropped accounts for every candidate exactly once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompilePlan {
    /// Kept piece ids, in candidate order.
    pub piece_ids: Vec<String>,
    /// Estimated tokens of the kept pieces, under `tokenizer_id`.
    pub estimated_tokens: usize,
    /// Estimator identity copied from the target profile.
    pub tokenizer_id: String,
    /// Budget this plan was compiled against.
    pub budget_tokens: usize,
    /// Pieces left out, in candidate order, each with its reason.
    pub dropped: Vec<DroppedPiece>,
}

impl CompilePlan {
    /// Whether this plan preserves every exact fact of `task`.
    ///
    /// See [`check_exact_preservation`]; a plan that drops an exact fact
    /// must be treated as corrupt, never rendered as a success.
    pub fn preserves_exact_facts(&self, task: &TaskIr) -> bool {
        check_exact_preservation(task, self).is_ok()
    }
}

/// Render `plan` as a deterministic text block: a header stamped with the
/// plan's actual totals, one line per kept piece in stored order, and a
/// `kept` footer.
///
/// The header uses the plan's own fields — `estimated_tokens` under
/// `tokenizer_id`, and the budget it was compiled against — so a plan
/// never presents an estimate as a measurement: the estimator id is
/// right there beside the total. Dropped pieces are not part of the
/// rendered plan; only kept ids appear, one per line, in the order the
/// plan stored them. Lines are joined by `\n` with no trailing newline,
/// e.g.:
///
/// ```text
/// tokens=12 budget=12 tokenizer=ratio-test-4.0
/// narrative-a
/// decision-1
/// kept=2
/// ```
pub fn render_plan_text(plan: &CompilePlan) -> String {
    let mut lines = Vec::with_capacity(plan.piece_ids.len() + 2);
    lines.push(format!(
        "tokens={} budget={} tokenizer={}",
        plan.estimated_tokens, plan.budget_tokens, plan.tokenizer_id
    ));
    lines.extend(plan.piece_ids.iter().cloned());
    lines.push(format!("kept={}", plan.piece_ids.len()));
    lines.join("\n")
}

/// What changed between an original plan and a retargeted one.
///
/// All three lists are in candidate (`task_refs`) order. `kept` holds
/// pieces kept under both targets, `dropped` pieces kept originally and
/// dropped now, and `added` pieces dropped originally and kept now.
/// A piece dropped under both targets is listed nowhere: the diff
/// describes movement, not the full candidate set. Exact facts are
/// always in `kept` when a diff exists — a retarget that would move an
/// exact fact is refused before any diff is produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlanDiff {
    /// Piece ids kept under both the original and the new target.
    pub kept: Vec<String>,
    /// Piece ids kept under the original target but dropped under the new one.
    pub dropped: Vec<String>,
    /// Piece ids dropped under the original target but kept under the new one.
    pub added: Vec<String>,
}

impl PlanDiff {
    /// Whether all three lists are empty: nothing moved and nothing stayed.
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.dropped.is_empty() && self.added.is_empty()
    }
}

/// Render `diff` as three deterministic lines, in `kept`, `dropped`,
/// `added` order.
///
/// Each line is `<label>: <ids>`, with ids joined by `, ` in their stored
/// (candidate) order, or `none` when the list is empty. Lines are joined
/// by `\n` with no trailing newline, e.g.:
///
/// ```text
/// kept: a, b
/// dropped: none
/// added: c
/// ```
pub fn render_plan_diff(diff: &PlanDiff) -> String {
    fn line(label: &str, ids: &[String]) -> String {
        if ids.is_empty() {
            format!("{label}: none")
        } else {
            format!("{label}: {}", ids.join(", "))
        }
    }
    format!(
        "{}\n{}\n{}",
        line("kept", &diff.kept),
        line("dropped", &diff.dropped),
        line("added", &diff.added),
    )
}

/// The outcome of [`retarget`]: the recompiled plan plus its diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetargetedPlan {
    /// The same task IR compiled for the new target.
    pub plan: CompilePlan,
    /// How the new plan differs from the original plan.
    pub diff: PlanDiff,
}

/// Why compilation did not produce a plan.
///
/// Every variant is a refusal, produced before any plan exists. In
/// particular, an exact-floor overflow refuses the whole compile: the
/// overflow is the outcome, and no partial plan is returned in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompileError {
    /// A piece id was empty.
    EmptyPieceId,
    /// A model reference was empty.
    EmptyModel,
    /// The target window was zero.
    ZeroWindow,
    /// The target named no estimator.
    EmptyTokenizerId,
    /// A candidate ref appeared twice in the IR.
    DuplicatePieceRef(String),
    /// An exact-fact id appeared twice.
    DuplicateExactFactId(String),
    /// An exact-fact id is not among the candidate refs.
    ExactFactNotCandidate(String),
    /// A candidate ref had no resolved piece.
    UnresolvedRef(String),
    /// A resolved piece matched no candidate ref.
    UnknownPiece(String),
    /// A piece id appeared twice among the resolved pieces.
    DuplicatePiece(String),
    /// The requested budget reaches past the target window.
    BudgetExceedsWindow {
        /// Budget the caller asked for.
        budget_tokens: usize,
        /// Target window the budget exceeded.
        window_tokens: usize,
    },
    /// Exact facts alone cost more than the budget.
    ExactFloorOverflow {
        /// Estimated cost of the exact facts alone, under the estimator.
        exact_tokens: usize,
        /// Budget the exact facts did not fit.
        budget_tokens: usize,
        /// The exact-fact ids that could not be held.
        exact_fact_ids: Vec<String>,
    },
    /// Estimated costs summed past what `usize` can hold.
    EstimateOverflow,
    /// The original plan's stamped tokenizer is not the source profile's.
    TokenizerMismatch {
        /// Tokenizer id stamped on the original plan.
        plan_tokenizer_id: String,
        /// Tokenizer id named by the source (from) profile.
        source_tokenizer_id: String,
    },
    /// A map key did not match the id of the piece stored under it.
    PieceIdMismatch {
        /// Map key the caller supplied.
        key: String,
        /// Piece id carried by the value stored under that key.
        piece_id: String,
    },
    /// The original plan does not account for the task's candidates
    /// exactly once (a duplicate, an unknown id, or a missing candidate).
    PlanDoesNotCoverTask(String),
    /// A plan in a retarget does not preserve the task's exact facts.
    ExactFactsNotPreserved(Vec<String>),
}

impl std::fmt::Display for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CompileError::EmptyPieceId => write!(f, "empty piece id"),
            CompileError::EmptyModel => write!(f, "empty model reference"),
            CompileError::ZeroWindow => write!(f, "target window is zero"),
            CompileError::EmptyTokenizerId => write!(f, "target names no tokenizer"),
            CompileError::DuplicatePieceRef(id) => {
                write!(f, "duplicate candidate ref: {id}")
            }
            CompileError::DuplicateExactFactId(id) => {
                write!(f, "duplicate exact-fact id: {id}")
            }
            CompileError::ExactFactNotCandidate(id) => {
                write!(f, "exact fact is not a candidate: {id}")
            }
            CompileError::UnresolvedRef(id) => {
                write!(f, "candidate ref has no resolved piece: {id}")
            }
            CompileError::UnknownPiece(id) => {
                write!(f, "resolved piece is not a candidate: {id}")
            }
            CompileError::DuplicatePiece(id) => {
                write!(f, "duplicate resolved piece: {id}")
            }
            CompileError::BudgetExceedsWindow {
                budget_tokens,
                window_tokens,
            } => write!(
                f,
                "budget {budget_tokens} exceeds target window {window_tokens}"
            ),
            CompileError::ExactFloorOverflow {
                exact_tokens,
                budget_tokens,
                exact_fact_ids,
            } => write!(
                f,
                "exact-floor-overflow: {exact_tokens} tokens of must-preserve \
                 facts exceed budget {budget_tokens} ({})",
                exact_fact_ids.join(", ")
            ),
            CompileError::EstimateOverflow => write!(f, "token estimate overflowed"),
            CompileError::TokenizerMismatch {
                plan_tokenizer_id,
                source_tokenizer_id,
            } => write!(
                f,
                "plan tokenizer {plan_tokenizer_id} does not match source profile \
                 tokenizer {source_tokenizer_id}"
            ),
            CompileError::PieceIdMismatch { key, piece_id } => {
                write!(f, "piece stored under key {key} carries id {piece_id}")
            }
            CompileError::PlanDoesNotCoverTask(reason) => {
                write!(f, "plan does not cover task: {reason}")
            }
            CompileError::ExactFactsNotPreserved(failures) => write!(
                f,
                "plan does not preserve exact facts: {}",
                failures.join(", ")
            ),
        }
    }
}

impl std::error::Error for CompileError {}

/// Check the exact-fact preservation invariant of a plan against its IR.
///
/// Every exact-fact id must appear exactly once among the kept pieces
/// and nowhere in the dropped list. Returns the offending ids, each
/// labelled missing, dropped, or duplicated; `Ok(())` means the
/// invariant holds. This is the check a receipt verifier runs before
/// trusting a plan it did not compile itself.
pub fn check_exact_preservation(task: &TaskIr, plan: &CompilePlan) -> Result<(), Vec<String>> {
    let mut failures = Vec::new();
    for fact_id in &task.exact_fact_ids {
        let kept = plan.piece_ids.iter().filter(|id| *id == fact_id).count();
        let dropped = plan.dropped.iter().any(|drop| &drop.piece_id == fact_id);
        if dropped {
            failures.push(format!("{fact_id} (dropped)"));
        } else if kept == 0 {
            failures.push(format!("{fact_id} (missing)"));
        } else if kept > 1 {
            failures.push(format!("{fact_id} (duplicated)"));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

/// A compact integrity verdict for one plan against its task.
///
/// Both fields are derived from the task's exact facts, enumerated in
/// candidate (`task_refs`) order, so the report does not depend on the
/// order of `exact_fact_ids` and ignores any id that is not a candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntegrityReport {
    /// Whether every exact fact is kept verbatim — the same fail-closed
    /// check `retarget` applies before it trusts a plan.
    pub exact_preserved: bool,
    /// How many of the task's exact-fact candidates are present in the
    /// plan's kept list.
    pub kept_count: usize,
}

/// Summarise the integrity of `plan` against `task` without changing
/// either — a pure read of the two inputs.
///
/// `exact_preserved` delegates to [`check_exact_preservation`], so this
/// verdict cannot drift from the invariant the rest of the module
/// enforces: an exact fact that is missing, dropped, or duplicated
/// makes it false. Exact facts are walked in candidate (`task_refs`)
/// order — the order a plan keeps them — and `kept_count` counts only
/// ids that are both candidates and exact facts and appear among the
/// kept pieces. A task with no exact facts is trivially preserved, with
/// a kept count of zero.
pub fn plan_integrity(plan: &CompilePlan, task: &TaskIr) -> IntegrityReport {
    let kept_count = task
        .task_refs
        .iter()
        .filter(|piece_ref| task.is_exact_fact(piece_ref.as_str()))
        .filter(|piece_ref| plan.piece_ids.iter().any(|kept| kept == *piece_ref))
        .count();
    IntegrityReport {
        exact_preserved: check_exact_preservation(task, plan).is_ok(),
        kept_count,
    }
}

/// Lower `task` for `target` under `budget_tokens`, using `estimate`.
///
/// Order of operations is the contract:
///
/// 1. Resolve every candidate ref to exactly one piece; a ref with no
///    piece, a piece with no ref, or any duplicate is refused.
/// 2. Price every candidate once with `estimate`, in ref order. The
///    estimator is the only source of token counts, so a total never
///    mixes estimators.
/// 3. Reserve the exact facts against the budget. If they alone exceed
///    it, refuse with [`CompileError::ExactFloorOverflow`].
/// 4. Admit the remaining candidates in ref order while they fit;
///    the rest drop as [`DropReason::OverBudget`].
///
/// Kept pieces are emitted in ref order, so the plan is prefix-stable:
/// recompiling with a tail-only change leaves the kept prefix untouched.
pub fn compile<E>(
    task: &TaskIr,
    pieces: &[CandidatePiece],
    target: &TargetProfile,
    budget_tokens: usize,
    estimate: E,
) -> Result<CompilePlan, CompileError>
where
    E: Fn(&str) -> usize,
{
    task.validate()?;
    target.validate()?;
    let budget_tokens = target.effective_budget(budget_tokens)?;

    // Resolve refs to pieces. Lookup goes through a map, but every
    // iteration below walks `task_refs`, so output order never depends
    // on map order.
    let mut by_id: HashMap<&str, &CandidatePiece> = HashMap::with_capacity(pieces.len());
    for piece in pieces {
        if piece.id.is_empty() {
            return Err(CompileError::EmptyPieceId);
        }
        if !task.task_refs.contains(&piece.id) {
            return Err(CompileError::UnknownPiece(piece.id.clone()));
        }
        if by_id.insert(piece.id.as_str(), piece).is_some() {
            return Err(CompileError::DuplicatePiece(piece.id.clone()));
        }
    }
    let mut costs: Vec<usize> = Vec::with_capacity(task.task_refs.len());
    for piece_ref in &task.task_refs {
        let piece = by_id
            .get(piece_ref.as_str())
            .ok_or_else(|| CompileError::UnresolvedRef(piece_ref.clone()))?;
        costs.push(estimate(&piece.text));
    }

    // Reserve the exact floor before anything else competes for room.
    let mut exact_tokens = 0usize;
    for (piece_ref, cost) in task.task_refs.iter().zip(&costs) {
        if task.is_exact_fact(piece_ref) {
            exact_tokens = exact_tokens
                .checked_add(*cost)
                .ok_or(CompileError::EstimateOverflow)?;
        }
    }
    if exact_tokens > budget_tokens {
        return Err(CompileError::ExactFloorOverflow {
            exact_tokens,
            budget_tokens,
            exact_fact_ids: task.exact_fact_ids.clone(),
        });
    }

    let mut used = exact_tokens;
    let mut kept: Vec<String> = Vec::new();
    let mut dropped: Vec<DroppedPiece> = Vec::new();
    for (piece_ref, cost) in task.task_refs.iter().zip(&costs) {
        if task.is_exact_fact(piece_ref) {
            kept.push(piece_ref.clone());
            continue;
        }
        match used.checked_add(*cost) {
            Some(total) if total <= budget_tokens => {
                used = total;
                kept.push(piece_ref.clone());
            }
            Some(_) => dropped.push(DroppedPiece {
                piece_id: piece_ref.clone(),
                reason: DropReason::OverBudget,
            }),
            None => return Err(CompileError::EstimateOverflow),
        }
    }

    let plan = CompilePlan {
        piece_ids: kept,
        estimated_tokens: used,
        tokenizer_id: target.tokenizer_id.clone(),
        budget_tokens,
        dropped,
    };
    debug_assert!(plan.preserves_exact_facts(task));
    Ok(plan)
}

/// Check that `plan` accounts for every candidate of `task` exactly once:
/// kept and dropped are disjoint, contain no duplicates or unknown ids,
/// and together cover `task_refs`.
fn check_plan_accounts(task: &TaskIr, plan: &CompilePlan) -> Result<(), CompileError> {
    let mut seen: HashSet<&str> = HashSet::new();
    for piece_id in plan
        .piece_ids
        .iter()
        .chain(plan.dropped.iter().map(|dropped| &dropped.piece_id))
    {
        if !task.task_refs.contains(piece_id) {
            return Err(CompileError::PlanDoesNotCoverTask(format!(
                "unknown piece in plan: {piece_id}"
            )));
        }
        if !seen.insert(piece_id.as_str()) {
            return Err(CompileError::PlanDoesNotCoverTask(format!(
                "piece accounted twice in plan: {piece_id}"
            )));
        }
    }
    for piece_ref in &task.task_refs {
        if !seen.contains(piece_ref.as_str()) {
            return Err(CompileError::PlanDoesNotCoverTask(format!(
                "candidate missing from plan: {piece_ref}"
            )));
        }
    }
    Ok(())
}

/// Diff the kept sets of two plans that account for the same task, in
/// candidate order. See [`PlanDiff`] for what each list means.
fn plan_diff(task: &TaskIr, original: &CompilePlan, retargeted: &CompilePlan) -> PlanDiff {
    let was_kept: HashSet<&str> = original.piece_ids.iter().map(String::as_str).collect();
    let is_kept: HashSet<&str> = retargeted.piece_ids.iter().map(String::as_str).collect();
    let mut diff = PlanDiff::default();
    for piece_ref in &task.task_refs {
        match (
            was_kept.contains(piece_ref.as_str()),
            is_kept.contains(piece_ref.as_str()),
        ) {
            (true, true) => diff.kept.push(piece_ref.clone()),
            (true, false) => diff.dropped.push(piece_ref.clone()),
            (false, true) => diff.added.push(piece_ref.clone()),
            (false, false) => {}
        }
    }
    diff
}

/// Recompile `task` for `to_profile`, given the `plan` it was compiled
/// for under `from_profile`.
///
/// The new plan is compiled against `to_profile`'s full window — a
/// retarget spends the new target's window, so moving to a smaller
/// window sheds non-exact pieces and moving to a larger one admits
/// pieces the original budget dropped — under `estimate`, which the
/// caller pairs with `to_profile.tokenizer_id` exactly as in
/// [`compile`]. The returned plan is stamped with that tokenizer id.
///
/// Everything is refused before a plan exists:
///
/// 1. `plan` must belong to `from_profile`: its stamped tokenizer must
///    match the profile's, and its budget must fit the profile's window.
/// 2. `plan` must account for `task` exactly once and preserve its
///    exact facts; a corrupt original makes any diff against it
///    meaningless, so retargeting it fails closed.
/// 3. `pieces_by_id` must resolve every candidate ref to the piece
///    stored under its own id, with no unknown pieces.
///
/// The recompiled plan is then checked against the exact-fact
/// invariant explicitly, and the diff is computed against `plan`.
pub fn retarget<E>(
    task: &TaskIr,
    plan: &CompilePlan,
    from_profile: &TargetProfile,
    to_profile: &TargetProfile,
    pieces_by_id: &HashMap<String, CandidatePiece>,
    estimate: E,
) -> Result<RetargetedPlan, CompileError>
where
    E: Fn(&str) -> usize,
{
    task.validate()?;
    from_profile.validate()?;
    to_profile.validate()?;

    if plan.tokenizer_id != from_profile.tokenizer_id {
        return Err(CompileError::TokenizerMismatch {
            plan_tokenizer_id: plan.tokenizer_id.clone(),
            source_tokenizer_id: from_profile.tokenizer_id.clone(),
        });
    }
    if plan.budget_tokens > from_profile.window_tokens {
        return Err(CompileError::BudgetExceedsWindow {
            budget_tokens: plan.budget_tokens,
            window_tokens: from_profile.window_tokens,
        });
    }
    check_plan_accounts(task, plan)?;
    check_exact_preservation(task, plan).map_err(CompileError::ExactFactsNotPreserved)?;

    // Validate the resolution map in key order so the refusal named for
    // a multiply-broken map does not depend on map iteration order.
    let mut entries: Vec<(&String, &CandidatePiece)> = pieces_by_id.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(b.0));
    for (key, piece) in entries {
        if key.is_empty() || piece.id.is_empty() {
            return Err(CompileError::EmptyPieceId);
        }
        if !task.task_refs.contains(key) {
            return Err(CompileError::UnknownPiece(key.clone()));
        }
        if piece.id != *key {
            return Err(CompileError::PieceIdMismatch {
                key: key.clone(),
                piece_id: piece.id.clone(),
            });
        }
    }
    // Resolve in candidate order; this is the order compile prices in.
    let mut pieces: Vec<CandidatePiece> = Vec::with_capacity(task.task_refs.len());
    for piece_ref in &task.task_refs {
        let piece = pieces_by_id
            .get(piece_ref.as_str())
            .ok_or_else(|| CompileError::UnresolvedRef(piece_ref.clone()))?;
        pieces.push(piece.clone());
    }

    let new_plan = compile(
        task,
        &pieces,
        to_profile,
        to_profile.window_tokens,
        estimate,
    )?;
    check_exact_preservation(task, &new_plan).map_err(CompileError::ExactFactsNotPreserved)?;

    let diff = plan_diff(task, plan, &new_plan);
    Ok(RetargetedPlan {
        plan: new_plan,
        diff,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One token per four characters, rounded up; empty text is free.
    fn quarter_tokens(text: &str) -> usize {
        if text.is_empty() {
            0
        } else {
            text.chars().count().div_ceil(4).max(1)
        }
    }

    /// One token per character: a target whose pieces cost four times more.
    fn char_tokens(text: &str) -> usize {
        text.chars().count()
    }

    fn piece(id: &str, chars: usize) -> CandidatePiece {
        CandidatePiece::new(id, "x".repeat(chars))
    }

    fn task_and_pieces() -> (TaskIr, Vec<CandidatePiece>) {
        // Under quarter_tokens: narrative-a = 2, decision-1 = 10, narrative-b = 2.
        let task = TaskIr::new(
            vec![
                "narrative-a".to_string(),
                "decision-1".to_string(),
                "narrative-b".to_string(),
            ],
            vec!["decision-1".to_string()],
        );
        let pieces = vec![
            piece("narrative-a", 8),
            piece("decision-1", 40),
            piece("narrative-b", 8),
        ];
        (task, pieces)
    }

    fn target(window_tokens: usize) -> TargetProfile {
        TargetProfile::new("model/test-target", window_tokens, "ratio-test-4.0")
    }

    #[test]
    fn exact_fact_is_kept_and_drops_are_accounted() {
        let (task, pieces) = task_and_pieces();
        // Budget holds the exact fact (10) plus one narrative (2).
        let plan =
            compile(&task, &pieces, &target(1_000), 12, quarter_tokens).expect("exact floor fits");
        assert_eq!(plan.piece_ids, ["narrative-a", "decision-1"]);
        assert_eq!(plan.estimated_tokens, 12);
        assert_eq!(plan.budget_tokens, 12);
        assert_eq!(plan.dropped.len(), 1);
        assert_eq!(plan.dropped[0].piece_id, "narrative-b");
        assert_eq!(plan.dropped[0].reason, DropReason::OverBudget);
        assert!(plan.preserves_exact_facts(&task));
        // Every candidate accounted for exactly once.
        assert_eq!(
            plan.piece_ids.len() + plan.dropped.len(),
            task.task_refs.len()
        );
    }

    #[test]
    fn exact_floor_is_reserved_before_earlier_candidates() {
        // narrative-first (9) precedes the exact fact (10); at budget 11 a
        // greedy in-order fill would starve the exact fact. Reservation wins.
        let task = TaskIr::new(
            vec![
                "narrative-first".to_string(),
                "decision-1".to_string(),
                "narrative-last".to_string(),
            ],
            vec!["decision-1".to_string()],
        );
        let pieces = vec![
            piece("narrative-first", 36), // 9 tokens
            piece("decision-1", 40),      // 10 tokens
            piece("narrative-last", 4),   // 1 token
        ];
        let plan =
            compile(&task, &pieces, &target(1_000), 11, quarter_tokens).expect("exact floor fits");
        assert_eq!(plan.piece_ids, ["decision-1", "narrative-last"]);
        assert_eq!(plan.estimated_tokens, 11);
        assert_eq!(plan.dropped.len(), 1);
        assert_eq!(plan.dropped[0].piece_id, "narrative-first");
    }

    #[test]
    fn exact_floor_overflow_is_refused_not_dropped() {
        let (task, pieces) = task_and_pieces();
        let err = compile(&task, &pieces, &target(1_000), 9, quarter_tokens)
            .expect_err("exact facts alone exceed the budget");
        assert_eq!(
            err,
            CompileError::ExactFloorOverflow {
                exact_tokens: 10,
                budget_tokens: 9,
                exact_fact_ids: vec!["decision-1".to_string()],
            }
        );
        assert!(err.to_string().contains("exact-floor-overflow"));
    }

    #[test]
    fn estimator_counts_are_stamped_from_the_target() {
        let (task, pieces) = task_and_pieces();
        let loose = compile(&task, &pieces, &target(1_000), 200, quarter_tokens).unwrap();
        let tight = TargetProfile::new("model/other-target", 1_000, "tokenizer-test@1");
        let dense = compile(&task, &pieces, &tight, 200, char_tokens).unwrap();
        // Same pieces, different estimator: different totals, each stamped.
        assert_eq!(loose.tokenizer_id, "ratio-test-4.0");
        assert_eq!(loose.estimated_tokens, 14);
        assert_eq!(dense.tokenizer_id, "tokenizer-test@1");
        assert_eq!(dense.estimated_tokens, 56);
    }

    #[test]
    fn retarget_to_a_denser_estimator_keeps_exact_and_sheds_narrative() {
        let (task, pieces) = task_and_pieces();
        let big = compile(&task, &pieces, &target(1_000), 200, quarter_tokens).unwrap();
        let small_target = TargetProfile::new("model/small-target", 64, "tokenizer-test@1");
        // Decision costs 40 here; budget 48 admits it plus one narrative.
        let small = compile(&task, &pieces, &small_target, 48, char_tokens).unwrap();
        assert_eq!(big.piece_ids.len(), 3);
        assert_eq!(small.piece_ids, ["narrative-a", "decision-1"]);
        assert_eq!(small.dropped.len(), 1);
        assert!(check_exact_preservation(&task, &big).is_ok());
        assert!(check_exact_preservation(&task, &small).is_ok());
    }

    #[test]
    fn preservation_check_fails_closed_on_a_bad_plan() {
        let (task, _) = task_and_pieces();
        let missing = CompilePlan {
            piece_ids: vec!["narrative-a".to_string()],
            estimated_tokens: 2,
            tokenizer_id: "ratio-test-4.0".to_string(),
            budget_tokens: 12,
            dropped: vec![],
        };
        assert_eq!(
            check_exact_preservation(&task, &missing),
            Err(vec!["decision-1 (missing)".to_string()])
        );

        let dropped_exact = CompilePlan {
            piece_ids: vec!["narrative-a".to_string(), "decision-1".to_string()],
            estimated_tokens: 12,
            tokenizer_id: "ratio-test-4.0".to_string(),
            budget_tokens: 12,
            dropped: vec![DroppedPiece {
                piece_id: "narrative-b".to_string(),
                reason: DropReason::OverBudget,
            }],
        };
        assert!(check_exact_preservation(&task, &dropped_exact).is_ok());

        let mut exact_dropped = dropped_exact.clone();
        exact_dropped.dropped.push(DroppedPiece {
            piece_id: "decision-1".to_string(),
            reason: DropReason::OverBudget,
        });
        assert_eq!(
            check_exact_preservation(&task, &exact_dropped),
            Err(vec!["decision-1 (dropped)".to_string()])
        );
        assert!(!exact_dropped.preserves_exact_facts(&task));
    }

    #[test]
    fn malformed_inputs_are_refused_by_name() {
        let (task, pieces) = task_and_pieces();

        let mut bad_exact = task.clone();
        bad_exact.exact_fact_ids = vec!["not-a-candidate".to_string()];
        assert_eq!(
            compile(&bad_exact, &pieces, &target(1_000), 100, quarter_tokens),
            Err(CompileError::ExactFactNotCandidate(
                "not-a-candidate".to_string()
            ))
        );

        let mut dup_refs = task.clone();
        dup_refs.task_refs.push("narrative-a".to_string());
        assert_eq!(
            compile(&dup_refs, &pieces, &target(1_000), 100, quarter_tokens),
            Err(CompileError::DuplicatePieceRef("narrative-a".to_string()))
        );

        let short_pieces = pieces[..2].to_vec();
        assert_eq!(
            compile(&task, &short_pieces, &target(1_000), 100, quarter_tokens),
            Err(CompileError::UnresolvedRef("narrative-b".to_string()))
        );

        let mut extra = pieces.clone();
        extra.push(piece("narrative-extra", 4));
        assert_eq!(
            compile(&task, &extra, &target(1_000), 100, quarter_tokens),
            Err(CompileError::UnknownPiece("narrative-extra".to_string()))
        );

        assert_eq!(
            compile(&task, &pieces, &target(100), 101, quarter_tokens),
            Err(CompileError::BudgetExceedsWindow {
                budget_tokens: 101,
                window_tokens: 100,
            })
        );

        let nameless = TargetProfile::new("model/test-target", 100, "");
        assert_eq!(
            compile(&task, &pieces, &nameless, 100, quarter_tokens),
            Err(CompileError::EmptyTokenizerId)
        );
    }

    #[test]
    fn empty_task_compiles_to_an_empty_plan() {
        let task = TaskIr::new(vec![], vec![]);
        let plan = compile(&task, &[], &target(1_000), 0, quarter_tokens).unwrap();
        assert!(plan.piece_ids.is_empty());
        assert_eq!(plan.estimated_tokens, 0);
        assert!(plan.dropped.is_empty());
        assert!(plan.preserves_exact_facts(&task));
    }

    #[test]
    fn zero_cost_pieces_fit_a_zero_budget() {
        let task = TaskIr::new(vec!["blank".to_string()], vec![]);
        let pieces = vec![CandidatePiece::new("blank", "")];
        let plan = compile(&task, &pieces, &target(1_000), 0, quarter_tokens).unwrap();
        assert_eq!(plan.piece_ids, ["blank"]);
        assert_eq!(plan.estimated_tokens, 0);
    }

    #[test]
    fn compile_is_deterministic() {
        let (task, pieces) = task_and_pieces();
        let first = compile(&task, &pieces, &target(1_000), 12, quarter_tokens).unwrap();
        let second = compile(&task, &pieces, &target(1_000), 12, quarter_tokens).unwrap();
        assert_eq!(first, second);
    }

    fn pieces_map(pieces: &[CandidatePiece]) -> HashMap<String, CandidatePiece> {
        pieces
            .iter()
            .cloned()
            .map(|piece| (piece.id.clone(), piece))
            .collect()
    }

    /// The diff must reconcile both kept sets exactly: every originally
    /// kept piece is either still kept or newly dropped, every newly
    /// kept piece is either still kept or newly added, and no piece is
    /// named twice.
    fn assert_diff_accounting(task: &TaskIr, original: &CompilePlan, retargeted: &RetargetedPlan) {
        let diff = &retargeted.diff;
        assert_eq!(
            diff.kept.len() + diff.dropped.len(),
            original.piece_ids.len()
        );
        assert_eq!(
            diff.kept.len() + diff.added.len(),
            retargeted.plan.piece_ids.len()
        );
        let mut named: Vec<&str> = diff
            .kept
            .iter()
            .chain(&diff.dropped)
            .chain(&diff.added)
            .map(String::as_str)
            .collect();
        named.sort_unstable();
        named.dedup();
        assert_eq!(
            named.len(),
            diff.kept.len() + diff.dropped.len() + diff.added.len()
        );
        // All three lists follow candidate order.
        for list in [&diff.kept, &diff.dropped, &diff.added] {
            let positions: Vec<usize> = list
                .iter()
                .map(|id| task.task_refs.iter().position(|r| r == id).unwrap())
                .collect();
            assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
        }
        // Exact facts never move: they are always in kept.
        for fact_id in &task.exact_fact_ids {
            assert!(diff.kept.contains(fact_id));
            assert!(!diff.dropped.contains(fact_id));
            assert!(!diff.added.contains(fact_id));
        }
    }

    #[test]
    fn retarget_to_a_smaller_window_drops_filler_not_exact() {
        let (task, pieces) = task_and_pieces();
        let from = target(1_000);
        let original = compile(&task, &pieces, &from, 1_000, quarter_tokens).unwrap();
        assert_eq!(original.piece_ids.len(), 3);

        let to = TargetProfile::new("model/test-target", 12, "ratio-test-4.0");
        let retargeted = retarget(
            &task,
            &original,
            &from,
            &to,
            &pieces_map(&pieces),
            quarter_tokens,
        )
        .unwrap();

        // The new plan spends the new window (12): exact fact (10) plus
        // the first narrative (2); the trailing filler drops.
        assert_eq!(retargeted.plan.piece_ids, ["narrative-a", "decision-1"]);
        assert_eq!(retargeted.plan.estimated_tokens, 12);
        assert_eq!(retargeted.plan.budget_tokens, 12);
        assert_eq!(retargeted.plan.tokenizer_id, "ratio-test-4.0");
        assert!(retargeted.plan.preserves_exact_facts(&task));

        assert_eq!(retargeted.diff.kept, ["narrative-a", "decision-1"]);
        assert_eq!(retargeted.diff.dropped, ["narrative-b"]);
        assert!(retargeted.diff.added.is_empty());
        assert_diff_accounting(&task, &original, &retargeted);
    }

    #[test]
    fn retarget_stamps_the_new_tokenizer_and_reprices() {
        let (task, pieces) = task_and_pieces();
        let from = target(1_000);
        let original = compile(&task, &pieces, &from, 1_000, quarter_tokens).unwrap();

        // Denser estimator: the exact fact costs 40 here, so a 48-token
        // window admits it plus one narrative, stamped with the new id.
        let to = TargetProfile::new("model/small-target", 48, "tokenizer-test@1");
        let retargeted = retarget(
            &task,
            &original,
            &from,
            &to,
            &pieces_map(&pieces),
            char_tokens,
        )
        .unwrap();

        assert_eq!(retargeted.plan.tokenizer_id, "tokenizer-test@1");
        assert_eq!(retargeted.plan.estimated_tokens, 48);
        assert_eq!(retargeted.plan.budget_tokens, 48);
        assert_eq!(retargeted.plan.piece_ids, ["narrative-a", "decision-1"]);
        assert_eq!(retargeted.diff.dropped, ["narrative-b"]);
        assert!(retargeted.plan.preserves_exact_facts(&task));
        assert_diff_accounting(&task, &original, &retargeted);
    }

    #[test]
    fn retarget_to_a_larger_window_adds_back_dropped_pieces() {
        let (task, pieces) = task_and_pieces();
        let from = target(1_000);
        // Original plan was compiled tight: budget 12 dropped narrative-b.
        let original = compile(&task, &pieces, &from, 12, quarter_tokens).unwrap();
        assert_eq!(original.dropped.len(), 1);

        let to = target(1_000);
        let retargeted = retarget(
            &task,
            &original,
            &from,
            &to,
            &pieces_map(&pieces),
            quarter_tokens,
        )
        .unwrap();
        assert_eq!(
            retargeted.plan.piece_ids,
            ["narrative-a", "decision-1", "narrative-b"]
        );
        assert_eq!(retargeted.plan.estimated_tokens, 14);
        assert_eq!(retargeted.diff.added, ["narrative-b"]);
        assert!(retargeted.diff.dropped.is_empty());
        assert_eq!(retargeted.diff.kept, ["narrative-a", "decision-1"]);
        assert_diff_accounting(&task, &original, &retargeted);
    }

    #[test]
    fn diff_leaves_pieces_dropped_under_both_targets_unlisted() {
        let task = TaskIr::new(
            vec![
                "narrative-a".to_string(),
                "decision-1".to_string(),
                "narrative-b".to_string(),
                "narrative-c".to_string(),
            ],
            vec!["decision-1".to_string()],
        );
        let pieces = vec![
            piece("narrative-a", 8),
            piece("decision-1", 40),
            piece("narrative-b", 8),
            piece("narrative-c", 8),
        ];
        let from = target(1_000);
        let original = compile(&task, &pieces, &from, 12, quarter_tokens).unwrap();
        assert_eq!(original.dropped.len(), 2);

        let to = TargetProfile::new("model/test-target", 12, "ratio-test-4.0");
        let retargeted = retarget(
            &task,
            &original,
            &from,
            &to,
            &pieces_map(&pieces),
            quarter_tokens,
        )
        .unwrap();
        // Same outcome under both: nothing moved, and the still-dropped
        // pieces are named nowhere in the diff.
        assert_eq!(retargeted.plan, original);
        assert_eq!(retargeted.diff.kept, ["narrative-a", "decision-1"]);
        assert!(retargeted.diff.dropped.is_empty());
        assert!(retargeted.diff.added.is_empty());
        assert_diff_accounting(&task, &original, &retargeted);
    }

    #[test]
    fn retarget_below_the_exact_floor_is_refused() {
        let (task, pieces) = task_and_pieces();
        let from = target(1_000);
        let original = compile(&task, &pieces, &from, 1_000, quarter_tokens).unwrap();
        // Window 9 cannot hold the 10-token exact fact under this estimator.
        let to = TargetProfile::new("model/tiny-target", 9, "ratio-test-4.0");
        assert_eq!(
            retarget(
                &task,
                &original,
                &from,
                &to,
                &pieces_map(&pieces),
                quarter_tokens
            ),
            Err(CompileError::ExactFloorOverflow {
                exact_tokens: 10,
                budget_tokens: 9,
                exact_fact_ids: vec!["decision-1".to_string()],
            })
        );
    }

    #[test]
    fn retarget_refuses_a_plan_from_another_profile() {
        let (task, pieces) = task_and_pieces();
        let from = target(1_000);
        let original = compile(&task, &pieces, &from, 1_000, quarter_tokens).unwrap();
        let to = target(1_000);

        let wrong_tokenizer = TargetProfile::new("model/test-target", 1_000, "tokenizer-test@1");
        assert_eq!(
            retarget(
                &task,
                &original,
                &wrong_tokenizer,
                &to,
                &pieces_map(&pieces),
                quarter_tokens
            ),
            Err(CompileError::TokenizerMismatch {
                plan_tokenizer_id: "ratio-test-4.0".to_string(),
                source_tokenizer_id: "tokenizer-test@1".to_string(),
            })
        );

        let wrong_window = TargetProfile::new("model/test-target", 999, "ratio-test-4.0");
        assert_eq!(
            retarget(
                &task,
                &original,
                &wrong_window,
                &to,
                &pieces_map(&pieces),
                quarter_tokens
            ),
            Err(CompileError::BudgetExceedsWindow {
                budget_tokens: 1_000,
                window_tokens: 999,
            })
        );
    }

    #[test]
    fn retarget_refuses_a_corrupt_original_plan() {
        let (task, pieces) = task_and_pieces();
        let from = target(1_000);
        let original = compile(&task, &pieces, &from, 12, quarter_tokens).unwrap();
        let to = target(1_000);
        let map = pieces_map(&pieces);

        // Accounting gap: narrative-b is neither kept nor dropped.
        let mut gap = original.clone();
        gap.dropped.clear();
        assert_eq!(
            retarget(&task, &gap, &from, &to, &map, quarter_tokens),
            Err(CompileError::PlanDoesNotCoverTask(
                "candidate missing from plan: narrative-b".to_string()
            ))
        );

        // Accounting intact but the exact fact was dropped originally.
        let mut exact_dropped = original.clone();
        exact_dropped.piece_ids.retain(|id| id != "decision-1");
        exact_dropped.dropped.push(DroppedPiece {
            piece_id: "decision-1".to_string(),
            reason: DropReason::OverBudget,
        });
        assert_eq!(
            retarget(&task, &exact_dropped, &from, &to, &map, quarter_tokens),
            Err(CompileError::ExactFactsNotPreserved(vec![
                "decision-1 (dropped)".to_string()
            ]))
        );
    }

    #[test]
    fn retarget_refuses_unresolved_and_mismatched_pieces() {
        let (task, pieces) = task_and_pieces();
        let from = target(1_000);
        let original = compile(&task, &pieces, &from, 12, quarter_tokens).unwrap();
        let to = target(1_000);

        let mut short = pieces_map(&pieces);
        short.remove("narrative-b");
        assert_eq!(
            retarget(&task, &original, &from, &to, &short, quarter_tokens),
            Err(CompileError::UnresolvedRef("narrative-b".to_string()))
        );

        let mut mismatched = pieces_map(&pieces);
        mismatched.insert(
            "narrative-b".to_string(),
            CandidatePiece::new("decision-1", "x".repeat(8)),
        );
        assert_eq!(
            retarget(&task, &original, &from, &to, &mismatched, quarter_tokens),
            Err(CompileError::PieceIdMismatch {
                key: "narrative-b".to_string(),
                piece_id: "decision-1".to_string(),
            })
        );
    }

    #[test]
    fn render_plan_diff_populated_is_exact() {
        let diff = PlanDiff {
            kept: vec!["narrative-a".to_string(), "decision-1".to_string()],
            dropped: vec!["narrative-b".to_string()],
            added: vec!["narrative-c".to_string()],
        };
        assert_eq!(
            render_plan_diff(&diff),
            "kept: narrative-a, decision-1\ndropped: narrative-b\nadded: narrative-c"
        );
    }

    #[test]
    fn render_plan_diff_all_none_is_exact() {
        let diff = PlanDiff::default();
        assert_eq!(
            render_plan_diff(&diff),
            "kept: none\ndropped: none\nadded: none"
        );
    }

    #[test]
    fn plan_diff_is_empty_only_when_all_lists_are_empty() {
        assert!(PlanDiff::default().is_empty());
        assert!(
            !PlanDiff {
                kept: vec!["narrative-a".to_string()],
                ..PlanDiff::default()
            }
            .is_empty()
        );
        assert!(
            !PlanDiff {
                dropped: vec!["narrative-b".to_string()],
                ..PlanDiff::default()
            }
            .is_empty()
        );
        assert!(
            !PlanDiff {
                added: vec!["narrative-c".to_string()],
                ..PlanDiff::default()
            }
            .is_empty()
        );
    }

    #[test]
    fn render_plan_text_is_exact_and_omits_dropped_pieces() {
        // Budget 12 keeps narrative-a + decision-1 and drops narrative-b.
        let (task, pieces) = task_and_pieces();
        let plan =
            compile(&task, &pieces, &target(1_000), 12, quarter_tokens).expect("exact floor fits");
        assert_eq!(plan.dropped.len(), 1);
        assert_eq!(plan.dropped[0].piece_id, "narrative-b");

        assert_eq!(
            render_plan_text(&plan),
            "tokens=12 budget=12 tokenizer=ratio-test-4.0\n\
             narrative-a\n\
             decision-1\n\
             kept=2"
        );
        // A dropped piece is not in the plan, so it is not rendered.
        assert!(!render_plan_text(&plan).contains("narrative-b"));
    }

    #[test]
    fn render_plan_text_empty_plan_is_exact() {
        let task = TaskIr::new(vec![], vec![]);
        let plan = compile(&task, &[], &target(1_000), 0, quarter_tokens).unwrap();
        assert_eq!(
            render_plan_text(&plan),
            "tokens=0 budget=0 tokenizer=ratio-test-4.0\nkept=0"
        );
    }

    #[test]
    fn render_plan_text_stamps_the_plans_own_estimator_and_total() {
        let (task, pieces) = task_and_pieces();
        let tight = TargetProfile::new("model/other-target", 1_000, "tokenizer-test@1");
        // Denser estimator: both narratives (2 each) plus the exact fact
        // (40) fit under 56, for a total stamped with that estimator's id.
        let plan = compile(&task, &pieces, &tight, 200, char_tokens).unwrap();
        assert_eq!(plan.estimated_tokens, 56);
        assert_eq!(
            render_plan_text(&plan),
            "tokens=56 budget=200 tokenizer=tokenizer-test@1\n\
             narrative-a\n\
             decision-1\n\
             narrative-b\n\
             kept=3"
        );
    }

    #[test]
    fn plan_integrity_reports_a_valid_plan_as_preserved() {
        let (task, pieces) = task_and_pieces();
        let plan = compile(&task, &pieces, &target(1_000), 12, quarter_tokens).unwrap();
        assert_eq!(
            plan_integrity(&plan, &task),
            IntegrityReport {
                exact_preserved: true,
                kept_count: 1,
            }
        );
    }

    #[test]
    fn plan_integrity_reports_a_corrupt_plan_as_not_preserved() {
        let (task, _) = task_and_pieces();
        // Accounting is intact (every candidate appears once), but the
        // exact fact decision-1 was dropped: the invariant must fail closed.
        let corrupt = CompilePlan {
            piece_ids: vec!["narrative-a".to_string()],
            estimated_tokens: 2,
            tokenizer_id: "ratio-test-4.0".to_string(),
            budget_tokens: 12,
            dropped: vec![DroppedPiece {
                piece_id: "decision-1".to_string(),
                reason: DropReason::OverBudget,
            }],
        };
        assert_eq!(
            plan_integrity(&corrupt, &task),
            IntegrityReport {
                exact_preserved: false,
                kept_count: 0,
            }
        );
    }

    #[test]
    fn plan_integrity_of_an_empty_task_is_trivially_preserved() {
        let task = TaskIr::new(vec![], vec![]);
        let plan = compile(&task, &[], &target(1_000), 0, quarter_tokens).unwrap();
        assert_eq!(
            plan_integrity(&plan, &task),
            IntegrityReport {
                exact_preserved: true,
                kept_count: 0,
            }
        );
    }
}
