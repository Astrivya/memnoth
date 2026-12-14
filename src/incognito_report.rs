//! Wave-6 F103 — incognito mode: the report half of the zero-trace proof.
//!
//! An incognito session promises that nothing Memnoth controls is written. A
//! promise is only worth as much as the probe behind it, so the post-session
//! check hands this module one row per surface it inspected: the surface's name
//! and the number of traces left there. A count of zero means the probe found
//! nothing; any positive count means the promise was broken on that surface.
//!
//! Two rules shape the report, both borrowed from the receipt modules beside
//! this one:
//!
//! * **Every surface is named, including the clean ones.** A report that listed
//!   only failures could not show *which* surfaces were checked, and a dropped
//!   row would read as a pass. No sorting, deduplication or coalescing: input
//!   order and duplicates survive into the receipt verbatim.
//! * **Failure is reported, not thrown away.** [`render`] returns a [`Value`],
//!   not a `Result`, so a dirty run is an honest receipt with `ok: false` and
//!   the offending surfaces named in `failing_surfaces`. [`run`] reserves `Err`
//!   for malformed arguments, never for a residue the caller measured.
//!
//! Deliberately pure: no files, no network, no clock and no `crate::` paths, so
//! the module can be included by source path in an integration test before it
//! is declared in `lib.rs`.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-incognito-report/1";

/// Stable status for a run that left no residue on any surface.
pub const STATUS_CLEAN: &str = "clean";
/// Stable status for a run that left residue on at least one surface.
pub const STATUS_RESIDUE: &str = "residue_found";

/// Stable reason code paired with [`STATUS_CLEAN`].
pub const REASON_NO_RESIDUE: &str = "no_residue";
/// Stable reason code paired with [`STATUS_RESIDUE`].
pub const REASON_RESIDUE_PRESENT: &str = "residue_present";

/// Render one post-session probe as an auditable receipt.
///
/// Each `(surface, residue)` pair becomes a row in `surfaces` with its count.
/// `ok` is true only when *every* count is zero; a positive count marks the run
/// `failed`, adds the surface to `failing_surfaces`, and is summed into
/// `residue_total`. The reason always names the surfaces that leaked (or says
/// plainly that none did), so a reader never has to infer failure from absence.
pub fn render(surface_residue: &[(String, usize)]) -> Value {
    let surfaces: Vec<Value> = surface_residue
        .iter()
        .map(|(surface, residue)| json!({ "surface": surface, "residue": residue }))
        .collect();
    let failing: Vec<&str> = surface_residue
        .iter()
        .filter(|(_, residue)| *residue > 0)
        .map(|(surface, _)| surface.as_str())
        .collect();
    let residue_total = surface_residue
        .iter()
        .fold(0usize, |total, (_, residue)| total.saturating_add(*residue));
    let ok = failing.is_empty();
    let reason = if ok {
        format!(
            "incognito run left no residue on {} checked surface(s)",
            surface_residue.len()
        )
    } else {
        format!("incognito run left residue on: {}", failing.join(", "))
    };

    json!({
        "schema": SCHEMA,
        "status": if ok { STATUS_CLEAN } else { STATUS_RESIDUE },
        "ok": ok,
        "failed": !ok,
        "reason_code": if ok { REASON_NO_RESIDUE } else { REASON_RESIDUE_PRESENT },
        "reason": reason,
        "surfaces_checked": surface_residue.len(),
        "residue_total": residue_total,
        "failing_surfaces": failing,
        "surfaces": surfaces,
    })
}

/// CLI-shaped entry point: read the probed surfaces from a JSON object and
/// return their receipt.
///
/// Accepted shapes are `{"surfaces": [["session", 0], ...]}`,
/// `{"surfaces": [{"surface": "session", "residue": 0}, ...]}`, a bare array of
/// either kind, and the alias key `surface_residue`. The `surfaces` key must be
/// present (an empty array is a valid "nothing was probed" report): a caller
/// that forgot to record its surfaces must not produce a clean receipt by
/// accident. Residues must be non-negative integers.
///
/// A dirty probe is still returned as `Ok(receipt)` — the receipt *is* the
/// failure signal. `Err` means the arguments could not be read at all.
pub fn run(args: &Value) -> Result<Value> {
    Ok(render(&surfaces_from_args(args)?))
}

/// Decode the surface/residue rows from a CLI argument document.
fn surfaces_from_args(args: &Value) -> Result<Vec<(String, usize)>> {
    let rows = args
        .get("surfaces")
        .or_else(|| args.get("surface_residue"))
        .or_else(|| args.is_array().then_some(args))
        .ok_or_else(|| anyhow!("missing 'surfaces' array of surface/residue pairs"))?;
    let entries = rows
        .as_array()
        .ok_or_else(|| anyhow!("'surfaces' must be an array"))?;
    entries.iter().map(surface_from_entry).collect()
}

/// Decode one row, either `["name", count]` or `{"surface": "name", "residue": count}`.
fn surface_from_entry(entry: &Value) -> Result<(String, usize)> {
    if let Some(pair) = entry.as_array() {
        if pair.len() != 2 {
            bail!(
                "a surface pair must have exactly two elements, got {}",
                pair.len()
            );
        }
        let surface = pair[0]
            .as_str()
            .ok_or_else(|| anyhow!("surface name must be a string"))?;
        let residue = residue_from(&pair[1])?;
        return Ok((surface.to_string(), residue));
    }

    let object = entry
        .as_object()
        .ok_or_else(|| anyhow!("a surface must be a pair or an object"))?;
    let surface = object
        .get("surface")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("surface.name must be a string"))?;
    let residue_value = object
        .get("residue")
        .or_else(|| object.get("count"))
        .ok_or_else(|| anyhow!("surface.residue is required"))?;
    Ok((surface.to_string(), residue_from(residue_value)?))
}

/// Read a residue count: a non-negative integer that fits this platform.
fn residue_from(value: &Value) -> Result<usize> {
    let count = value
        .as_u64()
        .ok_or_else(|| anyhow!("residue must be a non-negative integer"))?;
    usize::try_from(count).map_err(|_| anyhow!("residue {count} is too large for this platform"))
}
