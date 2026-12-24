/// Render a [`ConsolidationOutcome`] as deterministic plain text: a
/// `scanned` line and a `merged` line always, then a `proposed` line only
/// when `proposed` is greater than zero, then a `deferred` line only when
/// `deferred_ids` is non-empty. The deferred line carries the count only,
/// never the ids themselves.
///
/// Lines are joined with `\n` and there is no trailing newline, so an
/// outcome with nothing proposed or deferred renders as exactly its two
/// count lines:
///
/// ```text
/// scanned: 3
/// merged: 1
/// ```
pub fn render_outcome_text(outcome: &ConsolidationOutcome) -> String {
    let mut out = format!("scanned: {}\nmerged: {}", outcome.scanned, outcome.merged);
    if outcome.proposed > 0 {
        out.push_str(&format!("\nproposed: {}", outcome.proposed));
    }
    if !outcome.deferred_ids.is_empty() {
        out.push_str(&format!("\ndeferred: {}", outcome.deferred_ids.len()));
    }
    out
}
