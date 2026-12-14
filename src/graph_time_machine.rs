//! Wave-6 F17 — graph time machine: as-of snapshot lookup.
//!
//! A time machine answers one question: what did the graph look like at a
//! given moment? Given a set of timestamped snapshots, [`query`] returns the
//! most recent snapshot taken at or before the requested time (the greatest
//! `at_ms <= at`). When every snapshot is still in the future relative to the
//! request, there is no as-of state and [`query`] returns `None` rather than
//! inventing one.
//!
//! This module is pure: no files, no network, no clock read. Time enters only
//! as the `at_ms` values carried by the snapshots and the request, so the
//! result is fully determined by its inputs.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-graph-time-machine/1";

/// One timestamped graph state.
///
/// `at_ms` is the snapshot time in milliseconds. `state` is the graph's
/// key-value content at that moment; entries are kept in a [`BTreeMap`] so
/// iteration order is deterministic.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Snapshot {
    /// Snapshot time, in milliseconds.
    pub at_ms: u64,
    /// Graph state at `at_ms`.
    pub state: BTreeMap<String, String>,
}

/// Return the as-of snapshot for `at_ms`: the snapshot with the greatest
/// `at_ms` that is still `<= at_ms`.
///
/// The slice need not be sorted. When several snapshots share the winning
/// timestamp, the last one in the slice wins, matching the "latest record
/// for a time" reading. Returns `None` when `snaps` is empty or every
/// snapshot is after `at_ms`.
pub fn query(snaps: &[Snapshot], at_ms: u64) -> Option<Snapshot> {
    snaps
        .iter()
        .filter(|snapshot| snapshot.at_ms <= at_ms)
        .max_by_key(|snapshot| snapshot.at_ms)
        .cloned()
}

/// CLI-shaped entry point: read `at_ms` and `snapshots` from a JSON object,
/// run the as-of lookup, and return a receipt.
///
/// Input shape:
///
/// ```json
/// {
///   "at_ms": 1500,
///   "snapshots": [
///     {"at_ms": 1000, "state": {"node:a": "present"}},
///     {"at_ms": 2000, "state": {"node:a": "renamed"}}
///   ]
/// }
/// ```
///
/// The receipt always carries `schema`, the requested `at_ms`, a `found`
/// flag, the winning `snapshot_at_ms` (null when none qualifies) and the
/// winning `state` (an empty object when none qualifies). A query before the
/// first snapshot is a successful `found: false` receipt, not an error;
/// malformed input (a missing `at_ms`, a non-array `snapshots`, or a
/// non-string state value) is an error with no receipt.
pub fn run(args: &Value) -> Result<Value> {
    let at_ms = args
        .get("at_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'at_ms' non-negative integer"))?;
    let snapshots = parse_snapshots(args)?;
    let found = query(&snapshots, at_ms);
    let (found_flag, snapshot_at_ms, state) = match &found {
        Some(snapshot) => (true, json!(snapshot.at_ms), snapshot.state.clone()),
        None => (false, Value::Null, BTreeMap::new()),
    };
    Ok(json!({
        "schema": SCHEMA,
        "found": found_flag,
        "at_ms": at_ms,
        "snapshot_at_ms": snapshot_at_ms,
        "state": state,
    }))
}

fn parse_snapshots(args: &Value) -> Result<Vec<Snapshot>> {
    let raw = args
        .get("snapshots")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'snapshots' array"))?;
    let mut snapshots = Vec::with_capacity(raw.len());
    for (index, entry) in raw.iter().enumerate() {
        let entry_at_ms = entry
            .get("at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("snapshot {index} is missing 'at_ms' non-negative integer"))?;
        let state = match entry.get("state") {
            None => BTreeMap::new(),
            Some(value) => parse_state(value, index)?,
        };
        snapshots.push(Snapshot {
            at_ms: entry_at_ms,
            state,
        });
    }
    Ok(snapshots)
}

fn parse_state(value: &Value, index: usize) -> Result<BTreeMap<String, String>> {
    let object = value
        .as_object()
        .ok_or_else(|| anyhow!("snapshot {index} 'state' must be an object"))?;
    let mut state = BTreeMap::new();
    for (key, entry_value) in object {
        let Some(text) = entry_value.as_str() else {
            bail!("snapshot {index} state value for '{key}' must be a string");
        };
        state.insert(key.clone(), text.to_string());
    }
    Ok(state)
}
