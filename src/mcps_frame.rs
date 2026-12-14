//! Wave-6 MC-13 mcps overlay frame logic: the first frame before any probe, and
//! the picker write set.
//!
//! This module does no I/O. It spawns no process, opens no socket, reads no
//! config, and reads no clock. A caller supplies picker rows (host name,
//! checkbox state, whether that host has been probed yet) and this module
//! renders the first frame and computes the write set as pure functions of
//! those rows.
//!
//! Two rules, both load-bearing:
//!
//! * **The first frame never waits for a probe.** [`first_frame`] renders
//!   each row's checkbox state — which is known cheaply, from config — the
//!   moment the picker opens. It never reads [`Row::probed`] and never shows
//!   a probe result, so a slow or hung probe cannot blank the picker. Probe
//!   detail, when it arrives, belongs to a later frame.
//! * **The picker writes only checked hosts.** [`write_targets`] returns
//!   exactly the checked rows: a probed-but-unchecked host is never written,
//!   and a checked-but-not-yet-probed host still is, because the person's
//!   checkbox is the intent and a pending probe must not veto it.
//!
//! An empty picker is honest: [`first_frame`] says `no hosts detected`
//! instead of drawing a blank frame, and [`run`] reports `empty` rather
//! than a clean-looking success with nothing behind it.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt tag emitted by [`run`].
pub const RECEIPT_SCHEMA: &str = "mn-mcps-frame/1";

/// The single line [`first_frame`] renders when there is nothing to show:
/// the absence is named, never a blank picker.
pub const EMPTY_FRAME_LINE: &str = "no hosts detected";

/// One picker row: a host, its checkbox, and whether a probe has run for it.
///
/// `probed` is carried so callers can hand probe state through the same
/// rows, but the functions in this module deliberately ignore it — the
/// first frame must not wait for it and the write set must not require it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub host: String,
    pub checked: bool,
    pub probed: bool,
}

/// Render the picker's first frame: one `[x] host` / `[ ] host` line per
/// row, in the caller's order.
///
/// No probe data of any kind appears here — not a result, not a pending
/// marker — and flipping [`Row::probed`] on any row changes nothing, so the
/// frame is identical whether or not probes have run. Blank host names are
/// skipped: there is nothing to show or check. With no rows to show, the
/// frame is the single honest [`EMPTY_FRAME_LINE`].
pub fn first_frame(rows: &[Row]) -> Vec<String> {
    let lines: Vec<String> = rows
        .iter()
        .filter_map(|row| {
            let host = row.host.trim();
            if host.is_empty() {
                return None;
            }
            let mark = if row.checked { "x" } else { " " };
            Some(format!("[{mark}] {host}"))
        })
        .collect();
    if lines.is_empty() {
        vec![EMPTY_FRAME_LINE.to_string()]
    } else {
        lines
    }
}

/// The hosts a picker confirm writes to: exactly the checked rows, in the
/// caller's order, trimmed and de-duplicated.
///
/// Unchecked hosts are never returned, however the probe went; checked
/// hosts are returned whether or not they have been probed yet. Blank host
/// names are never a write target.
pub fn write_targets(rows: &[Row]) -> Vec<String> {
    let mut targets: Vec<String> = Vec::new();
    for row in rows.iter().filter(|row| row.checked) {
        let host = row.host.trim();
        if !host.is_empty() && !targets.iter().any(|target| target == host) {
            targets.push(host.to_string());
        }
    }
    targets
}

/// Parse caller-supplied rows from a JSON object.
///
/// `checked` defaults to `false` — a missing flag is never read as consent
/// to write — and `probed` defaults to `false`. Rows with a missing or
/// blank `host` are skipped: they cannot be shown or written to.
fn rows_from(args: &Value) -> Result<Vec<Row>> {
    if !args.is_object() {
        bail!("mcps frame args must be a JSON object");
    }
    let Some(raw) = args.get("rows") else {
        return Ok(Vec::new());
    };
    let Some(array) = raw.as_array() else {
        bail!("mcps frame rows must be an array");
    };
    let rows = array
        .iter()
        .filter_map(|item| {
            let host = item.get("host")?.as_str()?.trim().to_string();
            if host.is_empty() {
                return None;
            }
            Some(Row {
                host,
                checked: item
                    .get("checked")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                probed: item.get("probed").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    Ok(rows)
}

/// Assemble a frame receipt from caller-supplied picker rows. Pure and
/// offline.
///
/// `args` is a JSON object with one optional key:
///
/// * `rows` — array of `{host, checked, probed}` objects (default empty).
///
/// The receipt carries the first frame and the write set computed from
/// exactly those rows. It contains no clock field and no probe result:
/// two calls with the same args are identical, and the frame in the
/// receipt is the frame that could have been drawn before any probe ran.
pub fn run(args: &Value) -> Result<Value> {
    let rows = rows_from(args)?;
    let targets = write_targets(&rows);
    let checked_count = rows.iter().filter(|row| row.checked).count();
    let empty = rows.is_empty();

    Ok(json!({
        "schema": RECEIPT_SCHEMA,
        "offline": true,
        "deterministic": true,
        "status": if empty { "empty" } else { "shown" },
        "empty": empty,
        "row_count": rows.len(),
        "checked_count": checked_count,
        "first_frame": first_frame(&rows),
        "write_targets": targets,
        "note": if empty {
            "No hosts supplied: the frame names the absence instead of showing an empty picker, and nothing is written."
        } else {
            "First frame shows checkbox state only — it never waits for a probe result; writes go only to checked hosts."
        },
    }))
}
