//! One decision point for tool calls: tier, class, and verdict (HA-17/F109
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
}
