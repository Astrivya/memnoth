/// Render `statement` as deterministic plain text: one header, one line
/// per entry in issuance order, then a footer count. Pure — no IO, no
/// clock, no randomness — so a given statement always renders the same
/// bytes.
///
/// The header's `allocated` is the period's gross issued points
/// ([`DividendStatement::issued_micro`]). A line's `points` is that
/// entry's issued points and `vested` is true only while its state is
/// [`VestingState::Vested`]; a superseded entry reads `vested=false`
/// whether it was clawed back before vesting or impaired after it. The
/// footer counts those superseded entries. Lines are ledger rows in
/// issuance order, never a ranking of anyone.
pub fn render_dividend_statement(statement: &DividendStatement) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let _ = writeln!(
        out,
        "dividend period={} allocated={}",
        statement.period,
        statement.issued_micro()
    );
    for entry in &statement.entries {
        let _ = writeln!(
            out,
            "{} points={} vested={}",
            entry.asset_id,
            entry.vrp_micro,
            entry.state == VestingState::Vested
        );
    }
    let superseded = statement
        .entries
        .iter()
        .filter(|entry| {
            matches!(
                entry.state,
                VestingState::ClawedBack | VestingState::Impaired
            )
        })
        .count();
    let _ = write!(out, "superseded={superseded}");
    out
}
