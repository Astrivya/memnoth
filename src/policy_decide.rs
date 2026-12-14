//! Wave-6 HA-17 — One decision point for tool calls: tier, class, and verdict (F109
//! slice 1, types only).
//!
//! This module is a pure core. It reads no files, touches no network, and
//! holds no state: every input arrives as a value and every output is a
//! value. It is not wired into `lib.rs` yet; a later slice replaces the
//! mirror enums below with the crate types they copy and calls [`decide`]
//! from the enforcement points.
//!
//! # Tier vocabulary
//!
//! A tier is the consent level of one concrete call, strictest-wins across
//! layers (deny, then gated, then ask, then allow): `T0` never runs, `T1`
//! runs unasked, `T2` asks once (or is waived by mode/autonomy, below), and
//! `T3` asks every time and is never waived by either.
//!
//! # Input mapping (existing fields only; nothing invented)
//!
//! * [`ToolClassInput::approval`] mirrors `ToolDef::approval`
//!   (`crates/memnoth-capability/src/registry.rs:33`), whose type is the
//!   three-variant approval enum in
//!   `crates/memnoth-capability/src/receipt.rs:50-57`.
//! * [`ToolClassInput::open_world`] is `Some(..)` when the source states an
//!   open-world flag — the served catalogue's `Annotations.open_world`
//!   (`crates/memnoth-mcp/src/lib.rs:7398`) — and `None` when the source is a
//!   registry `ToolDef`, whose wire form emits no `openWorldHint`
//!   (`registry.rs:43-57`). A foreign tool's stated hint arrives through the
//!   same `Option<bool>` shape (`ToolInfo.open_world_hint`,
//!   `crates/memnoth-mcp-client/src/client.rs:94-96`); adapting foreign
//!   definitions into [`ApprovalInput`] is a later slice, because a hint is a
//!   claim about a tool, never the classification itself.
//! * [`ModeInput`] and [`AutonomyInput`] mirror `mode::Mode`
//!   (`src/mode.rs:24-36`) and `mode::Autonomy` (`src/mode.rs:239-253`)
//!   variant for variant.
//! * The remaining `ToolDef` fields (`name`, `description`, `schema`,
//!   `cost`, `cache`) exist in the source but are not decision inputs, so
//!   they are not carried here.
//!
//! # Decision matrix
//!
//! [`decide`] projects the current mode/autonomy matrix onto tiers:
//!
//! * `T0` denies and `T1` allows in every mode at every autonomy: the floor
//!   is not the matrix's to move.
//! * In `Ask` and `Plan` modes a `T2`/`T3` call is refused outright, with no
//!   card: those modes refuse the operation itself, so a prompt would ask
//!   about something the mode has already ruled out (`Mode::allows_writes`,
//!   `src/mode.rs:94-97`; `must_prompt_for_local_op`, `src/mode.rs:118-120`).
//! * In `Review` a `T2` call reaches the person (`mode:review-prompt`): an
//!   ask-classified local operation prompts in Review even though unasked
//!   local operations run there (`src/mode.rs:106-120`). Whether an edit to
//!   the code under review is refused is still the tool layer's call; this
//!   projection does not override it.
//! * In `Build`/`Debug` a `T2` call asks at [`AutonomyInput::Ask`] and is
//!   waived at `AcceptEdits`/`Auto`, following the autonomy arms that approve
//!   edits and authorised commands without a card
//!   (`src/tui/mod.rs:184-193`). One deliberate deviation, recorded rather
//!   than hidden: the current approver also auto-approves Build/Debug local
//!   writes at `Autonomy::Ask` (`src/tui/mod.rs:242-245`), so this cell is
//!   stricter than today's behaviour until the wiring slice reconciles the
//!   two.
//! * `T3` asks in every mode that permits operations at all, at every
//!   autonomy level: gated calls are never waived, remembered, or silently
//!   satisfied.
//!
//! Two residues are inherent to tier-only inputs and belong to later slices:
//! the Plan-mode plan-document exception is a tool-and-path fact tiers cannot
//! state, and an egress read shares `T2` with a mutating call, so this
//! projection cannot yet reproduce the web waiver in read-only modes.
//!
//! This is a different `Decision` from `policy_engine::Decision`: that module
//! evaluates authored rules over principals; this one decides consent for a
//! tool call. The vocabularies are kept apart on purpose.

/// The consent level of one concrete call.
///
/// Declaration order is the label order (`T0`..`T3`), not the strictness
/// order: `T0` is the strictest tier, so [`Tier::strictest`] compares
/// [`Tier::strictness`] ranks rather than declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tier {
    /// Never runs. No in-session answer moves it; only a new floor does.
    T0,
    /// Runs unasked, receipted. Reserved for read-only-in-bounds floors.
    T1,
    /// Asks once: one approval, or a mode/autonomy waiver in [`decide`].
    T2,
    /// Asks every time. Never waived by mode or autonomy.
    T3,
}

impl Tier {
    /// Every tier, in label order.
    pub const ALL: [Tier; 4] = [Tier::T0, Tier::T1, Tier::T2, Tier::T3];

    /// The label the screen and config use.
    pub const fn as_str(self) -> &'static str {
        match self {
            Tier::T0 => "T0",
            Tier::T1 => "T1",
            Tier::T2 => "T2",
            Tier::T3 => "T3",
        }
    }

    /// The wire word for the tier.
    pub const fn wire_name(self) -> &'static str {
        match self {
            Tier::T0 => "deny",
            Tier::T1 => "allow",
            Tier::T2 => "ask",
            Tier::T3 => "gated",
        }
    }

    /// Strictness rank for strictest-wins composition: deny outranks gated,
    /// gated outranks ask, ask outranks allow.
    pub const fn strictness(self) -> u8 {
        match self {
            Tier::T0 => 3,
            Tier::T3 => 2,
            Tier::T2 => 1,
            Tier::T1 => 0,
        }
    }

    /// The stricter of two tiers. A lower layer may raise a tier through
    /// this; none may lower it below the floor it started from.
    pub fn strictest(self, other: Tier) -> Tier {
        if other.strictness() > self.strictness() {
            other
        } else {
            self
        }
    }

    /// Parse a label back into the tier it names. The inverse of
    /// [`Tier::as_str`], built from [`Tier::ALL`] so the four words keep one
    /// home and this method never re-spells them. A label outside the
    /// vocabulary is an error with a stable message, not a guess.
    pub fn from_label(label: &str) -> Result<Self, &'static str> {
        Tier::ALL
            .into_iter()
            .find(|tier| tier.as_str() == label)
            .ok_or("unknown tier")
    }
}

/// What a caller must consent to before a tool runs, as the registry states
/// it. Variant-for-variant mirror of the capability crate's approval enum
/// (`crates/memnoth-capability/src/receipt.rs:50-57`); see the module docs
/// for why this slice carries a copy instead of the crate type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApprovalInput {
    /// Reads only.
    ReadOnly,
    /// Changes the workspace or a store.
    MutatesWorkspace,
    /// Deletes, overwrites or executes.
    Destructive,
}

/// The decision-relevant facts about one tool, as its source states them.
///
/// The approval class is an enum rather than loose booleans because the
/// source already guarantees the combinations are coherent: `ReadOnly`
/// cannot also claim to mutate. Wire hints (`readOnlyHint` and friends) are
/// derived from this class when a definition is served
/// (`crates/memnoth-capability/src/registry.rs:44-50`), never the other way
/// round, so a stated hint cannot talk its way into a lower floor here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ToolClassInput {
    /// The tool's approval class, from its registry definition.
    pub approval: ApprovalInput,
    /// Whether the source states the tool reaches an open world (egress):
    /// `Some(true)`/`Some(false)` when stated, `None` when the source does
    /// not say. See the module docs for which sources state it.
    pub open_world: Option<bool>,
}

impl ToolClassInput {
    /// A registry-sourced input: the registry states no open-world flag, so
    /// `open_world` is `None` and classification treats the tool as
    /// closed-world.
    pub const fn from_registry(approval: ApprovalInput) -> Self {
        Self {
            approval,
            open_world: None,
        }
    }

    /// An input whose source states the open-world flag explicitly.
    pub const fn with_open_world(approval: ApprovalInput, open_world: bool) -> Self {
        Self {
            approval,
            open_world: Some(open_world),
        }
    }

    /// Whether the source states this tool reaches an open world. Only an
    /// explicit `Some(true)` counts; silence is not an egress claim.
    pub fn egress(self) -> bool {
        self.open_world == Some(true)
    }
}

/// What a tool does, in the four flags a decision needs.
///
/// `destructive` implies `write`: a destructive call is a mutating call with
/// worse consequences, matching the wire annotations where destructive
/// tools carry `readOnlyHint: false` alongside `destructiveHint: true`.
/// `read` and `egress` are separate axes: an egress read reads, but outside
/// the local boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ToolClass {
    /// Reads without changing anything.
    pub read: bool,
    /// Changes the workspace or a store (including destructive changes).
    pub write: bool,
    /// Deletes, overwrites or executes.
    pub destructive: bool,
    /// Reaches an open world: network egress beyond the local stores.
    pub egress: bool,
}

impl ToolClass {
    /// Whether the tool changes nothing, whatever else it may do. Egress is
    /// a boundary question, not a mutation, so it does not clear this.
    pub const fn read_only(self) -> bool {
        self.read && !self.write && !self.destructive
    }

    /// Whether the tool changes state.
    pub const fn mutates(self) -> bool {
        self.write || self.destructive
    }
}

/// One tool, classified: what it does, and the lowest tier it may run at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClassifiedTool {
    /// The tool's class flags.
    pub class: ToolClass,
    /// The floor: the minimum tier for any call to this tool. Selectors and
    /// rules in later slices may only raise it, via [`Tier::strictest`].
    pub floor: Tier,
}

impl ClassifiedTool {
    /// The stable id naming the floor rule that produced this tier, for
    /// receipts and explanations.
    pub const fn floor_rule(self) -> &'static str {
        match self.floor {
            Tier::T0 => "floor:t0-deny",
            Tier::T1 => "floor:t1-allow",
            Tier::T2 => "floor:t2-ask",
            Tier::T3 => "floor:t3-gated",
        }
    }
}

/// Classify one tool from its stated facts. Pure: the same input always
/// yields the same class and floor.
///
/// Floor mapping:
///
/// * `ReadOnly`, closed-world: `T1`. A read-only tool that reaches an open
///   world (`open_world == Some(true)`) floors at `T2`, because leaving the
///   local boundary is a consent question even when nothing is written.
/// * `MutatesWorkspace`: `T2`.
/// * `Destructive`: `T3`.
pub fn classify(input: ToolClassInput) -> ClassifiedTool {
    let egress = input.egress();
    let (class, floor) = match input.approval {
        ApprovalInput::ReadOnly => {
            let floor = if egress { Tier::T2 } else { Tier::T1 };
            (
                ToolClass {
                    read: true,
                    write: false,
                    destructive: false,
                    egress,
                },
                floor,
            )
        }
        ApprovalInput::MutatesWorkspace => (
            ToolClass {
                read: false,
                write: true,
                destructive: false,
                egress,
            },
            Tier::T2,
        ),
        ApprovalInput::Destructive => (
            ToolClass {
                read: false,
                write: true,
                destructive: true,
                egress,
            },
            Tier::T3,
        ),
    };
    ClassifiedTool { class, floor }
}

/// What the turn must produce. Variant-for-variant mirror of `mode::Mode`
/// (`src/mode.rs:24-36`); see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ModeInput {
    /// Answer the question and change nothing.
    Ask,
    /// Produce options and a persisted plan, and change no source.
    Plan,
    /// Make the change.
    #[default]
    Build,
    /// Reproduce, fix the cause, prove it with the same check.
    Debug,
    /// Report evidenced findings on work already done.
    Review,
}

impl ModeInput {
    /// Every mode, in cycle order.
    pub const ALL: [ModeInput; 5] = [
        ModeInput::Ask,
        ModeInput::Plan,
        ModeInput::Build,
        ModeInput::Debug,
        ModeInput::Review,
    ];

    /// The word the screen shows and the config stores.
    pub const fn as_str(self) -> &'static str {
        match self {
            ModeInput::Ask => "ask",
            ModeInput::Plan => "plan",
            ModeInput::Build => "build",
            ModeInput::Debug => "debug",
            ModeInput::Review => "review",
        }
    }

    /// Whether a turn in this mode may change source at all. Mirrors
    /// `Mode::allows_writes` (`src/mode.rs:94-97`).
    pub const fn allows_writes(self) -> bool {
        matches!(self, ModeInput::Build | ModeInput::Debug)
    }

    /// Whether local workspace operations may run unasked in this mode.
    /// Mirrors `Mode::allows_unasked_local_ops` (`src/mode.rs:106-108`):
    /// Build and Debug write freely, Review runs read-only operations while
    /// its ban on editing stays in the tool layer, and Ask/Plan are
    /// read-only here.
    pub const fn allows_unasked_local_ops(self) -> bool {
        !matches!(self, ModeInput::Ask | ModeInput::Plan)
    }
}

/// How much runs without asking. Variant-for-variant mirror of
/// `mode::Autonomy` (`src/mode.rs:239-253`); see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AutonomyInput {
    /// Nothing is waived beyond what the mode itself authorises.
    #[default]
    Ask,
    /// Writes inside the workspace are receipted without asking.
    AcceptEdits,
    /// Accept-edits, plus authorised operations beyond plain edits.
    Auto,
}

impl AutonomyInput {
    /// Every autonomy level, in increasing waiver order.
    pub const ALL: [AutonomyInput; 3] = [
        AutonomyInput::Ask,
        AutonomyInput::AcceptEdits,
        AutonomyInput::Auto,
    ];

    /// The word the config stores.
    pub const fn as_str(self) -> &'static str {
        match self {
            AutonomyInput::Ask => "ask",
            AutonomyInput::AcceptEdits => "accept-edits",
            AutonomyInput::Auto => "auto",
        }
    }
}

/// The outcome of a decision: run it, put it to a person, or refuse it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DecisionOutcome {
    /// The call may run.
    Allow,
    /// The call needs a person's answer before it may run.
    Ask,
    /// The call must not run.
    Deny,
}

impl DecisionOutcome {
    /// The wire word for the outcome.
    pub const fn as_str(self) -> &'static str {
        match self {
            DecisionOutcome::Allow => "allow",
            DecisionOutcome::Ask => "ask",
            DecisionOutcome::Deny => "deny",
        }
    }

    /// Parse a label back into the outcome it names. The inverse of
    /// [`DecisionOutcome::as_str`]: it searches the same three variants
    /// through their own `as_str`, so the three words live in exactly one
    /// place. An unrecognised label is an error with a stable message.
    pub fn from_label(label: &str) -> Result<Self, &'static str> {
        [
            DecisionOutcome::Allow,
            DecisionOutcome::Ask,
            DecisionOutcome::Deny,
        ]
        .into_iter()
        .find(|outcome| outcome.as_str() == label)
        .ok_or("unknown outcome")
    }
}

/// One decision: the outcome, the tier that produced it, and the stable id
/// of the rule that decided it. The rule id is part of the value — a
/// decision nobody can attribute is a decision nobody can audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Decision {
    /// Allow, ask, or deny.
    pub outcome: DecisionOutcome,
    /// The effective tier this decision applied.
    pub tier: Tier,
    /// The rule that decided it, e.g. `tier:t3-gated` or `mode:ask-read-only`.
    pub rule_id: &'static str,
}

impl Decision {
    const fn new(outcome: DecisionOutcome, tier: Tier, rule_id: &'static str) -> Self {
        Self {
            outcome,
            tier,
            rule_id,
        }
    }

    /// Whether the call may run without a person's answer.
    pub const fn allows(self) -> bool {
        matches!(self.outcome, DecisionOutcome::Allow)
    }

    /// Whether the call must go to a person before it may run.
    pub const fn asks(self) -> bool {
        matches!(self.outcome, DecisionOutcome::Ask)
    }

    /// Whether the call must not run.
    pub const fn denies(self) -> bool {
        matches!(self.outcome, DecisionOutcome::Deny)
    }
}

/// The refusal a read-only mode gives a call above the read floor, with no
/// card: the mode has already ruled the operation out, so asking would be
/// asking about nothing. `None` for modes that permit operations.
const fn mode_refusal(mode: ModeInput) -> Option<&'static str> {
    match mode {
        ModeInput::Ask => Some("mode:ask-read-only"),
        ModeInput::Plan => Some("mode:plan-read-only"),
        ModeInput::Build | ModeInput::Debug | ModeInput::Review => None,
    }
}

/// Decide consent for one call from its effective tier and the turn's
/// mode/autonomy. Pure and total: every combination has an answer, and the
/// rule id names which clause gave it. See the module docs for the matrix
/// and its two recorded residues.
pub fn decide(tier: Tier, mode: ModeInput, autonomy: AutonomyInput) -> Decision {
    match tier {
        Tier::T0 => Decision::new(DecisionOutcome::Deny, tier, "tier:t0-deny"),
        Tier::T1 => Decision::new(DecisionOutcome::Allow, tier, "tier:t1-allow"),
        Tier::T2 => {
            if let Some(rule_id) = mode_refusal(mode) {
                return Decision::new(DecisionOutcome::Deny, tier, rule_id);
            }
            match mode {
                ModeInput::Review => {
                    Decision::new(DecisionOutcome::Ask, tier, "mode:review-prompt")
                }
                ModeInput::Build | ModeInput::Debug => match autonomy {
                    AutonomyInput::Ask => Decision::new(DecisionOutcome::Ask, tier, "tier:t2-ask"),
                    AutonomyInput::AcceptEdits => {
                        Decision::new(DecisionOutcome::Allow, tier, "autonomy:accept-edits")
                    }
                    AutonomyInput::Auto => {
                        Decision::new(DecisionOutcome::Allow, tier, "autonomy:auto")
                    }
                },
                ModeInput::Ask | ModeInput::Plan => {
                    // Unreachable: mode_refusal returned above. Kept as the
                    // same refusal rather than a panic path.
                    Decision::new(
                        DecisionOutcome::Deny,
                        tier,
                        mode_refusal(mode).unwrap_or("mode:ask-read-only"),
                    )
                }
            }
        }
        Tier::T3 => {
            if let Some(rule_id) = mode_refusal(mode) {
                Decision::new(DecisionOutcome::Deny, tier, rule_id)
            } else {
                Decision::new(DecisionOutcome::Ask, tier, "tier:t3-gated")
            }
        }
    }
}

