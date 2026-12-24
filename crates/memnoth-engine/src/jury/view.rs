/// Render a gate-facing text receipt for a [`JuryOutcome`]: one header
/// line, `<kind label> admitted=<n> withheld=<n>`, followed by one
/// `<juror> <reason>` line per dissent record in stored order. The
/// reason is the record's preserved dissenting claim.
///
/// Pure: it only formats fields already present on `outcome` — no I/O,
/// no clock reads, no recomputation. Lines are joined with `\n` and
/// there is no trailing newline, so an outcome with no dissent is a
/// single header line.
pub fn render_jury_text(outcome: &JuryOutcome) -> String {
    let mut lines = Vec::with_capacity(1 + outcome.dissent.len());
    lines.push(format!(
        "{} admitted={} withheld={}",
        outcome.outcome.as_str(),
        outcome.admitted_count(),
        outcome.withheld_count()
    ));
    lines.extend(
        outcome
            .dissent
            .iter()
            .map(|record| format!("{} {}", record.juror, record.claim)),
    );
    lines.join("\n")
}
