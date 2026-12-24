//! Wave-6 HA-49 — mission board: the fleet home over the coordination DAG.
//!
//! A board partitions work items into three lanes: `running`, `queued` and
//! `needs_you`. The partitioning rule is ordered and total:
//!
//! * an item with `needs_human == true` is always in `needs_you`, whatever
//!   its `state` says — a running item that needs a person is a needs-you
//!   item, not a running one;
//! * otherwise an item whose state is `running` (or the coordination
//!   spelling `in_progress`) is in `running`;
//! * every other item is in `queued`, with its original state preserved in
//!   the output, so no item is ever dropped by an unrecognised state.
//!
//! Because every item lands in exactly one lane, the counts always
//! reconcile: `total == running + queued + needs_you == items.len()`.
//! The `needs_you` lane is present as data on every board — an empty array
//! when nobody is waiting on a person — so the human lane is visible at
//! pick time without probing for a missing key.
//!
//! This is a pure core. It reads no files, opens no sockets and holds no
//! state; items arrive as values and the board leaves as a value. It
//! depends only on `anyhow` and `serde_json`, so it compiles on its own or
//! can be pulled into a test directly with `#[path]`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every board this module emits.
pub const SCHEMA: &str = "mn-mission-board/1";

/// One unit of work on the mission board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkItem {
    /// Stable id of the work item.
    pub id: String,
    /// Lifecycle state, as reported by the caller (for example `running`,
    /// `in_progress`, `pending` or `queued`). Preserved verbatim in output.
    pub state: String,
    /// Whether a person must act before this item can proceed. When true
    /// the item is always partitioned into `needs_you`, regardless of
    /// `state`.
    pub needs_human: bool,
}

/// Render one work item for a board lane.
fn render_item(item: &WorkItem) -> Value {
    json!({
        "id": item.id,
        "state": item.state,
        "needs_human": item.needs_human,
    })
}

/// Partition `items` into the mission-board lanes.
///
/// `needs_human` is checked first and wins over every state: an item that
/// needs a person lands in `needs_you` even while it reports `running`.
/// The returned object always carries all three lanes and a `counts`
/// object whose `total` equals the sum of the lane counts.
pub fn board(items: &[WorkItem]) -> Value {
    let mut running: Vec<Value> = Vec::new();
    let mut queued: Vec<Value> = Vec::new();
    let mut needs_you: Vec<Value> = Vec::new();

    for item in items {
        let state = item.state.trim();
        if item.needs_human {
            needs_you.push(render_item(item));
        } else if state.eq_ignore_ascii_case("running") || state.eq_ignore_ascii_case("in_progress")
        {
            running.push(render_item(item));
        } else {
            queued.push(render_item(item));
        }
    }

    let total = items.len();
    json!({
        "schema": SCHEMA,
        "kind": "mission_board",
        "total": total,
        "counts": {
            "total": total,
            "running": running.len(),
            "queued": queued.len(),
            "needs_you": needs_you.len(),
        },
        "running": running,
        "queued": queued,
        "needs_you": needs_you,
    })
}

fn parse_item(row: &Value, index: usize) -> Result<WorkItem> {
    let id = row
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| anyhow!("mission-board.run items[{index}] needs a non-blank 'id'"))?;
    let state = row
        .get("state")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("mission-board.run items[{index}] needs a 'state' string"))?;
    let needs_human = match row.get("needs_human") {
        None => false,
        Some(value) => value.as_bool().ok_or_else(|| {
            anyhow!("mission-board.run items[{index}] needs a boolean 'needs_human'")
        })?,
    };
    Ok(WorkItem {
        id: id.to_string(),
        state: state.to_string(),
        needs_human,
    })
}

/// Build a mission board from JSON args.
///
/// Args are either a top-level array of items or an object with an `items`
/// array, where each item is `{"id", "state", "needs_human"}`. An object
/// without `items` is an honest empty board, not an error. A present but
/// non-boolean `needs_human`, a blank `id` or a missing `state` is an
/// error rather than a guessed partition.
pub fn run(args: &Value) -> Result<Value> {
    let rows: Vec<Value> = match args {
        Value::Array(rows) => rows.clone(),
        _ => match args.get("items") {
            Some(Value::Array(rows)) => rows.clone(),
            Some(_) => return Err(anyhow!("mission-board.run needs an 'items' array")),
            None => Vec::new(),
        },
    };
    let items: Vec<WorkItem> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| parse_item(row, index))
        .collect::<Result<_>>()?;
    Ok(board(&items))
}
