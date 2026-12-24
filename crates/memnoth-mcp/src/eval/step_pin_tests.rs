use super::*;

/// `action`/`observation` of one turn share a clock value; the ids never repeat.
fn trace(n_turns: i64) -> Group {
    let mut docs = Vec::new();
    for t in 0..n_turns {
        docs.push(Doc {
            id: format!("t1#s{}", 2 * t),
            text: format!("step {t} action: move {t}"),
        });
        docs.push(Doc {
            id: format!("t1#s{}", 2 * t + 1),
            text: format!("step {t} observation: moved {t}"),
        });
    }
    Group {
        name: "t1".into(),
        docs,
        questions: Vec::new(),
    }
}

/// The core unit claim: the question's number selects documents whose *rendered* header shows it,
/// even though their ids carry a different number. Turn 7 is `#s14`/`#s15`; a pin that matched the
/// id would return nothing at all.
#[test]
fn a_referenced_step_is_found_by_the_number_it_renders_not_by_its_id() {
    let g = trace(20);
    let pinned = pinned_step_docs(&g, "What did the agent do at step 7?", 0);
    let ids: Vec<&str> = pinned.iter().map(|p| p.2.as_str()).collect();
    assert_eq!(ids, vec!["t1#s14", "t1#s15"]);
}

/// The radius widens in **document** order, which is the trace's chronology, so a pinned step
/// arrives with the turns around it rather than with the passages that happen to sit nearby in an
/// index.
#[test]
fn the_radius_takes_neighbours_in_document_order() {
    let g = trace(20);
    let pinned = pinned_step_docs(&g, "at step 10, what was observed?", 1);
    let ids: Vec<&str> = pinned.iter().map(|p| p.2.as_str()).collect();
    // Turn 10 is the two documents `#s20`/`#s21`; radius 1 around each widens to `#s19..#s22`.
    // Four documents, not six: the two halves of a turn sit *adjacent*, so their neighbourhoods
    // overlap by construction — which is also why the pin cannot double-count a turn.
    assert_eq!(ids, vec!["t1#s19", "t1#s20", "t1#s21", "t1#s22"]);
}

/// A question that names no step pins nothing. Returning the whole group here would turn every
/// summarization question into a pin and make the knob untestable.
#[test]
fn a_question_with_no_step_reference_pins_nothing() {
    assert!(pinned_step_docs(&trace(20), "Summarise the trajectory.", 2).is_empty());
}

/// The radius must clamp at both ends: a pin near turn 0 must not underflow, and one near the end
/// must not run past the last document.
#[test]
fn the_radius_clamps_at_both_ends_of_the_trace() {
    let g = trace(4);
    // Turn 0 is `#s0`/`#s1`; a radius of 5 reaches `#s5` and `#s6`, so the whole 4-turn trace is
    // covered and nothing wraps past it.
    let first: Vec<String> = pinned_step_docs(&g, "at step 0, what happened?", 5)
        .into_iter()
        .map(|p| p.2)
        .collect();
    assert_eq!(first.first().map(String::as_str), Some("t1#s0"));
    assert_eq!(
        first.len(),
        7,
        "clamped at the end, not wrapped to the start"
    );

    // Turn 3 is `#s6`/`#s7`: the same radius reaches back to `#s1` and must not run past `#s7`.
    let last: Vec<String> = pinned_step_docs(&g, "at step 3, what happened?", 5)
        .into_iter()
        .map(|p| p.2)
        .collect();
    assert_eq!(last.last().map(String::as_str), Some("t1#s7"));
    assert_eq!(last.first().map(String::as_str), Some("t1#s1"));
    assert_eq!(last.len(), 7);
}

/// A document whose header is only *step-like* must not be pinned, or an observation containing
/// the words "step 3" would be promoted by every question about step 3.
#[test]
fn a_mention_of_a_step_is_not_a_rendered_step() {
    let g = Group {
        name: "t1".into(),
        docs: vec![
            Doc {
                id: "t1#s0".into(),
                text: "step 0 action: run `echo step 3`".into(),
            },
            Doc {
                id: "t1#s1".into(),
                text: "step 1 observation: the command printed step 3".into(),
            },
        ],
        questions: Vec::new(),
    };
    // Both documents are turn 0 and 1, so a pin on step 3 finds the *first* document only because
    // its own header is `step 0` and the radius is 2 — the mention inside the text is not read.
    let pinned = pinned_step_docs(&g, "at step 3, what happened?", 0);
    assert!(pinned.is_empty(), "no document renders as step 3");
}
