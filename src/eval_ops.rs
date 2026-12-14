//! Wave-6 F157 — eval harness operations: frozen universes, judge grids, bundle ops.
//!
//! An eval run is only worth citing when a rerun lands on exactly the bundle
//! that was published. [`Bundle`] carries that identity: a frozen universe of
//! cases — `(case id, frozen content)` pairs fixed before the run — plus the
//! judge grid — `(judge name, weight)` pairs the run was scored against —
//! plus the published `hash` of the two.
//!
//! [`publish`] is the bundle operation. It hashes the cases and judges in a
//! canonical, sorted order (SHA-256 of a length-prefixed transcript), so the
//! input order of a bundle never changes its identity, and it refuses — a
//! `refused` receipt carrying no hash — an empty or unfrozen bundle: no
//! cases, a blank case id or content, a duplicate case id, or a malformed
//! judge entry. An unfrozen bundle is never published under a hash that a
//! later edit could silently claim.
//!
//! [`reproduce`] is the rerun check. It recomputes the digest from the
//! bundle's current contents and reports whether that digest is the expected
//! published hash. Any tampering with a frozen case, a judge weight, or a
//! stored hash therefore mismatches, while a bundle whose cases and judges
//! were merely listed in a different order still reproduces.
//!
//! [`run`] is the JSON entry point. It reads
//! `{"frozen": […], "judge_grid": […], "hash": …, "expected_hash": …}` and
//! publishes the bundle, refusing (an error, never a partial receipt) a
//! bundle [`publish`] refuses or a rerun that does not reproduce
//! `expected_hash` when one is supplied.
//!
//! Pure over its arguments: no files, network, clock or model. The module is
//! deliberately self-contained (only `anyhow`, `serde_json` and `sha2`) so it
//! can be included straight from a test with `#[path]`, before it is wired
//! into `lib.rs`.

use std::collections::HashSet;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-eval-ops/1";

/// One eval bundle: a frozen universe, a judge grid, and the published hash.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bundle {
    /// Frozen cases as `(case id, frozen content)` pairs. Ids are compared
    /// exactly — no trimming or case folding.
    pub frozen: Vec<(String, String)>,
    /// Judge grid as `(judge name, weight)` pairs, in audit order.
    pub judge_grid: Vec<(String, f64)>,
    /// Published digest from [`publish`]. Empty before a bundle is published.
    pub hash: String,
}

/// SHA-256 of `bytes`, lowercase hex encoded.
fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Append a length-prefixed field so concatenated fields cannot be re-split
/// into different fields with the same transcript.
fn push_field(out: &mut String, field: &str) {
    out.push_str(&field.len().to_string());
    out.push(':');
    out.push_str(field);
    out.push('\n');
}

/// The canonical transcript `hash` is taken over: the schema tag, then the
/// frozen cases sorted by `(id, content)`, then the judge grid sorted by
/// `(name, weight bits)`. Sorting makes the digest a function of the bundle's
/// contents, not of the order they were listed in.
fn canonical(b: &Bundle) -> String {
    let mut frozen: Vec<&(String, String)> = b.frozen.iter().collect();
    frozen.sort();
    let mut judges: Vec<&(String, f64)> = b.judge_grid.iter().collect();
    judges.sort_by(|x, y| {
        x.0.cmp(&y.0)
            .then_with(|| x.1.to_bits().cmp(&y.1.to_bits()))
    });
    let mut out = String::from(SCHEMA);
    out.push_str("\nfrozen\n");
    for (id, content) in frozen {
        push_field(&mut out, id);
        push_field(&mut out, content);
    }
    out.push_str("judge_grid\n");
    for (name, weight) in judges {
        push_field(&mut out, name);
        push_field(&mut out, &weight.to_bits().to_string());
    }
    out
}

