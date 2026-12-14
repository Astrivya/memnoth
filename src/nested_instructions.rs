//! Wave-6 HA-44 — Nested instruction chain core.
//!
//! Nested instruction files are layered from the root of a tree down to the
//! leaf nearest the work. [`load`] orders them root first, so general rules
//! land before the nearer rules that refine them.
//!
//! Precedence is per key line. A line of the form `key=value` in a nearer
//! (deeper) file overrides the same key from an ancestor file, and the
//! winning entry names the path it came from as its provenance. Lines that
//! are not key lines, are blank, or are comments starting with `#` stay in
//! the body but do not take part in key precedence.
//!
//! The total retained body is capped at `cap_bytes`. The budget is spent
//! root first: each file in sorted order contributes as much of its body as
//! the remaining budget allows, cut on a character boundary. A final line
//! cut mid-line by the cap is not applied as a key override, because a
//! partial `key=value` is not a complete instruction. Truncation is always
//! named in the receipt — which files were truncated, and how many bytes
//! were dropped — never applied silently.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-nested-instructions/1";

/// Default total-body cap applied by [`run`] when the input names none.
pub const DEFAULT_CAP_BYTES: usize = 32 * 1024;

/// One nested instruction file: its path and its body verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doc {
    /// Provenance: the path this document was loaded from.
    pub path: String,
    /// File content, verbatim.
    pub body: String,
}

/// The winning `key=value` entry for one key, with its provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AppliedKey {
    value: String,
    provenance: String,
    depth: u32,
    order: usize,
}

/// Depth of `path`: its number of non-empty components, counting both `/`
/// and `\` as separators and ignoring `.` components. A root file such as
/// `AGENTS.md` is depth 1; each nested directory adds one.
fn path_depth(path: &str) -> u32 {
    let depth = path
        .split(['/', '\\'])
        .filter(|component| !component.is_empty() && *component != ".")
        .count();
    u32::try_from(depth).unwrap_or(u32::MAX)
}

/// The longest prefix of `body` that fits in `budget` bytes, cut on a
/// character boundary so the retained text is always valid UTF-8.
fn capped_prefix(body: &str, budget: usize) -> &str {
    if body.len() <= budget {
        return body;
    }
    let mut end = budget;
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    &body[..end]
}