/// Render one decision as a single line: the outcome (`allow`, `ask`, or
/// `deny`), the tier label (`T0`..`T3`), then a literal ` reason=` and either
/// the caller's reason or `none` when it is absent or blank. A reason that
/// slips in a line break is folded to a space so the result stays a single
/// line.
///
/// Pure and deterministic: no I/O, no clock, no state, and no label invented
/// here — the verdict and tier come from [`DecisionOutcome::as_str`] and
/// [`Tier::as_str`].
pub fn render_policy_decision(
    outcome: DecisionOutcome,
    tier: Tier,
    reason: Option<&str>,
) -> String {
    let reason = match reason.map(str::trim) {
        Some(reason) if !reason.is_empty() => reason,
        _ => "none",
    };
    let reason: String = reason
        .chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect();
    format!("{} {} reason={}", outcome.as_str(), tier.as_str(), reason)
}

/// Every outcome/tier pair the typed vocabulary allows, in declaration
/// order: outcomes outer (`Allow`, `Ask`, `Deny`), tiers inner (`T0`..`T3`).
///
/// Pure: both labels come from existing `as_str()` methods — no new label,
/// no I/O, no state.
pub fn tier_matrix() -> Vec<(&'static str, &'static str)> {
    let outcomes = [
        DecisionOutcome::Allow,
        DecisionOutcome::Ask,
        DecisionOutcome::Deny,
    ];
    let mut matrix = Vec::with_capacity(outcomes.len() * Tier::ALL.len());
    for outcome in outcomes {
        for tier in Tier::ALL {
            matrix.push((outcome.as_str(), tier.as_str()));
        }
    }
    matrix
}

/// Whether a tier meets or exceeds a minimum tier. The ordinal comes from
/// the position of the label in [`Tier::ALL`] via [`Tier::as_str`]: `T0` is
/// `0` through `T3` as `3`, so `T3` is the highest and a tier allows a
/// minimum when its ordinal is at least the minimum's.
///
/// Pure: reads no state, invents no label, and compares only the two strings
/// against the existing vocabulary. A label outside `T0`..`T3` in either
/// position is an error with a stable message, not a panic or a guess.
pub fn tier_allows(tier: &str, minimum: &str) -> Result<bool, &'static str> {
    let ordinal = |label: &str| {
        Tier::ALL
            .iter()
            .position(|candidate| candidate.as_str() == label)
    };
    let tier_rank = ordinal(tier).ok_or("tier_allows: unknown tier")?;
    let minimum_rank = ordinal(minimum).ok_or("tier_allows: unknown minimum")?;
    Ok(tier_rank >= minimum_rank)
}

/// Render several decisions as one line per row, joined by `\n`.
///
/// Each row is `(outcome label, tier label, reason)`: the two labels are
/// parsed back into [`DecisionOutcome`] and [`Tier`] through their `from_label`
/// — never by re-spelling the words here — and then handed to
/// [`render_policy_decision`], so every emitted line is exactly one that
/// function would produce. An empty batch renders the stable sentinel
/// `no decisions`.
///
/// A label outside the typed vocabulary refuses the whole batch with a stable
/// message rather than inventing a verdict or emitting a partial list: a
/// caller cannot mistake a half-rendered batch for a complete one. Pure: no
/// I/O, no clock, no state.
pub fn render_decision_batch(rows: &[(&str, &str, Option<&str>)]) -> String {
    if rows.is_empty() {
        return "no decisions".to_string();
    }
    let mut lines = Vec::with_capacity(rows.len());
    for &(outcome, tier, reason) in rows {
        let outcome = match DecisionOutcome::from_label(outcome) {
            Ok(outcome) => outcome,
            Err(error) => return format!("refused: {error}"),
        };
        let tier = match Tier::from_label(tier) {
            Ok(tier) => tier,
            Err(error) => return format!("refused: {error}"),
        };
        lines.push(render_policy_decision(outcome, tier, reason));
    }
    lines.join("\n")
}

/// Outcome tallies for one batch of decision rows.
///
/// A pure value: four independent counters, one per outcome label plus a
/// `refused` bucket for rows the typed vocabulary cannot parse. No state is
/// held and no label is invented here — see [`decision_counts`], which fills
/// these from the same `from_label` validators the batch renderer uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecisionCounts {
    /// Rows whose outcome label is `allow` and whose tier label also parses.
    pub allow: usize,
    /// Rows whose outcome label is `ask` and whose tier label also parses.
    pub ask: usize,
    /// Rows whose outcome label is `deny` and whose tier label also parses.
    pub deny: usize,
    /// Rows with an unrecognised outcome or tier label, fail-closed exactly
    /// as [`render_decision_batch`] refuses such a row.
    pub refused: usize,
}

/// Count how many rows in a batch fall into each outcome bucket.
///
/// Each row is `(outcome label, tier label, reason)`, the same shape
/// [`render_decision_batch`] takes. A row counts toward `allow`, `ask`, or
/// `deny` only when **both** labels parse through their existing `from_label`
/// methods — the same validation the batch renderer applies before it emits
/// a line. A row with an unrecognised outcome or tier label increments
/// `refused`, so an unparseable verdict can never be mistaken for a real one.
/// The `reason` is deliberately not consulted: it never affects a verdict.
///
/// Pure and total: no I/O, no clock, no state, and no new label rules — every
/// verdict word comes from [`DecisionOutcome::from_label`] and every tier word
/// from [`Tier::from_label`]. Counts use saturating addition, so even an
/// absurdly large batch cannot overflow a counter in a debug build.
pub fn decision_counts(rows: &[(&str, &str, Option<&str>)]) -> DecisionCounts {
    let mut counts = DecisionCounts::default();
    for &(outcome, tier, _) in rows {
        let outcome = match DecisionOutcome::from_label(outcome) {
            Ok(outcome) => outcome,
            Err(_) => {
                counts.refused = counts.refused.saturating_add(1);
                continue;
            }
        };
        if Tier::from_label(tier).is_err() {
            counts.refused = counts.refused.saturating_add(1);
            continue;
        }
        match outcome {
            DecisionOutcome::Allow => counts.allow = counts.allow.saturating_add(1),
            DecisionOutcome::Ask => counts.ask = counts.ask.saturating_add(1),
            DecisionOutcome::Deny => counts.deny = counts.deny.saturating_add(1),
        }
    }
    counts
}

/// Stable reason labels for the rows a caller cannot accept because a label
/// fails to parse, in input order.
///
/// Each row is `(outcome label, tier label, reason)`, the same shape
/// [`render_decision_batch`] and [`decision_counts`] take. The helper reports
/// only *why* a row is unacceptable; the `reason` field is deliberately not
/// consulted, since it never affects whether a label parses.
///
/// The returned labels are a fixed two-word vocabulary, declared here and
/// pinned by tests. They name a parse failure, not a verdict, and introduce no
/// new outcome or tier word — the only parsing is delegated to
/// [`DecisionOutcome::from_label`] and [`Tier::from_label`]:
///
/// * `unknown_outcome` — the row's outcome label fails
///   [`DecisionOutcome::from_label`].
/// * `unknown_tier` — the outcome label parses, but the row's tier label fails
///   [`Tier::from_label`].
///
/// Precedence matches [`render_decision_batch`] and [`decision_counts`]: the
/// outcome is checked first, so a row whose **both** labels are unknown
/// contributes exactly one `unknown_outcome` and its tier is never consulted.
/// A row whose two labels both parse contributes nothing. Duplicates are kept
/// — one label per failing row, in arrival order — so each reason maps back
/// to its row by index. An empty batch yields an empty vector.
///
/// Pure and total: no I/O, no clock, no state.
pub fn refusal_reasons(rows: &[(&str, &str, Option<&str>)]) -> Vec<&'static str> {
    const UNKNOWN_OUTCOME: &str = "unknown_outcome";
    const UNKNOWN_TIER: &str = "unknown_tier";

    let mut reasons = Vec::with_capacity(rows.len());
    for &(outcome, tier, _) in rows {
        if DecisionOutcome::from_label(outcome).is_err() {
            reasons.push(UNKNOWN_OUTCOME);
        } else if Tier::from_label(tier).is_err() {
            reasons.push(UNKNOWN_TIER);
        }
    }
    reasons
}

/// The tier labels at or above a minimum tier, in declaration order.
///
/// Each label in [`Tier::ALL`] is tested against the minimum through
/// [`tier_allows`]: a tier qualifies when its ordinal is at least the
/// minimum's (`T0` is `0` through `T3` as `3`, so `T3` is highest). Because
/// [`Tier::ALL`] is in label order, the result keeps that order.
///
/// An unknown minimum qualifies no tier: every comparison through
/// [`tier_allows`] fails closed, so the result is an empty vector rather than
/// a guess or a partial list. A label outside `T0`..`T3` is never returned —
/// every word comes from [`Tier::as_str`].
///
/// Pure: no I/O, no clock, no state, and no new vocabulary.
pub fn allowed_tiers(minimum: &str) -> Vec<&'static str> {
    Tier::ALL
        .into_iter()
        .filter(|tier| tier_allows(tier.as_str(), minimum) == Ok(true))
        .map(|tier| tier.as_str())
        .collect()
}

/// The minimum tier label that admits exactly a tier and every tier above it.
///
/// The smallest minimum whose [`allowed_tiers`] list begins with a given tier
/// is that tier itself, so this is the identity on the four known labels: the
/// input is parsed through [`Tier::from_label`] and rendered back through
/// [`Tier::as_str`], the same two methods the other helpers use. No new label
/// is invented here and the result is always one of `T0`..`T3`. A label
/// outside the vocabulary yields `None`, so a caller cannot turn a guess into
/// a floor.
///
/// Pure: no I/O, no clock, no state, no new vocabulary.
pub fn minimum_for_tier(tier: &str) -> Option<&'static str> {
    Tier::from_label(tier).ok().map(Tier::as_str)
}

/// The four tier labels in declaration order, as a fresh vector per call.
///
/// Every label comes from [`Tier::ALL`] through [`Tier::as_str`], so the words
/// keep one home and none is invented here. The result is a new allocation on
/// every call: a caller who mutates one vector cannot change what another
/// caller sees. The order is the label order `T0`, `T1`, `T2`, `T3` — not the
/// strictness order used by [`Tier::strictest`].
///
/// Pure: no I/O, no clock, no state.
pub fn tier_order() -> Vec<&'static str> {
    Tier::ALL.into_iter().map(Tier::as_str).collect()
}

/// The declaration index of a tier label in [`tier_order`], or `None` when
/// the label is not one of the four exact words.
///
/// The rank is the position in [`tier_order`] (`T0` is `0` through `T3` as
/// `3`), the same ordinal [`tier_allows`] compares. The match is exact: a
/// label qualifies only when it equals a word [`tier_order`] emits, with no
/// trimming and no case folding. No new label is invented here — every
/// comparison is against a label from [`tier_order`].
///
/// Pure: no I/O, no clock, no state.
pub fn tier_rank(tier: &str) -> Option<usize> {
    tier_order().iter().position(|label| *label == tier)
}

/// The number of tier labels at or above a minimum tier.
///
/// This is exactly the length of [`allowed_tiers`]: the same tiers, in the
/// same declaration order, counted. Nothing is decided or re-spelled here —
/// every tier counted is one [`allowed_tiers`] already admits through
/// [`tier_allows`]. For the four real minima the count is `4`, `3`, `2`, `1`
/// (`T0` admits every tier, `T3` admits only itself); an unknown, blank, or
/// wrong-case minimum admits none, so the count is `0`.
///
/// Pure and total: no I/O, no clock, no state.
pub fn allowed_tier_count(minimum: &str) -> usize {
    allowed_tiers(minimum).len()
}

/// The canonical label of a known tier, or `T0` for any label outside the
/// typed vocabulary.
///
/// A label is resolved only through [`Tier::from_label`] and rendered only
/// through [`Tier::as_str`], so no tier word is re-spelled here. A label that
/// is unknown, blank, padded, or of the wrong case names no tier: the helper
/// fails closed to `T0`, the strictest tier, so a caller can never turn a
/// guess or a typo into a permissive tier. The fallback is named through
/// [`Tier::T0`] and [`Tier::as_str`] rather than written as a literal, keeping
/// the four words in one home. Because `T0` is the strictest tier, this is
/// safe to use wherever an untrusted label must become a tier before the
/// result is checked — an unusable label becomes a call that never runs.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn fail_closed_tier(tier: &str) -> &'static str {
    Tier::from_label(tier)
        .map(Tier::as_str)
        .unwrap_or(Tier::T0.as_str())
}

/// The real outcome label implied by [`fail_closed_tier`]: the strictest tier
/// `T0` denies, `T1` and `T2` ask, and `T3` allows.
///
/// The input is first resolved through [`fail_closed_tier`], so an unknown,
/// blank, padded or wrong-case label fails closed to `T0` and therefore
/// denies — a caller can never turn a guess into an allowing outcome. The
/// canonical label is read back through [`Tier::from_label`] rather than
/// re-spelled, and every emitted outcome word comes from
/// [`DecisionOutcome::as_str`], so no new label is invented here.
///
/// Pure and total: no I/O, no clock, no state, and no new vocabulary.
pub fn outcome_for_tier(tier: &str) -> &'static str {
    let canonical = fail_closed_tier(tier);
    let resolved = Tier::from_label(canonical).unwrap_or(Tier::T0);
    match resolved {
        Tier::T0 => DecisionOutcome::Deny.as_str(),
        Tier::T1 | Tier::T2 => DecisionOutcome::Ask.as_str(),
        Tier::T3 => DecisionOutcome::Allow.as_str(),
    }
}

/// The exact outcome label a tier projects to: a pure composition of
/// [`outcome_for_tier`], with no rule of its own.
///
/// `outcome_label(tier)` *is* `outcome_for_tier(tier)` for every label: `T0`
/// denies, `T1` and `T2` ask, and `T3` allows. A label that is unknown, blank,
/// padded or of the wrong case takes the same fail-closed path and denies.
/// Every emitted word comes from [`DecisionOutcome::as_str`] through
/// [`outcome_for_tier`], so no new label is invented here and the three verdict
/// words keep their single home. Because it is the same projection, the label
/// for any tier agrees with the bucket [`outcome_counts`] places that tier in.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn outcome_label(tier: &str) -> &'static str {
    outcome_for_tier(tier)
}

/// The default consent tier, `T0` — the strictest tier, which never runs.
///
/// This is a pure composition of [`fail_closed_tier`] over the empty label:
/// `default_tier()` *is* `fail_closed_tier("")`. An empty label names no tier,
/// so [`fail_closed_tier`] fails closed to [`Tier::T0`] and the result is
/// [`Tier::T0`]'s own label through [`Tier::as_str`]. No tier word is
/// re-spelled here, no label is invented, and no other input is consulted — a
/// caller that has no tier yet gets the one that permits nothing until a real
/// floor raises it.
///
/// Because it delegates to [`fail_closed_tier`], its projected outcome through
/// [`outcome_for_tier`] is the same as `outcome_for_tier("")`: `T0` denies.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn default_tier() -> &'static str {
    fail_closed_tier("")
}

/// The strictest tier, `T0` — the one [`default_tier`] already returns.
///
/// This is a pure composition of [`default_tier`] with no rule of its own: it
/// adds no check and consults no other input. [`default_tier`] is itself
/// [`fail_closed_tier`] over the empty label, which fails closed to [`Tier::T0`],
/// the strictest tier that never runs. No tier word is re-spelled here and no
/// label is invented — the result is whatever [`default_tier`] returns.
///
/// Because it delegates to [`default_tier`], its projected outcome through
/// [`outcome_for_tier`] is the same as `outcome_for_tier(default_tier())`:
/// `T0` denies.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn strictest_tier() -> &'static str {
    default_tier()
}

/// The outcome label of the default tier, `deny` — a pure composition of
/// [`outcome_label`] over [`default_tier`], with no rule of its own.
///
/// `allowed_outcome_label()` *is* `outcome_label(default_tier())`. The default
/// tier is [`Tier::T0`], the strictest tier that never runs, and [`outcome_label`]
/// projects `T0` to the deny outcome — so the result is the `deny` word through
/// [`DecisionOutcome::as_str`], reached only through existing helpers. No
/// outcome word is re-spelled here, no label is invented, and no input is
/// consulted: a caller that has no tier yet gets the outcome that permits
/// nothing until a real floor raises it.
///
/// Because it composes [`outcome_label`] and [`default_tier`], its answer agrees
/// with `outcome_for_tier(default_tier())` and with `outcome_for_tier("")`, both
/// of which resolve to `T0` and deny.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn allowed_outcome_label() -> &'static str {
    outcome_label(default_tier())
}

/// The default outcome label, `deny` — a pure composition of
/// [`allowed_outcome_label`] over [`default_tier`], with no rule of its own.
///
/// `default_outcome()` *is* `allowed_outcome_label()`. The default tier is
/// [`Tier::T0`], the strictest tier that never runs, and
/// [`allowed_outcome_label`] projects it to the deny outcome — so the result
/// is the `deny` word through [`DecisionOutcome::as_str`], reached only through
/// existing helpers. No outcome word is re-spelled here, no label is invented,
/// and no input is consulted: a caller that has no tier yet gets the outcome
/// that permits nothing until a real floor raises it.
///
/// Because it composes [`allowed_outcome_label`], its answer agrees with
/// `outcome_for_tier(strictest_tier())` and with `outcome_for_tier("")`: the
/// strictest tier and the empty label both resolve to `T0` and deny.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn default_outcome() -> &'static str {
    allowed_outcome_label()
}

