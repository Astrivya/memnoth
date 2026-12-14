//! Wave-6 F125 — team completeness pack core: a trim receipt per surface, and
//! conflicts that preserve both sides.
//!
//! A team pack ships on many surfaces, and each one trims what it shows to a
//! given viewer. Completeness is therefore a per-surface claim, never a
//! pack-wide impression: every surface carries a receipt stating how many
//! items it `shown`, how many it `trimmed` (withheld), and the denominator
//! those two counts partition — `offered == shown + trimmed`, named
//! `denominator` in the receipt. [`report`] aggregates one record per surface
//! (repeated records for the same surface are summed, in first-seen order),
//! emits one receipt row per surface, and totals the rows beside a
//! `reconciles` check over all of them. An empty report is honest rather than
//! complete: `empty: true`, `complete: false`, every total zero, and a note
//! saying completeness is not claimed.
//!
//! When two sides disagree, the answer is never last-write-wins.
//! [`conflict`] takes no timestamp and no arrival order, preserves both sides
//! verbatim in `sides`, and leaves `winner` and `current` null with
//! `resolution: "preserved"` — so reversing the arguments cannot crown the
//! other side, and a disagreement needs review (when the sides differ)
//! instead of silently keeping whichever value arrived last.
//!
//! Pure core only: no I/O, no clock, no network. A CLI-shaped caller reads a
//! JSON object through [`run`] and gets the same receipt back.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-team-completeness/1";

/// One surface's trim record: what it showed and what it withheld.
///
/// `offered` (the denominator) is derived as `shown + trimmed`, never stored,
/// so a record cannot disagree with its own receipt by construction.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SurfaceRec {
    /// Surface name, e.g. `cli`, `tui` or `docs`. Blank names do not
    /// reconcile in [`report`]; [`run`] refuses them outright.
    pub surface: String,
    /// Items this surface showed.
    pub shown: usize,
    /// Items this surface trimmed (withheld).
    pub trimmed: usize,
}

impl SurfaceRec {
    /// Items considered by this surface: the denominator
    /// `shown + trimmed` (saturating, so [`report`] stays total).
    pub fn offered(&self) -> usize {
        self.shown.saturating_add(self.trimmed)
    }
}

/// Sum repeated records for the same surface into one record per surface,
/// keeping first-seen surface order. Totals are unchanged by the grouping.
fn aggregate(recs: &[SurfaceRec]) -> Vec<SurfaceRec> {
    let mut surfaces: Vec<SurfaceRec> = Vec::new();
    for rec in recs {
        match surfaces.iter_mut().find(|row| row.surface == rec.surface) {
            Some(row) => {
                row.shown = row.shown.saturating_add(rec.shown);
                row.trimmed = row.trimmed.saturating_add(rec.trimmed);
            }
            None => surfaces.push(rec.clone()),
        }
    }
    surfaces
}

/// Build the completeness report for `recs`: one trim receipt per surface,
/// each stating `shown`, `trimmed`, `offered` and its `denominator`
/// (`offered == shown + trimmed`), plus totals that reconcile the same way.
///
/// `reconciles` is true only when every surface is named and its counts
/// partition its denominator; `complete` additionally requires at least one
/// surface, so [`report`] of an empty slice — `complete: false`, totals all
/// zero, denominator zero — never claims a completeness it cannot show.
pub fn report(recs: &[SurfaceRec]) -> Value {
    let surfaces = aggregate(recs);
    let mut rows: Vec<Value> = Vec::with_capacity(surfaces.len());
    let mut total_shown = 0usize;
    let mut total_trimmed = 0usize;
    let mut reconciles = true;
    for rec in &surfaces {
        let offered = rec.offered();
        let named = !rec.surface.trim().is_empty();
        reconciles &= named && offered == rec.shown.saturating_add(rec.trimmed);
        total_shown = total_shown.saturating_add(rec.shown);
        total_trimmed = total_trimmed.saturating_add(rec.trimmed);
        rows.push(json!({
            "surface": rec.surface,
            "shown": rec.shown,
            "trimmed": rec.trimmed,
            "offered": offered,
            "denominator": offered,
            "reconciles": named,
        }));
    }
    let total_offered = total_shown.saturating_add(total_trimmed);
    let empty = surfaces.is_empty();
    json!({
        "schema": SCHEMA,
        "complete": !empty && reconciles,
        "empty": empty,
        "reconciles": reconciles,
        "surfaces": rows,
        "totals": {
            "surfaces": surfaces.len(),
            "shown": total_shown,
            "trimmed": total_trimmed,
            "offered": total_offered,
            "denominator": total_offered,
        },
        "shown": total_shown,
        "trimmed": total_trimmed,
        "offered": total_offered,
        "denominator": total_offered,
        "note": if empty {
            "no surfaces reported; completeness is not claimed"
        } else {
            "every surface carries a trim receipt; offered = shown + trimmed per surface and in total"
        },
    })
}

