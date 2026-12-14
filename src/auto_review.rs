//! Wave-6 HA-43 — Classifier auto-review mode core.
//!
//! Given a change set, [`classify`] decides the risk and whether a change may
//! be auto-reviewed. The rule is deliberately narrow: a set is `low` only
//! when it is non-empty, every change is small (`lines <= 50`), and no change
//! touches authentication. Anything else is `high` and always needs a human.
//! An empty set is neither: it is `unverified`, because nothing there is not
//! proof that something is low risk.
//!
//! [`run`] is the JSON receipt form of the same decision. It never defaults a
//! missing field to a safe-looking value: a change without an explicit
//! `touches_auth` flag is malformed input, not a non-auth change.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-auto-review/1";

/// Largest change (in lines) that can still be low risk.
pub const MAX_LOW_RISK_LINES: u64 = 50;

/// One changed file in a change set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Path of the changed file, as named in the offending lists.
    pub path: String,
    /// Lines changed in this file.
    pub lines: u64,
    /// Whether this change touches authentication.
    pub touches_auth: bool,
}

/// Classify `changes` and return the receipt.
///
/// * `risk` is `"low"` only when the set is non-empty, every change is at
///   most [`MAX_LOW_RISK_LINES`] lines, and none touches authentication.
/// * Otherwise a non-empty set is `"high"`; `offending_paths` (and the
///   `auth_paths` / `oversize_paths` splits) name exactly what disqualified
///   it, and `reasons` states why per path.
/// * An empty set is `"unverified"` with `verified: false`.
/// * `auto_review` is true only for `low`; `human_review` is its inverse, so
///   high-risk and unverified sets always route to a person.
pub fn classify(changes: &[Change]) -> Value {
    let total_lines = changes
        .iter()
        .fold(0u64, |sum, change| sum.saturating_add(change.lines));

    if changes.is_empty() {
        return json!({
            "schema": SCHEMA,
            "risk": "unverified",
            "verified": false,
            "auto_review": false,
            "human_review": true,
            "change_count": 0,
            "total_lines": 0,
            "max_low_risk_lines": MAX_LOW_RISK_LINES,
            "offending_paths": [],
            "auth_paths": [],
            "oversize_paths": [],
            "reasons": ["empty change set: nothing to verify"],
        });
    }

    let mut offending_paths: Vec<String> = Vec::new();
    let mut auth_paths: Vec<String> = Vec::new();
    let mut oversize_paths: Vec<String> = Vec::new();
    let mut reasons: Vec<String> = Vec::new();
    for change in changes {
        let offending = change.lines > MAX_LOW_RISK_LINES || change.touches_auth;
        if !offending {
            continue;
        }
        if !offending_paths.contains(&change.path) {
            offending_paths.push(change.path.clone());
        }
        if change.touches_auth {
            auth_paths.push(change.path.clone());
            reasons.push(format!("{} touches authentication", change.path));
        }
        if change.lines > MAX_LOW_RISK_LINES {
            oversize_paths.push(change.path.clone());
            reasons.push(format!(
                "{} exceeds the low-risk size limit ({} > {} lines)",
                change.path, change.lines, MAX_LOW_RISK_LINES
            ));
        }
    }

    let low = offending_paths.is_empty();
    if low {
        reasons.push("every change is small and none touches authentication".to_string());
    }

    json!({
        "schema": SCHEMA,
        "risk": if low { "low" } else { "high" },
        "verified": true,
        "auto_review": low,
        "human_review": !low,
        "change_count": changes.len(),
        "total_lines": total_lines,
        "max_low_risk_lines": MAX_LOW_RISK_LINES,
        "offending_paths": offending_paths,
        "auth_paths": auth_paths,
        "oversize_paths": oversize_paths,
        "reasons": reasons,
    })
}

/// Read the `changes` array (or a bare top-level array) from `args`.
fn changes_from(args: &Value) -> Result<Vec<Change>> {
    if let Some(action) = args.get("action").and_then(Value::as_str) {
        if action != "classify" {
            return Err(anyhow!("unknown auto-review action '{action}'"));
        }
    }
    let array_value = if args.is_array() {
        args
    } else {
        args.get("changes")
            .ok_or_else(|| anyhow!("missing 'changes' array"))?
    };
    let array = array_value
        .as_array()
        .ok_or_else(|| anyhow!("missing 'changes' array"))?;
    array
        .iter()
        .map(|entry| {
            let path = entry
                .get("path")
                .and_then(Value::as_str)
                .filter(|path| !path.is_empty())
                .ok_or_else(|| anyhow!("change 'path' must be a non-empty string"))?;
            let lines = entry
                .get("lines")
                .and_then(Value::as_u64)
                .ok_or_else(|| anyhow!("change 'lines' must be a non-negative integer"))?;
            let touches_auth = entry
                .get("touches_auth")
                .and_then(Value::as_bool)
                .ok_or_else(|| anyhow!("change 'touches_auth' must be a boolean"))?;
            Ok(Change {
                path: path.to_string(),
                lines,
                touches_auth,
            })
        })
        .collect()
}

/// CLI-shaped entry point: classify the change set in `args` and return the
/// same receipt [`classify`] builds.
///
/// Input is `{"action": "classify", "changes": [...]}` (`action` optional),
/// a bare `{"changes": [...]}` object, or a bare changes array. Each change
/// needs `path` (non-empty string), `lines` (non-negative integer) and
/// `touches_auth` (boolean). Malformed input is an error, never a silent
/// `low` verdict; an empty array is valid input and returns `unverified`.
pub fn run(args: &Value) -> Result<Value> {
    let changes = changes_from(args)?;
    Ok(classify(&changes))
}
