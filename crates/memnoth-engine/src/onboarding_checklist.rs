//! Onboarding checklist: pure progress core for first-run setup.
//!
//! An [`OnboardingChecklist`] is an ordered list of [`ChecklistItem`]s,
//! each with a caller-supplied id, a human-readable label, and a
//! [`ChecklistState`]. This module owns only the state machine and the
//! progress counts: no IO, no clocks, no persistence, and no knowledge
//! of the commands a step may eventually run.
//!
//! Transitions:
//!
//! - `complete`: `Pending`, `Blocked` or `Skipped` -> `Done`, clearing
//!   any block reason. Completing a `Blocked` item is the unblock path.
//! - `skip`: `Pending` or `Blocked` -> `Skipped`, clearing any block
//!   reason.
//! - `block`: `Pending`, `Skipped` or `Blocked` -> `Blocked`, storing
//!   the reason; re-blocking a blocked item replaces its reason.
//!
//! Queries: `next_pending` is the first `Pending` item in order
//! (`Done`, `Skipped` and `Blocked` items are passed over),
//! `first_blocked` is the first `Blocked` item in order, and
//! `items_with_state` / `count_with_state` select every item in a
//! given state, in checklist order. `completion_percent` is
//! `done * 100 / total` by integer division, defined as 0 for an
//! empty checklist, and `is_all_done_or_skipped` is true when no
//! item is `Pending` or `Blocked` (vacuously true when empty).
//!
//! Rendering: [`render_checklist_text`] formats one line per item in
//! order, with a `progress: <done>/<total>` footer, and no trailing
//! newline.
//!
//! `Done` is terminal for per-item transitions: every transition
//! attempted on a done item is refused and the item is left unchanged.
//! Unknown ids are refused. [`OnboardingChecklist::reset`] is the sole
//! exception: it is a whole-checklist operation that returns every
//! item, `Done` items included, to `Pending`.

use std::fmt;

/// State of one onboarding step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ChecklistState {
    /// Not yet attempted.
    #[default]
    Pending,
    /// Attempted and finished. Terminal.
    Done,
    /// Deliberately passed over for now.
    Skipped,
    /// Cannot proceed until the recorded reason clears.
    Blocked,
}

impl ChecklistState {
    /// Lowercase name: `pending`, `done`, `skipped`, or `blocked`.
    pub fn as_str(&self) -> &'static str {
        match self {
            ChecklistState::Pending => "pending",
            ChecklistState::Done => "done",
            ChecklistState::Skipped => "skipped",
            ChecklistState::Blocked => "blocked",
        }
    }

    /// Human-readable label for the state: `pending`, `done`, `skipped`,
    /// or `blocked`. Delegates to [`Self::as_str`] so the label cannot
    /// drift from the name used by [`fmt::Display`] and rendering.
    pub fn label(&self) -> &'static str {
        self.as_str()
    }
}

impl fmt::Display for ChecklistState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One onboarding step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecklistItem {
    /// Caller-supplied key used to address transitions, e.g. `run-doctor`.
    pub id: String,
    /// Human-readable step description shown to the user.
    pub label: String,
    /// Current state of the step.
    pub state: ChecklistState,
    /// Why the step is blocked. Set by `block`, cleared by every
    /// transition out of `Blocked`; `Some` exactly while blocked when
    /// the item is mutated through [`OnboardingChecklist`] transitions.
    pub blocked_reason: Option<String>,
}

impl ChecklistItem {
    /// A fresh step in the [`ChecklistState::Pending`] state.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        ChecklistItem {
            id: id.into(),
            label: label.into(),
            state: ChecklistState::Pending,
            blocked_reason: None,
        }
    }

    /// `<id>: <label>` for display, independent of state or block reason.
    pub fn display_label(&self) -> String {
        format!("{}: {}", self.id, self.label)
    }
}

