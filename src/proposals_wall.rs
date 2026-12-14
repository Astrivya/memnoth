//! Wave-6 HA-32 — Proposals wall: memory writes enter only as proposals, never as direct asserts.
//!
//! HA-32 core. A fact may reach memory only through the proposed path, where
//! it can be reviewed, deduped and expired before it is stored. The direct
//! path — asserting a fact straight into memory — has no admitted caller:
//! [`admit`] refuses it and [`run`] reports the refusal in its receipt
//! instead of quietly storing the fact. There are zero direct-assert paths
//! by construction, not by convention.
//!
//! Deduplication is expiry-first: when the same text arrives more than once,
//! the copy with the earliest expiry wins, and the surviving facts are
//! ordered earliest-expiry first. The earliest deadline is the one a stored
//! fact must honour, so a later duplicate can never extend a fact's life by
//! arriving again.
//!
//! Pure by design: no files, no network, no model. A CLI caller passes a
//! JSON object to [`run`] and renders the returned receipt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-proposals-wall/1";

/// Stable reason code for a write admitted through the proposed path.
pub const REASON_PROPOSED_PATH: &str = "proposed_path";
/// Stable reason code for a write refused on the direct path.
pub const REASON_DIRECT_REFUSED: &str = "direct_assert_refused";

/// How a memory write arrives. Only one of these is admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Path {
    /// Asserted straight into memory. Always refused: a direct assert skips
    /// review, dedupe and expiry, so it must never reach the store.
    Direct,
    /// Submitted as a proposal for review, dedupe and expiry before storage.
    /// This is the only admitted path.
    Proposed,
}

impl Path {
    /// `"direct"` or `"proposed"` — the spelling receipts report.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Proposed => "proposed",
        }
    }

    /// Parse a write path from text, case-insensitively. An unknown value is
    /// an error rather than a guess: an unrecognised path must not be
    /// silently treated as either side of the wall.
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "direct" => Ok(Self::Direct),
            "proposed" => Ok(Self::Proposed),
            other => Err(anyhow!(
                "unknown write path '{other}': expected 'direct' or 'proposed'"
            )),
        }
    }

    /// Read a [`Path`] from a JSON string.
    pub fn from_value(value: &Value) -> Result<Self> {
        let text = value
            .as_str()
            .ok_or_else(|| anyhow!("path must be a string"))?;
        Self::parse(text)
    }
}

/// The wall itself: a write is admitted only when it arrives as a proposal.
/// Direct asserts are refused unconditionally.
pub fn admit(path: Path) -> bool {
    matches!(path, Path::Proposed)
}

/// Dedupe facts by text, keeping the earliest expiry for each text, and
/// return the surviving texts ordered earliest-expiry first. Ties on expiry
/// break alphabetically by text, so the order is deterministic regardless of
/// arrival order.
pub fn dedupe(facts: &[(String, u64)]) -> Vec<String> {
    deduped_entries(facts)
        .into_iter()
        .map(|(text, _expiry)| text)
        .collect()
}

/// The surviving `(text, expiry)` pairs behind [`dedupe`]: one entry per
/// distinct text carrying that text's earliest expiry, sorted by expiry
/// ascending. The map collects in text order first, so the stable sort by
/// expiry keeps equal expiries alphabetical.
fn deduped_entries(facts: &[(String, u64)]) -> Vec<(String, u64)> {
    let mut best: BTreeMap<&str, u64> = BTreeMap::new();
    for (text, expiry) in facts {
        best.entry(text.as_str())
            .and_modify(|current| {
                if *expiry < *current {
                    *current = *expiry;
                }
            })
            .or_insert(*expiry);
    }
    let mut entries: Vec<(String, u64)> = best
        .into_iter()
        .map(|(text, expiry)| (text.to_string(), expiry))
        .collect();
    entries.sort_by_key(|(_text, expiry)| *expiry);
    entries
}

/// Read the `facts` array from a [`run`] argument object. Each fact is an
/// object with a `text` string and an `expiry` integer (also accepted as
/// `expires_at` or `expiry_at`), a `[text, expiry]` pair, or a bare string
/// with no expiry. A missing `facts` field reads as an empty list.
fn parse_facts(value: Option<&Value>) -> Result<Vec<(String, u64)>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| anyhow!("facts must be an array"))?;
    let mut facts = Vec::with_capacity(items.len());
    for item in items {
        if let Some(text) = item.as_str() {
            facts.push((text.to_string(), u64::MAX));
        } else if let Some(pair) = item.as_array() {
            let text = pair
                .first()
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("fact pair must start with a text string"))?;
            let expiry = pair.get(1).and_then(Value::as_u64).unwrap_or(u64::MAX);
            facts.push((text.to_string(), expiry));
        } else {
            let text = item
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("each fact must carry a 'text' string"))?;
            let expiry = ["expiry", "expires_at", "expiry_at"]
                .iter()
                .find_map(|key| item.get(*key).and_then(Value::as_u64))
                .unwrap_or(u64::MAX);
            facts.push((text.to_string(), expiry));
        }
    }
    Ok(facts)
}

/// CLI-shaped entry point: read a write `path` and its `facts` from a JSON
/// object, pass the write through the wall, and return the receipt.
///
/// A proposed write is admitted and its facts come back deduped
/// expiry-first. A direct write is refused: the receipt says so explicitly
/// and carries no facts, because nothing crossed the wall. A missing or
/// unknown `path` is an error, not a default in either direction.
pub fn run(args: &Value) -> Result<Value> {
    let path_value = args
        .get("path")
        .or_else(|| args.get("write_path"))
        .ok_or_else(|| anyhow!("missing 'path': expected 'direct' or 'proposed'"))?;
    let path = Path::from_value(path_value)?;
    let admitted = admit(path);
    let presented = parse_facts(args.get("facts"))?;
    let entries = if admitted {
        deduped_entries(&presented)
    } else {
        Vec::new()
    };
    let texts: Vec<&str> = entries
        .iter()
        .map(|(text, _expiry)| text.as_str())
        .collect();
    let (status, reason_code, reason) = if admitted {
        (
            "admitted",
            REASON_PROPOSED_PATH,
            format!(
                "write admitted as a proposal: {} fact(s) passed the wall after expiry-first dedupe",
                texts.len()
            ),
        )
    } else {
        (
            "refused",
            REASON_DIRECT_REFUSED,
            "direct assert refused: memory writes must arrive as proposals".to_string(),
        )
    };
    Ok(json!({
        "schema": SCHEMA,
        "path": path.as_str(),
        "admitted": admitted,
        "status": status,
        "reason_code": reason_code,
        "reason": reason,
        "input_count": presented.len(),
        "count": texts.len(),
        "facts": texts,
        "entries": entries
            .iter()
            .map(|(text, expiry)| json!({ "text": text, "expiry": expiry }))
            .collect::<Vec<Value>>(),
    }))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid proposals-wall arguments: {err}"))?;
    run(&args)
}
