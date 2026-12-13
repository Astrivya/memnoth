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
//! `Done` is terminal: every transition attempted on a done item is
//! refused and the item is left unchanged. Unknown ids are refused.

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
