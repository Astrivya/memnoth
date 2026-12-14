//! Wave-6 F129 — CI/review context bots: pre-merge governed checks.
//!
//! A bot suggestion is a claim about a changed file, made before merge. The
//! governance rule here is receipt-carrying: a suggestion exists only when it
//! carries the trim receipt for the context it was built from. A finding with
//! no receipt produces no suggestion — it is named in the receipt as blocked,
//! never silently dropped. This module is the pure decision core: findings
//! arrive as values and a receipt leaves as a value. It reads no files, opens
//! no vault, touches no network, holds no state between calls and calls no
//! model.
//!
//! # Pair form
//!
//! [`suggest`] takes `(head, trim_receipt)` pairs. `head` is
//! `"<file>: <claim>"` (split on the first `": "`), or a bare claim when the
//! finding supplies no file — then `file` is empty, stated rather than
//! invented. [`run`] additionally accepts explicit object rows
//! `{"file", "claim", "trim_receipt"}` and `[file, claim, trim_receipt]`
//! triples, so a caller holding the fields separately never packs them.
//!
//! # Counts
//!
//! Every finding is accounted for: `findings == suggestion_count +
//! blocked_count`, in input order. A blocked row says why: a missing trim
//! receipt, or a missing claim.
//!
//! # Integration left to the parent task (this file does not edit those files)
//!   * `src/lib.rs`: `pub mod review_bots;`
//!   * `src/cli.rs`: a hidden verb carrying a `Value` argument object
//!   * `src/commands.rs`: call `review_bots::run(&args)?` and put the receipt
//!     in the verb's JSON answer

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-review-bots/1";

/// One pre-merge suggestion, carrying the receipt it was governed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The file the claim is about; empty when the finding supplied none.
    pub file: String,
    /// What the bot claims about that file.
    pub claim: String,
    /// The trim receipt for the context behind the claim. Never empty on a
    /// suggestion this module emits: no receipt, no suggestion.
    pub trim_receipt: String,
}

impl Suggestion {
    /// The JSON row used in receipts.
    pub fn to_value(&self) -> Value {
        json!({
            "file": self.file,
            "claim": self.claim,
            "trim_receipt": self.trim_receipt,
        })
    }
}

/// Trimmed text, or `None` when nothing but whitespace was supplied.
fn present(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// Split a pair-form head into `(file, claim)` on the first `": "`.
///
/// A head with no separator is a bare claim and an empty file: the file was
/// not supplied, so it is stated as empty rather than guessed from the claim.
fn split_head(head: &str) -> (String, String) {
    let head = head.trim();
    match head.split_once(": ") {
        Some((file, claim)) => (file.trim().to_string(), claim.trim().to_string()),
        None => (String::new(), head.to_string()),
    }
}

/// Build a suggestion when the claim and the trim receipt are both present.
///
/// The receipt is the gate: an empty or whitespace-only receipt blocks the
/// suggestion outright. The file is not gated — a finding may legitimately
/// name no file — but it is carried exactly as supplied (trimmed).
fn suggestion_from(file: &str, claim: &str, trim_receipt: &str) -> Option<Suggestion> {
    Some(Suggestion {
        file: file.trim().to_string(),
        claim: present(claim)?,
        trim_receipt: present(trim_receipt)?,
    })
}

/// Why a finding produced no suggestion, naming the missing piece.
fn blocked_reason(claim: &str, trim_receipt: &str) -> String {
    if present(trim_receipt).is_none() {
        "missing trim receipt: no suggestion without a receipt".to_string()
    } else if present(claim).is_none() {
        "missing claim: nothing to suggest".to_string()
    } else {
        "blocked".to_string()
    }
}

/// Turn findings into the suggestions that carry a trim receipt.
///
/// Each finding is a `(head, trim_receipt)` pair (see the module docs for the
/// head form). Findings with an empty receipt — or an empty claim — produce
/// no suggestion; [`run`] names those as blocked so nothing vanishes.
pub fn suggest(findings: &[(String, String)]) -> Vec<Suggestion> {
    findings
        .iter()
        .filter_map(|(head, trim_receipt)| {
            let (file, claim) = split_head(head);
            suggestion_from(&file, &claim, trim_receipt)
        })
        .collect()
}

/// One string field of an object row: absent or `null` reads as empty (the
/// row is then blocked and named), a non-string field is malformed input.
fn object_field(row: &Value, name: &str) -> Result<String> {
    match row.get(name) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(value) => value
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| anyhow!("finding '{name}' must be a string")),
    }
}

/// Resolve one `findings` row to `(file, claim, trim_receipt)`.
///
/// Rows may be `{"file", "claim", "trim_receipt"}` objects, `[file, claim,
/// trim_receipt]` triples, or `[head, trim_receipt]` pairs as [`suggest`]
/// takes them. Any other shape is an error, not a guessed finding.
fn parse_row(row: &Value) -> Result<(String, String, String)> {
    if row.is_object() {
        return Ok((
            object_field(row, "file")?,
            object_field(row, "claim")?,
            object_field(row, "trim_receipt")?,
        ));
    }
    if let Some(pair) = row.as_array() {
        let text = |index: usize| -> Result<String> {
            pair.get(index)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| anyhow!("finding row elements must be strings"))
        };
        return match pair.len() {
            2 => {
                let (file, claim) = split_head(&text(0)?);
                Ok((file, claim, text(1)?))
            }
            3 => Ok((text(0)?, text(1)?, text(2)?)),
            _ => Err(anyhow!(
                "finding row must be an object, a pair, or a triple"
            )),
        };
    }
    Err(anyhow!(
        "finding row must be an object, a pair, or a triple"
    ))
}

/// CLI-shaped entry point: read a `findings` array from a JSON object and
/// return one receipt carrying the suggestions, the blocked findings with
/// their reasons, and counts that reconcile
/// (`findings == suggestion_count + blocked_count`).
///
/// A missing or empty trim receipt blocks its finding rather than failing
/// the run: the receipt names it, so a pre-merge check can show exactly
/// which claims were withheld and why. Malformed rows (wrong shapes, wrong
/// types) are errors, never findings.
pub fn run(args: &Value) -> Result<Value> {
    let rows = args
        .get("findings")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("review-bots.run needs a 'findings' array"))?;
    let mut suggestions: Vec<Suggestion> = Vec::new();
    let mut blocked: Vec<Value> = Vec::new();
    for row in rows {
        let (file, claim, trim_receipt) = parse_row(row)?;
        match suggestion_from(&file, &claim, &trim_receipt) {
            Some(suggestion) => suggestions.push(suggestion),
            None => {
                let reason = blocked_reason(&claim, &trim_receipt);
                blocked.push(json!({
                    "file": file,
                    "claim": claim,
                    "reason": reason,
                }));
            }
        }
    }
    let findings = rows.len();
    let suggestion_count = suggestions.len();
    let blocked_count = blocked.len();
    Ok(json!({
        "schema": SCHEMA,
        "event": "review_suggestions",
        "findings": findings,
        "suggestion_count": suggestion_count,
        "blocked_count": blocked_count,
        "reconciled": findings == suggestion_count + blocked_count,
        "suggestions": suggestions.iter().map(Suggestion::to_value).collect::<Vec<Value>>(),
        "blocked": blocked,
    }))
}