/// Why a checklist transition was refused. The checklist is unchanged
/// whenever an error is returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChecklistError {
    /// No item carries this id.
    NotFound {
        /// The id that matched no item.
        id: String,
    },
    /// The item is `Done`, which is terminal.
    DoneTerminal {
        /// The id of the done item.
        id: String,
    },
    /// The transition does not apply from the item's current state.
    InvalidTransition {
        /// The id of the item.
        id: String,
        /// State the item was in when the transition was attempted.
        from: ChecklistState,
        /// Transition attempted: `complete`, `skip`, or `block`.
        attempted: &'static str,
    },
    /// `block` was called with an empty or whitespace-only reason.
    EmptyBlockReason {
        /// The id of the item that could not be blocked.
        id: String,
    },
}

impl fmt::Display for ChecklistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChecklistError::NotFound { id } => write!(f, "no checklist item with id {id:?}"),
            ChecklistError::DoneTerminal { id } => {
                write!(f, "checklist item {id:?} is done and cannot change")
            }
            ChecklistError::InvalidTransition {
                id,
                from,
                attempted,
            } => write!(
                f,
                "cannot {attempted} checklist item {id:?} from state {from}"
            ),
            ChecklistError::EmptyBlockReason { id } => {
                write!(f, "blocking checklist item {id:?} requires a reason")
            }
        }
    }
}

impl std::error::Error for ChecklistError {}

/// An ordered onboarding checklist and its transition rules.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OnboardingChecklist {
    /// Steps in display order.
    pub items: Vec<ChecklistItem>,
}

impl OnboardingChecklist {
    /// A checklist over `items`, in the given order.
    pub fn new(items: Vec<ChecklistItem>) -> Self {
        OnboardingChecklist { items }
    }

    /// The item with `id`, if present.
    pub fn get(&self, id: &str) -> Option<&ChecklistItem> {
        self.items.iter().find(|item| item.id == id)
    }

