//! Wave-6 HA-45 — Generic import round-trip checker.
//!
//! A dry-run import receipt is checked by comparing the record ids present
//! before the import with the ids present after it. The comparison is over
//! id multisets, so a duplicated id counts as many times as it appears.
//! The round trip is lossless only when the two multisets are equal: every
//! id before the import is still present afterwards, with the same
//! multiplicity, and no new id appeared.
//!
//! When the multisets differ, the loss is named rather than summarized
//! away. Ids present before but short afterwards are reported in
//! `lost_ids`, ids present afterwards but not before are reported in
//! `added_ids`, and a repeated id is named once per missing or extra
//! occurrence. The counts always reconcile, with or without loss:
//! `before_count` equals `retained_count` plus `lost_count`, and
//! `after_count` equals `retained_count` plus `added_count`.
//!
//! The item kind is caller-supplied data only. A caller may label a check
//! with a kind such as `"rules"`, `"memories"`, or `"config"`; the label is
//! echoed in the receipt verbatim and never changes how ids are compared,
//! so one checker serves every kind.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-import-roundtrip/1";

/// One record in a before/after snapshot. Only the id is compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rec {
    /// The record identifier, exactly as supplied by the caller.
    pub id: String,
}

impl Rec {
    /// Build a record from an id.
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

/// Compare two id snapshots and return the round-trip receipt.
///
/// `lossless` is true only when the id multisets are equal. Otherwise the
/// differing ids are named in `lost_ids` and `added_ids`, sorted, with a
/// repeated id repeated once per missing or extra occurrence. The counts
/// reconcile in every receipt: `before_count == retained_count +
/// lost_count` and `after_count == retained_count + added_count`.
pub fn roundtrip(before: &[Rec], after: &[Rec]) -> Value {
    let before_counts = id_counts(before);
    let after_counts = id_counts(after);

    let mut retained_count = 0usize;
    let mut lost_ids: Vec<String> = Vec::new();
    let mut added_ids: Vec<String> = Vec::new();

    for (id, before_total) in &before_counts {
        let after_total = after_counts.get(id).copied().unwrap_or(0);
        retained_count += (*before_total).min(after_total);
        for _ in after_total..*before_total {
            lost_ids.push(id.clone());
        }
    }
    for (id, after_total) in &after_counts {
        let before_total = before_counts.get(id).copied().unwrap_or(0);
        for _ in before_total..*after_total {
            added_ids.push(id.clone());
        }
    }

    let lost_count = lost_ids.len();
    let added_count = added_ids.len();
    let lossless = lost_ids.is_empty() && added_ids.is_empty();
    let counts_reconcile =
        before.len() == retained_count + lost_count && after.len() == retained_count + added_count;

    json!({
        "schema": SCHEMA,
        "lossless": lossless,
        "before_count": before.len(),
        "after_count": after.len(),
        "retained_count": retained_count,
        "lost_count": lost_count,
        "added_count": added_count,
        "lost_ids": lost_ids,
        "added_ids": added_ids,
        "counts_reconcile": counts_reconcile,
    })
}

/// Count occurrences of each id. `BTreeMap` keeps ids sorted, so the
/// named lost and added lists come out in a stable order.
fn id_counts(recs: &[Rec]) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for rec in recs {
        *counts.entry(rec.id.clone()).or_insert(0) += 1;
    }
    counts
}

/// Read one snapshot field (`"before"` or `"after"`) from the arguments
/// object. Each entry is either an id string or an object with a string
/// `"id"` field; anything else is an error naming the field and index,
/// never the entry value.
fn recs_field(args: &Value, name: &str) -> Result<Vec<Rec>> {
    let entries = args
        .get(name)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{name}' array"))?;
    let mut recs = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let id = match entry {
            Value::String(id) => id.clone(),
            Value::Object(object) => object
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    anyhow!("'{name}' entry {index} must be an id string or carry a string 'id'")
                })?
                .to_string(),
            _ => {
                return Err(anyhow!(
                    "'{name}' entry {index} must be an id string or carry a string 'id'"
                ));
            }
        };
        recs.push(Rec::new(id));
    }
    Ok(recs)
}

/// CLI-shaped entry point: read `"before"` and `"after"` snapshots from a
/// JSON object, compare them with [`roundtrip`], and return the receipt.
///
/// An optional string `"kind"` is caller-supplied data — for example
/// `"rules"`, `"memories"`, or `"config"` — echoed into the receipt
/// verbatim. It is never branched on, so the id comparison is identical
/// for every kind. A missing snapshot, a non-array snapshot, or an entry
/// without a string id is an error rather than a receipt, so a malformed
/// request can never read as a clean round trip.
pub fn run(args: &Value) -> Result<Value> {
    let before = recs_field(args, "before")?;
    let after = recs_field(args, "after")?;
    let mut receipt = roundtrip(&before, &after);
    if let Some(kind) = args.get("kind") {
        let kind = kind
            .as_str()
            .ok_or_else(|| anyhow!("'kind' must be a string"))?;
        receipt["kind"] = json!(kind);
    }
    Ok(receipt)
}
