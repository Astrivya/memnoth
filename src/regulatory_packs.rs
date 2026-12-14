//! Wave-6 F68 — regulatory evidence packs: one manifest that names exactly what
//! was handed over, and can be re-checked later.
//!
//! A pack is built from [`Evidence`] rows. [`pack`] returns a manifest
//! carrying every row in input order, a `total`, per-kind counts in
//! `counts_by_kind`, and a `hash`: the SHA-256 of a canonical transcript
//! over the schema, the total, the sorted counts and every row. The same
//! rows in the same order always produce the same manifest and hash.
//!
//! [`verify`] recomputes that hash and the counts from the manifest's own
//! items. A row whose `id`, `kind` or `at_ms` is changed after packing, a
//! count that no longer matches the rows, or a missing or wrong hash all
//! make it return `false`. The hash is an integrity digest over the
//! manifest, not a signature: it proves a manifest was not edited after
//! packing, and claims nothing about who packed it.
//!
//! An empty pack is stated, not dressed up: `total: 0`, empty
//! `counts_by_kind`, `empty: true`, a note saying no evidence was
//! supplied, and the hash of the empty manifest. It verifies as an empty
//! pack — never as evidence of anything.
//!
//! This module is pure and self-contained (only `anyhow`, `serde_json`
//! and `sha2`): no files, no network, no clock. Timestamps arrive on the
//! rows themselves.

use std::collections::BTreeMap;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Schema tag written into every pack manifest this module emits.
pub const SCHEMA: &str = "mn-regulatory-evidence-pack/1";

/// One piece of evidence handed over in a pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Evidence {
    /// Stable identity of the evidence item.
    pub id: String,
    /// Category of the evidence, counted in `counts_by_kind`.
    pub kind: String,
    /// When the evidence was recorded, in milliseconds since the epoch.
    pub at_ms: u64,
}

impl Evidence {
    /// Build one evidence row.
    pub fn new(id: impl Into<String>, kind: impl Into<String>, at_ms: u64) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
            at_ms,
        }
    }

    /// Read an [`Evidence`] from a JSON object with `id`, `kind` and
    /// `at_ms` fields. A missing or wrongly typed field, or a blank
    /// `id`/`kind`, is an error rather than a default: a row whose
    /// identity or category is unknown must not enter a pack.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("evidence.id must be a string"))?;
        if id.trim().is_empty() {
            bail!("evidence.id must not be blank");
        }
        let kind = value
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("evidence.kind must be a string"))?;
        if kind.trim().is_empty() {
            bail!("evidence.kind must not be blank");
        }
        let at_ms = value
            .get("at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("evidence.at_ms must be a non-negative integer"))?;
        Ok(Self {
            id: id.to_string(),
            kind: kind.to_string(),
            at_ms,
        })
    }

    /// This row as a manifest item.
    fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "kind": self.kind,
            "at_ms": self.at_ms,
        })
    }
}

/// Per-kind counts over `items`, in sorted kind order.
fn counts_by_kind(items: &[Evidence]) -> BTreeMap<String, usize> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in items {
        *counts.entry(item.kind.clone()).or_default() += 1;
    }
    counts
}

/// Length-prefixed field, so separator bytes inside a value can never
/// be mistaken for transcript structure.
fn field(value: &str) -> String {
    format!("{}:{value}", value.len())
}

/// The canonical transcript `hash` is taken over: schema, total, sorted
/// counts, then every row in order. Same rows, same transcript, same hash.
fn canonical_transcript(items: &[Evidence], counts: &BTreeMap<String, usize>) -> String {
    let mut transcript = String::new();
    transcript.push_str(SCHEMA);
    transcript.push('\n');
    transcript.push_str(&format!("total={}\n", items.len()));
    for (kind, count) in counts {
        transcript.push_str(&format!("kind={}={count}\n", field(kind)));
    }
    for item in items {
        transcript.push_str(&format!(
            "item\t{}\t{}\t{}\n",
            field(&item.id),
            field(&item.kind),
            item.at_ms
        ));
    }
    transcript
}