    fn item_mut(&mut self, id: &str) -> Result<&mut ChecklistItem, ChecklistError> {
        self.items
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| ChecklistError::NotFound { id: id.to_string() })
    }

    /// Mark the item `id` done, clearing any block reason. Works from
    /// `Pending`, `Blocked` (the unblock path) and `Skipped`; refused
    /// for a `Done` item, which is terminal.
    pub fn complete(&mut self, id: &str) -> Result<(), ChecklistError> {
        let item = self.item_mut(id)?;
        if item.state == ChecklistState::Done {
            return Err(ChecklistError::DoneTerminal { id: id.to_string() });
        }
        item.state = ChecklistState::Done;
        item.blocked_reason = None;
        Ok(())
    }

    /// Mark the item `id` skipped, clearing any block reason. Works
    /// from `Pending` and `Blocked`; refused for a `Done` item, which
    /// is terminal, and for an item already `Skipped`.
    pub fn skip(&mut self, id: &str) -> Result<(), ChecklistError> {
        let item = self.item_mut(id)?;
        match item.state {
            ChecklistState::Done => Err(ChecklistError::DoneTerminal { id: id.to_string() }),
            ChecklistState::Skipped => Err(ChecklistError::InvalidTransition {
                id: id.to_string(),
                from: item.state,
                attempted: "skip",
            }),
            ChecklistState::Pending | ChecklistState::Blocked => {
                item.state = ChecklistState::Skipped;
                item.blocked_reason = None;
                Ok(())
            }
        }
    }

    /// Mark the item `id` blocked, recording `reason`. Works from
    /// `Pending`, `Skipped` and `Blocked` (re-blocking replaces the
    /// reason); refused for a `Done` item, which is terminal, and for
    /// an empty or whitespace-only reason.
    pub fn block(&mut self, id: &str, reason: &str) -> Result<(), ChecklistError> {
        if reason.trim().is_empty() {
            return Err(ChecklistError::EmptyBlockReason { id: id.to_string() });
        }
        let item = self.item_mut(id)?;
        if item.state == ChecklistState::Done {
            return Err(ChecklistError::DoneTerminal { id: id.to_string() });
        }
        item.state = ChecklistState::Blocked;
        item.blocked_reason = Some(reason.to_string());
        Ok(())
    }

    /// `(done, total)` counts: items in the `Done` state over all
    /// items. Skipped items count toward the total, not toward done.
    pub fn progress(&self) -> (usize, usize) {
        let done = self
            .items
            .iter()
            .filter(|item| item.state == ChecklistState::Done)
            .count();
        (done, self.items.len())
    }

    /// Whole-number completion percentage: `done * 100 / total` from
    /// [`Self::progress`], truncated by integer division. Returns 0
    /// for an empty checklist, where there is no total to divide by.
    pub fn completion_percent(&self) -> u32 {
        let (done, total) = self.progress();
        if total == 0 {
            return 0;
        }
        (done * 100 / total) as u32
    }

    /// The first `Pending` item in order, if any. `Done`, `Skipped`
    /// and `Blocked` items are passed over, so a blocked item is
    /// never the next pending item; use [`Self::first_blocked`] to
    /// surface it. `None` when no item is pending, including for an
    /// empty checklist.
    pub fn next_pending(&self) -> Option<&ChecklistItem> {
        self.items
            .iter()
            .find(|item| item.state == ChecklistState::Pending)
    }

    /// The first `Blocked` item in order, if any. `None` when no item
    /// is blocked, including for an empty checklist.
    pub fn first_blocked(&self) -> Option<&ChecklistItem> {
        self.items
            .iter()
            .find(|item| item.state == ChecklistState::Blocked)
    }

    /// Every item in `state`, in checklist order. Empty when no item
    /// has that state, including for an empty checklist.
    pub fn items_with_state(&self, state: ChecklistState) -> Vec<&ChecklistItem> {
        self.items
            .iter()
            .filter(|item| item.state == state)
            .collect()
    }

    /// How many items are in `state`. Zero when no item has that
    /// state, including for an empty checklist.
    pub fn count_with_state(&self, state: ChecklistState) -> usize {
        self.items.iter().filter(|item| item.state == state).count()
    }

    /// True only when no item is `Pending` or `Blocked`: every item is
    /// `Done` or `Skipped` (vacuously true for an empty checklist).
    pub fn is_complete(&self) -> bool {
        !self.items.iter().any(|item| {
            matches!(
                item.state,
                ChecklistState::Pending | ChecklistState::Blocked
            )
        })
    }

    /// True when every item is `Done` or `Skipped`: no `Pending` and
    /// no `Blocked` item remains. Vacuously true for an empty
    /// checklist. Equivalent to [`Self::is_complete`], named for the
    /// exact states it admits.
    pub fn is_all_done_or_skipped(&self) -> bool {
        !self.items.iter().any(|item| {
            matches!(
                item.state,
                ChecklistState::Pending | ChecklistState::Blocked
            )
        })
    }

    /// Return every item to `Pending`, clearing any block reason.
    ///
    /// This applies regardless of current state: `Done` items are
    /// reset too, even though `Done` is terminal for the per-item
    /// transitions above. After `reset`, [`Self::progress`] is
    /// `(0, total)` and no item is blocked. A no-op on an empty
    /// checklist.
    pub fn reset(&mut self) {
        for item in &mut self.items {
            item.state = ChecklistState::Pending;
            item.blocked_reason = None;
        }
    }
}

/// The generic first-run steps, all `Pending`. Labels name the action
/// only; no host, product, or provider is implied.
pub fn default_checklist() -> OnboardingChecklist {
    OnboardingChecklist::new(vec![
        ChecklistItem::new("connect-model-key", "Connect a model key"),
        ChecklistItem::new("index-repo", "Index a repo"),
        ChecklistItem::new("register-mcp-host", "Register an MCP host"),
        ChecklistItem::new("run-doctor", "Run doctor"),
    ])
}

