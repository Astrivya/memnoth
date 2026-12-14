//! Wave-6 HA-10 — Plain-mode sweep: zero decorative glyphs on a plain surface.
//!
//! Screen-reader plain mode still reaches lines drawn with box-drawing,
//! block-element and geometric-shape glyphs — rules, corners, fills — that a
//! speech synthesizer reads aloud as noise. This module is the sweep that
//! keeps a plain surface honest:
//!
//! * [`render_line`] is the per-line gate. In plain mode every glyph in
//!   U+2500..=U+25FF (box drawing, block elements, geometric shapes) becomes
//!   a space, one space per glyph, so character positions and column layout
//!   survive. Outside plain mode the line is returned untouched.
//! * [`sweep`] is the audit. It counts decorative glyphs per line over a
//!   whole surface without rendering anything, so a caller can prove a
//!   rendered surface is clean — or find the line that is not.
//! * [`run`] is the CLI-shaped receipt: render every supplied line under the
//!   requested mode, then re-sweep the rendered lines and report the count
//!   that remains. In plain mode that remainder must be zero; the receipt
//!   says so from a fresh count, never from the renderer's own say-so.
//!
//! Scope is exactly the U+2500..=U+25FF range. Braille progress frames and
//! other symbols outside it are not decorative *drawing* glyphs and are
//! governed elsewhere (the motion policy owns the spinner); this sweep
//! neither strips nor counts them.
//!
//! Pure: no files, no terminal, no clock. The caller supplies the lines and
//! the mode; this module draws nothing itself.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-plain-mode/1";

/// Inclusive bounds of the decorative range: box drawing (U+2500..U+257F),
/// block elements (U+2580..U+259F) and geometric shapes (U+25A0..U+25FF).
pub const DECORATIVE_FIRST: char = '\u{2500}';
pub const DECORATIVE_LAST: char = '\u{25FF}';

/// Whether `c` is a decorative drawing glyph this sweep strips and counts.
pub fn is_decorative(c: char) -> bool {
    (DECORATIVE_FIRST..=DECORATIVE_LAST).contains(&c)
}

/// Render one line for the requested mode.
///
/// In plain mode each decorative glyph (see [`is_decorative`]) is replaced by
/// a single space — runs stay runs, so "───" becomes three spaces and the
/// columns after it do not shift. Every other character passes through
/// unchanged. Outside plain mode the line is returned exactly as supplied.
pub fn render_line(text: &str, plain: bool) -> String {
    if !plain {
        return text.to_string();
    }
    text.chars()
        .map(|c| if is_decorative(c) { ' ' } else { c })
        .collect()
}

/// Count decorative glyphs per line, without rendering anything.
///
/// The receipt carries the count for every line in order, the total across
/// the surface, how many lines carry any decoration at all, and whether the
/// surface is already clean (`total_decorative_glyphs == 0`). An empty
/// surface counts honestly as zero lines and zero glyphs.
pub fn sweep(lines: &[String]) -> Value {
    let per_line_counts: Vec<usize> = lines
        .iter()
        .map(|line| line.chars().filter(|&c| is_decorative(c)).count())
        .collect();
    let total: usize = per_line_counts.iter().sum();
    let lines_with_decoration = per_line_counts.iter().filter(|&&n| n > 0).count();

    json!({
        "schema": SCHEMA,
        "line_count": lines.len(),
        "per_line_counts": per_line_counts,
        "total_decorative_glyphs": total,
        "lines_with_decoration": lines_with_decoration,
        "zero_decorative_glyphs": total == 0,
    })
}

/// Read the `lines` field: a required array of strings.
///
/// Missing or wrongly typed input is an error naming the field (and the
/// index for a bad element), never a silently empty surface: a sweep over
/// lines nobody supplied must not read as a clean bill of health.
fn string_lines(args: &Value) -> Result<Vec<String>> {
    let raw = args
        .get("lines")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'lines' array of strings"))?;
    let mut lines = Vec::with_capacity(raw.len());
    for (index, value) in raw.iter().enumerate() {
        let line = value
            .as_str()
            .ok_or_else(|| anyhow!("'lines[{index}]' is not a string"))?;
        lines.push(line.to_string());
    }
    Ok(lines)
}

/// CLI-shaped entry point: read `lines` (required array of strings) and
/// `plain` (optional boolean, default `true`) from a JSON object and return
/// the receipt.
///
/// The receipt states the mode, the rendered lines, the sweep of the lines
/// as supplied, and `remaining_decorative_glyphs` — a fresh count over the
/// rendered lines. In plain mode the remainder is zero by construction of
/// the range; the receipt still counts it rather than asserting it.
pub fn run(args: &Value) -> Result<Value> {
    let plain = args
        .get("plain")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| anyhow!("'plain' is not a boolean"))
        })
        .transpose()?
        .unwrap_or(true);
    let lines = string_lines(args)?;

    let rendered: Vec<String> = lines.iter().map(|line| render_line(line, plain)).collect();
    let supplied_sweep = sweep(&lines);
    let remaining: usize = rendered
        .iter()
        .map(|line| line.chars().filter(|&c| is_decorative(c)).count())
        .sum();

    Ok(json!({
        "schema": SCHEMA,
        "mode": if plain { "plain" } else { "decorated" },
        "plain": plain,
        "line_count": lines.len(),
        "rendered_lines": rendered,
        "sweep": supplied_sweep,
        "remaining_decorative_glyphs": remaining,
        "zero_decorative_glyphs": remaining == 0,
    }))
}