/// SHA-256 of the canonical transcript for `items`, lowercase hex.
fn pack_hash(items: &[Evidence], counts: &BTreeMap<String, usize>) -> String {
    let transcript = canonical_transcript(items, counts);
    let digest = Sha256::digest(transcript.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Build a pack manifest from `items`, in input order.
///
/// The manifest carries `schema`, `total`, `counts_by_kind`, `items`,
/// `empty`, `hash` and `hash_alg`. An empty slice yields an honest empty
/// pack: `total: 0`, no counts, `empty: true`, a note stating that no
/// evidence was supplied, and the hash of that empty manifest.
pub fn pack(items: &[Evidence]) -> Value {
    let counts = counts_by_kind(items);
    let mut manifest = json!({
        "schema": SCHEMA,
        "total": items.len(),
        "counts_by_kind": counts,
        "items": items.iter().map(Evidence::to_value).collect::<Vec<_>>(),
        "empty": items.is_empty(),
        "hash": pack_hash(items, &counts),
        "hash_alg": "sha256",
    });
    if items.is_empty() {
        if let Some(object) = manifest.as_object_mut() {
            object.insert(
                "note".to_string(),
                json!("empty pack: no evidence items were supplied"),
            );
        }
    }
    manifest
}

/// Whether `manifest` still matches its own contents.
///
/// Recomputes the counts, total and hash from the manifest's `items`
/// and compares them with what the manifest records. A tampered item
/// (any of `id`, `kind`, `at_ms`), a count or total that disagrees
/// with the items, a wrong `empty` flag, a foreign schema or hash
/// algorithm, or a missing or wrong hash all return `false`. A
/// malformed item returns `false` rather than being skipped.
pub fn verify(manifest: &Value) -> bool {
    if let Some(schema) = manifest.get("schema")
        && schema.as_str() != Some(SCHEMA)
    {
        return false;
    }
    let Some(rows) = manifest.get("items").and_then(Value::as_array) else {
        return false;
    };
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        match Evidence::from_value(row) {
            Ok(item) => items.push(item),
            Err(_) => return false,
        }
    }
    if let Some(total) = manifest.get("total")
        && total.as_u64() != Some(items.len() as u64)
    {
        return false;
    }
    if let Some(empty) = manifest.get("empty")
        && empty.as_bool() != Some(items.is_empty())
    {
        return false;
    }
    if let Some(alg) = manifest.get("hash_alg")
        && alg.as_str() != Some("sha256")
    {
        return false;
    }
    let counts = counts_by_kind(&items);
    if let Some(recorded) = manifest.get("counts_by_kind") {
        let Some(object) = recorded.as_object() else {
            return false;
        };
        if object.len() != counts.len() {
            return false;
        }
        for (kind, count) in &counts {
            if object.get(kind).and_then(Value::as_u64) != Some(*count as u64) {
                return false;
            }
        }
    }
    let Some(recorded_hash) = manifest.get("hash").and_then(Value::as_str) else {
        return false;
    };
    recorded_hash
        .trim()
        .eq_ignore_ascii_case(&pack_hash(&items, &counts))
}

/// Parse evidence rows from a JSON array, naming the offending row.
fn items_from_rows(rows: &[Value]) -> Result<Vec<Evidence>> {
    let mut items = Vec::with_capacity(rows.len());
    for (index, row) in rows.iter().enumerate() {
        let item = Evidence::from_value(row)
            .map_err(|error| anyhow!("evidence.items[{index}]: {error}"))?;
        items.push(item);
    }
    Ok(items)
}

/// CLI-shaped entry point.
///
/// Accepted shapes:
///
/// * `{"items": [...]}` or `{"evidence": [...]}` — build a pack;
/// * a bare array `[...]` of evidence rows — build a pack;
/// * `{"action": "pack", "items": [...]}` — build a pack;
/// * `{"action": "verify", "pack": {...}}` — return a receipt with
///   `verified` recomputed from the manifest. A tampered manifest
///   verifies as `false`; it is reported, not an error.
///
/// A manifest handed back in packs again to the same manifest. Missing
/// `items`, wrongly typed rows and blank `id`/`kind` values are errors,
/// never an invented empty pack.
pub fn run(args: &Value) -> Result<Value> {
    if args.get("action").and_then(Value::as_str) == Some("verify") {
        let manifest = args.get("pack").unwrap_or(args);
        return Ok(json!({
            "schema": SCHEMA,
            "action": "verify",
            "verified": verify(manifest),
            "total": manifest
                .get("items")
                .and_then(Value::as_array)
                .map_or(Value::Null, |rows| json!(rows.len())),
            "hash": manifest.get("hash").cloned().unwrap_or(Value::Null),
        }));
    }
    let rows: &[Value] = match args {
        Value::Array(rows) => rows,
        Value::Object(_) => {
            let source = args
                .get("items")
                .or_else(|| args.get("evidence"))
                .or_else(|| args.get("pack"))
                .ok_or_else(|| {
                    anyhow!(
                        "expected an evidence array, an object with an `items` or \
                         `evidence` array, or an `action: \"verify\"` request with a `pack`"
                    )
                })?;
            source
                .as_array()
                .ok_or_else(|| anyhow!("`items` must be an array of evidence objects"))?
        }
        _ => bail!(
            "expected an evidence array, an object with an `items` or \
             `evidence` array, or an `action: \"verify\"` request with a `pack`"
        ),
    };
    Ok(pack(&items_from_rows(rows)?))
}
