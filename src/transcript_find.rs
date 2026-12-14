//! Wave-6 HA-13 — Transcript find and scroll core.
//!
//! Pure model: no I/O, no clock, no global state. The caller owns the
//! rendered transcript lines and how many of them it has already seen;
//! this module owns only the search arithmetic — which lines match, which
//! match comes next, and whether anything new sits below the seen mark.
//!
//! Rules:
//!
//! * Matching is case-sensitive. An empty needle matches nothing rather
//!   than every line, so a cleared search box shows no hits.
//! * [`next_match`] wraps: past the last match it returns the first one,
//!   and with no matches it returns `None`.
//! * [`new_below`] is honest arithmetic only: it is true exactly when
//!   `seen < total`. A caller that has seen everything (or more) is
//!   never told there is something new below.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-transcript-find/1";

/// Indexes of the lines containing `needle`, in line order.
///
/// Matching is case-sensitive: a line holding `alpha` does not match the
/// needle `Alpha`. An empty needle matches nothing.
pub fn find(lines: &[String], needle: &str) -> Vec<usize> {
    if needle.is_empty() {
        return Vec::new();
    }
    lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| line.contains(needle).then_some(index))
        .collect()
}

/// The next match strictly after `after`, wrapping to the first match.
///
/// With `after: None` this is the first match. When no match sits after
/// `after`, the first match is returned again so repeated "next" steps
/// cycle through every hit. An empty `matches` slice yields `None`.
pub fn next_match(matches: &[usize], after: Option<usize>) -> Option<usize> {
    let first = *matches.first()?;
    Some(match after {
        None => first,
        Some(after) => matches
            .iter()
            .copied()
            .find(|&candidate| candidate > after)
            .unwrap_or(first),
    })
}

/// Whether unseen lines exist below the seen mark: `seen < total`.
///
/// Equal counts mean everything has been seen; a `seen` count past
/// `total` is an over-count and likewise reports nothing new.
pub fn new_below(total: usize, seen: usize) -> bool {
    seen < total
}

/// Read an optional non-negative integer field, treating a missing or
/// null field as `None`.
fn parse_optional_usize(args: &Value, key: &str) -> Result<Option<usize>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .map(Some)
            .ok_or_else(|| anyhow!("'{key}' is not a non-negative integer")),
    }
}

/// CLI-shaped entry point: search `lines` for `needle` and return a
/// receipt stating the matches, the next match after the optional
/// `after` line index, and whether anything sits below the optional
/// `seen` count.
///
/// A missing `seen` defaults to the full line count — nothing is claimed
/// new below that the caller did not count. Errors when `lines` is
/// missing or holds a non-string, when `needle` is missing or not a
/// string, or when `after`/`seen` is present but not a non-negative
/// integer, so malformed input can never read as an empty result.
pub fn run(args: &Value) -> Result<Value> {
    let needle = args
        .get("needle")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'needle' string"))?;
    let raw_lines = args
        .get("lines")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'lines' array"))?;
    let mut lines = Vec::with_capacity(raw_lines.len());
    for (index, raw_line) in raw_lines.iter().enumerate() {
        let line = raw_line
            .as_str()
            .ok_or_else(|| anyhow!("'lines[{index}]' is not a string"))?;
        lines.push(line.to_owned());
    }

    let total = lines.len();
    let seen = parse_optional_usize(args, "seen")?.unwrap_or(total);
    let after = parse_optional_usize(args, "after")?;
    let matches = find(&lines, needle);
    let receipt = json!({
        "schema": SCHEMA,
        "matches": matches,
        "count": matches.len(),
        "next": next_match(&matches, after),
        "total": total,
        "seen": seen,
        "unseen": total.saturating_sub(seen),
        "new_below": new_below(total, seen),
    });
    Ok(receipt)
}
