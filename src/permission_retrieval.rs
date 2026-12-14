//! Wave-6 F140 permission-aware retrieval core: denied docs leave no trace.
//!
//! The bug this guards against is filtering too late. Counting or embedding
//! every doc first and only then dropping denied hits still leaks that a
//! denied doc existed, what owner it belonged to, and the vector itself.
//! So [`retrieve`] partitions the input in a single pass, before anything
//! is counted for display or copied into a receipt: an allowed owner's doc
//! is appended to both `hits` and `embeddings`; any other doc increments
//! `excluded_count` and nothing else. A denied id, owner or embedding is
//! never stored, listed or serialised anywhere in the returned value.
//!
//! `hit_count` and `embedding_count` therefore count allowed docs only. The
//! sole number that accounts for denied docs is `excluded_count`, which
//! carries no identity. No total or offered count is emitted, so no count
//! on the receipt can be read back as "allowed plus denied" under another
//! name.
//!
//! This module is pure: no files, no network, no clock, no state. [`run`] is
//! the JSON-shaped entry point a caller wires to a transport.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-permission-retrieval/1";

/// One retrievable document and the owner it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    /// Document identity. Only ever emitted for an allowed owner.
    pub id: String,
    /// Owner identity the permission decision is made against.
    pub owner: String,
    /// Embedding vector. Only ever emitted for an allowed owner.
    pub embedding: Vec<f64>,
}

/// Partition `docs` by whether their owner is in `allowed_owners`.
///
/// Matching is exact string equality against `allowed_owners`; an owner not
/// listed — including when `allowed_owners` is empty — is excluded. Allowed
/// docs appear, in input order, in both `hits` and `embeddings`, each entry
/// carrying `id`, `owner` and `embedding`. Excluded docs appear nowhere:
/// they contribute only to `excluded_count`, so the receipt counts allowed
/// work in `hit_count`/`embedding_count` and never names a denied doc.
///
/// An empty `allowed_owners` is an honest empty result — empty lists and
/// zero hit/embedding counts — not an error and not a fabricated hit.
pub fn retrieve(docs: &[Doc], allowed_owners: &[String]) -> Value {
    let mut hits: Vec<Value> = Vec::new();
    let mut embeddings: Vec<Value> = Vec::new();
    let mut excluded_count: usize = 0;
    for doc in docs {
        if allowed_owners.iter().any(|owner| owner == &doc.owner) {
            hits.push(json!({
                "id": doc.id,
                "owner": doc.owner,
                "embedding": doc.embedding,
            }));
            embeddings.push(json!({
                "id": doc.id,
                "owner": doc.owner,
                "embedding": doc.embedding,
            }));
        } else {
            // Deliberately nothing else: no id, owner or vector is kept.
            excluded_count += 1;
        }
    }
    let empty = hits.is_empty();
    json!({
        "schema": SCHEMA,
        "ok": true,
        "status": if empty { "empty" } else { "ok" },
        "empty": empty,
        "hit_count": hits.len(),
        "embedding_count": embeddings.len(),
        "excluded_count": excluded_count,
        "hits": hits,
        "embeddings": embeddings,
    })
}

/// Read the docs for [`run`] from a JSON value.
///
/// Each doc must be an object with `id` and `owner` strings and an
/// `embedding` array of numbers. A malformed entry is an error naming only
/// its index, so the error path cannot leak a denied identity either.
fn docs_from_value(value: &Value) -> Result<Vec<Doc>> {
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("'docs' must be an array"))?;
    let mut docs = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("docs[{index}] must name an 'id' string"))?
            .to_string();
        let owner = item
            .get("owner")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("docs[{index}] must name an 'owner' string"))?
            .to_string();
        let raw = item
            .get("embedding")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("docs[{index}] must carry an 'embedding' array"))?;
        let mut embedding = Vec::with_capacity(raw.len());
        for (dim, number) in raw.iter().enumerate() {
            embedding.push(
                number
                    .as_f64()
                    .ok_or_else(|| anyhow!("docs[{index}].embedding[{dim}] must be a number"))?,
            );
        }
        docs.push(Doc {
            id,
            owner,
            embedding,
        });
    }
    Ok(docs)
}

/// Read the allowed owners for [`run`] from a JSON value.
///
/// An absent `allowed_owners` is treated as an empty allowlist — fail
/// closed, releasing nothing — rather than as permission for every owner.
/// A present value must be an array of strings.
fn allowed_from_value(args: &Value) -> Result<Vec<String>> {
    let Some(raw) = args.get("allowed_owners") else {
        return Ok(Vec::new());
    };
    let items = raw
        .as_array()
        .ok_or_else(|| anyhow!("'allowed_owners' must be an array"))?;
    let mut allowed = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        allowed.push(
            item.as_str()
                .ok_or_else(|| anyhow!("allowed_owners[{index}] must be a string"))?
                .to_string(),
        );
    }
    Ok(allowed)
}

/// JSON-shaped entry point: `{"docs": [...], "allowed_owners": [...]}`.
///
/// `docs` is required and each entry must be well formed; a missing or
/// wrongly typed field is an error rather than a silently dropped doc.
/// `allowed_owners` may be omitted, which allows nobody. The receipt is
/// exactly [`retrieve`]'s: allowed docs in `hits` and `embeddings`, denied
/// docs counted only in `excluded_count` and named nowhere.
pub fn run(args: &Value) -> Result<Value> {
    let raw_docs = args
        .get("docs")
        .ok_or_else(|| anyhow!("missing 'docs' array"))?;
    let docs = docs_from_value(raw_docs)?;
    let allowed_owners = allowed_from_value(args)?;
    Ok(retrieve(&docs, &allowed_owners))
}
