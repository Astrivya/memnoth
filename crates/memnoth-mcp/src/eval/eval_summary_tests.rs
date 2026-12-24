use super::*;

/// The exact single-line form is the contract: any extra field, changed word,
/// or trailing whitespace would break a consumer that parses this line.
#[test]
fn render_eval_summary_matches_exact_cases() {
    assert_eq!(render_eval_summary(0, 0), "eval passed=0 failed=0");
    assert_eq!(render_eval_summary(1, 0), "eval passed=1 failed=0");
    assert_eq!(render_eval_summary(0, 1), "eval passed=0 failed=1");
    assert_eq!(render_eval_summary(12, 3), "eval passed=12 failed=3");
    assert_eq!(render_eval_summary(100, 0), "eval passed=100 failed=0");
    assert_eq!(
        render_eval_summary(usize::MAX, usize::MAX),
        format!("eval passed={} failed={}", usize::MAX, usize::MAX)
    );
}

/// The summary must be exactly one line — no leading or trailing newline, no
/// embedded carriage return — so it can be appended to a log verbatim.
#[test]
fn render_eval_summary_is_a_single_line() {
    let summary = render_eval_summary(7, 2);
    assert!(!summary.contains('\n'), "embedded newline: {summary:?}");
    assert!(
        !summary.contains('\r'),
        "embedded carriage return: {summary:?}"
    );
    assert_eq!(summary.lines().count(), 1);
    assert_eq!(summary, summary.trim(), "leading/trailing whitespace");
}
