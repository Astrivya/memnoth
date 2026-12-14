//! Wave-6 F169 — Open-core boundary grep.
//!
//! The public tree must never name a private path or crate. This module is
//! the pure scanner behind that check: given the lines of a file and the
//! forbidden tokens for the boundary, it reports *where* the boundary was
//! crossed — by line number — and nothing else.
//!
//! The receipt deliberately carries no line text and no matched token. A
//! violation report is pasted into CI logs and public issues; echoing the
//! offending line would publish the very token the boundary exists to keep
//! out. Counts and line numbers are enough to find and fix the leak.
//!
//! An empty scan is not a pass. `lines_scanned: 0` (or a token list with no
//! usable tokens) reports `no-input` / `no-tokens` with `passed: false`, so
//! a misconfigured job cannot read as a clean tree. The target metric is
//! `leakage_incidents: 0` over a scan that actually ran.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-oss-boundary/1";

/// Whether `line` contains any forbidden private path/crate token.
///
/// Empty tokens are ignored: the empty string is contained in every line,
/// so counting it would flag the whole tree. Matching is a plain
/// case-sensitive substring check — boundary tokens are paths and crate
/// names, which are case-sensitive by construction.
pub fn scan_line(line: &str, forbidden: &[&str]) -> bool {
    forbidden
        .iter()
        .any(|token| !token.is_empty() && line.contains(token))
}

/// Scan `lines` against `forbidden` and build the boundary receipt.
///
/// The receipt counts violations and names their 1-based line numbers. It
/// never echoes a line or a matched token. `passed` is true only for a
/// scan that ran over at least one line with at least one usable token
/// and found nothing; every other outcome says why it did not pass.
pub fn report(lines: &[String], forbidden: &[&str]) -> Value {
    let usable: Vec<&str> = forbidden
        .iter()
        .copied()
        .filter(|t| !t.is_empty())
        .collect();
    let violation_lines: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| scan_line(line, &usable))
        .map(|(index, _)| index + 1)
        .collect();
    let violations = violation_lines.len();
    let (status, passed, reason): (&str, bool, &str) = if lines.is_empty() {
        (
            "no-input",
            false,
            "no lines were scanned; an empty scan proves nothing",
        )
    } else if violations > 0 {
        (
            "violations-found",
            false,
            "forbidden boundary token(s) found; see violation_lines",
        )
    } else if usable.is_empty() {
        (
            "no-tokens",
            false,
            "no forbidden tokens configured; nothing was checked",
        )
    } else {
        (
            "clean",
            true,
            "no forbidden boundary token found in any scanned line",
        )
    };
    json!({
        "schema": SCHEMA,
        "status": status,
        "passed": passed,
        "lines_scanned": lines.len(),
        "forbidden_tokens": usable.len(),
        "violations": violations,
        "leakage_incidents": violations,
        "violation_lines": violation_lines,
        "reason": reason,
    })
}

/// Parse a string array out of a JSON object.
fn string_array(args: &Value, key: &str) -> Result<Vec<String>> {
    let items = args
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing '{key}' array"))?;
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let text = item
            .as_str()
            .ok_or_else(|| anyhow!("'{key}[{index}]' is not a string"))?;
        out.push(text.to_string());
    }
    Ok(out)
}

/// CLI-shaped entry point: read `lines` and `forbidden` string arrays from
/// a JSON object and return the boundary receipt.
///
/// Errors when either array is missing, is not an array, or holds a
/// non-string, so malformed input can never be mistaken for a clean scan.
pub fn run(args: &Value) -> Result<Value> {
    let lines = string_array(args, "lines")?;
    let forbidden = string_array(args, "forbidden")?;
    let tokens: Vec<&str> = forbidden.iter().map(String::as_str).collect();
    Ok(report(&lines, &tokens))
}