/// Render several tiers as one `<tier>: <outcome>` line per tier, in input
/// order, joined by `\n`.
///
/// Each line echoes the caller's tier label verbatim on the left and appends
/// the outcome projected by [`outcome_for_tier`] on the right. A tier that is
/// unknown, blank, padded or of the wrong case is not refused: it still gets a
/// line whose outcome fails closed to `deny` through [`outcome_for_tier`], so a
/// caller can never turn a guess into an allowing outcome. An empty batch
/// renders the stable sentinel `no outcomes`.
///
/// Duplicates are kept — one line per input tier, in arrival order — so each
/// outcome maps back to its tier by index. Pure and deterministic: no I/O, no
/// clock, no state, and no label invented here — every outcome word comes from
/// [`outcome_for_tier`] and every tier word is echoed from the caller.
pub fn render_outcome_batch(tiers: &[&str]) -> String {
    if tiers.is_empty() {
        return "no outcomes".to_string();
    }
    let mut lines = Vec::with_capacity(tiers.len());
    for &tier in tiers {
        lines.push(format!("{tier}: {}", outcome_for_tier(tier)));
    }
    lines.join("\n")
}

/// Outcome tallies for a batch of tier labels, as `(deny, ask, allow)`.
///
/// One counter per outcome, in that exact order. Every input label is
/// projected through [`outcome_for_tier`], so the three buckets are precisely
/// the three words that helper emits: a label outside the typed vocabulary
/// fails closed to `deny` there and is counted as a denial here, never as an
/// ask or an allow. The emitted word is read back through
/// [`DecisionOutcome::from_label`] rather than re-spelled, so no new label is
/// invented and the three verdict words keep their single home in
/// [`DecisionOutcome::as_str`].
///
/// Duplicates count once per occurrence, and an empty batch yields `(0, 0, 0)`.
/// Counts use saturating addition, so even an absurdly large batch cannot
/// overflow a counter in a debug build.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn outcome_counts(tiers: &[&str]) -> (usize, usize, usize) {
    let mut deny = 0usize;
    let mut ask = 0usize;
    let mut allow = 0usize;
    for &tier in tiers {
        let outcome =
            DecisionOutcome::from_label(outcome_for_tier(tier)).unwrap_or(DecisionOutcome::Deny);
        match outcome {
            DecisionOutcome::Deny => deny = deny.saturating_add(1),
            DecisionOutcome::Ask => ask = ask.saturating_add(1),
            DecisionOutcome::Allow => allow = allow.saturating_add(1),
        }
    }
    (deny, ask, allow)
}

/// The total number of tiers in a batch, as the saturating sum of the three
/// buckets [`outcome_counts`] emits.
///
/// This is composition only: `outcome_total(tiers)` is
/// `deny.saturating_add(ask).saturating_add(allow)`, where `(deny, ask, allow)`
/// is [`outcome_counts`]. It adds no counting rule of its own, invents no
/// label, and consults no input other than the slice — every tier is already
/// projected by [`outcome_for_tier`] and counted in [`outcome_counts`].
///
/// Because every input tier lands in exactly one of the three buckets, on any
/// realizable slice the total is the number of input tiers: duplicates count
/// once per occurrence and an empty batch totals `0`. Each component is
/// already saturated in [`outcome_counts`], and both additions here saturate
/// too, so the result never wraps past `usize::MAX` even in a debug build.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn outcome_total(tiers: &[&str]) -> usize {
    let (deny, ask, allow) = outcome_counts(tiers);
    deny.saturating_add(ask).saturating_add(allow)
}

/// Render the tallies from [`outcome_counts`] as one `deny=… ask=… allow=…`
/// line, in that exact order.
///
/// This is a pure composition: the three numbers are read from
/// [`outcome_counts`] in its `(deny, ask, allow)` order, and the three labels
/// come from [`DecisionOutcome::as_str`] through [`DecisionOutcome::Deny`],
/// [`DecisionOutcome::Ask`] and [`DecisionOutcome::Allow`], so no label is
/// invented here. An empty batch renders `deny=0 ask=0 allow=0`. Duplicates
/// count once per occurrence, exactly as [`outcome_counts`] counts them, and a
/// label outside the typed vocabulary fails closed to the deny bucket there.
///
/// Pure and deterministic: no I/O, no clock, no state, and no new labels.
pub fn render_outcome_summary(tiers: &[&str]) -> String {
    let (deny, ask, allow) = outcome_counts(tiers);
    format!(
        "{}={deny} {}={ask} {}={allow}",
        DecisionOutcome::Deny.as_str(),
        DecisionOutcome::Ask.as_str(),
        DecisionOutcome::Allow.as_str(),
    )
}

/// The exact outcome label for an explicit tier, or the default outcome when
/// the caller has no tier — a pure composition of [`outcome_label`] over
/// `tier.unwrap_or(default_tier())`, with no rule of its own.
///
/// `explicit_outcome(None)` *is* `outcome_label(default_tier())`: the default
/// tier is [`Tier::T0`], the strictest tier that never runs, so an absent tier
/// denies. `explicit_outcome(Some(label))` *is* `outcome_label(label)` for
/// every label: `T0` denies, `T1` and `T2` ask, and `T3` allows. A label that
/// is unknown, blank, padded or of the wrong case takes the same fail-closed
/// path through [`outcome_label`] and denies, so an explicit guess never
/// becomes an allowing outcome and `None` is the same as having no tier yet.
///
/// Every emitted word comes from [`DecisionOutcome::as_str`] through
/// [`outcome_label`], so no outcome word is re-spelled here and no new label is
/// invented. The fallback is reached through [`default_tier`], itself a
/// composition of [`fail_closed_tier`] over the empty label, so no tier word is
/// re-spelled here either.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn explicit_outcome(tier: Option<&str>) -> &'static str {
    outcome_label(tier.unwrap_or(default_tier()))
}

/// The canonical tier label of an explicit tier, or the default tier label
/// when the caller has no tier — a pure composition of [`fail_closed_tier`]
/// over `tier.unwrap_or("")`, with no rule of its own.
///
/// `explicit_tier(None)` *is* `fail_closed_tier("")`: an absent tier resolves
/// through the empty label, which names no tier and fails closed to [`Tier::T0`],
/// the strictest tier that never runs. `explicit_tier(Some(label))` *is*
/// `fail_closed_tier(label)` for every label: the four exact words resolve to
/// themselves, while a label that is unknown, blank, padded or of the wrong
/// case fails closed to `T0`. Every emitted word comes from [`Tier::as_str`]
/// through [`fail_closed_tier`], so no tier word is re-spelled here and no new
/// label is invented. The fallback is reached through the empty label, the
/// same one [`default_tier`] uses, so a caller that has no tier yet gets the
/// one that permits nothing until a real floor raises it.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn explicit_tier(tier: Option<&str>) -> &'static str {
    fail_closed_tier(tier.unwrap_or(""))
}

/// The canonical tier label paired with the outcome that tier projects to —
/// a pure composition of [`explicit_tier`] and [`outcome_label`], with no rule
/// of its own.
///
/// `tier_pair(tier)` *is*
/// `(explicit_tier(tier), outcome_label(explicit_tier(tier)))` for every
/// input: the first word is the canonical tier label and the second is the
/// outcome that label projects to. `None` resolves through the empty label to
/// [`Tier::T0`], so it pairs `T0` with `deny`. Each of the four exact labels
/// pairs with itself and its outcome — `T0` with `deny`, `T1` and `T2` with
/// `ask`, and `T3` with `allow`. A label that is unknown, blank, padded or of
/// the wrong case fails closed to `T0` through [`explicit_tier`], so it pairs
/// `T0` with `deny` too; an explicit guess can never become a permissive pair.
///
/// Both words come from existing helpers: the tier word through
/// [`explicit_tier`] (itself [`fail_closed_tier`] over `tier.unwrap_or("")`),
/// and the outcome word through [`outcome_label`] (itself [`outcome_for_tier`]
/// over [`DecisionOutcome::as_str`]). No word is re-spelled here and no new
/// label is invented.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn tier_pair(tier: Option<&str>) -> (&'static str, &'static str) {
    (explicit_tier(tier), outcome_label(explicit_tier(tier)))
}

/// The canonical `(tier, outcome)` pair for each tier in a batch, in input
/// order — a pure composition of [`tier_pair`] over the slice.
///
/// Every input label is mapped through [`tier_pair`], which resolves it through
/// [`explicit_tier`] (itself [`fail_closed_tier`] over `tier.unwrap_or("")`) and
/// projects the canonical tier through [`outcome_label`]. The four exact labels
/// pair with themselves and their outcome (`T0`/`deny`, `T1` and `T2`/`ask`,
/// `T3`/`allow`); a label that is unknown, blank, padded or of the wrong case
/// fails closed to the `T0`/`deny` pair. No word is re-spelled here and no new
/// label is invented — both words stay inside the typed vocabularies.
///
/// Order and duplicates are preserved: one pair per input label, in arrival
/// order, so each pair maps back to its tier by index. An empty slice yields an
/// empty vector. The result is a fresh allocation on every call: a caller who
/// mutates one vector cannot change what another caller sees.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn tier_outcome_map(tiers: &[&str]) -> Vec<(&'static str, &'static str)> {
    tiers.iter().map(|&tier| tier_pair(Some(tier))).collect()
}

