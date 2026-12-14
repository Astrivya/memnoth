//! Wave-6 MC-42 — migration provenance core: a migration that keeps its receipts.
//!
//! This is a pure, draft-only core. It answers one narrow question: given the
//! records a migration offers, which of them could be carried forward with
//! their provenance intact — every `id`, `origin` and `at_ms` copied verbatim,
//! never reminted, restamped or rewritten — and which could not? It performs
//! no I/O, reads no clock and writes no store; wiring it to any caller is a
//! later step, and nothing here is wired to a dispatcher yet.
//!
//! The module is self-contained — it depends only on `anyhow` and `serde_json`
//! and names no other module — so it can be compiled on its own or pulled into
//! a test directly with `#[path]`.
//!
//! # Provenance rules
//!
//! * A [`Rec`] is one offered record: `id` names it, `origin` says where it
//!   came from, and `at_ms` is its source timestamp in milliseconds.
//! * A record is preserved only when both `id` and `origin` are non-empty.
//!   Preserved records are emitted verbatim — the same `id`, `origin` and
//!   `at_ms`, in input order. No new identifiers are minted and no timestamp
//!   is replaced with the time of the migration.
//! * A record with an empty `id` or an empty `origin` is not preserved. It is
//!   named in `dropped` and described in `dropped_details` (with its fields
//!   verbatim and which field was missing), so a loss is visible rather than
//!   silently absorbed.
//! * `provenance_preserved` is `true` only when at least one record was
//!   offered and every offered record was preserved. Empty input claims no
//!   preservation: an empty migration preserved nothing.
//! * The receipt always reconciles: `record_count` equals
//!   `preserved_count` plus `dropped_count`.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// One record offered to a migration, with its source provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rec {
    /// Source identifier for this record. Copied verbatim when preserved.
    pub id: String,
    /// Where this record came from. Copied verbatim when preserved.
    pub origin: String,
    /// Source timestamp in milliseconds. Copied verbatim when preserved.
    pub at_ms: u64,
}

/// Whether a record's provenance is complete enough to carry forward.
fn is_preserved(rec: &Rec) -> bool {
    !rec.id.is_empty() && !rec.origin.is_empty()
}

/// The name under which a dropped record is reported: its `id` when it has
/// one, otherwise a marker saying the identifier itself was missing.
fn dropped_name(rec: &Rec) -> String {
    if rec.id.is_empty() {
        "<missing-id>".to_string()
    } else {
        rec.id.clone()
    }
}

/// Which provenance field a record is missing, for `dropped_details`.
fn missing_field(rec: &Rec) -> &'static str {
    match (rec.id.is_empty(), rec.origin.is_empty()) {
        (true, true) => "id+origin",
        (true, false) => "id",
        (false, true) => "origin",
        (false, false) => "",
    }
}

/// Migrate records, preserving the provenance of every record that has any.
///
/// Returns a receipt object with `kind` (`migration_provenance`), the counts
/// (`record_count`, `preserved_count`, `dropped_count`), the preserved
/// `records` verbatim and in input order, the `dropped` ids plus
/// `dropped_details` for each, a `reconciles` flag (preserved plus dropped
/// equals offered), and `provenance_preserved` — `true` only when at least
/// one record was offered and every one of them was preserved.
pub fn migrate(recs: &[Rec]) -> Value {
    let mut records = Vec::with_capacity(recs.len());
    let mut dropped = Vec::new();
    let mut dropped_details = Vec::new();

    for rec in recs {
        if is_preserved(rec) {
            records.push(json!({
                "id": rec.id.clone(),
                "origin": rec.origin.clone(),
                "at_ms": rec.at_ms,
            }));
        } else {
            dropped.push(dropped_name(rec));
            dropped_details.push(json!({
                "id": dropped_name(rec),
                "origin": rec.origin.clone(),
                "at_ms": rec.at_ms,
                "missing": missing_field(rec),
            }));
        }
    }

    let preserved_count = records.len();
    let dropped_count = dropped.len();
    let provenance_preserved =
        !recs.is_empty() && dropped_count == 0 && preserved_count == recs.len();

    json!({
        "kind": "migration_provenance",
        "record_count": recs.len(),
        "preserved_count": preserved_count,
        "dropped_count": dropped_count,
        "records": records,
        "dropped": dropped,
        "dropped_details": dropped_details,
        "reconciles": preserved_count + dropped_count == recs.len(),
        "provenance_preserved": provenance_preserved,
    })
}

/// Parse the `records` array of an args value into offered records.
///
/// Args must be an object with a `records` array. Each record is an object
/// with a non-negative integer `at_ms` and string `id` / `origin` fields. A
/// missing or empty `id` or `origin` is not refused here: it parses to an
/// empty field and [`migrate`] flags that record as dropped, so the loss is
/// named in the receipt instead of hiding behind an error. A missing or
/// mistyped `at_ms`, a mistyped `id`/`origin`, or a non-array `records`
/// refuses the whole receipt.
fn parse_recs(args: &Value) -> Result<Vec<Rec>> {
    let raw = args
        .get("records")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("args must carry a records array"))?;

    let mut recs = Vec::with_capacity(raw.len());
    for (index, item) in raw.iter().enumerate() {
        if !item.is_object() {
            bail!("record {index} must be an object");
        }

        let id = match item.get("id") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(id)) => id.clone(),
            _ => bail!("record {index} id must be a string"),
        };

        let origin = match item.get("origin") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(origin)) => origin.clone(),
            _ => bail!("record {index} origin must be a string"),
        };

        let at_ms = item
            .get("at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow::anyhow!("record {index} needs a non-negative at_ms"))?;

        recs.push(Rec { id, origin, at_ms });
    }
    Ok(recs)
}

/// Build a migration provenance receipt from JSON args.
///
/// Args are the object described by [`parse_recs`]; the receipt is exactly
/// the [`migrate`] receipt for the parsed records. Pure and draft-only: no
/// I/O, no clock and no store write happens on this path.
pub fn run(args: &Value) -> Result<Value> {
    let recs = parse_recs(args)?;
    Ok(migrate(&recs))
}
