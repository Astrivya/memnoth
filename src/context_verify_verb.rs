//! `mn context verify` — re-derive a settled turn's context receipt from the
//! session file.
//!
//! [`crate::context_verify`] is a pure core: it re-hashes recorded layer pieces
//! and fails closed on a mismatch, but nothing reaches it from a command. This
//! module is the wiring point. It reads the real session tape, selects a
//! settled turn (a receipt row), and hands the turn's recorded
//! `mn-context-receipt/1` document and its assembled pieces to the core's
//! [`verify`]. The verdict is reported as either an exact re-derivation or a
//! *named* mismatch — never a bare "failed".
//!
//! The read is strictly read-only and content-free. The report carries hashes,
//! counts, slot names and reason labels only; prompt bytes, piece text and
//! credentials are never copied into it. [`redaction_closed`] checks that
//! invariant on the finished report and [`run`] refuses to return a report that
//! breaks it. Redaction starts from an allow-list, never from a filter over the
//! whole tape: there is no path from a secret in the session to the output.
//!
//! The additive tape fields this reader understands are
//! `"context_receipt"` (the `mn-context-receipt/1` document) and
//! `"context_pieces"` (`[{layer, slot, text}]`, the pieces actually assembled).
//! They sit on the receipt row, which the session crate classifies by its
//! `prefix_hash` and ignores unknown fields on, so older sessions stay
//! readable. A session without them earns `unreconstructable:<named gap>` —
//! the core is never asked to guess a prefix it was not given.
//!
//! The module is deliberately dependency-light so it can be exercised
//! standalone (`rustc --test tests/context_verify_verb.rs`) with the pure core
//! path-included, before `lib.rs` declares it as a module.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use memnoth_context::{Layer, Piece, hex};
use serde_json::{Value, json};

use crate::context_verify::{ContextReceipt, VerifyError, is_prefix_layer, piece_digest, verify};

/// Schema tag on every report this verb returns.
pub const SCHEMA: &str = "mn-context-verify-report/1";
/// Session receipt-row field holding the `mn-context-receipt/1` document.
pub const SESSION_FIELD: &str = "context_receipt";
/// Session receipt-row field holding the assembled layer pieces with text.
pub const PIECES_FIELD: &str = "context_pieces";

/// Why this verb could not produce a report. Verification *outcomes* (a match,
/// a named divergence, or an honestly unreconstructable turn) are not errors:
/// they are returned in the report. Only an unreadable file or a breach of the
/// redaction invariant is an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextVerifyError {
    /// The session file could not be read.
    Io(String),
    /// A line or field had the wrong shape.
    Invalid(String),
    /// The redaction allow-list check failed; nothing is returned.
    Redaction(String),
}

impl fmt::Display for ContextVerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(detail) => write!(f, "cannot read session: {detail}"),
            Self::Invalid(detail) => write!(f, "invalid session tape: {detail}"),
            Self::Redaction(detail) => write!(f, "redaction closure failed: {detail}"),
        }
    }
}

impl std::error::Error for ContextVerifyError {}

/// Result type used by this verb. A single-parameter alias so the public
/// signature reads `run(args: &VerifyArgs) -> Result<Value>`.
pub type Result<T> = std::result::Result<T, ContextVerifyError>;

/// Input to [`run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyArgs {
    /// Path to the `.jsonl` session file holding the settled turn.
    pub session: PathBuf,
    /// Zero-based receipt index; `None` selects the most recent settled turn.
    pub turn: Option<usize>,
}

/// One receipt row recovered from the tape, before interpretation.
struct SettledTurn {
    index: usize,
    receipt: Option<Value>,
    pieces: Option<Value>,
    prompt_recorded: bool,
}

/// Keys that must never appear in a report. A report is built from an
/// allow-list of metadata, so none of these are expected; this is the closing
/// check, not the mechanism that keeps content out.
const FORBIDDEN_KEYS: &[&str] = &[
    "prompt",
    "content",
    "text",
    "before",
    "after",
    "secret",
    "token",
    "password",
    "credential",
    "authorization",
    "api_key",
    "apikey",
    "body",
    "raw",
];

/// Shapes that must never appear in a report string. Hashes are `hex(u64)`
/// labels (digits and `a`..`f`), so none of these can occur in legitimate
/// output.
const SECRET_MARKERS: &[&str] = &["sk-", "Bearer ", "-----BEGIN", "eyJ", "token=", "api_key="];

/// Whether a report is closed under redaction: no content-bearing key and no
/// credential-shaped string anywhere in the tree.
pub fn redaction_closed(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().all(|(key, child)| {
            let lowered = key.to_ascii_lowercase();
            !FORBIDDEN_KEYS.contains(&lowered.as_str()) && redaction_closed(child)
        }),
        Value::Array(items) => items.iter().all(redaction_closed),
        Value::String(text) => !SECRET_MARKERS.iter().any(|marker| text.contains(marker)),
        _ => true,
    }
}

