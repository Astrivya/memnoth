/// Render a [`TournamentOutcome`] as deterministic plain text: the
/// election summary first, then one refusal line per tamper refusal,
/// then one lesson line per retained lesson, each in stored order.
///
/// Lines are joined with `\n` and there is no trailing newline:
///
/// ```text
/// winner: clean
/// refusal sneaky expected=pin-1 actual=pin-other
/// lesson sneaky no_tamper
/// ```
///
/// The election line is `winner: <branch>`, `needs round 2: <branches>`
/// (branches joined with `, `), or `no winner (<n> gated out)` with the
/// knockout count. A refusal line is
/// `refusal <branch> expected=<hash> actual=<hash>`. A lesson line is
/// `lesson <branch> <gates>` with its failed gates joined with `, `, or
/// `none` when the lesson carries no failed gate. Pure: identical
/// outcomes render identically.
pub fn render_tournament_text(outcome: &TournamentOutcome) -> String {
    let mut out = match &outcome.election {
        ElectionOutcome::Winner(winner) => format!("winner: {}", winner.branch),
        ElectionOutcome::NeedsRound2(tie) => {
            format!("needs round 2: {}", tie.branches.join(", "))
        }
        ElectionOutcome::NoWinner { knockouts } => {
            format!("no winner ({} gated out)", knockouts.len())
        }
    };
    for refusal in &outcome.refusals {
        out.push_str(&format!(
            "\nrefusal {} expected={} actual={}",
            refusal.branch, refusal.expected_verifier_hash, refusal.actual_verifier_hash
        ));
    }
    for lesson in &outcome.lessons {
        let gates = if lesson.failed_gates.is_empty() {
            "none".to_string()
        } else {
            lesson.failed_gates.join(", ")
        };
        out.push_str(&format!("\nlesson {} {}", lesson.branch, gates));
    }
    out
}
/// Render `counts` as a single deterministic line:
/// `refusals=<n> lessons=<n> gated_out=<n> clean=<true|false>`, where
/// `clean` is [`TournamentCounts::is_clean`]. There is no trailing
/// newline. Pure: identical counts render identically.
pub fn render_counts_text(counts: &TournamentCounts) -> String {
    format!(
        "refusals={} lessons={} gated_out={} clean={}",
        counts.refusals,
        counts.lessons,
        counts.gated_out,
        counts.is_clean()
    )
}
/// Render `outcome` as the full deterministic text: the tournament text
/// ([`render_tournament_text`]) followed by a single `\n` and the counts
/// line ([`render_counts_text`] applied to [`outcome_counts`]).
///
/// This is pure composition: no formatting is duplicated. There is one
/// separator newline between the two parts and no trailing newline.
/// Pure: identical outcomes render identically.
pub fn render_full_text(outcome: &TournamentOutcome) -> String {
    format!(
        "{}\n{}",
        render_tournament_text(outcome),
        render_counts_text(&outcome_counts(outcome))
    )
}
