//! Wave-6 HA-19 — one delegator behind every delegation door.
//!
//! A model-side delegate call, the TUI `/delegate` command and a headless
//! caller are three doors into the same act: handing work to a subagent
//! through the session. This core keeps them on one path. [`delegator`]
//! resolves each known door to the same delegator id, `session`, and refuses
//! every other door, so no caller can grow a second delegation path.
//!
//! Memory writes follow the matching rule: a delegated agent may persist
//! memory only by committing a slice. [`slice_only`] is true only for
//! `commit_slice`; any direct write is refused by [`run`].
//!
//! The module is self-contained — it depends only on `anyhow` and
//! `serde_json` and names no other module — so it can be compiled on its own
//! or pulled into a test directly with `#[path]`. There is no I/O, no clock
//! and no model work here.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// The single delegator every known door resolves to.
pub const DELEGATOR: &str = "session";

/// The known delegation doors: model delegate, TUI `/delegate`, headless.
pub const DOORS: [&str; 3] = ["model", "tui", "headless"];

/// The only write kind allowed to persist delegated memory.
pub const SLICE_WRITE: &str = "commit_slice";

/// Resolve a delegation door to its delegator id.
///
/// The three known doors — `model`, `tui` and `headless` — all return the
/// same [`DELEGATOR`] id, `session`. Any other door returns `None`: there is
/// no second delegator and no fallback path.
pub fn delegator(door: &str) -> Option<&'static str> {
    match door {
        "model" | "tui" | "headless" => Some(DELEGATOR),
        _ => None,
    }
}

/// Whether `write` may persist delegated memory.
///
/// Only `commit_slice` may; every direct write returns `false`.
pub fn slice_only(write: &str) -> bool {
    write == SLICE_WRITE
}

/// Resolve one delegation request into a receipt.
///
/// Args are an object with a `door` string naming one of [`DOORS`] and an
/// optional `write` string. An unknown door is refused, as is any `write`
/// other than `commit_slice`. The receipt names the door, the one
/// `delegator` it resolved through, the requested `write` (or `null`) and
/// whether that write is slice-only.
pub fn run(args: &Value) -> Result<Value> {
    let door = args
        .get("door")
        .and_then(Value::as_str)
        .filter(|door| !door.is_empty())
        .ok_or_else(|| anyhow::anyhow!("args must carry a non-empty door"))?;

    let delegator =
        delegator(door).ok_or_else(|| anyhow::anyhow!("unknown delegation door: {door}"))?;

    let write = match args.get("write") {
        None | Some(Value::Null) => None,
        Some(Value::String(write)) => Some(write.as_str()),
        Some(_) => bail!("write must be a string"),
    };

    if let Some(write) = write {
        if !slice_only(write) {
            bail!("direct write refused: delegated memory is slice-only via {SLICE_WRITE}");
        }
    }

    Ok(json!({
        "kind": "delegation_doors",
        "door": door,
        "delegator": delegator,
        "write": write,
        "slice_only": write.is_some_and(slice_only),
        "doors": DOORS,
    }))
}