/// Record a disagreement between two sides, preserving both.
///
/// Neither side is picked: there is no `winner` and no `current` (both null),
/// no timestamp is consulted or emitted, and `sides` carries `a` and `b`
/// verbatim in argument order — reversing the arguments reverses only the
/// listing, never the outcome. `resolution` is `"preserved"`; `needs_review`
/// is true exactly when the sides differ, so an identical pair is recorded
/// without inventing a dispute.
pub fn conflict(a: &str, b: &str) -> Value {
    json!({
        "schema": SCHEMA,
        "conflict": true,
        "distinct": a != b,
        "sides": [a, b],
        "winner": null,
        "current": null,
        "resolution": "preserved",
        "needs_review": a != b,
        "rule": "both sides are preserved; neither timestamp nor arrival order selects a winner (never last-write-wins)",
    })
}

/// CLI-shaped entry point.
///
/// * Report: `{"surfaces": [{"surface": "...", "shown": n, "trimmed": n}]}`
///   (an `action: "report"` tag is accepted, as is a bare top-level array of
///   records). An empty object, an empty array or an empty `surfaces` list
///   yields the honest empty report instead of an error.
/// * Conflict: `{"conflict": {"a": "...", "b": "..."}}`, a flat
///   `{"a": "...", "b": "..."}` pair, or `left`/`right` spellings, optionally
///   tagged `action: "conflict"`.
///
/// Malformed input is an error: a record needs a non-blank `surface` string
/// and non-negative integer `shown`/`trimmed` counts — a missing count is
/// never assumed to be zero.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(records) = args.as_array() {
        return Ok(report(&parse_records(records)?));
    }
    let object = args
        .as_object()
        .ok_or_else(|| anyhow!("team-completeness arguments must be a JSON object or array"))?;
    if let Some(pair) = args.get("conflict").filter(|value| value.is_object()) {
        let (a, b) = parse_pair(pair)?;
        return Ok(conflict(&a, &b));
    }
    let action = args.get("action").and_then(Value::as_str);
    let names_pair = ["a", "b", "left", "right"]
        .iter()
        .any(|key| object.contains_key(*key));
    if action == Some("conflict") || names_pair {
        let (a, b) = parse_pair(args)?;
        return Ok(conflict(&a, &b));
    }
    if let Some(action) = action.filter(|name| *name != "report") {
        bail!("unknown team-completeness action '{action}'");
    }
    match args.get("surfaces").or_else(|| args.get("records")) {
        Some(Value::Array(records)) => Ok(report(&parse_records(records)?)),
        Some(_) => bail!("'surfaces' must be an array of surface records"),
        None if object.is_empty() => Ok(report(&[])),
        None => bail!("missing 'surfaces' array of surface records"),
    }
}

fn parse_records(records: &[Value]) -> Result<Vec<SurfaceRec>> {
    let mut parsed = Vec::with_capacity(records.len());
    for (index, record) in records.iter().enumerate() {
        let surface = record
            .get("surface")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| anyhow!("surface record {index} needs a non-blank 'surface' string"))?;
        parsed.push(SurfaceRec {
            surface: surface.to_string(),
            shown: count(record, "shown")?,
            trimmed: count(record, "trimmed")?,
        });
    }
    Ok(parsed)
}

fn parse_pair(args: &Value) -> Result<(String, String)> {
    let side = |keys: &[&str]| -> Result<String> {
        for key in keys {
            if let Some(value) = args.get(*key) {
                return value
                    .as_str()
                    .map(str::to_string)
                    .ok_or_else(|| anyhow!("'{key}' must be a string"));
            }
        }
        Err(anyhow!(
            "conflict needs both side strings (a/b or left/right)"
        ))
    };
    Ok((side(&["a", "left"])?, side(&["b", "right"])?))
}

fn count(v: &Value, key: &str) -> Result<usize> {
    let n = v
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing '{key}' non-negative integer count"))?;
    usize::try_from(n).map_err(|_| anyhow!("'{key}' count {n} exceeds this platform's usize"))
}