/// Why publishing `b` would be refused, if it would be: an empty or unfrozen
/// bundle, or a malformed judge entry. `None` means the bundle is frozen and
/// publishable.
fn refusal_reason(b: &Bundle) -> Option<String> {
    if b.frozen.is_empty() {
        return Some(
            "frozen universe is empty: refusing to publish an unfrozen bundle".to_string(),
        );
    }
    let mut case_ids: HashSet<&str> = HashSet::new();
    for (id, content) in &b.frozen {
        if id.trim().is_empty() {
            return Some("frozen case id must not be blank".to_string());
        }
        if content.trim().is_empty() {
            return Some(format!("frozen case '{id}' has no frozen content"));
        }
        if !case_ids.insert(id.as_str()) {
            return Some(format!("duplicate frozen case id '{id}'"));
        }
    }
    let mut judges: HashSet<&str> = HashSet::new();
    for (name, weight) in &b.judge_grid {
        if name.trim().is_empty() {
            return Some("judge name must not be blank".to_string());
        }
        if !weight.is_finite() || *weight < 0.0 {
            return Some(format!(
                "judge '{name}' weight must be finite and non-negative"
            ));
        }
        if !judges.insert(name.as_str()) {
            return Some(format!("duplicate judge '{name}' in judge grid"));
        }
    }
    None
}

/// Publish `b`: compute its deterministic hash and return the receipt.
///
/// The hash is SHA-256 over the canonical transcript in [`canonical`] — the
/// frozen cases and judge grid in sorted order — so the same contents publish
/// under the same hash regardless of listing order. An empty or unfrozen
/// bundle is refused instead: the receipt has `"status": "refused"`, the
/// exact `reason`, and an empty `hash`, so no caller can mistake it for a
/// published bundle.
///
/// A published receipt is
/// `{"schema", "status": "published", "hash", "frozen", "judge_grid",
/// "frozen_count", "judge_count"}` with `frozen` and `judge_grid` in the same
/// sorted order the hash was taken over.
#[must_use]
pub fn publish(b: &Bundle) -> Value {
    if let Some(reason) = refusal_reason(b) {
        return json!({
            "schema": SCHEMA,
            "status": "refused",
            "reason": reason,
            "hash": "",
            "frozen_count": b.frozen.len(),
            "judge_count": b.judge_grid.len(),
        });
    }
    let hash = sha256_hex(canonical(b).as_bytes());
    let mut frozen: Vec<&(String, String)> = b.frozen.iter().collect();
    frozen.sort();
    let mut judges: Vec<&(String, f64)> = b.judge_grid.iter().collect();
    judges.sort_by(|x, y| {
        x.0.cmp(&y.0)
            .then_with(|| x.1.to_bits().cmp(&y.1.to_bits()))
    });
    json!({
        "schema": SCHEMA,
        "status": "published",
        "hash": hash,
        "frozen": frozen
            .iter()
            .map(|(id, content)| json!({ "id": id, "content": content }))
            .collect::<Vec<_>>(),
        "judge_grid": judges
            .iter()
            .map(|(name, weight)| json!({ "judge": name, "weight": weight }))
            .collect::<Vec<_>>(),
        "frozen_count": frozen.len(),
        "judge_count": judges.len(),
    })
}

/// Whether rerunning `b` reproduces the published bundle named by
/// `expected_hash`.
///
/// Fail-closed: an empty or unfrozen bundle, a blank expected hash, a
/// recomputed digest that differs from `expected_hash`, or a non-empty stored
/// `hash` that disagrees with `expected_hash` all return `false`. The stored
/// hash may be empty (a bundle being checked against a published hash it has
/// not been stamped with); a stamped bundle whose stamp was altered is a
/// mismatch even when its contents are untouched.
#[must_use]
pub fn reproduce(b: &Bundle, expected_hash: &str) -> bool {
    let expected = expected_hash.trim();
    if expected.is_empty() || refusal_reason(b).is_some() {
        return false;
    }
    if !b.hash.is_empty() && !b.hash.eq_ignore_ascii_case(expected) {
        return false;
    }
    sha256_hex(canonical(b).as_bytes()).eq_ignore_ascii_case(expected)
}

