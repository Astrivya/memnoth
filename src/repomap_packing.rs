//! Wave-6 HA-51 repomap packing core: personalized ranking, tokenizer-aware
//! byte budgets, and per-model map-off honesty.
//!
//! The caller has already measured everything: each [`Sym`] carries the
//! mentions it earned, whether this conversation touched it, whether its
//! definer is one of the common ones, and `bytes`, its rendered cost under
//! the active model's tokenizer. This module only orders and packs what it
//! is handed, and it says so plainly when it packs nothing.
//!
//! Ranking is lexicographic and deterministic:
//!
//! 1. mentions, descending — the symbol more of the graph points at first;
//! 2. chat boost — among equal mentions, a symbol in the current chat
//!    comes before one that is not;
//! 3. common-definer penalty — among equal mentions, a symbol whose
//!    definer is a common one comes last;
//! 4. name, ascending — a stable final tie-break, so identical input
//!    always packs identically.
//!
//! Packing is a byte-exact prefix: symbols are taken in rank order while
//! the running byte total stays within `budget_bytes` (an exact fill fits;
//! one byte over stops the pack). The first symbol that does not fit stops
//! the prefix — a smaller later symbol is not skipped ahead to — and it
//! and everything after it are named in `overflow`. Costs are never
//! re-estimated here: `bytes` and `budget_bytes` must be measured in the
//! same unit by the caller, which is what makes the packing
//! tokenizer-aware rather than an estimate wearing a tokenizer's name.
//!
//! Map-off is honest, not empty-magic. When `map_enabled` is false — the
//! caller's per-model decision that this model should not be given a map —
//! [`pack`] packs nothing and names `map_off` in `status` and `reason`. An
//! empty `packed` with the map on means "nothing ranked fit"; an empty
//! `packed` with the map off means "the map was off", and the receipt
//! keeps those two answers apart.
//!
//! Pure: no files, no network, no clock, no model. The caller owns the
//! ranking inputs, the tokenizer costs and the map on/off decision.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the receipt document.
pub const SCHEMA: &str = "mn-repomap-packing/1";

/// One candidate symbol for the map, with the inputs to its rank and its
/// rendered cost kept beside its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sym {
    /// Symbol name, as packed into the map.
    pub name: String,
    /// Mentions earned in the graph; higher ranks first.
    pub mentions: u64,
    /// Whether this conversation touched the symbol (the chat boost).
    pub in_chat: bool,
    /// Whether the symbol's definer is a common one (the penalty).
    pub common_definer: bool,
    /// Rendered cost in bytes under the active model's tokenizer.
    pub bytes: u64,
}