/// Render the pairs from [`tier_outcome_map`] as one `<tier>=<outcome>` line
/// per pair, in input order, joined by `\n`.
///
/// This is a pure composition: every pair comes from [`tier_outcome_map`], so
/// each line holds the canonical tier label and the outcome projected for it —
/// both words stay inside the typed vocabularies and no label is invented here.
/// Because [`tier_outcome_map`] resolves each input through [`explicit_tier`]
/// (itself [`fail_closed_tier`] over `tier.unwrap_or("")`), a label that is
/// unknown, blank, padded or of the wrong case renders as the `T0`/`deny` pair
/// rather than echoing the caller's guess. Duplicates are kept — one line per
/// input tier, in arrival order — so each line maps back to its tier by index.
/// An empty slice renders the stable sentinel `no tiers`.
///
/// Pure and deterministic: no I/O, no clock, no state, and no new labels.
pub fn render_tier_outcome_map(tiers: &[&str]) -> String {
    if tiers.is_empty() {
        return "no tiers".to_string();
    }
    tier_outcome_map(tiers)
        .into_iter()
        .map(|(tier, outcome)| format!("{tier}={outcome}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The distinct outcome labels a batch of tiers produces, in this module's
/// canonical outcome order: `deny`, then `ask`, then `allow`.
///
/// This is a pure composition of [`tier_outcome_map`]: every candidate word is
/// the second element of one of its `(tier, outcome)` pairs, which comes from
/// [`outcome_for_tier`] and ultimately [`DecisionOutcome::as_str`], so no new
/// label is invented here. The order is fixed rather than arrival-based — the
/// same `(deny, ask, allow)` order [`outcome_counts`] and
/// [`render_outcome_summary`] declare — so two batches that produce the same
/// set of outcomes yield the same vector however their tiers are ordered.
/// Duplicates collapse: a word appears at most once even when many tiers
/// project to it (unknown, blank and mis-cased labels all fail closed to
/// `T0`/`deny`, so together they contribute a single `deny`). An empty slice
/// yields an empty vector.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn tier_outcome_set(tiers: &[&str]) -> Vec<&'static str> {
    let mapped = tier_outcome_map(tiers);
    [
        DecisionOutcome::Deny,
        DecisionOutcome::Ask,
        DecisionOutcome::Allow,
    ]
    .into_iter()
    .filter(|outcome| {
        mapped
            .iter()
            .any(|&(_, outcome_label)| outcome_label == outcome.as_str())
    })
    .map(DecisionOutcome::as_str)
    .collect()
}

/// The distinct `(tier, outcome)` pairs a batch of tiers produces, in outcome
/// declaration order — a pure composition of [`tier_outcome_map`].
///
/// Every candidate is a pair [`tier_outcome_map`] actually produces: the first
/// word is the canonical tier label through [`Tier::as_str`], the second is the
/// outcome projected by [`outcome_for_tier`] through
/// [`DecisionOutcome::as_str`]. A label that is unknown, blank, padded or of
/// the wrong case resolves to the `T0`/`deny` pair there, so a caller's guess
/// never manufactures a pair outside the two typed vocabularies.
///
/// The order is fixed rather than arrival-based: pairs are emitted by outcome
/// in [`DecisionOutcome`] declaration order — `allow`, then `ask`, then `deny`,
/// the same order [`tier_matrix`] declares — and within one outcome by tier
/// declaration order (`T0`..`T3`) from [`Tier::ALL`]. Two batches whose tiers
/// project to the same pairs therefore yield the same vector however their
/// tiers are ordered. Distinctness is by pair: each `(tier, outcome)`
/// combination appears at most once even when many input tiers resolve to it
/// (every unrecognised label shares the single `T0`/`deny` pair). An empty
/// slice yields an empty vector.
///
/// Pure and total: no I/O, no clock, no state, and no new labels — both words
/// come from [`tier_outcome_map`], itself built only from the typed
/// vocabularies. The result is a fresh allocation on every call.
pub fn outcome_pair_set(tiers: &[&str]) -> Vec<(&'static str, &'static str)> {
    let mapped = tier_outcome_map(tiers);
    let mut pairs = Vec::with_capacity(mapped.len());
    for outcome in [
        DecisionOutcome::Allow,
        DecisionOutcome::Ask,
        DecisionOutcome::Deny,
    ] {
        for tier in Tier::ALL {
            let candidate = (tier.as_str(), outcome.as_str());
            if mapped.contains(&candidate) {
                pairs.push(candidate);
            }
        }
    }
    pairs
}

/// The number of distinct `(tier, outcome)` pairs a batch of tiers produces —
/// a pure composition of [`outcome_pair_set`], with no rule of its own.
///
/// `outcome_pair_count(tiers)` *is* `outcome_pair_set(tiers).len()`: the same
/// distinct pairs, in the same fixed outcome declaration order, counted.
/// Nothing is decided or re-spelled here — every pair counted is one
/// [`outcome_pair_set`] already emits through [`tier_outcome_map`] and the two
/// typed vocabularies. Because the pair set deduplicates and keeps only pairs
/// the typed vocabularies allow, the count is the number of distinct pairs:
/// `0` for an empty slice, up to `4` when all of `T0`/`deny`, `T1`/`ask`,
/// `T2`/`ask` and `T3`/`allow` occur. Unknown, blank, padded and mis-cased
/// labels all share the single fail-closed `T0`/`deny` pair, so together they
/// contribute at most one to the count; repeating one label never raises it
/// twice.
///
/// Pure and total: no I/O, no clock, no state, and no new labels.
pub fn outcome_pair_count(tiers: &[&str]) -> usize {
    outcome_pair_set(tiers).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_read_classifies_read_only_at_t1() {
        let classified = classify(ToolClassInput::from_registry(ApprovalInput::ReadOnly));
        assert_eq!(
            classified.class,
            ToolClass {
                read: true,
                write: false,
                destructive: false,
                egress: false,
            }
        );
        assert!(classified.class.read_only());
        assert!(!classified.class.mutates());
        assert_eq!(classified.floor, Tier::T1);
        assert_eq!(classified.floor_rule(), "floor:t1-allow");
    }

    #[test]
    fn stated_open_world_raises_a_read_floor_to_t2_without_making_it_a_write() {
        let classified = classify(ToolClassInput::with_open_world(
            ApprovalInput::ReadOnly,
            true,
        ));
        assert!(classified.class.read);
        assert!(classified.class.egress);
        assert!(classified.class.read_only(), "egress is not a mutation");
        assert_eq!(classified.floor, Tier::T2);
        assert_eq!(classified.floor_rule(), "floor:t2-ask");

        let stated_closed = classify(ToolClassInput::with_open_world(
            ApprovalInput::ReadOnly,
            false,
        ));
        assert!(!stated_closed.class.egress);
        assert_eq!(stated_closed.floor, Tier::T1);
    }

    #[test]
    fn mutating_classifies_as_write_at_t2() {
        let classified = classify(ToolClassInput::from_registry(
            ApprovalInput::MutatesWorkspace,
        ));
        assert_eq!(
            classified.class,
            ToolClass {
                read: false,
                write: true,
                destructive: false,
                egress: false,
            }
        );
        assert!(classified.class.mutates());
        assert!(!classified.class.read_only());
        assert_eq!(classified.floor, Tier::T2);
    }

    #[test]
    fn destructive_classifies_as_writing_and_destructive_at_t3() {
        let classified = classify(ToolClassInput::with_open_world(
            ApprovalInput::Destructive,
            true,
        ));
        assert_eq!(
            classified.class,
            ToolClass {
                read: false,
                write: true,
                destructive: true,
                egress: true,
            }
        );
        assert!(classified.class.mutates());
        assert_eq!(classified.floor, Tier::T3);
        assert_eq!(classified.floor_rule(), "floor:t3-gated");
    }

    #[test]
    fn strictest_wins_deny_then_gated_then_ask_then_allow() {
        // Label order is not strictness order: T0 outranks every other tier.
        assert_eq!(Tier::T0.strictest(Tier::T3), Tier::T0);
        assert_eq!(Tier::T3.strictest(Tier::T0), Tier::T0);
        assert_eq!(Tier::T3.strictest(Tier::T2), Tier::T3);
        assert_eq!(Tier::T2.strictest(Tier::T1), Tier::T2);
        assert_eq!(Tier::T1.strictest(Tier::T1), Tier::T1);
        for tier in Tier::ALL {
            assert_eq!(tier.strictest(Tier::T0), Tier::T0, "{tier:?}");
            assert_eq!(Tier::T0.strictest(tier), Tier::T0, "{tier:?}");
        }
    }

    #[test]
    fn tier_labels_and_wire_names_agree() {
        assert_eq!(Tier::T0.as_str(), "T0");
        assert_eq!(Tier::T0.wire_name(), "deny");
        assert_eq!(Tier::T1.wire_name(), "allow");
        assert_eq!(Tier::T2.wire_name(), "ask");
        assert_eq!(Tier::T3.wire_name(), "gated");
        assert_eq!(DecisionOutcome::Allow.as_str(), "allow");
        assert_eq!(DecisionOutcome::Ask.as_str(), "ask");
        assert_eq!(DecisionOutcome::Deny.as_str(), "deny");
    }

    #[test]
    fn mode_predicates_mirror_the_mode_matrix() {
        // allows_writes: Build and Debug only.
        assert!(!ModeInput::Ask.allows_writes());
        assert!(!ModeInput::Plan.allows_writes());
        assert!(ModeInput::Build.allows_writes());
        assert!(ModeInput::Debug.allows_writes());
        assert!(!ModeInput::Review.allows_writes());
        // allows_unasked_local_ops: everything except Ask and Plan.
        assert!(!ModeInput::Ask.allows_unasked_local_ops());
        assert!(!ModeInput::Plan.allows_unasked_local_ops());
        assert!(ModeInput::Build.allows_unasked_local_ops());
        assert!(ModeInput::Debug.allows_unasked_local_ops());
        assert!(ModeInput::Review.allows_unasked_local_ops());
        assert_eq!(ModeInput::default(), ModeInput::Build);
        assert_eq!(AutonomyInput::default(), AutonomyInput::Ask);
    }

    #[test]
    fn t0_denies_and_t1_allows_in_every_mode_at_every_autonomy() {
        for mode in ModeInput::ALL {
            for autonomy in AutonomyInput::ALL {
                let denied = decide(Tier::T0, mode, autonomy);
                assert_eq!(
                    denied.outcome,
                    DecisionOutcome::Deny,
                    "T0/{mode:?}/{autonomy:?}"
                );
                assert_eq!(denied.rule_id, "tier:t0-deny");
                assert!(denied.denies() && !denied.allows() && !denied.asks());

                let allowed = decide(Tier::T1, mode, autonomy);
                assert_eq!(
                    allowed.outcome,
                    DecisionOutcome::Allow,
                    "T1/{mode:?}/{autonomy:?}"
                );
                assert_eq!(allowed.rule_id, "tier:t1-allow");
                assert!(allowed.allows() && !allowed.asks() && !allowed.denies());
            }
        }
    }

    #[test]
    fn t2_is_refused_without_a_card_in_read_only_modes() {
        for autonomy in AutonomyInput::ALL {
            let ask = decide(Tier::T2, ModeInput::Ask, autonomy);
            assert_eq!(ask.outcome, DecisionOutcome::Deny, "Ask/{autonomy:?}");
            assert_eq!(ask.rule_id, "mode:ask-read-only");

            let plan = decide(Tier::T2, ModeInput::Plan, autonomy);
            assert_eq!(plan.outcome, DecisionOutcome::Deny, "Plan/{autonomy:?}");
            assert_eq!(plan.rule_id, "mode:plan-read-only");
        }
    }

    #[test]
    fn t2_prompts_in_review_and_asks_or_waives_by_autonomy_in_build_modes() {
        for autonomy in AutonomyInput::ALL {
            let review = decide(Tier::T2, ModeInput::Review, autonomy);
            assert_eq!(review.outcome, DecisionOutcome::Ask, "Review/{autonomy:?}");
            assert_eq!(review.rule_id, "mode:review-prompt");
            assert_eq!(review.tier, Tier::T2);
        }
        for mode in [ModeInput::Build, ModeInput::Debug] {
            let ask = decide(Tier::T2, mode, AutonomyInput::Ask);
            assert_eq!(ask.outcome, DecisionOutcome::Ask, "{mode:?}");
            assert_eq!(ask.rule_id, "tier:t2-ask");

            let edits = decide(Tier::T2, mode, AutonomyInput::AcceptEdits);
            assert_eq!(edits.outcome, DecisionOutcome::Allow, "{mode:?}");
            assert_eq!(edits.rule_id, "autonomy:accept-edits");

            let auto = decide(Tier::T2, mode, AutonomyInput::Auto);
            assert_eq!(auto.outcome, DecisionOutcome::Allow, "{mode:?}");
            assert_eq!(auto.rule_id, "autonomy:auto");
        }
    }

    #[test]
    fn t3_asks_in_operating_modes_and_is_never_waived() {
        for mode in [ModeInput::Build, ModeInput::Debug, ModeInput::Review] {
            for autonomy in AutonomyInput::ALL {
                let gated = decide(Tier::T3, mode, autonomy);
                assert_eq!(
                    gated.outcome,
                    DecisionOutcome::Ask,
                    "T3/{mode:?}/{autonomy:?} must prompt every time"
                );
                assert_eq!(gated.rule_id, "tier:t3-gated");
            }
        }
        for autonomy in AutonomyInput::ALL {
            let ask = decide(Tier::T3, ModeInput::Ask, autonomy);
            assert_eq!(ask.outcome, DecisionOutcome::Deny, "Ask/{autonomy:?}");
            assert_eq!(ask.rule_id, "mode:ask-read-only");

            let plan = decide(Tier::T3, ModeInput::Plan, autonomy);
            assert_eq!(plan.outcome, DecisionOutcome::Deny, "Plan/{autonomy:?}");
            assert_eq!(plan.rule_id, "mode:plan-read-only");
        }
    }

    #[test]
    fn classified_floors_feed_decide_without_dropping_the_tier() {
        // A mutating tool reached through classification decides at its T2
        // floor; the decision echoes the tier it applied.
        let floor = classify(ToolClassInput::from_registry(
            ApprovalInput::MutatesWorkspace,
        ))
        .floor;
        let decision = decide(floor, ModeInput::Build, AutonomyInput::Auto);
        assert_eq!(decision.tier, Tier::T2);
        assert!(decision.allows());

        let floor = classify(ToolClassInput::from_registry(ApprovalInput::Destructive)).floor;
        let decision = decide(floor, ModeInput::Build, AutonomyInput::Auto);
        assert_eq!(decision.tier, Tier::T3);
        assert!(decision.asks(), "T3 stays gated even at Auto");
    }

    #[test]
    fn render_policy_decision_uses_existing_labels_for_allow_deny_and_ask() {
        let cases: [(DecisionOutcome, Tier, Option<&str>, &str); 12] = [
            (
                DecisionOutcome::Allow,
                Tier::T1,
                Some("floor:t1-allow"),
                "allow T1 reason=floor:t1-allow",
            ),
            (
                DecisionOutcome::Allow,
                Tier::T2,
                Some("autonomy:auto"),
                "allow T2 reason=autonomy:auto",
            ),
            (
                DecisionOutcome::Deny,
                Tier::T0,
                Some("tier:t0-deny"),
                "deny T0 reason=tier:t0-deny",
            ),
            (
                DecisionOutcome::Deny,
                Tier::T2,
                Some("mode:ask-read-only"),
                "deny T2 reason=mode:ask-read-only",
            ),
            (
                DecisionOutcome::Ask,
                Tier::T2,
                Some("tier:t2-ask"),
                "ask T2 reason=tier:t2-ask",
            ),
            (
                DecisionOutcome::Ask,
                Tier::T3,
                Some("tier:t3-gated"),
                "ask T3 reason=tier:t3-gated",
            ),
            (
                DecisionOutcome::Ask,
                Tier::T3,
                Some("mode:review-prompt"),
                "ask T3 reason=mode:review-prompt",
            ),
            (
                DecisionOutcome::Allow,
                Tier::T1,
                Some(""),
                "allow T1 reason=none",
            ),
            (
                DecisionOutcome::Deny,
                Tier::T0,
                Some("  \t "),
                "deny T0 reason=none",
            ),
            (
                DecisionOutcome::Ask,
                Tier::T2,
                Some("\n"),
                "ask T2 reason=none",
            ),
            (
                DecisionOutcome::Allow,
                Tier::T1,
                None,
                "allow T1 reason=none",
            ),
            (DecisionOutcome::Deny, Tier::T0, None, "deny T0 reason=none"),
        ];
        for (outcome, tier, reason, expected) in cases {
            assert_eq!(
                render_policy_decision(outcome, tier, reason),
                expected,
                "{outcome:?}/{tier:?}/{reason:?}"
            );
        }
    }

    #[test]
    fn render_policy_decision_is_one_line_folds_breaks_and_is_pure() {
        let rendered = render_policy_decision(DecisionOutcome::Ask, Tier::T3, Some("no\napprover"));
        assert_eq!(rendered, "ask T3 reason=no approver");
        assert!(!rendered.contains('\n'));
        assert!(!rendered.contains('\r'));
        assert_eq!(
            rendered,
            render_policy_decision(DecisionOutcome::Ask, Tier::T3, Some("no\napprover"))
        );
    }

    #[test]
    fn tier_matrix_lists_all_twelve_pairs_in_declaration_order() {
        let expected: [(&str, &str); 12] = [
            ("allow", "T0"),
            ("allow", "T1"),
            ("allow", "T2"),
            ("allow", "T3"),
            ("ask", "T0"),
            ("ask", "T1"),
            ("ask", "T2"),
            ("ask", "T3"),
            ("deny", "T0"),
            ("deny", "T1"),
            ("deny", "T2"),
            ("deny", "T3"),
        ];
        let matrix = tier_matrix();
        assert_eq!(matrix.len(), expected.len(), "Allow/Ask/Deny x T0..T3");
        assert_eq!(matrix, expected, "outcomes outer, tiers inner");
    }

    #[test]
    fn tier_matrix_labels_come_from_existing_as_str_methods() {
        let outcomes = [
            DecisionOutcome::Allow,
            DecisionOutcome::Ask,
            DecisionOutcome::Deny,
        ];
        let matrix = tier_matrix();
        let mut index = 0;
        for outcome in outcomes {
            for tier in Tier::ALL {
                assert_eq!(
                    matrix[index],
                    (outcome.as_str(), tier.as_str()),
                    "pair {index}: {outcome:?}/{tier:?}"
                );
                index += 1;
            }
        }
        assert_eq!(index, matrix.len(), "no extra pairs");
    }

    #[test]
    fn tier_allows_compares_all_sixteen_pairs_by_ordinal_with_t3_highest() {
        // Ordinal is the label position in Tier::ALL (T0..T3), so T3 is the
        // highest: a tier allows a minimum when its ordinal >= the minimum's.
        let cases: [(&str, &str, bool); 16] = [
            ("T0", "T0", true),
            ("T0", "T1", false),
            ("T0", "T2", false),
            ("T0", "T3", false),
            ("T1", "T0", true),
            ("T1", "T1", true),
            ("T1", "T2", false),
            ("T1", "T3", false),
            ("T2", "T0", true),
            ("T2", "T1", true),
            ("T2", "T2", true),
            ("T2", "T3", false),
            ("T3", "T0", true),
            ("T3", "T1", true),
            ("T3", "T2", true),
            ("T3", "T3", true),
        ];
        for (tier, minimum, expected) in cases {
            assert_eq!(
                tier_allows(tier, minimum),
                Ok(expected),
                "tier={tier} minimum={minimum}"
            );
        }
    }

    #[test]
    fn tier_allows_rejects_unknown_labels_with_stable_messages() {
        // Unknown tier argument, in both orders of the other argument.
        for minimum in ["T0", "T3"] {
            for unknown in ["T4", "t0", "", "deny"] {
                assert_eq!(
                    tier_allows(unknown, minimum),
                    Err("tier_allows: unknown tier"),
                    "tier={unknown:?} minimum={minimum}"
                );
            }
        }
        // Unknown minimum argument.
        for tier in ["T0", "T3"] {
            for unknown in ["T4", "t0", "", "gated"] {
                assert_eq!(
                    tier_allows(tier, unknown),
                    Err("tier_allows: unknown minimum"),
                    "tier={tier} minimum={unknown:?}"
                );
            }
        }
        // The message is stable across calls with different other arguments.
        assert_eq!(tier_allows("T4", "T1"), tier_allows("T4", "T2"));
        assert_eq!(tier_allows("T1", "T4"), tier_allows("T2", "T4"));
    }

    type Row<'a> = (&'a str, &'a str, Option<&'a str>);

    #[test]
    fn decision_label_parsers_invert_as_str_without_new_words() {
        // Every label the typed vocabulary can emit parses back to its value.
        for outcome in [
            DecisionOutcome::Allow,
            DecisionOutcome::Ask,
            DecisionOutcome::Deny,
        ] {
            assert_eq!(
                DecisionOutcome::from_label(outcome.as_str()),
                Ok(outcome),
                "{outcome:?}"
            );
        }
        for tier in Tier::ALL {
            assert_eq!(Tier::from_label(tier.as_str()), Ok(tier), "{tier:?}");
        }
        // Unknown labels refuse with the same stable messages the batch uses.
        assert_eq!(DecisionOutcome::from_label("bogus"), Err("unknown outcome"));
        assert_eq!(Tier::from_label("T4"), Err("unknown tier"));
    }

    #[test]
    fn render_decision_batch_renders_one_exact_line_per_row() {
        let cases: [(&[Row], &str); 5] = [
            (&[], "no decisions"),
            (
                &[("allow", "T1", Some("floor:t1-allow"))],
                "allow T1 reason=floor:t1-allow",
            ),
            (
                &[
                    ("deny", "T0", Some("tier:t0-deny")),
                    ("ask", "T3", Some("tier:t3-gated")),
                    ("allow", "T2", Some("autonomy:auto")),
                ],
                "deny T0 reason=tier:t0-deny\nask T3 reason=tier:t3-gated\nallow T2 reason=autonomy:auto",
            ),
            (
                &[
                    ("allow", "T1", None),
                    ("ask", "T2", Some("")),
                    ("deny", "T0", Some(" \t ")),
                ],
                "allow T1 reason=none\nask T2 reason=none\ndeny T0 reason=none",
            ),
            (
                &[("allow", "T1", Some("no\ncarrier"))],
                "allow T1 reason=no carrier",
            ),
        ];
        for (rows, expected) in cases {
            assert_eq!(render_decision_batch(rows), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn render_decision_batch_lines_are_exactly_render_policy_decision() {
        let rows: [Row; 2] = [("ask", "T3", Some("no approver")), ("deny", "T0", None)];
        let expected = [
            render_policy_decision(DecisionOutcome::Ask, Tier::T3, Some("no approver")),
            render_policy_decision(DecisionOutcome::Deny, Tier::T0, None),
        ]
        .join("\n");
        assert_eq!(render_decision_batch(&rows), expected);
        // Same input, same bytes: no I/O, clock, or state leaks into the line.
        assert_eq!(render_decision_batch(&rows), render_decision_batch(&rows));
    }

    #[test]
    fn render_decision_batch_refuses_unknown_labels_with_stable_messages() {
        let cases: [(&[Row], &str); 5] = [
            (&[("bogus", "T1", None)], "refused: unknown outcome"),
            (&[("ALLOW", "T1", None)], "refused: unknown outcome"),
            (&[("allow", "T9", None)], "refused: unknown tier"),
            (&[("allow", "t1", None)], "refused: unknown tier"),
            (
                &[("allow", "T1", None), ("deny", "T4", None)],
                "refused: unknown tier",
            ),
        ];
        for (rows, expected) in cases {
            assert_eq!(render_decision_batch(rows), expected, "rows={rows:?}");
        }
        // A refused batch emits no decision line at all: it fails closed.
        assert!(!render_decision_batch(&[("bogus", "T1", None)]).contains("reason="));
    }

    #[test]
    fn decision_counts_tallies_empty_mixed_all_refused_and_large_batches() {
        // A sizeable batch still tallies exactly; the reason field is ignored.
        let many: Vec<Row<'static>> = vec![("allow", "T1", Some("floor:t1-allow")); 4096];
        let cases: [(&[Row], DecisionCounts); 4] = [
            (
                &[],
                DecisionCounts {
                    allow: 0,
                    ask: 0,
                    deny: 0,
                    refused: 0,
                },
            ),
            (
                &[
                    ("allow", "T1", None),
                    ("ask", "T2", None),
                    ("deny", "T0", None),
                    ("allow", "T3", Some("autonomy:auto")),
                    ("bogus", "T1", None),
                    ("allow", "T9", None),
                    ("ask", "t1", None),
                ],
                DecisionCounts {
                    allow: 2,
                    ask: 1,
                    deny: 1,
                    refused: 3,
                },
            ),
            (
                &[
                    ("bogus", "T1", None),
                    ("ALLOW", "T1", None),
                    ("allow", "T9", None),
                    ("deny", "t0", None),
                ],
                DecisionCounts {
                    allow: 0,
                    ask: 0,
                    deny: 0,
                    refused: 4,
                },
            ),
            (
                &many[..],
                DecisionCounts {
                    allow: 4096,
                    ask: 0,
                    deny: 0,
                    refused: 0,
                },
            ),
        ];
        for (rows, expected) in cases {
            assert_eq!(decision_counts(rows), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn decision_counts_valid_rows_agree_with_render_decision_batch() {
        // Every label that renders is counted; anything the renderer refuses
        // lands in `refused`. Both paths use the same from_label validators.
        let rows: [Row; 3] = [
            ("allow", "T2", Some("autonomy:auto")),
            ("ask", "T3", Some("tier:t3-gated")),
            ("deny", "T0", None),
        ];
        let counts = decision_counts(&rows);
        assert_eq!(
            counts,
            DecisionCounts {
                allow: 1,
                ask: 1,
                deny: 1,
                refused: 0,
            }
        );
        assert_eq!(
            counts.allow + counts.ask + counts.deny + counts.refused,
            rows.len()
        );
        assert_eq!(decision_counts(&rows), decision_counts(&rows));
    }

    #[test]
    fn refusal_reasons_labels_only_unparseable_rows_in_order() {
        // One label per failing row, in arrival order; valid rows and the
        // reason field contribute nothing. Outcome-first precedence pins the
        // both-unknown cell to `unknown_outcome` (tier never consulted).
        let cases: [(&[Row], &[&str]); 6] = [
            (&[], &[]),
            (
                &[
                    ("allow", "T1", None),
                    ("ask", "T3", Some("tier:t3-gated")),
                    ("deny", "T0", None),
                ],
                &[],
            ),
            (
                &[
                    ("allow", "T1", None),
                    ("bogus", "T1", None),
                    ("ALLOW", "T1", Some("reason ignored")),
                ],
                &["unknown_outcome", "unknown_outcome"],
            ),
            (
                &[("allow", "T9", None), ("deny", "t0", None)],
                &["unknown_tier", "unknown_tier"],
            ),
            (
                &[
                    ("bogus", "T9", None),
                    ("allow", "T1", None),
                    ("nope", "T4", None),
                ],
                &["unknown_outcome", "unknown_outcome"],
            ),
            (
                &[
                    ("bogus", "T1", None),
                    ("bogus", "T1", None),
                    ("allow", "T9", Some("a")),
                    ("allow", "T9", Some("b")),
                ],
                &[
                    "unknown_outcome",
                    "unknown_outcome",
                    "unknown_tier",
                    "unknown_tier",
                ],
            ),
        ];
        for (rows, expected) in cases {
            assert_eq!(refusal_reasons(rows), expected, "rows={rows:?}");
        }
    }

    #[test]
    fn refusal_reasons_agrees_with_decision_counts_on_refused_rows() {
        // Every row the tallies mark `refused` yields exactly one label, and
        // the labels land in the same relative order as the rows.
        let rows: [Row; 7] = [
            ("allow", "T1", None),
            ("bogus", "T1", None),
            ("ask", "T2", Some("tier:t2-ask")),
            ("deny", "T4", None),
            ("bogus", "T9", None),
            ("allow", "T3", None),
            ("deny", "t0", None),
        ];
        let reasons = refusal_reasons(&rows);
        let counts = decision_counts(&rows);
        assert_eq!(
            reasons,
            [
                "unknown_outcome",
                "unknown_tier",
                "unknown_outcome",
                "unknown_tier"
            ]
        );
        assert_eq!(reasons.len(), counts.refused);
    }

    #[test]
    fn refusal_reasons_is_pure() {
        let rows: [Row; 3] = [
            ("allow", "T1", None),
            ("bogus", "T9", None),
            ("deny", "t0", None),
        ];
        let first = refusal_reasons(&rows);
        assert_eq!(first, refusal_reasons(&rows));
        assert_eq!(first, ["unknown_outcome", "unknown_tier"]);
    }

    #[test]
    fn allowed_tiers_lists_every_tier_at_or_above_each_real_minimum() {
        // Ordinal is the label position in Tier::ALL (T0..T3), so T3 is the
        // highest: a minimum of T0 admits all four, T3 admits only itself.
        // Results stay in Tier::ALL declaration order, using existing labels.
        let cases: [(&str, &[&str]); 4] = [
            ("T0", &["T0", "T1", "T2", "T3"]),
            ("T1", &["T1", "T2", "T3"]),
            ("T2", &["T2", "T3"]),
            ("T3", &["T3"]),
        ];
        for (minimum, expected) in cases {
            assert_eq!(allowed_tiers(minimum), expected, "minimum={minimum}");
        }
    }

    #[test]
    fn allowed_tiers_is_empty_for_unknown_and_empty_minima() {
        // Every label outside the typed vocabulary fails closed: no tier is
        // admitted, so callers cannot mistake a guess for a valid floor.
        for unknown in ["T4", "t0", "deny", "gated", "T", ""] {
            assert!(allowed_tiers(unknown).is_empty(), "minimum={unknown:?}");
        }
    }

    #[test]
    fn allowed_tiers_agrees_with_tier_allows_and_is_pure() {
        // Cross-check each returned label against the primitive it is built
        // on: a tier is present exactly when tier_allows says it meets the
        // minimum, and a second call returns the same bytes.
        for minimum in ["T0", "T1", "T2", "T3", "T4", ""] {
            let allowed = allowed_tiers(minimum);
            for tier in Tier::ALL {
                let meets = tier_allows(tier.as_str(), minimum) == Ok(true);
                assert_eq!(
                    allowed.contains(&tier.as_str()),
                    meets,
                    "tier={} minimum={minimum}",
                    tier.as_str()
                );
            }
            assert_eq!(allowed, allowed_tiers(minimum), "minimum={minimum}");
        }
    }

    #[test]
    fn minimum_for_tier_returns_the_same_label_for_each_real_tier() {
        // The minimum that admits a tier and every tier above it is the tier
        // itself: the identity on T0..T3, via from_label/as_str.
        let cases: [(&str, Option<&str>); 4] = [
            ("T0", Some("T0")),
            ("T1", Some("T1")),
            ("T2", Some("T2")),
            ("T3", Some("T3")),
        ];
        for (tier, expected) in cases {
            assert_eq!(minimum_for_tier(tier), expected, "tier={tier}");
            assert_eq!(
                minimum_for_tier(tier),
                Some(Tier::from_label(tier).unwrap().as_str()),
                "tier={tier}"
            );
        }
        for tier in Tier::ALL {
            assert_eq!(minimum_for_tier(tier.as_str()), Some(tier.as_str()));
        }
    }

    #[test]
    fn minimum_for_tier_is_none_for_unknown_empty_and_case_variants() {
        // Anything outside the exact four labels fails closed: no floor is
        // manufactured from an empty string, a different case, or an invented
        // tier/outcome word.
        for unknown in [
            "T4", "T9", "t0", "t1", "t2", "t3", "T", "", "deny", "gated", "allow", "ask",
        ] {
            assert_eq!(minimum_for_tier(unknown), None, "tier={unknown:?}");
        }
    }

    #[test]
    fn minimum_for_tier_is_the_minimum_that_admits_exactly_that_tier_and_above() {
        // Feeding the returned minimum to allowed_tiers admits exactly the
        // input tier and every tier above it, in Tier::ALL declaration order.
        for tier in Tier::ALL {
            let label = tier.as_str();
            let minimum = minimum_for_tier(label).expect("known tier");
            let admitted = allowed_tiers(minimum);
            assert_eq!(admitted.first(), Some(&label), "tier={label}");
            for candidate in Tier::ALL {
                let expected = tier_allows(candidate.as_str(), label) == Ok(true);
                assert_eq!(
                    admitted.contains(&candidate.as_str()),
                    expected,
                    "tier={label} candidate={}",
                    candidate.as_str()
                );
            }
            assert_eq!(Some(minimum), minimum_for_tier(label), "pure: tier={label}");
        }
    }

    #[test]
    fn tier_order_lists_the_four_labels_in_declaration_order() {
        // Exact list, pinned by position: no new label and no reordering.
        let expected: [&str; 4] = ["T0", "T1", "T2", "T3"];
        assert_eq!(tier_order(), expected);
        for (index, (label, tier)) in tier_order().into_iter().zip(Tier::ALL).enumerate() {
            assert_eq!(label, tier.as_str(), "position {index}");
            assert_eq!(label, expected[index], "position {index}");
        }
    }

    #[test]
    fn tier_order_returns_a_fresh_vector_each_call() {
        let first = tier_order();
        let second = tier_order();
        assert_eq!(first, second, "equal contents");
        assert_ne!(first.as_ptr(), second.as_ptr(), "distinct backing storage");
        let mut mutated = tier_order();
        mutated[0] = "changed";
        assert_ne!(mutated, first, "mutating one result leaves another intact");
        assert_eq!(first, ["T0", "T1", "T2", "T3"], "first unchanged");
        assert_eq!(tier_order(), ["T0", "T1", "T2", "T3"], "next call fresh");
    }

    #[test]
    fn tier_order_agrees_with_tier_matrix_and_allowed_tiers() {
        let order = tier_order();
        // tier_matrix is outcomes outer, tiers inner: each outcome group's
        // tier labels are exactly tier_order().
        let matrix = tier_matrix();
        assert_eq!(matrix.len(), 3 * order.len(), "three outcome groups");
        for group in matrix.chunks(order.len()) {
            let tiers: Vec<&str> = group.iter().map(|(_, tier)| *tier).collect();
            assert_eq!(tiers, order, "matrix tier group");
        }
        // Table: each minimum admits exactly the suffix of tier_order whose
        // labels meet that minimum, in the same declaration order.
        let cases: [(&str, &[&str]); 4] = [
            ("T0", &["T0", "T1", "T2", "T3"]),
            ("T1", &["T1", "T2", "T3"]),
            ("T2", &["T2", "T3"]),
            ("T3", &["T3"]),
        ];
        for (minimum, expected) in cases {
            let admitted = allowed_tiers(minimum);
            assert_eq!(admitted, expected, "minimum={minimum}");
            let from_order: Vec<&str> = order
                .iter()
                .copied()
                .filter(|label| tier_allows(label, minimum) == Ok(true))
                .collect();
            assert_eq!(admitted, from_order, "minimum={minimum} via tier_order");
        }
        assert_eq!(allowed_tiers("T0"), order, "lowest minimum admits all");
    }

    #[test]
    fn tier_rank_returns_the_declaration_index_for_each_real_tier() {
        // Exact table: the rank is the position in label order, T0..T3.
        let cases: [(&str, Option<usize>); 4] = [
            ("T0", Some(0)),
            ("T1", Some(1)),
            ("T2", Some(2)),
            ("T3", Some(3)),
        ];
        for (label, expected) in cases {
            assert_eq!(tier_rank(label), expected, "label={label}");
        }
        // The same positions come from the typed vocabulary and from the
        // declaration-order vector the rank is defined against.
        for (index, tier) in Tier::ALL.iter().enumerate() {
            assert_eq!(tier_rank(tier.as_str()), Some(index), "tier={tier:?}");
        }
        for (index, label) in tier_order().iter().enumerate() {
            assert_eq!(tier_rank(label), Some(index), "label={label}");
        }
    }

    #[test]
    fn tier_rank_is_none_for_unknown_blank_and_case_variants() {
        // Anything outside the four exact words fails closed: an invented
        // tier, an outcome/wire word, a blank, a wrong case, or padded input
        // all yield None rather than a manufactured index.
        for label in [
            "T4", "T9", "T", "", " ", "  ", "t0", "t1", "t2", "t3", "T0 ", " T0", "T0\n", "deny",
            "allow", "ask", "gated",
        ] {
            assert_eq!(tier_rank(label), None, "label={label:?}");
        }
    }

    #[test]
    fn tier_rank_agrees_with_tier_allows() {
        // For two known labels, tier_allows is true exactly when the first
        // label's rank is >= the second's, over all sixteen ordered pairs.
        for tier in Tier::ALL {
            for minimum in Tier::ALL {
                let rank = tier_rank(tier.as_str()).expect("known tier");
                let min_rank = tier_rank(minimum.as_str()).expect("known minimum");
                assert_eq!(
                    tier_allows(tier.as_str(), minimum.as_str()),
                    Ok(rank >= min_rank),
                    "tier={} minimum={}",
                    tier.as_str(),
                    minimum.as_str()
                );
            }
        }
        // An unknown label ranks None and tier_allows fails closed on either
        // side with its stable message, so the two never disagree.
        for unknown in ["T4", "", "t0", "deny"] {
            assert_eq!(tier_rank(unknown), None, "label={unknown:?}");
            assert_eq!(tier_allows(unknown, "T0"), Err("tier_allows: unknown tier"));
            assert_eq!(
                tier_allows("T0", unknown),
                Err("tier_allows: unknown minimum")
            );
        }
    }

    #[test]
    fn tier_rank_is_pure() {
        // Same input, same answer, no state or clock leaked into the result.
        let cases = ["T0", "T1", "T2", "T3", "T4", "", "t0"];
        for label in cases {
            assert_eq!(tier_rank(label), tier_rank(label), "label={label:?}");
        }
    }

    #[test]
    fn allowed_tier_count_counts_each_real_minimum_exactly() {
        // allowed_tiers admits a suffix of T0..T3; its length is 4 minus the
        // minimum's declaration index: T0 -> 4, T1 -> 3, T2 -> 2, T3 -> 1.
        let cases: [(&str, usize); 4] = [("T0", 4), ("T1", 3), ("T2", 2), ("T3", 1)];
        for (minimum, expected) in cases {
            assert_eq!(allowed_tier_count(minimum), expected, "minimum={minimum}");
        }
    }

    #[test]
    fn allowed_tier_count_is_zero_for_unknown_blank_and_case_variants() {
        // Unknown minima, blanks, wrong cases and padded labels all admit no
        // tier through allowed_tiers, so the count fails closed to zero.
        for minimum in [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "gated", "allow", "ask",
        ] {
            assert_eq!(allowed_tier_count(minimum), 0, "minimum={minimum:?}");
        }
    }

    #[test]
    fn allowed_tier_count_is_exactly_the_length_of_allowed_tiers() {
        // Composition only: for every input the count is allowed_tiers' length
        // — there is no independent rule of its own to drift from the source.
        for minimum in [
            "T0", "T1", "T2", "T3", "T4", "T9", "T", "", " ", "\t", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "deny", "gated", "allow", "ask",
        ] {
            assert_eq!(
                allowed_tier_count(minimum),
                allowed_tiers(minimum).len(),
                "minimum={minimum:?}"
            );
        }
    }

    #[test]
    fn allowed_tier_count_agrees_with_tier_rank() {
        // A known minimum at declaration index r admits exactly the tiers at
        // ranks r..=3, so the count is Tier::ALL.len() - r.
        for tier in Tier::ALL {
            let rank = tier_rank(tier.as_str()).expect("known tier");
            assert_eq!(
                allowed_tier_count(tier.as_str()),
                Tier::ALL.len() - rank,
                "tier={}",
                tier.as_str()
            );
        }
        // A label that ranks None admits nothing, agreeing with the
        // fail-closed empty allowed_tiers result and a count of zero.
        for unknown in [
            "T4", "T9", "T", "", " ", "\t", "t0", "t1", "t2", "t3", "T0 ", "deny", "gated",
            "allow", "ask",
        ] {
            assert_eq!(tier_rank(unknown), None, "label={unknown:?}");
            assert!(allowed_tiers(unknown).is_empty(), "label={unknown:?}");
            assert_eq!(allowed_tier_count(unknown), 0, "label={unknown:?}");
        }
    }

    #[test]
    fn allowed_tier_count_is_pure() {
        // Same input, same answer; no I/O, clock, or state leaks into the count.
        for minimum in ["T0", "T1", "T2", "T3", "T4", "", " ", "t0", "T0 "] {
            assert_eq!(
                allowed_tier_count(minimum),
                allowed_tier_count(minimum),
                "minimum={minimum:?}"
            );
        }
    }

    #[test]
    fn mode_and_autonomy_as_str_name_the_stored_words() {
        // The words the screen and config use, pinned per variant so neither
        // vocabulary can drift from its ALL array.
        let modes: [(ModeInput, &str); 5] = [
            (ModeInput::Ask, "ask"),
            (ModeInput::Plan, "plan"),
            (ModeInput::Build, "build"),
            (ModeInput::Debug, "debug"),
            (ModeInput::Review, "review"),
        ];
        for (mode, expected) in modes {
            assert_eq!(mode.as_str(), expected, "mode={mode:?}");
        }
        assert_eq!(ModeInput::ALL.len(), modes.len());

        let autonomies: [(AutonomyInput, &str); 3] = [
            (AutonomyInput::Ask, "ask"),
            (AutonomyInput::AcceptEdits, "accept-edits"),
            (AutonomyInput::Auto, "auto"),
        ];
        for (autonomy, expected) in autonomies {
            assert_eq!(autonomy.as_str(), expected, "autonomy={autonomy:?}");
        }
        assert_eq!(AutonomyInput::ALL.len(), autonomies.len());
    }

    #[test]
    fn fail_closed_tier_returns_the_canonical_label_for_each_real_tier() {
        // Exact table: the four known labels map to themselves, unchanged.
        let cases: [(&str, &str); 4] = [("T0", "T0"), ("T1", "T1"), ("T2", "T2"), ("T3", "T3")];
        for (input, expected) in cases {
            assert_eq!(fail_closed_tier(input), expected, "input={input:?}");
        }
        for tier in Tier::ALL {
            assert_eq!(
                fail_closed_tier(tier.as_str()),
                tier.as_str(),
                "tier={tier:?}"
            );
        }
    }

    #[test]
    fn fail_closed_tier_falls_back_to_t0_for_unknown_blank_and_case_variants() {
        // Anything outside the four exact words fails closed to the strictest
        // tier: an invented tier, an outcome/wire word, a blank, padding, or a
        // wrong case never yields a permissive label.
        for input in [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated",
        ] {
            assert_eq!(fail_closed_tier(input), "T0", "input={input:?}");
        }
    }

    #[test]
    fn fail_closed_tier_agrees_with_from_label_and_is_pure() {
        // For every input the answer is the canonical label when from_label
        // succeeds and T0 when it fails: there is no third path. Same input,
        // same bytes: no I/O, clock, or state leaks into the result.
        for input in [
            "T0", "T1", "T2", "T3", "T4", "t0", "", " ", "deny", "T0 ", "allow",
        ] {
            let expected = Tier::from_label(input)
                .map(Tier::as_str)
                .unwrap_or(Tier::T0.as_str());
            assert_eq!(fail_closed_tier(input), expected, "input={input:?}");
            assert_eq!(
                fail_closed_tier(input),
                fail_closed_tier(input),
                "pure: input={input:?}"
            );
        }
    }

    #[test]
    fn outcome_for_tier_maps_each_real_tier_to_its_outcome() {
        // Exact table: T0 denies, T1 and T2 ask, T3 allows. Every expected
        // label comes from DecisionOutcome::as_str, never re-spelled here.
        let cases: [(&str, &str); 4] = [
            ("T0", DecisionOutcome::Deny.as_str()),
            ("T1", DecisionOutcome::Ask.as_str()),
            ("T2", DecisionOutcome::Ask.as_str()),
            ("T3", DecisionOutcome::Allow.as_str()),
        ];
        for (tier, expected) in cases {
            assert_eq!(outcome_for_tier(tier), expected, "tier={tier:?}");
        }
    }

    #[test]
    fn outcome_for_tier_fails_closed_to_deny_for_unknown_blank_and_case_variants() {
        // fail_closed_tier maps every label outside the four exact words to
        // T0, so each of these inputs denies: an invented tier, a wire/outcome
        // word, a blank, padding, whitespace, or a wrong case.
        for input in [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated",
        ] {
            assert_eq!(
                outcome_for_tier(input),
                DecisionOutcome::Deny.as_str(),
                "input={input:?}"
            );
        }
    }

    #[test]
    fn outcome_for_tier_agrees_with_fail_closed_tier_and_is_pure() {
        // The outcome is a pure projection of fail_closed_tier: resolve its
        // canonical label through the typed tier, then the typed outcome. Same
        // input, same bytes: no I/O, clock, or state leaks into the result.
        for input in [
            "T0", "T1", "T2", "T3", "T4", "t0", "", " ", "deny", "T0 ", "allow",
        ] {
            let canonical = fail_closed_tier(input);
            let resolved = Tier::from_label(canonical).unwrap_or(Tier::T0);
            let expected = match resolved {
                Tier::T0 => DecisionOutcome::Deny.as_str(),
                Tier::T1 | Tier::T2 => DecisionOutcome::Ask.as_str(),
                Tier::T3 => DecisionOutcome::Allow.as_str(),
            };
            assert_eq!(outcome_for_tier(input), expected, "input={input:?}");
            assert_eq!(
                outcome_for_tier(input),
                outcome_for_tier(input),
                "pure: input={input:?}"
            );
        }
        // Every emitted word is one of the three typed outcome labels.
        for input in ["T0", "T1", "T2", "T3", "T4", ""] {
            let emitted = outcome_for_tier(input);
            assert!(
                [
                    DecisionOutcome::Allow.as_str(),
                    DecisionOutcome::Ask.as_str(),
                    DecisionOutcome::Deny.as_str(),
                ]
                .contains(&emitted),
                "input={input:?} emitted={emitted:?}"
            );
        }
    }

    #[test]
    fn outcome_label_maps_each_real_tier_to_its_exact_outcome() {
        // Exact table: T0 denies, T1 and T2 ask, T3 allows. Every expected
        // word comes from DecisionOutcome::as_str, and each answer is exactly
        // outcome_for_tier's — this helper is composition only, no new rule.
        let cases: [(&str, &str); 4] = [
            ("T0", DecisionOutcome::Deny.as_str()),
            ("T1", DecisionOutcome::Ask.as_str()),
            ("T2", DecisionOutcome::Ask.as_str()),
            ("T3", DecisionOutcome::Allow.as_str()),
        ];
        for (tier, expected) in cases {
            assert_eq!(outcome_label(tier), expected, "tier={tier:?}");
            assert_eq!(
                outcome_label(tier),
                outcome_for_tier(tier),
                "composition: tier={tier:?}"
            );
            // No label is invented: the emitted word is one of the three the
            // typed vocabulary defines, via its own from_label parser.
            assert!(
                DecisionOutcome::from_label(outcome_label(tier)).is_ok(),
                "typed label: tier={tier:?}"
            );
        }
    }

    #[test]
    fn outcome_label_fails_closed_to_deny_for_unknown_blank_and_case_variants() {
        // The same fail-closed path as outcome_for_tier: every label outside
        // the four exact words denies, and the composition still holds.
        let inputs = [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated",
        ];
        for input in inputs {
            assert_eq!(
                outcome_label(input),
                DecisionOutcome::Deny.as_str(),
                "input={input:?}"
            );
            assert_eq!(
                outcome_label(input),
                outcome_for_tier(input),
                "composition: input={input:?}"
            );
        }
    }

    #[test]
    fn outcome_label_agrees_with_outcome_counts_and_is_pure() {
        // For a batch, the bucket each tier lands in under outcome_counts is
        // exactly the word outcome_label names for that tier. The counts are
        // read in (deny, ask, allow) order. Same input, same bytes: no I/O,
        // clock, or state leaks into the answer.
        let batch = [
            "T0", "T1", "T2", "T3", "T4", "", "t0", "deny", "T0 ", "T1", "T3", "allow",
        ];
        let (deny, ask, allow) = outcome_counts(&batch);
        let mut tallied = (0usize, 0usize, 0usize);
        for &tier in &batch {
            match DecisionOutcome::from_label(outcome_label(tier)) {
                Ok(DecisionOutcome::Deny) => tallied.0 += 1,
                Ok(DecisionOutcome::Ask) => tallied.1 += 1,
                Ok(DecisionOutcome::Allow) => tallied.2 += 1,
                Err(_) => unreachable!("outcome_label emits only typed outcome labels"),
            }
            assert_eq!(
                outcome_label(tier),
                outcome_for_tier(tier),
                "composition: tier={tier:?}"
            );
            assert_eq!(
                outcome_label(tier),
                outcome_label(tier),
                "pure: tier={tier:?}"
            );
        }
        assert_eq!(tallied, (deny, ask, allow), "outcome_counts agrees");
    }

    #[test]
    fn default_tier_pins_the_exact_t0_label() {
        // Table-driven with one row: the default is a single value, but the
        // literal is spelled out so neither the label nor its resolution can
        // drift. Every expected word comes from the typed vocabulary except
        // the literal that pins the exact bytes.
        let cases: [(&str, &str); 1] = [(default_tier(), Tier::T0.as_str())];
        for (label, expected) in cases {
            assert_eq!(label, expected, "default tier label");
            assert_eq!(label, "T0", "the default is the strictest label");
            assert_eq!(Tier::from_label(label), Ok(Tier::T0), "label names T0");
        }
    }

    #[test]
    fn default_tier_agrees_with_fail_closed_tier_and_outcome_for_tier() {
        // Table of (default label, fail_closed_tier(""), outcome_for_tier(""),
        // outcome_for_tier(default)). The default is a composition of
        // fail_closed_tier over "", so the first two must be identical, and
        // projecting the default to an outcome must equal projecting "" — both
        // resolve to T0 and deny.
        let cases: [(&str, &str, &str, &str); 1] = [(
            default_tier(),
            fail_closed_tier(""),
            outcome_for_tier(""),
            outcome_for_tier(default_tier()),
        )];
        for (label, fail_closed, empty_outcome, default_outcome) in cases {
            assert_eq!(
                label, fail_closed,
                "default_tier() is fail_closed_tier(\"\")"
            );
            assert_eq!(
                default_outcome, empty_outcome,
                "outcome_for_tier(default) agrees with outcome_for_tier(\"\")"
            );
            assert_eq!(
                default_outcome,
                DecisionOutcome::Deny.as_str(),
                "the default tier denies"
            );
            assert_eq!(
                outcome_for_tier(label),
                empty_outcome,
                "projection through the label agrees too"
            );
        }
        // Purity: no I/O, clock, or state leaks into the answer.
        assert_eq!(default_tier(), default_tier());
        assert_eq!(default_tier(), fail_closed_tier(""));
    }

    #[test]
    fn strictest_tier_pins_the_exact_t0_label() {
        // Table-driven with one row: the strictest tier is a single value, but
        // the literal is spelled out so neither the label nor its resolution
        // can drift. Every expected word comes from the typed vocabulary
        // except the literal that pins the exact bytes.
        let cases: [(&str, &str); 1] = [(strictest_tier(), Tier::T0.as_str())];
        for (label, expected) in cases {
            assert_eq!(label, expected, "strictest tier label");
            assert_eq!(label, "T0", "the strictest tier is the T0 label");
            assert_eq!(Tier::from_label(label), Ok(Tier::T0), "label names T0");
        }
    }

    #[test]
    fn strictest_tier_agrees_with_default_fail_closed_and_outcome_helpers() {
        // Table of (strictest, default, fail_closed_tier(""),
        // outcome_for_tier(""), outcome_for_tier(strictest)). strictest_tier is
        // a composition of default_tier with no rule of its own, so it must
        // equal default_tier() and, through it, fail_closed_tier(""). Projecting
        // it to an outcome must deny, agreeing with outcome_for_tier("").
        let cases: [(&str, &str, &str, &str, &str); 1] = [(
            strictest_tier(),
            default_tier(),
            fail_closed_tier(""),
            outcome_for_tier(""),
            outcome_for_tier(strictest_tier()),
        )];
        for (label, default, fail_closed, empty_outcome, strict_outcome) in cases {
            assert_eq!(label, default, "strictest_tier() is default_tier()");
            assert_eq!(label, fail_closed, "and equals fail_closed_tier(\"\")");
            assert_eq!(
                strict_outcome, empty_outcome,
                "outcome_for_tier(strictest) agrees with outcome_for_tier(\"\")"
            );
            assert_eq!(
                strict_outcome,
                DecisionOutcome::Deny.as_str(),
                "the strictest tier denies"
            );
            assert_eq!(
                outcome_for_tier(label),
                empty_outcome,
                "projection through the label agrees too"
            );
        }
        // Purity: no I/O, clock, or state leaks into the answer; the result is
        // the same bytes on every call and identical to default_tier().
        assert_eq!(strictest_tier(), strictest_tier());
        assert_eq!(strictest_tier(), default_tier());
    }

    #[test]
    fn allowed_outcome_label_pins_the_exact_deny_label() {
        // Table-driven with one row: the default-derived outcome is a single
        // value, but the literal is spelled out so neither the word nor its
        // resolution can drift. The expected word comes from the typed
        // vocabulary; the literal pins the exact bytes.
        let cases: [(&str, &str); 1] = [(allowed_outcome_label(), DecisionOutcome::Deny.as_str())];
        for (label, expected) in cases {
            assert_eq!(label, expected, "allowed outcome label");
            assert_eq!(label, "deny", "the default tier denies");
            assert_eq!(
                DecisionOutcome::from_label(label),
                Ok(DecisionOutcome::Deny),
                "label names deny"
            );
        }
    }

    #[test]
    fn allowed_outcome_label_agrees_with_default_tier_and_outcome_for_tier() {
        // Table of (allowed, outcome_label(default), outcome_for_tier(default),
        // outcome_for_tier("")). The helper is outcome_label(default_tier()), so
        // it must equal that composition; and because default_tier is
        // fail_closed_tier("") == T0, every projection denies, matching
        // outcome_for_tier("").
        let default = default_tier();
        let cases: [(&str, &str, &str, &str); 1] = [(
            allowed_outcome_label(),
            outcome_label(default),
            outcome_for_tier(default),
            outcome_for_tier(""),
        )];
        for (allowed, via_label, via_outcome_for_tier, via_empty) in cases {
            assert_eq!(allowed, via_label, "is outcome_label(default_tier())");
            assert_eq!(default, Tier::T0.as_str(), "default resolves to T0");
            assert_eq!(
                via_label, via_outcome_for_tier,
                "outcome_label agrees with outcome_for_tier on the default"
            );
            assert_eq!(allowed, via_empty, "agrees with outcome_for_tier(\"\")");
            assert_eq!(
                allowed,
                DecisionOutcome::Deny.as_str(),
                "the default denies"
            );
        }
        // Purity: no I/O, clock, or state leaks into the answer.
        assert_eq!(allowed_outcome_label(), allowed_outcome_label());
    }

    #[test]
    fn default_outcome_pins_the_exact_deny_label() {
        // Table-driven with one row: the default outcome is a single value,
        // but the literal is spelled out so neither the word nor its
        // resolution can drift. The expected word comes from the typed
        // vocabulary; the literal pins the exact bytes.
        let cases: [(&str, &str); 1] = [(default_outcome(), DecisionOutcome::Deny.as_str())];
        for (label, expected) in cases {
            assert_eq!(label, expected, "default outcome label");
            assert_eq!(label, "deny", "the default outcome is deny");
            assert_eq!(
                DecisionOutcome::from_label(label),
                Ok(DecisionOutcome::Deny),
                "label names deny"
            );
        }
    }

    #[test]
    fn default_outcome_agrees_with_strictest_tier_and_outcome_for_tier() {
        // Table of (default, allowed composition, strictest projection,
        // default projection, empty projection). `default_outcome` is
        // `allowed_outcome_label()` with no rule of its own, and the strictest
        // tier is the default tier, so every projection denies — agreeing with
        // `outcome_for_tier("")`. Every expected word comes from a helper.
        let cases: [(&str, &str, &str, &str, &str); 1] = [(
            default_outcome(),
            allowed_outcome_label(),
            outcome_for_tier(strictest_tier()),
            outcome_for_tier(default_tier()),
            outcome_for_tier(""),
        )];
        for (default, allowed, strict, via_default, via_empty) in cases {
            assert_eq!(default, allowed, "is allowed_outcome_label()");
            assert_eq!(
                strictest_tier(),
                default_tier(),
                "strictest tier is the default tier"
            );
            assert_eq!(
                default, strict,
                "agrees with outcome_for_tier(strictest_tier())"
            );
            assert_eq!(
                default, via_default,
                "agrees with outcome_for_tier(default_tier())"
            );
            assert_eq!(default, via_empty, "agrees with outcome_for_tier(\"\")");
            assert_eq!(
                default,
                DecisionOutcome::Deny.as_str(),
                "the default denies"
            );
        }
        // Purity: no I/O, clock, or state leaks into the answer; the result is
        // the same bytes on every call and identical to allowed_outcome_label().
        assert_eq!(default_outcome(), default_outcome());
        assert_eq!(default_outcome(), allowed_outcome_label());
    }

    #[test]
    fn render_outcome_batch_empty_is_the_stable_sentinel() {
        assert_eq!(render_outcome_batch(&[]), "no outcomes");
    }

    #[test]
    fn render_outcome_batch_single_real_tiers_use_exact_outcomes() {
        // T0 denies, T1/T2 ask, T3 allows — the same projection as
        // outcome_for_tier, echoed with the tier label on the left.
        let cases: [(&str, &str); 4] = [
            ("T0", "T0: deny"),
            ("T1", "T1: ask"),
            ("T2", "T2: ask"),
            ("T3", "T3: allow"),
        ];
        for (tier, expected) in cases {
            assert_eq!(render_outcome_batch(&[tier]), expected, "tier={tier:?}");
        }
    }

    #[test]
    fn render_outcome_batch_unknown_and_blank_tiers_fall_back_to_deny() {
        // Every label outside the four exact words fails closed to deny, but
        // the caller's label is still echoed verbatim on the left.
        let inputs = [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated",
        ];
        for tier in inputs {
            assert_eq!(
                render_outcome_batch(&[tier]),
                format!("{tier}: deny"),
                "tier={tier:?}"
            );
        }
    }

    #[test]
    fn render_outcome_batch_mixed_tiers_keep_input_order() {
        let cases: [(&[&str], &str); 3] = [
            (&["T0", "T3", "T1"], "T0: deny\nT3: allow\nT1: ask"),
            (
                &["T2", "", "T4", "T3"],
                "T2: ask\n: deny\nT4: deny\nT3: allow",
            ),
            (
                &["T3", "T2", "T1", "T0", "bogus"],
                "T3: allow\nT2: ask\nT1: ask\nT0: deny\nbogus: deny",
            ),
        ];
        for (tiers, expected) in cases {
            assert_eq!(render_outcome_batch(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn render_outcome_batch_keeps_duplicates_one_line_per_occurrence() {
        let cases: [(&[&str], &str); 3] = [
            (&["T1", "T1"], "T1: ask\nT1: ask"),
            (&["T3", "T3", "T3"], "T3: allow\nT3: allow\nT3: allow"),
            (
                &["T4", "T4", "", "T0"],
                "T4: deny\nT4: deny\n: deny\nT0: deny",
            ),
        ];
        for (tiers, expected) in cases {
            assert_eq!(render_outcome_batch(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn render_outcome_batch_lines_match_outcome_for_tier_and_are_pure() {
        // Every line's right side is exactly outcome_for_tier for that tier,
        // and a second call returns the same bytes: no I/O, clock, or state.
        let tiers = ["T0", "T1", "T2", "T3", "T4", "", "t0", "deny", "T0 "];
        let rendered = render_outcome_batch(&tiers);
        let expected = tiers
            .iter()
            .map(|tier| format!("{tier}: {}", outcome_for_tier(tier)))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(rendered, expected);
        assert_eq!(rendered, render_outcome_batch(&tiers));
    }

    type TierCase = (&'static [&'static str], (usize, usize, usize));
    type ConsentCase<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);

    #[test]
    fn outcome_counts_empty_and_each_single_tier() {
        // Tuple order is (deny, ask, allow): T0 denies, T1/T2 ask, T3 allows.
        let cases: [TierCase; 5] = [
            (&[], (0, 0, 0)),
            (&["T0"], (1, 0, 0)),
            (&["T1"], (0, 1, 0)),
            (&["T2"], (0, 1, 0)),
            (&["T3"], (0, 0, 1)),
        ];
        for (tiers, expected) in cases {
            assert_eq!(outcome_counts(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn outcome_counts_mixed_tiers_tallies_each_bucket_exactly() {
        // The sum of the three buckets is exactly the number of input tiers.
        let cases: [TierCase; 4] = [
            (&["T0", "T1", "T2", "T3"], (1, 2, 1)),
            (&["T3", "T0", "T3", "T2"], (1, 1, 2)),
            (&["T2", "T2", "T0", "T1", "T3"], (1, 3, 1)),
            (&["T3", "T2", "T1", "T0", "bogus"], (2, 2, 1)),
        ];
        for (tiers, expected) in cases {
            let counts = outcome_counts(tiers);
            assert_eq!(counts, expected, "tiers={tiers:?}");
            assert_eq!(
                counts.0 + counts.1 + counts.2,
                tiers.len(),
                "tiers={tiers:?}"
            );
        }
    }

    #[test]
    fn outcome_counts_keeps_duplicates_counts_per_occurrence() {
        // One tally per input occurrence, regardless of where it came from.
        let cases: [TierCase; 3] = [
            (&["T1", "T1", "T1"], (0, 3, 0)),
            (&["T3", "T3"], (0, 0, 2)),
            (&["T4", "T4", "T4"], (3, 0, 0)),
        ];
        for (tiers, expected) in cases {
            assert_eq!(outcome_counts(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn outcome_counts_unknown_blank_and_case_variants_all_deny() {
        // Exactly the labels that outcome_for_tier fails closed to deny on.
        let inputs = [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated",
        ];
        let expected = (inputs.len(), 0, 0);
        assert_eq!(outcome_counts(&inputs), expected);
        for input in inputs {
            assert_eq!(outcome_counts(&[input]), (1, 0, 0), "input={input:?}");
        }
    }

    #[test]
    fn outcome_counts_agrees_with_outcome_for_tier_and_is_pure() {
        // Every count is the number of tiers whose projected outcome lands in
        // that bucket; a second call returns the same tuple (no I/O/clock/state).
        let tiers = ["T0", "T1", "T2", "T3", "T4", "", "t0", "deny", "T0 ", "T1"];
        let mut expected = (0usize, 0usize, 0usize);
        for &tier in &tiers {
            match DecisionOutcome::from_label(outcome_for_tier(tier)) {
                Ok(DecisionOutcome::Deny) => expected.0 += 1,
                Ok(DecisionOutcome::Ask) => expected.1 += 1,
                Ok(DecisionOutcome::Allow) => expected.2 += 1,
                Err(_) => unreachable!("outcome_for_tier emits only typed outcome labels"),
            }
        }
        assert_eq!(outcome_counts(&tiers), expected);
        assert_eq!(outcome_counts(&tiers), outcome_counts(&tiers));
    }

    #[test]
    fn outcome_total_table_empty_real_unknown_blank_duplicates_and_saturation() {
        // Table-driven exact totals. Every input tier lands in exactly one
        // outcome_counts bucket, so the total is the input length; unknown,
        // blank and mis-cased labels all deny but still count once each, and
        // duplicates count once per occurrence. The final large row exercises
        // the saturating additions: a big batch neither wraps nor panics in a
        // debug build, and still totals its exact length.
        let large = vec!["T0"; 8192];
        let cases: [(&[&str], usize); 8] = [
            (&[], 0),
            (&["T0", "T1", "T2", "T3"], 4),
            (&["T3", "T0", "T3", "T2"], 4),
            (&["T4", "", " ", "t0", "deny", "gated"], 6),
            (&["T1", "T1", "T1"], 3),
            (&["T3", "T3", "T3", "T3", "T3"], 5),
            (&["T4", "T4", "", "T0"], 4),
            (&large[..], large.len()),
        ];
        for (tiers, expected) in cases {
            assert_eq!(outcome_total(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn outcome_total_is_exactly_the_saturating_sum_of_outcome_counts() {
        // Composition only: for every batch the total is precisely the
        // saturating sum of the three buckets in (deny, ask, allow) order —
        // there is no independent counting rule here to drift from the source.
        let cases: [&[&str]; 7] = [
            &[],
            &["T0", "T1", "T2", "T3"],
            &["T3", "T0", "T3", "T2"],
            &["T4", "", "t0", "deny", "gated"],
            &["T1", "T1", "T3", "T3", "T3"],
            &["T0", "T1", "T2", "T3", "T4", "", "t0", "deny", "T0 "],
            &["T2", "T2", "T2", "T2"],
        ];
        for tiers in cases {
            let (deny, ask, allow) = outcome_counts(tiers);
            let expected = deny.saturating_add(ask).saturating_add(allow);
            assert_eq!(outcome_total(tiers), expected, "tiers={tiers:?}");
        }
        // The saturating boundary the composition relies on: a component
        // capped at usize::MAX, or a sum of two such components, caps rather
        // than wrapping (plain `+` would overflow both expressions here).
        assert_eq!(usize::MAX.saturating_add(usize::MAX), usize::MAX);
        assert_eq!(usize::MAX.saturating_add(1), usize::MAX);
        assert_eq!(usize::MAX.saturating_add(0), usize::MAX);
    }

    #[test]
    fn outcome_total_is_pure() {
        // Same input, same answer; no I/O, clock, or state leaks into the sum.
        for tiers in [
            &[][..],
            &["T0", "T3"][..],
            &["T4", ""][..],
            &["T1", "T1"][..],
        ] {
            assert_eq!(
                outcome_total(tiers),
                outcome_total(tiers),
                "tiers={tiers:?}"
            );
        }
    }

    #[test]
    fn render_outcome_summary_table_empty_single_mixed_unknown_and_duplicates() {
        // Each expected line is the exact bytes: labels in (deny, ask, allow)
        // order, numbers from outcome_counts. Unknown, blank and mis-cased
        // labels fail closed to deny there, so they land in the deny bucket.
        let cases: [(&[&str], &str); 13] = [
            (&[], "deny=0 ask=0 allow=0"),
            (&["T0"], "deny=1 ask=0 allow=0"),
            (&["T1"], "deny=0 ask=1 allow=0"),
            (&["T2"], "deny=0 ask=1 allow=0"),
            (&["T3"], "deny=0 ask=0 allow=1"),
            (&["T0", "T1", "T2", "T3"], "deny=1 ask=2 allow=1"),
            (&["T3", "T0", "T3", "T2"], "deny=1 ask=1 allow=2"),
            (&["T2", "T2", "T0", "T1", "T3"], "deny=1 ask=3 allow=1"),
            (
                &["T4", "T9", "", " ", "t0", "deny", "gated"],
                "deny=7 ask=0 allow=0",
            ),
            (&["T1", "T1", "T1"], "deny=0 ask=3 allow=0"),
            (&["T3", "T3"], "deny=0 ask=0 allow=2"),
            (&["T4", "T4", "", "T0"], "deny=4 ask=0 allow=0"),
            (
                &["T0", "T1", "T2", "T3", "T4", "", "t0", "T0 "],
                "deny=5 ask=2 allow=1",
            ),
        ];
        for (tiers, expected) in cases {
            assert_eq!(render_outcome_summary(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn render_outcome_summary_is_a_pure_composition_of_outcome_counts() {
        // The numbers are exactly outcome_counts' three buckets in order, and
        // the labels come from the typed outcome vocabulary; a second call
        // returns the same bytes (no I/O, clock, or state).
        let tiers = ["T0", "T1", "T2", "T3", "T4", "", "t0", "deny", "T0 ", "T2"];
        let (deny, ask, allow) = outcome_counts(&tiers);
        let expected = format!(
            "{}={deny} {}={ask} {}={allow}",
            DecisionOutcome::Deny.as_str(),
            DecisionOutcome::Ask.as_str(),
            DecisionOutcome::Allow.as_str(),
        );
        assert_eq!(render_outcome_summary(&tiers), expected);
        assert_eq!(
            render_outcome_summary(&tiers),
            render_outcome_summary(&tiers)
        );
        // Every emitted label is one the typed vocabulary defines.
        let rendered = render_outcome_summary(&tiers);
        for label in [
            DecisionOutcome::Deny.as_str(),
            DecisionOutcome::Ask.as_str(),
            DecisionOutcome::Allow.as_str(),
        ] {
            assert!(rendered.contains(label), "label={label:?}");
        }
    }

    #[test]
    fn explicit_outcome_maps_none_and_each_real_tier_to_its_exact_outcome() {
        // Exact table: None falls back to the default tier (T0, which denies),
        // T0 denies, T1 and T2 ask, T3 allows. Every expected word comes from
        // DecisionOutcome::as_str, and each answer is exactly the composition
        // outcome_label(tier.unwrap_or(default_tier())) — no rule of its own.
        let cases: [(Option<&str>, &str); 5] = [
            (None, DecisionOutcome::Deny.as_str()),
            (Some("T0"), DecisionOutcome::Deny.as_str()),
            (Some("T1"), DecisionOutcome::Ask.as_str()),
            (Some("T2"), DecisionOutcome::Ask.as_str()),
            (Some("T3"), DecisionOutcome::Allow.as_str()),
        ];
        for (tier, expected) in cases {
            assert_eq!(explicit_outcome(tier), expected, "tier={tier:?}");
            assert_eq!(
                explicit_outcome(tier),
                outcome_label(tier.unwrap_or(default_tier())),
                "composition: tier={tier:?}"
            );
            assert!(
                DecisionOutcome::from_label(explicit_outcome(tier)).is_ok(),
                "typed label: tier={tier:?}"
            );
        }
        // Cover every real tier through the typed vocabulary as well: the
        // table above spells each label once, and this pins the loop to ALL.
        for tier in Tier::ALL {
            let expected = match tier {
                Tier::T0 => DecisionOutcome::Deny.as_str(),
                Tier::T1 | Tier::T2 => DecisionOutcome::Ask.as_str(),
                Tier::T3 => DecisionOutcome::Allow.as_str(),
            };
            assert_eq!(
                explicit_outcome(Some(tier.as_str())),
                expected,
                "tier={tier:?}"
            );
        }
    }

    #[test]
    fn explicit_outcome_fails_closed_to_deny_for_unknown_blank_and_case_variants() {
        // Every explicit label outside the four exact words denies through
        // outcome_label: an invented tier, a wire/outcome word, a blank,
        // padding, whitespace, or a wrong case. The composition still holds —
        // the explicit label is consumed as given, never normalised or guessed.
        let inputs = [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated", "bogus",
        ];
        for input in inputs {
            assert_eq!(
                explicit_outcome(Some(input)),
                DecisionOutcome::Deny.as_str(),
                "input={input:?}"
            );
            assert_eq!(
                explicit_outcome(Some(input)),
                outcome_label(input),
                "composition: input={input:?}"
            );
        }
    }

    #[test]
    fn explicit_outcome_agrees_with_default_and_is_pure() {
        // None resolves to the default tier, whose outcome denies; an explicit
        // default-tier label and an explicit empty label agree with it, as do
        // the other default-derived outcome helpers. Same input, same bytes:
        // no I/O, clock, or state leaks into the answer.
        let cases: [Option<&str>; 8] = [
            None,
            Some("T0"),
            Some("T3"),
            Some("T4"),
            Some(""),
            Some("t0"),
            Some("T0 "),
            Some("deny"),
        ];
        for tier in cases {
            assert_eq!(
                explicit_outcome(tier),
                explicit_outcome(tier),
                "pure: tier={tier:?}"
            );
        }
        assert_eq!(
            explicit_outcome(None),
            explicit_outcome(Some(default_tier()))
        );
        assert_eq!(explicit_outcome(None), explicit_outcome(Some("")));
        assert_eq!(explicit_outcome(None), default_outcome());
        assert_eq!(explicit_outcome(None), allowed_outcome_label());
        assert_eq!(explicit_outcome(None), outcome_for_tier(""));
        assert_eq!(explicit_outcome(None), outcome_label(default_tier()));
    }

    #[test]
    fn explicit_tier_maps_none_and_each_real_tier_to_its_exact_label() {
        // Exact table: None resolves through the empty label to T0, and each
        // of the four real labels maps to itself. Every expected word comes
        // from Tier::as_str, and each answer is exactly the composition
        // fail_closed_tier(tier.unwrap_or("")) — no rule of its own.
        let cases: [(Option<&str>, &str); 5] = [
            (None, Tier::T0.as_str()),
            (Some(Tier::T0.as_str()), Tier::T0.as_str()),
            (Some(Tier::T1.as_str()), Tier::T1.as_str()),
            (Some(Tier::T2.as_str()), Tier::T2.as_str()),
            (Some(Tier::T3.as_str()), Tier::T3.as_str()),
        ];
        for (tier, expected) in cases {
            assert_eq!(explicit_tier(tier), expected, "tier={tier:?}");
            assert_eq!(
                explicit_tier(tier),
                fail_closed_tier(tier.unwrap_or("")),
                "composition: tier={tier:?}"
            );
            assert!(
                Tier::from_label(explicit_tier(tier)).is_ok(),
                "typed label: tier={tier:?}"
            );
        }
        // Cover every real tier through the typed vocabulary as well: the
        // table above spells each label once, and this pins the loop to ALL.
        for tier in Tier::ALL {
            assert_eq!(
                explicit_tier(Some(tier.as_str())),
                tier.as_str(),
                "tier={tier:?}"
            );
        }
    }

    #[test]
    fn explicit_tier_fails_closed_to_t0_for_unknown_blank_and_case_variants() {
        // Every explicit label outside the four exact words fails closed
        // through fail_closed_tier: an invented tier, a wire/outcome word, a
        // blank, padding, whitespace, or a wrong case yields T0. The
        // composition still holds — the explicit label is consumed as given,
        // never normalised or guessed.
        let inputs = [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated", "bogus",
        ];
        for input in inputs {
            assert_eq!(
                explicit_tier(Some(input)),
                Tier::T0.as_str(),
                "input={input:?}"
            );
            assert_eq!(
                explicit_tier(Some(input)),
                fail_closed_tier(input),
                "composition: input={input:?}"
            );
        }
    }

    #[test]
    fn explicit_tier_agrees_with_default_and_is_pure() {
        // None resolves through the empty label to the default tier, so it
        // agrees with fail_closed_tier(""), default_tier() and strictest_tier().
        // An explicit empty label agrees with it too, as does an explicit
        // default-tier label. Same input, same bytes: no I/O, clock, or state
        // leaks into the answer.
        let cases: [Option<&str>; 8] = [
            None,
            Some(Tier::T0.as_str()),
            Some(Tier::T3.as_str()),
            Some("T4"),
            Some(""),
            Some("t0"),
            Some("T0 "),
            Some("deny"),
        ];
        for tier in cases {
            assert_eq!(
                explicit_tier(tier),
                explicit_tier(tier),
                "pure: tier={tier:?}"
            );
        }
        assert_eq!(explicit_tier(None), explicit_tier(Some("")));
        assert_eq!(explicit_tier(None), fail_closed_tier(""));
        assert_eq!(explicit_tier(None), default_tier());
        assert_eq!(explicit_tier(None), strictest_tier());
        assert_eq!(explicit_tier(None), explicit_tier(Some(default_tier())));
    }

    #[test]
    fn tier_pair_maps_none_and_each_real_tier_to_its_exact_pair() {
        // Exact table: None resolves to T0 (which denies); each real tier pairs
        // with its own label and exact outcome — T0 denies, T1 and T2 ask, T3
        // allows. Every word comes from the typed vocabularies, and each answer
        // is exactly (explicit_tier(tier), outcome_label(explicit_tier(tier))).
        let cases: [(Option<&str>, (&str, &str)); 5] = [
            (None, (Tier::T0.as_str(), DecisionOutcome::Deny.as_str())),
            (
                Some(Tier::T0.as_str()),
                (Tier::T0.as_str(), DecisionOutcome::Deny.as_str()),
            ),
            (
                Some(Tier::T1.as_str()),
                (Tier::T1.as_str(), DecisionOutcome::Ask.as_str()),
            ),
            (
                Some(Tier::T2.as_str()),
                (Tier::T2.as_str(), DecisionOutcome::Ask.as_str()),
            ),
            (
                Some(Tier::T3.as_str()),
                (Tier::T3.as_str(), DecisionOutcome::Allow.as_str()),
            ),
        ];
        for (tier, expected) in cases {
            assert_eq!(tier_pair(tier), expected, "tier={tier:?}");
            assert_eq!(
                tier_pair(tier),
                (explicit_tier(tier), outcome_label(explicit_tier(tier))),
                "composition: tier={tier:?}"
            );
        }
        // Cover every real tier through the typed vocabulary as well: the
        // table above spells each label once, and this pins the loop to ALL.
        for tier in Tier::ALL {
            let expected_outcome = match tier {
                Tier::T0 => DecisionOutcome::Deny.as_str(),
                Tier::T1 | Tier::T2 => DecisionOutcome::Ask.as_str(),
                Tier::T3 => DecisionOutcome::Allow.as_str(),
            };
            assert_eq!(
                tier_pair(Some(tier.as_str())),
                (tier.as_str(), expected_outcome),
                "tier={tier:?}"
            );
        }
    }

    #[test]
    fn tier_pair_fails_closed_to_t0_deny_for_unknown_blank_and_case_variants() {
        // Every explicit label outside the four exact words resolves to T0
        // through explicit_tier, so the pair is always (T0, deny): an invented
        // tier, a wire/outcome word, a blank, padding, whitespace or wrong case
        // can never yield a permissive pair. The composition still holds.
        let inputs = [
            "T4", "T9", "T", "", " ", "  ", "\t", "\n", " \t ", "t0", "t1", "t2", "t3", "T0 ",
            " T0", "T0\n", "deny", "allow", "ask", "gated", "bogus",
        ];
        for input in inputs {
            assert_eq!(
                tier_pair(Some(input)),
                (Tier::T0.as_str(), DecisionOutcome::Deny.as_str()),
                "input={input:?}"
            );
            assert_eq!(
                tier_pair(Some(input)),
                (
                    explicit_tier(Some(input)),
                    outcome_label(explicit_tier(Some(input)))
                ),
                "composition: input={input:?}"
            );
        }
        // None and an explicit empty label are the same pair.
        assert_eq!(tier_pair(None), tier_pair(Some("")));
    }

    #[test]
    fn tier_pair_is_exactly_the_composition_and_is_pure() {
        // Composition only: the pair is precisely (explicit_tier,
        // outcome_label of explicit_tier) for every input — there is no
        // independent rule here to drift from the source. Both words stay
        // inside the typed vocabularies, and same input gives same bytes: no
        // I/O, clock, or state leaks into the answer.
        let cases: [Option<&str>; 10] = [
            None,
            Some(Tier::T0.as_str()),
            Some(Tier::T1.as_str()),
            Some(Tier::T2.as_str()),
            Some(Tier::T3.as_str()),
            Some("T4"),
            Some(""),
            Some(" "),
            Some("t0"),
            Some("deny"),
        ];
        for tier in cases {
            let canonical = explicit_tier(tier);
            assert_eq!(tier_pair(tier).0, canonical, "tier={tier:?}");
            assert_eq!(tier_pair(tier).1, outcome_label(canonical), "tier={tier:?}");
            assert_eq!(tier_pair(tier), tier_pair(tier), "pure: tier={tier:?}");
            assert!(
                Tier::from_label(tier_pair(tier).0).is_ok(),
                "typed tier: tier={tier:?}"
            );
            assert!(
                DecisionOutcome::from_label(tier_pair(tier).1).is_ok(),
                "typed outcome: tier={tier:?}"
            );
        }
    }

    #[test]
    fn tier_outcome_map_maps_each_input_tier_to_its_exact_pair() {
        // Exact table: one (tier, outcome) pair per input label, in arrival
        // order. The four exact labels pair with themselves and their outcome;
        // every label outside that vocabulary fails closed to (T0, deny).
        // Duplicates are kept, case variants respect the exact match, and an
        // empty slice yields an empty vector.
        let deny = (Tier::T0.as_str(), DecisionOutcome::Deny.as_str());
        let cases: [ConsentCase; 7] = [
            (&[], &[]),
            (
                &["T0", "T1", "T2", "T3"],
                &[
                    ("T0", DecisionOutcome::Deny.as_str()),
                    ("T1", DecisionOutcome::Ask.as_str()),
                    ("T2", DecisionOutcome::Ask.as_str()),
                    ("T3", DecisionOutcome::Allow.as_str()),
                ],
            ),
            (
                &["T3", "T0", "T2", "T1"],
                &[
                    ("T3", DecisionOutcome::Allow.as_str()),
                    ("T0", DecisionOutcome::Deny.as_str()),
                    ("T2", DecisionOutcome::Ask.as_str()),
                    ("T1", DecisionOutcome::Ask.as_str()),
                ],
            ),
            (&["T4", "", " ", "\t", "deny", "gated", "bogus"], &[deny; 7]),
            (
                &["T1", "T1", "T3", "T3", "T3"],
                &[
                    ("T1", DecisionOutcome::Ask.as_str()),
                    ("T1", DecisionOutcome::Ask.as_str()),
                    ("T3", DecisionOutcome::Allow.as_str()),
                    ("T3", DecisionOutcome::Allow.as_str()),
                    ("T3", DecisionOutcome::Allow.as_str()),
                ],
            ),
            (&["t0", "t1", "t2", "t3", "T0 ", " T0", "T0\n"], &[deny; 7]),
            (
                &["T0", "t0", "T3", "", "T2", "T4"],
                &[
                    ("T0", DecisionOutcome::Deny.as_str()),
                    deny,
                    ("T3", DecisionOutcome::Allow.as_str()),
                    deny,
                    ("T2", DecisionOutcome::Ask.as_str()),
                    deny,
                ],
            ),
        ];
        for (tiers, expected) in cases {
            assert_eq!(tier_outcome_map(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn tier_outcome_map_is_exactly_tier_pair_per_label_and_is_pure() {
        // Composition only: each pair is precisely tier_pair(Some(label)) for
        // every input — there is no independent rule here to drift from the
        // source. Both words stay inside the typed vocabularies. Same input
        // gives the same bytes on every call: no I/O, clock, or state leaks in.
        let tiers = [
            "T0", "T1", "T2", "T3", "T4", "", " ", "t0", "deny", "T0 ", "T3", "T1",
        ];
        let expected: Vec<(&str, &str)> = tiers.iter().map(|&tier| tier_pair(Some(tier))).collect();
        assert_eq!(tier_outcome_map(&tiers), expected);
        assert_eq!(tier_outcome_map(&tiers), tier_outcome_map(&tiers));
        for (tier_label, outcome_label) in tier_outcome_map(&tiers) {
            assert!(
                Tier::from_label(tier_label).is_ok(),
                "typed tier: {tier_label:?}"
            );
            assert!(
                DecisionOutcome::from_label(outcome_label).is_ok(),
                "typed outcome: {outcome_label:?}"
            );
        }
    }

    #[test]
    fn tier_outcome_map_returns_a_fresh_vector_each_call() {
        // New allocation per call: mutating one result cannot change another,
        // and the next call is unaffected by the mutation.
        let tiers = ["T0", "T3"];
        let first = tier_outcome_map(&tiers);
        let second = tier_outcome_map(&tiers);
        assert_eq!(first, second, "equal contents");
        assert_ne!(first.as_ptr(), second.as_ptr(), "distinct backing storage");
        let mut mutated = tier_outcome_map(&tiers);
        mutated[0] = ("changed", "changed");
        assert_ne!(mutated, first, "mutating one result leaves another intact");
        assert_eq!(
            tier_outcome_map(&tiers),
            vec![
                (Tier::T0.as_str(), DecisionOutcome::Deny.as_str()),
                (Tier::T3.as_str(), DecisionOutcome::Allow.as_str()),
            ],
            "next call fresh"
        );
    }

    #[test]
    fn render_tier_outcome_map_table_empty_real_unknown_blank_and_duplicates() {
        // Exact bytes: one `<tier>=<outcome>` line per tier_outcome_map pair,
        // in arrival order. Unknown/blank/mis-cased labels resolve to the
        // canonical T0/deny pair through tier_outcome_map, so they render as
        // `T0=deny` — the caller's guess is never echoed. Duplicates render one
        // line per occurrence. An empty slice yields the `no tiers` sentinel.
        let cases: [(&[&str], &str); 8] = [
            (&[], "no tiers"),
            (&["T0"], "T0=deny"),
            (&["T1"], "T1=ask"),
            (&["T2"], "T2=ask"),
            (&["T3"], "T3=allow"),
            (
                &["T0", "T3", "T1", "T2"],
                "T0=deny\nT3=allow\nT1=ask\nT2=ask",
            ),
            (
                &["T4", "", " ", "t0", "deny", "gated", "bogus"],
                "T0=deny\nT0=deny\nT0=deny\nT0=deny\nT0=deny\nT0=deny\nT0=deny",
            ),
            (
                &["T1", "T1", "T3", "T3", "T3"],
                "T1=ask\nT1=ask\nT3=allow\nT3=allow\nT3=allow",
            ),
        ];
        for (tiers, expected) in cases {
            assert_eq!(render_tier_outcome_map(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn render_tier_outcome_map_is_a_pure_composition_of_tier_outcome_map() {
        // Every line is exactly `<pair.0>=<pair.1>` from tier_outcome_map, in
        // order, and a second call returns the same bytes: no I/O, clock, or
        // state leaks into the result. Every word comes from the typed
        // vocabularies, so no new tier or outcome label is introduced.
        let tiers = [
            "T0", "T1", "T2", "T3", "T4", "", " ", "t0", "deny", "T0 ", "T3", "T1",
        ];
        let expected = tier_outcome_map(&tiers)
            .into_iter()
            .map(|(tier, outcome)| format!("{tier}={outcome}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(render_tier_outcome_map(&tiers), expected);
        assert_eq!(
            render_tier_outcome_map(&tiers),
            render_tier_outcome_map(&tiers)
        );
        for (tier_label, outcome_label) in tier_outcome_map(&tiers) {
            assert!(
                Tier::from_label(tier_label).is_ok(),
                "typed tier: {tier_label:?}"
            );
            assert!(
                DecisionOutcome::from_label(outcome_label).is_ok(),
                "typed outcome: {outcome_label:?}"
            );
        }
        // Mixing a valid tier with unknown ones keeps order and canonicalises
        // only the guesses.
        assert_eq!(
            render_tier_outcome_map(&["T3", "bogus", "T0", ""]),
            "T3=allow\nT0=deny\nT0=deny\nT0=deny"
        );
    }

    #[test]
    fn tier_outcome_set_table_empty_real_unknown_blank_and_duplicates() {
        // Exact vectors, one row per case, in the fixed (deny, ask, allow)
        // order. Argument order never affects the result; duplicates collapse.
        let deny = DecisionOutcome::Deny.as_str();
        let ask = DecisionOutcome::Ask.as_str();
        let allow = DecisionOutcome::Allow.as_str();
        let cases: [(&[&str], &[&str]); 13] = [
            (&[], &[]),
            (&["T0"], &[deny]),
            (&["T1"], &[ask]),
            (&["T2"], &[ask]),
            (&["T3"], &[allow]),
            (&["T0", "T1", "T2", "T3"], &[deny, ask, allow]),
            (&["T3", "T0", "T2", "T1"], &[deny, ask, allow]),
            (&["T0", "T3"], &[deny, allow]),
            (&["T2", "T3"], &[ask, allow]),
            (
                &["T4", "", " ", "\t", "t0", "deny", "gated", "bogus"],
                &[deny],
            ),
            (&["bogus", "T3", ""], &[deny, allow]),
            (&["T0", "T0", "T0"], &[deny]),
            (&["T1", "T1", "T3", "T3", "T3", "T2"], &[ask, allow]),
        ];
        for (tiers, expected) in cases {
            assert_eq!(tier_outcome_set(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn tier_outcome_set_is_distinct_outcomes_of_tier_outcome_map_in_fixed_order() {
        // Every emitted word is the second element of a tier_outcome_map pair,
        // each is a typed outcome label, and the order is fixed rather than
        // arrival-based: reversing the input yields the same bytes. The result
        // is a fresh allocation, and same input gives same bytes (no I/O,
        // clock, or state).
        let tiers = ["T0", "T3", "T1", "T4", "", "T2", "t0", "T3", "T0"];
        let mapped = tier_outcome_map(&tiers);
        let actual = tier_outcome_set(&tiers);
        let deny = DecisionOutcome::Deny.as_str();
        let ask = DecisionOutcome::Ask.as_str();
        let allow = DecisionOutcome::Allow.as_str();

        for &word in &actual {
            assert!(
                mapped.iter().any(|&(_, outcome)| outcome == word),
                "word={word:?} must come from tier_outcome_map"
            );
            assert!(
                DecisionOutcome::from_label(word).is_ok(),
                "typed outcome: word={word:?}"
            );
        }
        assert_eq!(actual, [deny, ask, allow], "distinct, canonical order");

        let reordered = ["T3", "T2", "T1", "T0", "T4", "", "T3", "t0", "T0"];
        assert_eq!(tier_outcome_set(&reordered), actual, "order independent");

        let first = tier_outcome_set(&tiers);
        let second = tier_outcome_set(&tiers);
        assert_eq!(first, second, "pure: same bytes each call");
        assert_ne!(first.as_ptr(), second.as_ptr(), "distinct backing storage");
        let mut mutated = tier_outcome_set(&tiers);
        mutated[0] = "changed";
        assert_ne!(mutated, first, "mutating one result leaves another intact");
        assert_eq!(first, [deny, ask, allow], "first unchanged");
    }

    #[test]
    fn outcome_pair_set_table_empty_real_unknown_blank_and_duplicates() {
        // Exact vectors, one row per case. Pairs keep tier_outcome_map's
        // (tier, outcome) shape but are distinct and ordered by outcome
        // declaration order (allow, ask, deny), ties in tier order (T0..T3).
        // Every expected word comes from the typed vocabularies.
        let deny_pair = (Tier::T0.as_str(), DecisionOutcome::Deny.as_str());
        let ask_t1 = (Tier::T1.as_str(), DecisionOutcome::Ask.as_str());
        let ask_t2 = (Tier::T2.as_str(), DecisionOutcome::Ask.as_str());
        let allow_t3 = (Tier::T3.as_str(), DecisionOutcome::Allow.as_str());
        let cases: [ConsentCase; 11] = [
            (&[], &[]),
            (&["T0"], &[deny_pair]),
            (&["T1"], &[ask_t1]),
            (&["T2"], &[ask_t2]),
            (&["T3"], &[allow_t3]),
            (
                &["T0", "T1", "T2", "T3"],
                &[allow_t3, ask_t1, ask_t2, deny_pair],
            ),
            (
                &["T3", "T0", "T2", "T1"],
                &[allow_t3, ask_t1, ask_t2, deny_pair],
            ),
            (
                &["T4", "", " ", "\t", "t0", "deny", "gated", "bogus"],
                &[deny_pair],
            ),
            (&["bogus", "T3", ""], &[allow_t3, deny_pair]),
            (
                &["T1", "T1", "T3", "T3", "T3", "T2"],
                &[allow_t3, ask_t1, ask_t2],
            ),
            (&["T0", "T0", "T0"], &[deny_pair]),
        ];
        for (tiers, expected) in cases {
            assert_eq!(outcome_pair_set(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn outcome_pair_set_is_distinct_pairs_of_tier_outcome_map_in_outcome_order() {
        // Every emitted pair is one tier_outcome_map produces, distinct, in
        // fixed outcome declaration order with tier order as the tie-break.
        // Reversing the input yields the same bytes. The result is freshly
        // allocated, and same input gives same bytes: no I/O, clock or state.
        let tiers = ["T0", "T3", "T1", "T4", "", "T2", "t0", "T3", "T0"];
        let mapped = tier_outcome_map(&tiers);
        let actual = outcome_pair_set(&tiers);
        let allow = DecisionOutcome::Allow.as_str();
        let ask = DecisionOutcome::Ask.as_str();
        let deny = DecisionOutcome::Deny.as_str();

        assert_eq!(actual.len(), 4, "all four (tier, outcome) pairs");
        for &pair in &actual {
            assert!(
                mapped.contains(&pair),
                "pair={pair:?} from tier_outcome_map"
            );
            assert!(Tier::from_label(pair.0).is_ok(), "typed tier: {pair:?}");
            assert!(
                DecisionOutcome::from_label(pair.1).is_ok(),
                "typed outcome: {pair:?}"
            );
        }
        let mut seen = Vec::new();
        for &pair in &actual {
            assert!(!seen.contains(&pair), "distinct: {pair:?}");
            seen.push(pair);
        }
        let outcome_rank = |label: &str| match DecisionOutcome::from_label(label) {
            Ok(DecisionOutcome::Allow) => 0,
            Ok(DecisionOutcome::Ask) => 1,
            Ok(DecisionOutcome::Deny) => 2,
            Err(_) => unreachable!("outcome_pair_set emits only typed outcomes"),
        };
        for window in actual.windows(2) {
            let (left, right) = (window[0], window[1]);
            assert!(
                outcome_rank(left.1) <= outcome_rank(right.1),
                "outcome declaration order: {left:?} then {right:?}"
            );
            if outcome_rank(left.1) == outcome_rank(right.1) {
                let left_rank = tier_rank(left.0).expect("known tier");
                let right_rank = tier_rank(right.0).expect("known tier");
                assert!(
                    left_rank < right_rank,
                    "tier declaration order within an outcome: {left:?} then {right:?}"
                );
            }
        }
        assert_eq!(
            actual,
            [
                (Tier::T3.as_str(), allow),
                (Tier::T1.as_str(), ask),
                (Tier::T2.as_str(), ask),
                (Tier::T0.as_str(), deny),
            ],
            "allow, then ask, then deny"
        );

        let reordered = ["T3", "T2", "T1", "T0", "T4", "", "T3", "t0", "T0"];
        assert_eq!(outcome_pair_set(&reordered), actual, "order independent");

        let first = outcome_pair_set(&tiers);
        let second = outcome_pair_set(&tiers);
        assert_eq!(first, second, "pure: same bytes each call");
        assert_ne!(first.as_ptr(), second.as_ptr(), "distinct backing storage");
        let mut mutated = outcome_pair_set(&tiers);
        mutated[0] = ("changed", "changed");
        assert_ne!(mutated, first, "mutating one result leaves another intact");
    }

    #[test]
    fn outcome_pair_count_table_empty_real_unknown_blank_and_duplicates() {
        // Exact counts, one row per case: the count is precisely the length of
        // outcome_pair_set. Real tiers add one distinct pair each; every label
        // outside the typed vocabulary shares the single fail-closed T0/deny
        // pair; repeating one label never adds a pair. Order never affects it.
        let cases: [(&[&str], usize); 13] = [
            (&[], 0),
            (&["T0"], 1),
            (&["T1"], 1),
            (&["T2"], 1),
            (&["T3"], 1),
            (&["T0", "T1", "T2", "T3"], 4),
            (&["T3", "T0", "T2", "T1"], 4),
            (&["T0", "T3"], 2),
            (&["T1", "T2"], 2),
            (&["T4", "", " ", "\t", "t0", "deny", "gated", "bogus"], 1),
            (&["bogus", "T3", ""], 2),
            (&["T1", "T1", "T3", "T3", "T3", "T2"], 3),
            (&["T0", "T0", "T0"], 1),
        ];
        for (tiers, expected) in cases {
            assert_eq!(outcome_pair_count(tiers), expected, "tiers={tiers:?}");
        }
    }

    #[test]
    fn outcome_pair_count_is_exactly_the_length_of_outcome_pair_set_and_is_pure() {
        // Composition only: the count is outcome_pair_set's length for every
        // batch — there is no independent counting rule here to drift from the
        // source. It is bounded by the four distinct pairs the two typed
        // vocabularies allow, and same input gives the same answer on every
        // call: no I/O, clock, or state leaks into the count.
        let cases: [&[&str]; 8] = [
            &[],
            &["T0", "T1", "T2", "T3"],
            &["T3", "T0", "T2", "T1"],
            &["T4", "", " ", "t0", "deny", "gated", "bogus"],
            &["bogus", "T3", ""],
            &["T1", "T1", "T3", "T3", "T3", "T2"],
            &["T0", "T0", "T0"],
            &["T0", "t0", "T1", "T2", "T3", "T4"],
        ];
        for tiers in cases {
            let set = outcome_pair_set(tiers);
            assert!(set.len() <= Tier::ALL.len(), "tiers={tiers:?}");
            assert_eq!(outcome_pair_count(tiers), set.len(), "tiers={tiers:?}");
            assert_eq!(
                outcome_pair_count(tiers),
                outcome_pair_count(tiers),
                "pure: tiers={tiers:?}"
            );
        }
    }
}
