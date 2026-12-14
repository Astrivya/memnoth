//! Wave-6 HA-24 replay pieces: a settled turn is re-derived from the identities of
//! its pieces, persisted in order — never from a count, which cannot name
//! which pieces settled once an append is torn.
//!
//! Each piece is one `id|kind|text` line. [`load_tolerant`] tolerates a torn
//! final line (an append interrupted mid-write) by skipping and counting it;
//! it never invents the missing remainder. A malformed line anywhere else is
//! interior corruption: loading stops there, and [`run`] refuses the call
//! naming the offending line instead of silently dropping settled pieces.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-replay-pieces/1";

/// One settled piece of a turn: a stable identity, its kind and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// The persisted identity replayed on resume. Counts are not persisted.
    pub id: String,
    /// What sort of piece this is, reported verbatim.
    pub kind: String,
    /// The piece body. May itself contain `|`.
    pub text: String,
}

/// Re-derive the settled turn: the piece ids in persisted order.
pub fn rederive(pieces: &[Piece]) -> Vec<String> {
    pieces.iter().map(|piece| piece.id.clone()).collect()
}

/// Parse one `id|kind|text` line; `None` when torn or malformed.
fn parse_line(line: &str) -> Option<Piece> {
    let mut parts = line.splitn(3, '|');
    let id = parts.next()?;
    let kind = parts.next()?;
    let text = parts.next()?;
    if id.trim().is_empty() || kind.trim().is_empty() {
        return None;
    }
    Some(Piece {
        id: id.to_string(),
        kind: kind.to_string(),
        text: text.to_string(),
    })
}

/// Load pieces from `id|kind|text` lines, tolerating a torn final line.
///
/// Returns the pieces read and the number of torn lines skipped (at most
/// one: the final line). A malformed non-final line stops the load at the
/// corruption point; pieces after it are not guessed at. A blank final line
/// is a terminator artifact and is skipped uncounted.
pub fn load_tolerant(lines: &[String]) -> (Vec<Piece>, usize) {
    let mut pieces = Vec::new();
    let mut torn_lines = 0usize;
    for (index, line) in lines.iter().enumerate() {
        let is_last = index + 1 == lines.len();
        if is_last && line.trim().is_empty() {
            break;
        }
        match parse_line(line) {
            Some(piece) => pieces.push(piece),
            None if is_last => torn_lines += 1,
            None => break,
        }
    }
    (pieces, torn_lines)
}

/// Receipt call: re-derive a settled turn from persisted piece lines.
///
/// Input is a JSON object with `lines` (array of `id|kind|text` strings) and
/// an optional `action` (`rederive`, the default). A torn final line is
/// skipped and reported as `torn_lines`; a malformed non-final line fails
/// the call naming its 1-based line number.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a replay-pieces call needs a JSON object");
    }
    let action = match input.get("action") {
        None => "rederive",
        Some(Value::String(label)) => label.as_str(),
        Some(_) => bail!("`action` must be a string"),
    };
    if action != "rederive" {
        bail!("unknown replay-pieces action `{action}`");
    }
    let lines = parse_lines(input)?;
    for (index, line) in lines.iter().enumerate() {
        let is_last = index + 1 == lines.len();
        if !is_last && parse_line(line).is_none() {
            bail!(
                "malformed piece line {}: expected `id|kind|text`",
                index + 1
            );
        }
    }
    let (pieces, torn_lines) = load_tolerant(&lines);
    Ok(json!({
        "schema": SCHEMA,
        "action": action,
        "ids": rederive(&pieces),
        "count": pieces.len(),
        "torn_lines": torn_lines,
        "pieces": pieces.iter().map(|piece| json!({
            "id": piece.id,
            "kind": piece.kind,
            "text": piece.text,
        })).collect::<Vec<_>>(),
    }))
}

/// The caller's piece lines; absent or null means no lines.
fn parse_lines(input: &Value) -> Result<Vec<String>> {
    match input.get("lines") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                Value::String(line) => Ok(line.clone()),
                _ => Err(anyhow!("`lines[{index}]` must be a string")),
            })
            .collect(),
        Some(_) => bail!("`lines` must be an array of strings"),
    }
}
