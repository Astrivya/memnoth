//! Wave-6 F104 — memory admin: scopes, subscriptions, quality tally.
//!
//! The item's proof gate has two halves: scope transitions are receipted,
//! and subscriptions fire on change only. This module is the bounded,
//! I/O-free core of that gate, plus the item's memory quality score as a
//! transparent tally over flags the caller supplies.
//!
//! The caller supplies `scopes` as an ordered list, low to high. For each
//! fact, `from` and `to` name two scopes in that list: moving up is a
//! promote, moving down is a demote, and staying put is unchanged. Every
//! transition is receipted with its direction and a `changed` flag; a
//! subscription fires only when the fact it watches actually changed.
//!
//! The quality score is not a claim about the memory. It is a ratio of
//! facts the caller marked `verified` and not `contradicted` over all
//! facts, always emitted beside its denominator and its basis so a
//! reader can recompute it. With no facts the score is null rather than
//! a confident number.
//!
//! Pure over its arguments: no filesystem, network, clock or model. Only
//! `anyhow` and `serde_json` are used, so a test includes this file by
//! path and compiles it with plain `rustc --test` before `lib.rs` wiring.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-scope-subscriptions/1";

/// What the quality ratio counts, stated in every receipt.
pub const QUALITY_BASIS: &str = "verified and not contradicted over all facts";

/// One fact moving between scopes, with the flags the tally reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fact {
    id: String,
    from: String,
    to: String,
    verified: bool,
    contradicted: bool,
}

/// One subscription watching one fact by id.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Subscription {
    id: String,
    watch: String,
}

fn req_str(raw: &Value, key: &str) -> Result<String> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

fn req_bool(raw: &Value, key: &str) -> Result<bool> {
    match raw.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => bail!("`{key}` must be a boolean"),
    }
}

fn read_scopes(raw: &Value) -> Result<Vec<String>> {
    match raw.get("scopes") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow::anyhow!("`scopes` entries must be strings"))
            })
            .collect(),
        Some(_) => bail!("`scopes` must be an array"),
    }
}

fn read_facts(raw: &Value) -> Result<Vec<Fact>> {
    let items = match raw.get("facts") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => bail!("`facts` must be an array"),
    };
    items
        .iter()
        .map(|item| {
            if !item.is_object() {
                bail!("each fact must be an object");
            }
            Ok(Fact {
                id: req_str(item, "id")?,
                from: req_str(item, "from")?,
                to: req_str(item, "to")?,
                verified: req_bool(item, "verified")?,
                contradicted: req_bool(item, "contradicted")?,
            })
        })
        .collect()
}

fn read_subscriptions(raw: &Value) -> Result<Vec<Subscription>> {
    let items = match raw.get("subscriptions") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => bail!("`subscriptions` must be an array"),
    };
    items
        .iter()
        .map(|item| {
            if !item.is_object() {
                bail!("each subscription must be an object");
            }
            Ok(Subscription {
                id: req_str(item, "id")?,
                watch: req_str(item, "watch")?,
            })
        })
        .collect()
}

/// CLI-shaped entry point for the memory admin pack.
///
/// Reads `{"scopes": [low, ..., high], "facts": [{id, from, to,
/// verified, contradicted}, ...], "subscriptions": [{id, watch}, ...]}`.
/// The receipt carries `schema`, one transition per fact, `fired` and
/// `not_fired` subscription ids, and the quality ratio beside its
/// denominator (`total_facts`, `quality_facts`) and `quality_basis`.
///
/// # Errors
///
/// Refuses a fact whose `from` or `to` scope is not in `scopes`, naming
/// the fact and the bad scope, and refuses a wrongly-typed field by name.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a scope-subscriptions call needs a JSON object");
    }
    let scopes = read_scopes(input)?;
    let facts = read_facts(input)?;
    let subs = read_subscriptions(input)?;

    let position = |scope: &str| scopes.iter().position(|s| s == scope);
    let mut transitions: Vec<Value> = Vec::new();
    let mut changed: Vec<&str> = Vec::new();
    let mut quality_facts = 0usize;
    let mut contradicted_count = 0usize;

    for fact in &facts {
        let from_ix = position(&fact.from).ok_or_else(|| {
            anyhow::anyhow!(
                "fact `{}` refused: scope `{}` is not in `scopes`",
                fact.id,
                fact.from
            )
        })?;
        let to_ix = position(&fact.to).ok_or_else(|| {
            anyhow::anyhow!(
                "fact `{}` refused: scope `{}` is not in `scopes`",
                fact.id,
                fact.to
            )
        })?;
        let (direction, did_change) = match to_ix.cmp(&from_ix) {
            std::cmp::Ordering::Greater => ("promote", true),
            std::cmp::Ordering::Less => ("demote", true),
            std::cmp::Ordering::Equal => ("unchanged", false),
        };
        if did_change {
            changed.push(fact.id.as_str());
        }
        if fact.contradicted {
            contradicted_count += 1;
        } else if fact.verified {
            quality_facts += 1;
        }
        transitions.push(json!({
            "id": fact.id,
            "from": fact.from,
            "to": fact.to,
            "direction": direction,
            "changed": did_change,
        }));
    }

    let mut fired: Vec<Value> = Vec::new();
    let mut not_fired: Vec<Value> = Vec::new();
    for sub in &subs {
        let did_fire = changed.contains(&sub.watch.as_str());
        let row = json!({ "id": sub.id, "watch": sub.watch });
        if did_fire {
            fired.push(row);
        } else {
            not_fired.push(row);
        }
    }

    let total_facts = facts.len();
    let quality_score = if total_facts == 0 {
        Value::Null
    } else {
        json!(quality_facts as f64 / total_facts as f64)
    };
    Ok(json!({
        "schema": SCHEMA,
        "transitions": transitions,
        "fired": fired,
        "not_fired": not_fired,
        "total_facts": total_facts,
        "quality_facts": quality_facts,
        "contradicted_count": contradicted_count,
        "quality_score": quality_score,
        "quality_basis": QUALITY_BASIS,
        "empty": total_facts == 0,
    }))
}