/// Apply the complete `key=value` lines of one retained body to `keys`,
/// overwriting any earlier (ancestor) winner for the same key. When the
/// document was truncated and its retained text does not end in a newline,
/// its final line may be cut mid-line and is skipped rather than applied
/// as a partial override.
fn apply_body(
    keys: &mut BTreeMap<String, AppliedKey>,
    doc: &Doc,
    depth: u32,
    order: usize,
    retained: &str,
    doc_truncated: bool,
) {
    let lines: Vec<&str> = retained.lines().collect();
    let last_is_partial = doc_truncated && !retained.is_empty() && !retained.ends_with('\n');
    for (index, line) in lines.iter().enumerate() {
        if last_is_partial && index + 1 == lines.len() {
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        keys.insert(
            key.to_string(),
            AppliedKey {
                value: value.trim().to_string(),
                provenance: doc.path.clone(),
                depth,
                order,
            },
        );
    }
}

/// Load nested instruction documents into one capped, receipt-shaped chain.
///
/// Documents are sorted stably by path depth, root first, and numbered
/// `0, 1, 2, …` in that order regardless of the order the caller supplied
/// them in. Key lines are then applied in that order, so the nearer (later)
/// document wins per key, and every winning key names its provenance path.
/// The total retained body across all documents is capped at `cap_bytes`
/// bytes, spent root first; whatever does not fit is reported by name in
/// `truncation` and `truncated_docs`, with `dropped_bytes` counted, never
/// dropped silently. The caller owns discovering and reading the files;
/// this function owns ordering, precedence, and the cap only.
pub fn load(docs: &[Doc], cap_bytes: usize) -> Value {
    let mut ordered: Vec<&Doc> = docs.iter().collect();
    ordered.sort_by_key(|doc| path_depth(&doc.path));

    let original_bytes: usize = ordered.iter().map(|doc| doc.body.len()).sum();
    let mut remaining = cap_bytes;
    let mut body = String::new();
    let mut doc_receipts: Vec<Value> = Vec::new();
    let mut truncated_docs: Vec<String> = Vec::new();
    let mut keys: BTreeMap<String, AppliedKey> = BTreeMap::new();

    for (order, doc) in ordered.iter().enumerate() {
        let depth = path_depth(&doc.path);
        let retained = capped_prefix(&doc.body, remaining);
        let doc_truncated = retained.len() < doc.body.len();
        remaining = remaining.saturating_sub(retained.len());
        if doc_truncated {
            truncated_docs.push(doc.path.clone());
        }
        apply_body(&mut keys, doc, depth, order, retained, doc_truncated);
        body.push_str(retained);
        doc_receipts.push(json!({
            "order": order,
            "path": doc.path,
            "source": doc.path,
            "provenance": { "source": doc.path, "path": doc.path },
            "depth": depth,
            "body": retained,
            "original_bytes": doc.body.len(),
            "body_bytes": retained.len(),
            "dropped_bytes": doc.body.len() - retained.len(),
            "truncated": doc_truncated,
        }));
    }

    let body_bytes = body.len();
    let dropped_bytes = original_bytes - body_bytes;
    let truncated = !truncated_docs.is_empty();
    let truncation = if truncated {
        json!({
            "cap_bytes": cap_bytes,
            "original_bytes": original_bytes,
            "body_bytes": body_bytes,
            "dropped_bytes": dropped_bytes,
            "truncated_docs": truncated_docs,
            "note": "total body capped at cap_bytes, spent root first; \
                     bytes beyond the cap were not retained and key lines \
                     in the dropped portion were not applied",
        })
    } else {
        Value::Null
    };

    let mut values = serde_json::Map::new();
    let mut key_receipts = serde_json::Map::new();
    for (key, applied) in &keys {
        values.insert(key.clone(), Value::String(applied.value.clone()));
        key_receipts.insert(
            key.clone(),
            json!({
                "value": applied.value,
                "provenance": applied.provenance,
                "source": applied.provenance,
                "depth": applied.depth,
                "order": applied.order,
            }),
        );
    }

    let sources: Vec<&str> = ordered.iter().map(|doc| doc.path.as_str()).collect();
    json!({
        "schema": SCHEMA,
        "cap_bytes": cap_bytes,
        "count": ordered.len(),
        "empty": ordered.is_empty(),
        "order": sources,
        "sources": sources,
        "docs": doc_receipts,
        "body": body,
        "body_bytes": body_bytes,
        "original_bytes": original_bytes,
        "dropped_bytes": dropped_bytes,
        "truncated": truncated,
        "truncation": truncation,
        "truncated_docs": truncated_docs,
        "values": values,
        "keys": key_receipts,
    })
}

/// Receipt-shaped entry point: load the `docs` named in a JSON object and
/// return the ordered, capped chain with per-key provenance.
///
/// Input is `{"docs": [{"path": …, "body": …}, …], "cap_bytes": …}`; the
/// `cap_bytes` key is optional and defaults to [`DEFAULT_CAP_BYTES`], and
/// a two-element `[path, body]` array is also accepted per entry. A missing
/// `docs` key, or an empty array, is an honest empty load: no documents,
/// no keys, and nothing truncated. An entry without a string `path` and
/// `body` is refused by index rather than silently dropped, because a
/// dropped entry would lose its provenance.
pub fn run(input: &Value) -> Result<Value> {
    let cap_bytes = parse_cap(input)?;
    let docs = parse_docs(input)?;
    Ok(load(&docs, cap_bytes))
}

fn parse_cap(input: &Value) -> Result<usize> {
    let raw = input.get("cap_bytes").or_else(|| input.get("cap"));
    match raw {
        None => Ok(DEFAULT_CAP_BYTES),
        Some(value) => value
            .as_u64()
            .and_then(|cap| usize::try_from(cap).ok())
            .ok_or_else(|| anyhow!("'cap_bytes' must be a non-negative integer")),
    }
}

fn parse_docs(input: &Value) -> Result<Vec<Doc>> {
    match input.get("docs").or_else(|| input.get("files")) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_entry(item, index))
            .collect(),
        Some(_) => Err(anyhow!("'docs' must be an array of {{path, body}} entries")),
    }
}

fn parse_entry(item: &Value, index: usize) -> Result<Doc> {
    match item {
        Value::Object(_) => {
            let path = item
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("docs[{index}] is missing a 'path' string"))?;
            let body = item
                .get("body")
                .or_else(|| item.get("content"))
                .or_else(|| item.get("text"))
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("docs[{index}] is missing a 'body' string"))?;
            Ok(Doc {
                path: path.to_string(),
                body: body.to_string(),
            })
        }
        Value::Array(pair) => {
            let [path, body] = pair.as_slice() else {
                return Err(anyhow!(
                    "docs[{index}] must be a [path, body] pair of strings"
                ));
            };
            let (Some(path), Some(body)) = (path.as_str(), body.as_str()) else {
                return Err(anyhow!(
                    "docs[{index}] must be a [path, body] pair of strings"
                ));
            };
            Ok(Doc {
                path: path.to_string(),
                body: body.to_string(),
            })
        }
        _ => Err(anyhow!(
            "docs[{index}] must be an object with 'path' and 'body' strings"
        )),
    }
}