/// Read the receipt rows of a session tape, in file order. A receipt row is
/// classified exactly as the session crate classifies it: it has a
/// `prefix_hash` and no `role`. Unknown additive fields are carried as raw
/// values; they are interpreted only in [`run`], where a named gap can be
/// reported instead of failing the read.
fn settled_turns(path: &Path) -> Result<Vec<SettledTurn>> {
    let tape = fs::read_to_string(path)
        .map_err(|error| ContextVerifyError::Io(format!("{}: {error}", path.display())))?;
    let mut turns = Vec::new();
    for (line_number, line) in tape.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: Value = serde_json::from_str(line).map_err(|error| {
            ContextVerifyError::Invalid(format!("torn-tail@line {}: {error}", line_number + 1))
        })?;
        if row.get("role").is_some() || row.get("prefix_hash").is_none() {
            continue;
        }
        let index = turns.len();
        turns.push(SettledTurn {
            index,
            receipt: row.get(SESSION_FIELD).cloned(),
            pieces: row.get(PIECES_FIELD).cloned(),
            prompt_recorded: row
                .get("prompt")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty()),
        });
    }
    Ok(turns)
}

/// Rebuild the assembler's `Piece`s from the additive tape field. Only the
/// bytes that feed the stable hash are read: layer ordinal, slot and text.
/// Slot names are process-lifetime because `Piece` borrows a `&'static str`.
fn pieces_from(value: Option<&Value>) -> std::result::Result<Vec<Piece>, String> {
    let rows = value
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing '{PIECES_FIELD}'"))?;
    rows.iter()
        .enumerate()
        .map(|(position, row)| {
            let object = row
                .as_object()
                .ok_or_else(|| format!("{PIECES_FIELD}[{position}] is not an object"))?;
            let ordinal = object
                .get("layer")
                .and_then(Value::as_u64)
                .and_then(|number| u8::try_from(number).ok())
                .ok_or_else(|| format!("{PIECES_FIELD}[{position}] has no layer ordinal"))?;
            let layer = match ordinal {
                0 => Layer::Global,
                1 => Layer::Project,
                2 => Layer::Session,
                3 => Layer::Turn,
                other => return Err(format!("unknown layer ordinal {other}")),
            };
            let slot = object
                .get("slot")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{PIECES_FIELD}[{position}] has no slot"))?;
            let text = object
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{PIECES_FIELD}[{position}] has no text"))?;
            Ok(Piece {
                layer,
                slot: Box::leak(slot.to_string().into_boxed_str()),
                text: text.to_string(),
            })
        })
        .collect()
}

/// Find the first supplied prefix piece whose digest is not admitted by the
/// receipt, so a failure can name a slot instead of only reporting two hashes.
fn divergent_piece(
    receipt: &ContextReceipt,
    pieces: &[Piece],
) -> Option<(String, Option<u64>, u64)> {
    let mut recorded: HashMap<&str, Vec<u64>> = HashMap::new();
    for piece in &receipt.pieces {
        if is_prefix_layer(piece.layer) {
            recorded
                .entry(piece.slot.as_str())
                .or_default()
                .push(piece.hash);
        }
    }
    for piece in pieces {
        if !is_prefix_layer(piece.layer.index() as u8) {
            // Tail content may drift every turn; it never feeds the prefix.
            continue;
        }
        let digest = piece_digest(piece);
        let is_admitted = if let Some(digests) = recorded.get_mut(piece.slot) {
            match digests.iter().position(|candidate| *candidate == digest) {
                Some(position) => {
                    digests.remove(position);
                    true
                }
                None => false,
            }
        } else {
            false
        };
        if !is_admitted {
            let expected = recorded
                .get(piece.slot)
                .and_then(|digests| digests.first())
                .copied();
            return Some((piece.slot.to_string(), expected, digest));
        }
    }
    None
}

/// Turn a verifier error into a verdict label plus the two hashes that explain
/// it. A recorded-hash-only divergence has no changed piece to name, so it is
/// named `divergent@prefix-hash` rather than blaming an innocent slot.
fn name_failure(
    receipt: &ContextReceipt,
    pieces: &[Piece],
    error: &VerifyError,
) -> (String, Option<String>, Option<String>) {
    match error {
        VerifyError::PrefixMismatch {
            recorded,
            recomputed,
        } => match divergent_piece(receipt, pieces) {
            Some((slot, expected, digest)) => (
                format!("divergent@piece {slot}"),
                expected.map(hex),
                Some(hex(digest)),
            ),
            None => (
                "divergent@prefix-hash".to_string(),
                Some(recorded.clone()),
                Some(recomputed.clone()),
            ),
        },
        VerifyError::IncompleteReceipt(detail) => match divergent_piece(receipt, pieces) {
            Some((slot, expected, digest)) => (
                format!("divergent@piece {slot}"),
                expected.map(hex),
                Some(hex(digest)),
            ),
            None => (format!("unreconstructable:{detail}"), None, None),
        },
        VerifyError::InvalidReceipt(detail) => (format!("unreconstructable:{detail}"), None, None),
        VerifyError::MalformedPrefixHash(value) => (
            format!("unreconstructable:malformed-prefix-hash {value}"),
            None,
            None,
        ),
        VerifyError::MissingPrefixHash => (
            "unreconstructable:missing-prefix-hash".to_string(),
            None,
            None,
        ),
    }
}

