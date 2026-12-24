use super::*;

/// The env is process-global, so this test mutates it and restores it. Run the suite with
/// `--test-threads=1` (the repo's documented setting) or this pair can race another test that
/// reads the same variables.
#[test]
fn the_other_paths_fusion_knob_is_named_on_the_run_that_cannot_honour_it() {
    let had_mcp = std::env::var("MEMNOTH_MCP_FUSION").ok();
    let had_e2e = std::env::var("MEMNOTH_E2E_FUSION").ok();

    // SAFETY: this edition makes env mutation unsafe because another thread may read it. The
    // suite runs single-threaded (`--test-threads=1`, the documented setting for this crate),
    // and the two variables are restored before the test returns.
    unsafe {
        std::env::set_var("MEMNOTH_MCP_FUSION", "union");
        std::env::remove_var("MEMNOTH_E2E_FUSION");
    }
    let notes = unrelated_knob_notes();
    assert_eq!(
        notes.len(),
        1,
        "the wrong-path knob must be called out: {notes:?}"
    );
    assert!(notes[0].contains("MEMNOTH_E2E_FUSION"));

    // Naming the right knob silences it — the note is a mismatch detector, not a nag.
    unsafe { std::env::set_var("MEMNOTH_E2E_FUSION", "union") };
    assert!(unrelated_knob_notes().is_empty());

    unsafe {
        match had_mcp {
            Some(v) => std::env::set_var("MEMNOTH_MCP_FUSION", v),
            None => std::env::remove_var("MEMNOTH_MCP_FUSION"),
        }
        match had_e2e {
            Some(v) => std::env::set_var("MEMNOTH_E2E_FUSION", v),
            None => std::env::remove_var("MEMNOTH_E2E_FUSION"),
        }
    }
}

#[test]
fn a_verdict_is_read_from_booleans_strings_and_numbers() {
    assert_eq!(judge_match(r#"{"match": true}"#), Some(true));
    assert_eq!(judge_match(r#"{"match": false}"#), Some(false));
    assert_eq!(judge_match(r#"{"match": "yes"}"#), Some(true));
    assert_eq!(judge_match(r#"{"match": "NO"}"#), Some(false));
    assert_eq!(judge_match(r#"{"match": 1}"#), Some(true));
    assert_eq!(judge_match(r#"{"match": 0}"#), Some(false));
    // Fenced, with the thinking in front — the shape the judge prompt actually asks for.
    assert_eq!(
        judge_match("<judge_thinking>hmm</judge_thinking>\n```json\n{\"match\": true}\n```"),
        Some(true)
    );
}

#[test]
fn an_unreadable_response_is_not_a_verdict() {
    // Empty completion: the allowance was spent inside the model's thinking.
    assert_eq!(judge_match(""), None);
    assert_eq!(judge_match("   "), None);
    // JSON, but not a verdict.
    assert_eq!(judge_match(r#"{"reason": "close enough"}"#), None);
    // A verdict word we do not recognise is `None`, never silently a `false`.
    assert_eq!(judge_match(r#"{"match": "maybe"}"#), None);
    assert_eq!(judge_match(r#"{"match": null}"#), None);
    // **Prose whose verdict is NOT the first word.** This is the case the conservative rule is
    // for: a sentence that merely *contains* a yes-word is not a yes, and reading it as one is how
    // a judge's commentary gets scored as a verdict. It returns `None`, which the caller counts as
    // *unmeasured* rather than as a miss — the two are different, and the whole point of returning
    // `None` here is that the run can say so.
    assert_eq!(
        judge_match("The hypothesis and the reference differ; yes is not the answer."),
        None
    );
    assert_eq!(judge_match("I would say this is correct."), None);
    assert_eq!(
        judge_match("Reasoning: the two answers agree, so yes."),
        None
    );
    // Prose whose verdict **is** the first word is readable, and must be: requiring that position
    // is what keeps the case above out, while a judge that answers in a sentence instead of JSON
    // would otherwise be scored as silence. Measured cost of getting this wrong: 12-17% of AMA
    // rows and 2-6% of LongMemEval rows were counted as misses purely because the verdict could
    // not be read.
    assert_eq!(
        judge_match("Yes, this answer matches the gold answer."),
        Some(true)
    );
    assert_eq!(
        judge_match("No — it contradicts the reference."),
        Some(false)
    );
    // Leading markup is stripped rather than rejected, because `**Yes**` is a yes.
    assert_eq!(judge_match("**Yes.** The hypothesis matches."), Some(true));
}