/// Rank `syms` and pack the byte-exact prefix that fits `budget_bytes`.
///
/// When `map_enabled` is false the caller has decided, for this model,
/// that no map should be given: the receipt names `map_off`, packs
/// nothing, and counts every candidate as withheld by the map switch —
/// a caller must never read that empty `packed` as "nothing ranked".
///
/// When the map is on, the ranking is mentions descending, then the chat
/// boost, then the common-definer penalty, then name ascending. Packing
/// stops at the first symbol whose cost would take the running total
/// past `budget_bytes`; that symbol and the rest are named in `overflow`.
pub fn pack(syms: &[Sym], budget_bytes: u64, map_enabled: bool) -> Value {
    if !map_enabled {
        return json!({
            "schema": SCHEMA,
            "map_enabled": false,
            "map_off": true,
            "status": "map_off",
            "reason": "map_off: map disabled for this model; nothing packed",
            "packed": [],
            "packed_count": 0,
            "packed_bytes": 0,
            "budget_bytes": budget_bytes,
            "total_count": syms.len(),
            "total": syms.len(),
            "omitted_count": syms.len(),
            "withheld_map_off_count": syms.len(),
            "overflow": [],
            "overflow_count": 0,
            "overflowed_count": 0,
            "truncated": false,
        });
    }

    let mut ranked: Vec<&Sym> = syms.iter().collect();
    ranked.sort_by(|a, b| {
        b.mentions
            .cmp(&a.mentions)
            .then_with(|| b.in_chat.cmp(&a.in_chat))
            .then_with(|| a.common_definer.cmp(&b.common_definer))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut packed: Vec<String> = Vec::new();
    let mut packed_bytes: u64 = 0;
    let mut cut = ranked.len();
    for (index, sym) in ranked.iter().enumerate() {
        match packed_bytes.checked_add(sym.bytes) {
            Some(next) if next <= budget_bytes => {
                packed_bytes = next;
                packed.push(sym.name.clone());
            }
            _ => {
                cut = index;
                break;
            }
        }
    }
    let overflow: Vec<String> = ranked[cut..].iter().map(|sym| sym.name.clone()).collect();
    let overflow_count = overflow.len();

    json!({
        "schema": SCHEMA,
        "map_enabled": true,
        "map_off": false,
        "status": "packed",
        "reason": if overflow_count == 0 {
            "all ranked symbols packed within budget"
        } else {
            "budget_bytes exhausted; remaining ranked symbols named in overflow"
        },
        "packed": packed,
        "packed_count": packed.len(),
        "packed_bytes": packed_bytes,
        "budget_bytes": budget_bytes,
        "total_count": syms.len(),
        "total": syms.len(),
        "omitted_count": syms.len() - packed.len(),
        "withheld_map_off_count": 0,
        "overflow": overflow,
        "overflow_count": overflow_count,
        "overflowed_count": overflow_count,
        "truncated": overflow_count > 0,
    })
}

/// CLI-shaped entry point: parse a JSON object and return the packing
/// receipt.
///
/// Input fields:
///
/// * `symbols` (or `syms`) — the required array of candidate objects,
///   each with `name` (required string), `mentions`, `in_chat`,
///   `common_definer` and `bytes`. Missing `mentions` counts as zero,
///   missing booleans count as false, and missing `bytes` counts as the
///   name's byte length: a cost the caller did not measure with a
///   tokenizer is labelled by that fallback, never silently invented
///   under a tokenizer's name.
/// * `budget_bytes` (or `budget`) — the required non-negative budget,
///   in the same unit as each symbol's `bytes`.
/// * `map_enabled` — optional per-model switch; missing means the map
///   is on. Its inverse `map_off` is accepted too, and the two must not
///   disagree when both are given.
pub fn run(args: &Value) -> Result<Value> {
    let syms = parse_syms(args)?;
    let budget_bytes = required_u64(args, &["budget_bytes", "budget"])?;
    let map_enabled = parse_map_enabled(args)?;
    Ok(pack(&syms, budget_bytes, map_enabled))
}

fn parse_syms(args: &Value) -> Result<Vec<Sym>> {
    let items = args
        .get("symbols")
        .or_else(|| args.get("syms"))
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'symbols' array"))?;
    let mut syms = Vec::with_capacity(items.len());
    for item in items {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("each symbol needs a 'name' string"))?;
        syms.push(Sym {
            name: name.to_string(),
            mentions: optional_u64(item, "mentions")?.unwrap_or(0),
            in_chat: optional_bool(item, "in_chat")?.unwrap_or(false),
            common_definer: optional_bool(item, "common_definer")?.unwrap_or(false),
            bytes: optional_u64(item, "bytes")?.unwrap_or(name.len() as u64),
        });
    }
    Ok(syms)
}

fn parse_map_enabled(args: &Value) -> Result<bool> {
    match (args.get("map_enabled"), args.get("map_off")) {
        (Some(enabled), Some(off)) => {
            let enabled = enabled
                .as_bool()
                .ok_or_else(|| anyhow!("'map_enabled' must be a boolean"))?;
            let off = off
                .as_bool()
                .ok_or_else(|| anyhow!("'map_off' must be a boolean"))?;
            if enabled == off {
                bail!("'map_enabled' and 'map_off' disagree");
            }
            Ok(enabled)
        }
        (Some(enabled), None) => enabled
            .as_bool()
            .ok_or_else(|| anyhow!("'map_enabled' must be a boolean")),
        (None, Some(off)) => Ok(!off
            .as_bool()
            .ok_or_else(|| anyhow!("'map_off' must be a boolean"))?),
        (None, None) => Ok(true),
    }
}

fn required_u64(args: &Value, keys: &[&str]) -> Result<u64> {
    for key in keys {
        if let Some(value) = args.get(key) {
            return value
                .as_u64()
                .ok_or_else(|| anyhow!("'{key}' must be a non-negative integer"));
        }
    }
    Err(anyhow!("missing '{}' non-negative integer", keys[0]))
}

fn optional_u64(args: &Value, key: &str) -> Result<Option<u64>> {
    match args.get(key) {
        Some(value) => value
            .as_u64()
            .map(Some)
            .ok_or_else(|| anyhow!("'{key}' must be a non-negative integer")),
        None => Ok(None),
    }
}

fn optional_bool(args: &Value, key: &str) -> Result<Option<bool>> {
    match args.get(key) {
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| anyhow!("'{key}' must be a boolean")),
        None => Ok(None),
    }
}
