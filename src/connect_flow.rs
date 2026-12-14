//! Wave-6 MC-15 mcps connect-flow state machine core: pick hosts, dry-run
//! preview, write, probe, then a per-host receipt.
//!
//! This module does no I/O. It spawns no process, opens no socket, reads no
//! config, and reads no clock. A caller advances each host through the
//! stages — a dry-run preview of what would be written, the write itself,
//! then a probe of the written entry — and hands the resulting [`Step`]s to
//! [`run`], which renders the receipt as a pure function of those steps.
//!
//! Two rules, both load-bearing:
//!
//! * **Unverified is never shown green.** [`green`] is true only when a
//!   step was previewed, written *and* probed successfully. A host that
//!   was previewed and written but not yet probed reports `green: false`:
//!   the write happened, but nothing has verified it, so the receipt must
//!   not dress it up as done.
//! * **Rollback only after a write.** [`rollback`] is true only when a
//!   step was written — that is the only point at which a prior entry was
//!   overwritten and restoring it is owed. Before the write there is
//!   nothing to restore, and [`rollback`] says so instead of pretending a
//!   restore happened.
//!
//! An empty step list is honest: [`run`] reports `empty` with a green
//! count of zero rather than a clean-looking success with nothing behind
//! it.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt tag emitted by [`run`].
pub const RECEIPT_SCHEMA: &str = "mn-connect-flow/1";

/// One host's progress through the connect flow: picked, previewed by a
/// dry run, written, and probed.
///
/// The flags are a snapshot of stages completed, in flow order. They do
/// not imply each other — written does not entail previewed, and probed
/// does not entail written — which is exactly why [`green`] checks all
/// three rather than trusting any one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub host: String,
    pub previewed: bool,
    pub written: bool,
    pub probed_ok: bool,
}

/// Whether a step may be shown green: only when it was previewed, written
/// and probed successfully.
///
/// Every other combination — previewed but unwritten, written but
/// unprobed, probed but never previewed — is `false`. Unverified never
/// renders green.
pub fn green(s: &Step) -> bool {
    s.previewed && s.written && s.probed_ok
}

/// Whether rolling a step back restores a prior entry: only when the step
/// was written.
///
/// A write overwrites the host's prior entry, so a written step carries
/// the obligation to put that prior entry back if the flow is undone. A
/// step that was never written changed nothing on the host, so there is
/// nothing to restore and this returns `false` however far its preview or
/// probe got. The restore itself is the caller's write of the prior entry
/// it captured before this flow wrote; this module does no I/O and only
/// states whether that restore is owed.
pub fn rollback(s: &Step) -> bool {
    s.written
}

/// Parse caller-supplied steps from a JSON object.
///
/// Every flag defaults to `false` — a missing `previewed`, `written` or
/// `probed_ok` is never read as a completed stage, so an underspecified
/// step cannot come out green by accident. Steps with a missing or blank
/// `host` are skipped: there is no host for the receipt row to name.
fn steps_from(args: &Value) -> Result<Vec<Step>> {
    if !args.is_object() {
        bail!("connect flow args must be a JSON object");
    }
    let Some(raw) = args.get("steps") else {
        return Ok(Vec::new());
    };
    let Some(array) = raw.as_array() else {
        bail!("connect flow steps must be an array");
    };
    let steps = array
        .iter()
        .filter_map(|item| {
            let host = item.get("host")?.as_str()?.trim().to_string();
            if host.is_empty() {
                return None;
            }
            Some(Step {
                host,
                previewed: item
                    .get("previewed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                written: item
                    .get("written")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                probed_ok: item
                    .get("probed_ok")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect();
    Ok(steps)
}

/// Assemble a connect-flow receipt from caller-supplied steps. Pure and
/// offline.
///
/// `args` is a JSON object with one optional key:
///
/// * `steps` — array of `{host, previewed, written, probed_ok}` objects
///   (default empty), one per picked host.
///
/// The receipt carries one row per host with its stage flags, its `green`
/// verdict from [`green`] and its `rollback` eligibility from
/// [`rollback`], plus the total `green_count`. A host is green in its row
/// only when all three stages completed, and a row offers rollback only
/// when the host was actually written. It contains no clock field: two
/// calls with the same args are identical.
pub fn run(args: &Value) -> Result<Value> {
    let steps = steps_from(args)?;
    let rows: Vec<Value> = steps
        .iter()
        .map(|step| {
            json!({
                "host": step.host,
                "previewed": step.previewed,
                "written": step.written,
                "probed_ok": step.probed_ok,
                "green": green(step),
                "rollback": rollback(step),
            })
        })
        .collect();
    let green_count = steps.iter().filter(|step| green(step)).count();
    let rollback_count = steps.iter().filter(|step| rollback(step)).count();
    let empty = steps.is_empty();

    Ok(json!({
        "schema": RECEIPT_SCHEMA,
        "offline": true,
        "deterministic": true,
        "status": if empty {
            "empty"
        } else if green_count == steps.len() {
            "complete"
        } else {
            "partial"
        },
        "empty": empty,
        "row_count": steps.len(),
        "green_count": green_count,
        "rollback_count": rollback_count,
        "rows": rows,
        "note": if empty {
            "No hosts supplied: nothing was previewed, written or probed, and no host is shown green."
        } else {
            "A host is green only when previewed, written and probed; rollback is offered only after a write, where a prior entry can be restored."
        },
    }))
}
