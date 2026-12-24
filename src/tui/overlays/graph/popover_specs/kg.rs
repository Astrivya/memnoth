//! Windows for `kg …` answers.
//!
//! The six KG verbs that already had a window (`refs`, `impact`, `callers`,
//! `callees`, `search`, `dead_code`) stay in `popover.rs`, where they share the
//! hit-row renderer. These are the rest of the graph verbs whose answer is a
//! list: an explore, a tree, a review, the tests that cover a symbol, the people
//! a file belongs to, the import cycles and edges, a DSL query, the call chain
//! between two symbols, a file's outline, the churn rankings, the exports nothing
//! reaches, the blast radius of a diff, and the per-language totals the index
//! reports.
//!
//! `kg def` is the one window built around a single declaration, and it earns the
//! box because the row is not a dead end: Enter opens the full explore and the
//! footer asks the four questions that follow a declaration (refs, callers,
//! callees, impact). `kg status` outside an index is absent for the opposite
//! reason — "not indexed" is a sentence, not a table — while an indexed status
//! does open the language breakdown.
//!
//! Every row's action is a line the TUI really parses (`/kg explore`, `/kg def`,
//! `/kg tests-for`, `/kg tree`, `/kg deps`, `/kg refs`), so Enter is never a
//! promise the slash parser cannot keep.

use crate::tui::overlays::popover::{
    PopoverButton, PopoverRow, PopoverSpec, follow_buttons, list, present, string,
};
use serde_json::Value;
#[cfg(test)]
mod tests;

include!("kg/actions.rs");
include!("kg/core.rs");
include!("kg/view.rs");
