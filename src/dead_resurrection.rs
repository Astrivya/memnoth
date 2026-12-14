//! Wave-6 F20 — Dead-code resurrection: stage, owner-accept, revive.
//!
//! A dead symbol is never brought back to life by discovery or by staging.
//! Staging only records an owner-labelled *proposal*; the symbol stays dead and
//! is not live until its owner explicitly accepts that proposal. This module is
//! the pure, single source of truth for that rule: no files, no graph, no clock,
//! no model.
//!
//! An entry is labelled `owner:symbol`. The owner is the part before the first
//! `:`, and an unlabelled symbol uses [`DEFAULT_OWNER`]. [`accept`] returns true
//! only when the requesting `name` owns at least one staged entry — an unknown
//! requester is refused. [`run`] is the CLI-shaped entry point: it turns a
//! `stage` or `accept` request into an auditable receipt, so "staged but not
//! live" is always reported rather than mistaken for a revival.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-dead-resurrection/1";

/// Owner assigned to a symbol whose staged entry carries no explicit label.
pub const DEFAULT_OWNER: &str = "system";

/// Separator between the owner and the symbol in a staged label.
pub const LABEL_SEP: char = ':';

/// Split an owner-labelled entry `owner:symbol` into `(owner, symbol)`.
///
/// An entry without a non-empty label on both sides is treated as an unlabelled
/// symbol owned by [`DEFAULT_OWNER`]. Unknown or malformed labels never become
/// a named owner, so they cannot be accepted by a passing requester name.
fn split_label(entry: &str) -> (&str, &str) {
    match entry.split_once(LABEL_SEP) {
        Some((owner, symbol)) if !owner.is_empty() && !symbol.is_empty() => (owner, symbol),
        _ => (DEFAULT_OWNER, entry),
    }
}

/// True when `name` owns at least one of the `staged` entries.
///
/// This is the whole resurrection gate. Acceptance is explicit and per-owner:
/// staging alone never calls this, so a staged symbol cannot revive itself and
/// a requester who owns none of the proposals is refused.
pub fn accept(staged: &[String], name: &str) -> bool {
    staged.iter().any(|entry| split_label(entry).0 == name)
}

/// Stage dead `symbols` as owner-labelled proposals.
///
/// The returned value is a receipt that deliberately marks every proposal
/// `staged: true`, `live: false` and the whole batch `auto_revived: false`.
/// Staging records intent; it never revives anything.
pub fn stage(symbols: &[String]) -> Value {
    let proposals: Vec<Value> = symbols
        .iter()
        .map(|input| {
            let (owner, symbol) = split_label(input);
            json!({
                "symbol": symbol,
                "owner": owner,
                "label": format!("{owner}{LABEL_SEP}{symbol}"),
                "staged": true,
                "live": false,
                "state": "staged",
            })
        })
        .collect();

    json!({
        "schema": SCHEMA,
        "op": "stage",
        "count": proposals.len(),
        "proposals": proposals,
        "live": false,
        "auto_revived": false,
        "reason": "dead symbols are staged as owner-labelled proposals; staging alone never revives them",
    })
}

/// Receipt for an accept attempt by `name`.
fn accept_receipt(name: &str, accepted: bool) -> Value {
    let reason = if accepted {
        format!("owner '{name}' accepted a staged proposal; the symbol is revived and live")
    } else {
        format!(
            "no staged proposal is owned by '{name}'; the accept is refused and the symbol stays dead"
        )
    };
    json!({
        "schema": SCHEMA,
        "op": "accept",
        "name": name,
        "accepted": accepted,
        "revived": accepted,
        "live": accepted,
        "reason": reason,
    })
}

/// Read a required array-of-strings field from an arguments object.
fn as_strings(args: &Value, key: &str) -> Result<Vec<String>> {
    let array = args
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{key}' string array"))?;
    array
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("'{key}' must contain only strings"))
        })
        .collect()
}

/// CLI-shaped entry point: turn a request into an auditable receipt.
///
/// `op` is `stage` (with a `symbols` string array) or `accept` (with a
/// `staged` string array and the requester `name`). A missing, ill-typed or
/// unknown field is an error rather than a silent default, so malformed input
/// can never be mistaken for a successful revival.
pub fn run(args: &Value) -> Result<Value> {
    let op = args
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'op' string"))?;
    match op {
        "stage" => Ok(stage(&as_strings(args, "symbols")?)),
        "accept" => {
            let staged = as_strings(args, "staged")?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("missing 'name' string"))?;
            Ok(accept_receipt(name, accept(&staged, name)))
        }
        other => Err(anyhow!("unknown op '{other}'")),
    }
}