/// One frozen case read from either accepted JSON shape: an `[id, content]`
/// pair or an `{"id": …, "content": …}` object.
fn parse_case(entry: &Value, index: usize) -> Result<(String, String)> {
    if let Some(pair) = entry.as_array() {
        if pair.len() != 2 {
            bail!("frozen[{index}] must be an [id, content] pair");
        }
        let id = pair
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("frozen[{index}] id must be a string"))?;
        let content = pair
            .get(1)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("frozen[{index}] content must be a string"))?;
        return Ok((id.to_string(), content.to_string()));
    }
    let id = entry
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("frozen[{index}] must be a pair or an object with 'id'"))?;
    let content = entry
        .get("content")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("frozen[{index}] object must carry 'content'"))?;
    Ok((id.to_string(), content.to_string()))
}

/// One judge-grid row read from either accepted JSON shape: a `[name, weight]`
/// pair or a `{"judge": …, "weight": …}` object.
fn parse_judge(entry: &Value, index: usize) -> Result<(String, f64)> {
    if let Some(pair) = entry.as_array() {
        if pair.len() != 2 {
            bail!("judge_grid[{index}] must be a [judge, weight] pair");
        }
        let name = pair
            .first()
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("judge_grid[{index}] judge must be a string"))?;
        let weight = pair
            .get(1)
            .and_then(Value::as_f64)
            .ok_or_else(|| anyhow!("judge_grid[{index}] weight must be a number"))?;
        return Ok((name.to_string(), weight));
    }
    let name = entry
        .get("judge")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("judge_grid[{index}] must be a pair or an object with 'judge'"))?;
    let weight = entry
        .get("weight")
        .and_then(Value::as_f64)
        .ok_or_else(|| anyhow!("judge_grid[{index}] object must carry numeric 'weight'"))?;
    Ok((name.to_string(), weight))
}

/// CLI-shaped entry point: publish a bundle from JSON arguments, and check it
/// against `expected_hash` when one is supplied.
///
/// Accepted shape: `{"frozen": [[id, content], …] | [{"id", "content"}, …],
/// "judge_grid": [[judge, weight], …] | [{"judge", "weight"}, …],
/// "hash": …, "expected_hash": …}`. `judge_grid`, `hash` and `expected_hash`
/// are optional; `frozen` is required.
///
/// # Errors
///
/// Returns an error — and emits no receipt — when `frozen` is missing or any
/// case or judge row is malformed, when [`publish`] refuses the bundle
/// (empty or unfrozen), or when `expected_hash` is supplied and the bundle
/// does not [`reproduce`] it. A successful check adds `"reproduced": true` to
/// the published receipt.
pub fn run(args: &Value) -> Result<Value> {
    let raw_frozen = args
        .get("frozen")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'frozen' array"))?;
    let mut frozen: Vec<(String, String)> = Vec::with_capacity(raw_frozen.len());
    for (index, entry) in raw_frozen.iter().enumerate() {
        frozen.push(parse_case(entry, index)?);
    }
    let mut judge_grid: Vec<(String, f64)> = Vec::new();
    if let Some(raw_judges) = args.get("judge_grid") {
        let raw_judges = raw_judges
            .as_array()
            .ok_or_else(|| anyhow!("'judge_grid' must be an array"))?;
        for (index, entry) in raw_judges.iter().enumerate() {
            judge_grid.push(parse_judge(entry, index)?);
        }
    }
    let hash = args
        .get("hash")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let bundle = Bundle {
        frozen,
        judge_grid,
        hash,
    };
    let mut receipt = publish(&bundle);
    if receipt.get("status").and_then(Value::as_str) != Some("published") {
        let reason = receipt
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("bundle refused");
        bail!("{reason}");
    }
    if let Some(expected) = args.get("expected_hash") {
        let expected = expected
            .as_str()
            .ok_or_else(|| anyhow!("'expected_hash' must be a string"))?;
        if !reproduce(&bundle, expected) {
            bail!("rerun does not reproduce published hash '{expected}'");
        }
        if let Some(object) = receipt.as_object_mut() {
            object.insert("reproduced".to_string(), json!(true));
        }
    }
    Ok(receipt)
}