fn with_outcome(report: &mut Value, verdict: &str, matched: &str, summary: String) {
    report["verdict"] = json!(verdict);
    report["match"] = json!(matched);
    report["summary"] = json!(summary);
}

/// Close the report: no output leaves this module unless it passes the
/// redaction allow-list. A breach is an error, never a warning.
fn finish(report: Value) -> Result<Value> {
    if !redaction_closed(&report) {
        return Err(ContextVerifyError::Redaction(
            "report contains a content-bearing field or a credential-shaped string".to_string(),
        ));
    }
    Ok(report)
}

/// Re-derive one settled turn and return a content-free verdict receipt.
///
/// `Ok` carries a report for every verification outcome, including a named
/// mismatch and an honest `unreconstructable:` gap; the caller decides the exit
/// code from `report["verdict"]`. `Err` is reserved for an unreadable session
/// and for a redaction breach. Nothing is written, no model is contacted, and
/// no prompt or piece text is copied into the report.
pub fn run(args: &VerifyArgs) -> Result<Value> {
    let turns = settled_turns(&args.session)?;
    let chosen = match args.turn {
        Some(index) => turns.get(index),
        None => turns.last(),
    };

    let Some(chosen) = chosen else {
        let mut report = json!({
            "schema": SCHEMA,
            "verb": "context-verify",
            "read_only": true,
            "turn": args.turn,
            "redaction": "closed",
        });
        with_outcome(
            &mut report,
            "unreconstructable:turn-not-recorded",
            "not-recorded",
            "no settled turn was recorded in this session; nothing re-derived".to_string(),
        );
        return finish(report);
    };

    let mut report = json!({
        "schema": SCHEMA,
        "verb": "context-verify",
        "read_only": true,
        "turn": chosen.index,
        "prompt_recorded": chosen.prompt_recorded,
        "redaction": "closed",
    });

    let Some(receipt_value) = chosen.receipt.clone() else {
        with_outcome(
            &mut report,
            "unreconstructable:context-receipt-not-recorded",
            "not-recorded",
            "this turn has no context receipt; the core was not asked to guess a prefix"
                .to_string(),
        );
        return finish(report);
    };

    let pieces = match pieces_from(chosen.pieces.as_ref()) {
        Ok(pieces) => pieces,
        Err(gap) => {
            with_outcome(
                &mut report,
                &format!("unreconstructable:{gap}"),
                "not-recorded",
                format!("the assembled pieces were not recorded: {gap}"),
            );
            return finish(report);
        }
    };

    let receipt_json = match serde_json::to_string(&receipt_value) {
        Ok(json) => json,
        Err(error) => {
            with_outcome(
                &mut report,
                "unreconstructable:receipt-not-serialisable",
                "not-recorded",
                format!("the recorded receipt could not be read: {error}"),
            );
            return finish(report);
        }
    };
    let receipt: ContextReceipt = match serde_json::from_value(receipt_value) {
        Ok(receipt) => receipt,
        Err(error) => {
            with_outcome(
                &mut report,
                "unreconstructable:receipt-malformed",
                "not-recorded",
                format!("the recorded receipt is not a context receipt: {error}"),
            );
            return finish(report);
        }
    };

    match verify(&receipt_json, &pieces) {
        Ok(verdict) => {
            report["recorded_prefix_hash"] = json!(verdict.recorded_prefix_hash);
            report["recomputed_prefix_hash"] = json!(verdict.recomputed_prefix_hash);
            report["prefix_pieces"] = json!(verdict.prefix_pieces);
            report["dropped"] = json!(
                verdict
                    .dropped
                    .iter()
                    .map(|drop| json!({"slot": drop.slot, "reason": drop.reason}))
                    .collect::<Vec<_>>()
            );
            with_outcome(
                &mut report,
                "rederived",
                "exact",
                format!(
                    "exact re-derivation on turn {} — prefix {}",
                    chosen.index, verdict.recomputed_prefix_hash
                ),
            );
        }
        Err(error) => {
            let (verdict, expected, recomputed) = name_failure(&receipt, &pieces, &error);
            if let Some(expected) = expected {
                report["expected_hash"] = json!(expected);
            }
            if let Some(recomputed) = recomputed {
                report["recomputed_hash"] = json!(recomputed);
            }
            let summary = format!("turn {} could not be re-derived: {verdict}", chosen.index);
            with_outcome(&mut report, &verdict, "named-mismatch", summary);
        }
    }

    finish(report)
}

/// One-line human form of a report, for the CLI renderer. It reads only the
/// summary the report already carries; no tape content is involved.
pub fn render(report: &Value) -> String {
    report
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("context verification produced no summary")
        .to_string()
}