/// Render `checklist` as plain text: one line per item in order,
/// `<state> <id>: <label>`, followed by a `progress: <done>/<total>`
/// footer from [`OnboardingChecklist::progress`]. A `Blocked` item
/// with a recorded reason appends ` (<blocked_reason>)`. Lines are
/// joined with `\n` and there is no trailing newline, so an empty
/// checklist renders as exactly `progress: 0/0`.
pub fn render_checklist_text(checklist: &OnboardingChecklist) -> String {
    let mut lines: Vec<String> = checklist
        .items
        .iter()
        .map(|item| {
            let mut line = format!("{} {}: {}", item.state, item.id, item.label);
            if item.state == ChecklistState::Blocked
                && let Some(reason) = item.blocked_reason.as_deref()
            {
                line.push_str(&format!(" ({reason})"));
            }
            line
        })
        .collect();
    let (done, total) = checklist.progress();
    lines.push(format!("progress: {done}/{total}"));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_pending_skips_done_and_skipped() {
        let mut checklist = default_checklist();
        assert_eq!(
            checklist.next_pending().map(|item| item.id.as_str()),
            Some("connect-model-key")
        );

        checklist.complete("connect-model-key").unwrap();
        checklist.skip("index-repo").unwrap();

        assert_eq!(
            checklist.next_pending().map(|item| item.id.as_str()),
            Some("register-mcp-host")
        );

        checklist.complete("register-mcp-host").unwrap();
        checklist.skip("run-doctor").unwrap();

        assert_eq!(checklist.next_pending(), None);
        assert_eq!(checklist.first_blocked(), None);
    }

    #[test]
    fn blocked_is_not_next_pending_but_is_first_blocked() {
        let mut checklist = default_checklist();
        checklist.complete("connect-model-key").unwrap();
        checklist.block("index-repo", "waiting for access").unwrap();

        // The blocked item is passed over for next_pending...
        assert_eq!(
            checklist.next_pending().map(|item| item.id.as_str()),
            Some("register-mcp-host")
        );
        // ...but is found, with its reason, by first_blocked.
        let blocked = checklist.first_blocked().expect("a blocked item");
        assert_eq!(blocked.id, "index-repo");
        assert_eq!(
            blocked.blocked_reason.as_deref(),
            Some("waiting for access")
        );

        // With nothing pending left, next_pending is None while the
        // blocked item is still reported.
        checklist.skip("register-mcp-host").unwrap();
        checklist.skip("run-doctor").unwrap();
        assert_eq!(checklist.next_pending(), None);
        assert_eq!(
            checklist.first_blocked().map(|item| item.id.as_str()),
            Some("index-repo")
        );
    }

    #[test]
    fn reset_restores_progress_and_unblocks() {
        let mut checklist = default_checklist();
        let total = checklist.items.len();

        checklist.complete("connect-model-key").unwrap();
        checklist.skip("index-repo").unwrap();
        checklist
            .block("register-mcp-host", "waiting for access")
            .unwrap();
        assert_eq!(checklist.progress(), (1, total));
        assert!(checklist.first_blocked().is_some());

        checklist.reset();

        assert_eq!(checklist.progress(), (0, total));
        assert_eq!(checklist.first_blocked(), None);
        assert!(!checklist.is_complete());
        for item in &checklist.items {
            assert_eq!(item.state, ChecklistState::Pending, "{}", item.id);
            assert_eq!(item.blocked_reason, None, "{}", item.id);
        }
        // The previously done item was reset too, and is next again.
        assert_eq!(
            checklist.next_pending().map(|item| item.id.as_str()),
            Some("connect-model-key")
        );
    }

    #[test]
    fn queries_and_reset_handle_an_empty_checklist() {
        let mut checklist = OnboardingChecklist::new(vec![]);
        assert_eq!(checklist.next_pending(), None);
        assert_eq!(checklist.first_blocked(), None);

        checklist.reset();

        assert_eq!(checklist.progress(), (0, 0));
        assert_eq!(checklist.next_pending(), None);
        assert_eq!(checklist.first_blocked(), None);
    }

    #[test]
    fn completion_percent_at_zero_quarter_half_and_full() {
        let mut checklist = default_checklist();
        assert_eq!(checklist.completion_percent(), 0);

        checklist.complete("connect-model-key").unwrap();
        assert_eq!(checklist.completion_percent(), 25);

        checklist.complete("index-repo").unwrap();
        assert_eq!(checklist.completion_percent(), 50);

        checklist.complete("register-mcp-host").unwrap();
        checklist.complete("run-doctor").unwrap();
        assert_eq!(checklist.completion_percent(), 100);
    }

    #[test]
    fn completion_percent_truncates_by_integer_division() {
        let mut checklist = OnboardingChecklist::new(vec![
            ChecklistItem::new("a", "A"),
            ChecklistItem::new("b", "B"),
            ChecklistItem::new("c", "C"),
        ]);
        checklist.complete("a").unwrap();
        assert_eq!(checklist.completion_percent(), 33);
    }

    #[test]
    fn completion_percent_is_zero_for_empty_checklist() {
        let checklist = OnboardingChecklist::new(vec![]);
        assert_eq!(checklist.progress(), (0, 0));
        assert_eq!(checklist.completion_percent(), 0);
    }

    #[test]
    fn is_all_done_or_skipped_for_done_skipped_pending_and_blocked() {
        let mut checklist = default_checklist();
        assert!(!checklist.is_all_done_or_skipped());

        checklist.complete("connect-model-key").unwrap();
        checklist.skip("index-repo").unwrap();
        checklist.complete("register-mcp-host").unwrap();
        checklist.skip("run-doctor").unwrap();
        assert!(checklist.is_all_done_or_skipped());

        checklist.reset();
        checklist.skip("connect-model-key").unwrap();
        checklist.skip("index-repo").unwrap();
        checklist.skip("register-mcp-host").unwrap();
        checklist.skip("run-doctor").unwrap();
        assert!(checklist.is_all_done_or_skipped(), "all skipped");

        checklist.reset();
        checklist.block("index-repo", "waiting for access").unwrap();
        assert!(
            !checklist.is_all_done_or_skipped(),
            "a blocked item remains"
        );
    }

    #[test]
    fn is_all_done_or_skipped_is_true_for_empty_checklist() {
        let checklist = OnboardingChecklist::new(vec![]);
        assert!(checklist.is_all_done_or_skipped());
    }

    #[test]
    fn render_default_checklist_exact_text() {
        let checklist = default_checklist();
        assert_eq!(
            render_checklist_text(&checklist),
            "pending connect-model-key: Connect a model key\n\
             pending index-repo: Index a repo\n\
             pending register-mcp-host: Register an MCP host\n\
             pending run-doctor: Run doctor\n\
             progress: 0/4"
        );
    }

    #[test]
    fn render_blocked_item_line_includes_reason() {
        let mut checklist = default_checklist();
        checklist.block("index-repo", "waiting for access").unwrap();

        let rendered = render_checklist_text(&checklist);

        assert_eq!(
            rendered.lines().nth(1),
            Some("blocked index-repo: Index a repo (waiting for access)")
        );
    }

    #[test]
    fn render_empty_checklist_is_progress_footer_only() {
        let checklist = OnboardingChecklist::new(vec![]);
        assert_eq!(render_checklist_text(&checklist), "progress: 0/0");
    }

    fn mixed_checklist() -> OnboardingChecklist {
        fn item(id: &str, label: &str, state: ChecklistState) -> ChecklistItem {
            let mut item = ChecklistItem::new(id, label);
            item.state = state;
            if state == ChecklistState::Blocked {
                item.blocked_reason = Some("waiting for access".to_string());
            }
            item
        }

        OnboardingChecklist::new(vec![
            item("a-pending", "A", ChecklistState::Pending),
            item("b-done", "B", ChecklistState::Done),
            item("c-pending", "C", ChecklistState::Pending),
            item("d-skipped", "D", ChecklistState::Skipped),
            item("e-blocked", "E", ChecklistState::Blocked),
            item("f-done", "F", ChecklistState::Done),
            item("g-pending", "G", ChecklistState::Pending),
            item("h-blocked", "H", ChecklistState::Blocked),
            item("i-skipped", "I", ChecklistState::Skipped),
        ])
    }

    #[test]
    fn items_with_state_filters_each_state_on_mixed_checklist() {
        let checklist = mixed_checklist();
        let cases: [(ChecklistState, Vec<&str>); 4] = [
            (
                ChecklistState::Pending,
                vec!["a-pending", "c-pending", "g-pending"],
            ),
            (ChecklistState::Done, vec!["b-done", "f-done"]),
            (ChecklistState::Skipped, vec!["d-skipped", "i-skipped"]),
            (ChecklistState::Blocked, vec!["e-blocked", "h-blocked"]),
        ];

        for (state, expected) in cases {
            let filtered = checklist.items_with_state(state);
            let ids: Vec<&str> = filtered.iter().map(|item| item.id.as_str()).collect();
            assert_eq!(ids, expected, "state {state}");
            assert!(
                filtered.iter().all(|item| item.state == state),
                "state {state}"
            );
            assert_eq!(
                checklist.count_with_state(state),
                expected.len(),
                "state {state}"
            );
            assert_eq!(checklist.count_with_state(state), filtered.len());
        }
    }

    #[test]
    fn items_with_state_preserves_checklist_order() {
        let checklist = mixed_checklist();

        let pending = checklist.items_with_state(ChecklistState::Pending);
        assert!(std::ptr::eq(pending[0], &checklist.items[0]));
        assert!(std::ptr::eq(pending[1], &checklist.items[2]));
        assert!(std::ptr::eq(pending[2], &checklist.items[6]));

        let done = checklist.items_with_state(ChecklistState::Done);
        assert!(std::ptr::eq(done[0], &checklist.items[1]));
        assert!(std::ptr::eq(done[1], &checklist.items[5]));
    }

    #[test]
    fn items_with_state_and_count_are_zero_on_empty_checklist() {
        let checklist = OnboardingChecklist::new(vec![]);

        for state in [
            ChecklistState::Pending,
            ChecklistState::Done,
            ChecklistState::Skipped,
            ChecklistState::Blocked,
        ] {
            assert!(
                checklist.items_with_state(state).is_empty(),
                "state {state}"
            );
            assert_eq!(checklist.count_with_state(state), 0, "state {state}");
        }
    }

    #[test]
    fn state_label_covers_all_four_states() {
        assert_eq!(ChecklistState::Pending.label(), "pending");
        assert_eq!(ChecklistState::Done.label(), "done");
        assert_eq!(ChecklistState::Skipped.label(), "skipped");
        assert_eq!(ChecklistState::Blocked.label(), "blocked");
    }

    #[test]
    fn state_label_matches_as_str_and_display() {
        for state in [
            ChecklistState::Pending,
            ChecklistState::Done,
            ChecklistState::Skipped,
            ChecklistState::Blocked,
        ] {
            assert_eq!(state.label(), state.as_str(), "state {state}");
            assert_eq!(state.label(), state.to_string(), "state {state}");
        }
    }

    #[test]
    fn display_label_formats_id_and_label() {
        let item = ChecklistItem::new("run-doctor", "Run doctor");
        assert_eq!(item.display_label(), "run-doctor: Run doctor");
    }

    #[test]
    fn display_label_ignores_state_and_block_reason() {
        let mut item = ChecklistItem::new("index-repo", "Index a repo");
        let expected = "index-repo: Index a repo";
        assert_eq!(item.display_label(), expected);

        item.state = ChecklistState::Blocked;
        item.blocked_reason = Some("waiting for access".to_string());
        assert_eq!(item.display_label(), expected);
    }
}
