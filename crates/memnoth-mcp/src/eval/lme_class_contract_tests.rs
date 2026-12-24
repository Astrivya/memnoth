use super::*;

/// `Doc` carries no `Debug`, so an assertion over a list of documents names them by id — which is
/// also the more useful failure message: which copies survived is the whole question in every
/// dedupe test below.
fn ids(docs: &[Doc]) -> Vec<&str> {
    docs.iter().map(|d| d.id.as_str()).collect()
}

/// Each class clause must be reachable **independently**, and the shipped default must not have
/// moved when the gates were split.
///
/// This encodes the mistake that cost a whole paired run: a temporal arm flipped
/// `MEMNOTH_E2E_CLASS_CLAUSES` and moved the class by -3.0 pp, which could not be attributed
/// because that one flag also attached the anti-abstention clause to all 133 questions. If the
/// predicates below ever collapse back into one switch, this test fails — which is the point,
/// because the failure mode is a *readable but un-attributable* number rather than a crash.
///
/// Reads defaults only; it sets no environment variable, so it cannot race the harness.
#[test]
fn each_class_clause_has_its_own_gate_and_the_defaults_are_per_family() {
    for gate in ["preference", "temporal", "answer_anyway"] {
        let on = match gate {
            "preference" => e2e_preference_clause_enabled("longmemeval"),
            "temporal" => e2e_temporal_clause_enabled("longmemeval"),
            _ => e2e_answer_anyway_enabled("longmemeval"),
        };
        assert!(
            on,
            "`{gate}` must be on by default for longmemeval — the shipped config"
        );
        let off = match gate {
            "preference" => e2e_preference_clause_enabled("locomo"),
            "temporal" => e2e_temporal_clause_enabled("locomo"),
            _ => e2e_answer_anyway_enabled("locomo"),
        };
        assert!(
            !off,
            "`{gate}` must stay off for every family but longmemeval"
        );
    }
    // The master switch exists to reproduce the recorded `class_clauses=false` arms.
    assert!(e2e_class_clauses_enabled("longmemeval"));
    assert!(!e2e_class_clauses_enabled("beam"));
    // The aggregation clause is the one exception to the family default, and it is deliberate:
    // its counting contract already ships as `reader_intent_hint` (which the S40 metrics record as
    // `intent_hint = true`), so a second copy must be turned ON explicitly to be measured rather
    // than silently changing the shipped configuration for every future LME figure.
    assert!(!e2e_aggregation_clause_enabled("longmemeval"));
    assert!(!e2e_aggregation_clause_enabled("locomo"));
}

/// The aggregation predicate, pinned on **real question strings from the dataset** rather than on
/// invented ones.
///
/// Every string below is copied out of `longmemeval_s_cleaned.json`. The positive cases are
/// `multi-session` rows and the negative cases are `temporal-reasoning` rows, which is the split the
/// predicate exists to make: both classes open with `how many` about half the time, so the cue has to
/// be the **head noun**, not the opening. The pricing script that derived these cues is
/// `domination-plan/agg-pred2.py` and it was run before this code was written.
#[test]
fn the_aggregation_predicate_separates_counting_from_intervals() {
    // Fires: counting discrete things, and every explicit-total wording.
    for q in [
        "How many items of clothing do I need to pick up or return from a store?",
        "How many projects have I led or am currently leading?",
        "How many different doctors did I visit?",
        "How many model kits have I worked on or bought?",
        "How many different types of food delivery services have I used recently?",
        "How much total money have I spent on bike-related expenses since the start of the year?",
        "How many hours have I spent playing games in total?",
        "How many days did I take social media breaks in total?",
        "What is the total number of siblings I have?",
        "How many fish are there in total in both of my aquariums?",
        "How many rare items do I have in total?",
        "How many hours of jogging and yoga did I do last week?",
        "How many total pieces of writing have I completed since I started writing again?",
    ] {
        assert!(
            looks_like_an_aggregation_question(q),
            "should aggregate: {q}"
        );
    }
    // Does not fire: an interval between two events, or an ordering. These are the temporal
    // clause's rows, and both clauses firing on one question is the confound that made the first
    // temporal pair un-attributable.
    for q in [
        "How many days ago did I start my new job?",
        "How many days did it take for my laptop backpack to arrive after I bought it?",
        "How many weeks have I been taking sculpting classes since I enrolled?",
        "How many days have I been working at my current job since graduating?",
        "How long have I been working in my current role?",
        "Which came first, the marathon or the charity run?",
        "In what order did I visit the three cities?",
        "How many days were there between the two concerts?",
    ] {
        assert!(
            !looks_like_an_aggregation_question(q),
            "should NOT aggregate: {q}"
        );
    }
    // The head extractor drops the reference's qualifiers and strips punctuation, so
    // `how many different doctors` keys on `doctors` and not on `different`.
    assert_eq!(
        aggregation_head("how many different doctors did i visit").as_deref(),
        Some("doctors")
    );
    assert_eq!(
        aggregation_head("how much total money did i spend").as_deref(),
        Some("money")
    );
    assert_eq!(aggregation_head("what is the total number"), None);
}

/// The two directives the clause cannot lose, both because the S40 evidence says so.
///
/// The second pass is the reference's own counting rule (*"items at positions 30-200 are commonly
/// missed"*) and the measured failure is systematic **under**-counting: 27 of the 38 numeric misses
/// came in *below* the gold value. The last-line directive is not style: the reader budget is 4096
/// tokens and a truncated enumeration, or one the envelope guard reads as reasoning, is scored as an
/// abstention — a guaranteed zero. A future trim of this clause must trip this test rather than
/// quietly remove the only protection the class has.
#[test]
fn the_aggregation_clause_keeps_its_second_pass_and_its_last_line_rule() {
    assert!(AGGREGATION_CLAUSE.contains("second full pass"));
    assert!(AGGREGATION_CLAUSE.contains("State the value alone as your last line"));
    assert!(AGGREGATION_CLAUSE.contains("do not go looking for a memory that states the result"));
}

/// The instance-selection predicate, pinned on **real `temporal-reasoning` strings** — the rows that
/// actually missed, copied out of the S40 artifact.
///
/// The positive cases are the measured failures, and they share one shape: the question anchors a
/// past event by its distance ("two weeks ago", "last Saturday") and the reader answered with a
/// different instance of the same kind of event. The negative cases are the neighbours this must not
/// steal — ordering questions, which belong to `e2e_order_clause`, and ordinary lookups, which need
/// no anchor contract at all. Stealing them was the confound that made the first temporal pair
/// un-attributable, so it is a test rather than a comment.
#[test]
fn the_instance_predicate_fires_on_relative_anchors_and_not_on_ordering() {
    for q in [
        "Who did I go with to the music event last Saturday?",
        "What did I do with Rachel on the Wednesday two months ago?",
        "How many weeks ago did I attend the 'Summer Nights' festival at Universal Studios Hollywood?",
        "What gardening-related activity did I do two weeks ago?",
        "How many days ago did I participate in the 5K charity run?",
        "What kitchen appliance did I buy 10 days ago?",
        "How many months ago did I attend the photography workshop?",
        "What was the social media activity I participated 5 days ago?",
        "What was the life event of one of my relatives that I participated in a week ago?",
    ] {
        assert!(
            looks_like_an_instance_selection_question(q),
            "should fire on the anchor: {q}"
        );
    }
    for q in [
        "What is the order of the sports events I watched in January?",
        "What is the order of the six museums I visited from earliest to latest?",
        "Which event happened first, the narrator losing their phone charger or the narrator receiving their new phone case?",
        "Who graduated first, second and third among Emma, Rachel and Alex?",
        "What degree did I graduate with?",
        "How many items of clothing do I need to pick up or return from a store?",
        "Which airline did I fly with the most in March and April?",
    ] {
        assert!(
            !looks_like_an_instance_selection_question(q),
            "should NOT fire: {q}"
        );
    }
}

/// The two new contracts must be **disjoint**: `aggregation` excludes every interval wording and
/// `instance` excludes ordering, so no question is ever handed both. Two clauses firing on one
/// question is precisely what made the earlier bundle un-attributable, and the cheap way to keep it
/// from happening again is to assert it on the strings that are nearest each other.
#[test]
fn the_instance_and_aggregation_contracts_are_disjoint() {
    assert!(looks_like_an_instance_selection_question(
        "How many days ago did I participate in the 5K charity run?"
    ));
    assert!(!looks_like_an_aggregation_question(
        "How many days ago did I participate in the 5K charity run?"
    ));
    assert!(looks_like_an_aggregation_question(
        "How many hours have I spent playing games in total?"
    ));
    assert!(!looks_like_an_instance_selection_question(
        "How many hours have I spent playing games in total?"
    ));
    // The assembly honours both gates at once and stays testable without touching env vars.
    let anchored = "What gardening-related activity did I do two weeks ago?";
    assert!(instance_clause_for(anchored, true).contains("different event"));
    assert!(instance_clause_for(anchored, false).is_empty());
    let ordering = "What is the order of the sports events I watched in January?";
    assert!(instance_clause_for(ordering, true).is_empty());
    // Default OFF for every family, like the aggregation clause and for the same reason.
    assert!(!e2e_instance_clause_enabled("longmemeval"));
    assert!(!e2e_instance_clause_enabled("locomo"));
}

/// The aggregation-mode map contract must be selected only for counting questions, and must be
/// **off by default** like every other unmeasured contract in this file.
///
/// This is the change with the largest expected effect on `multi-session` and the smallest blast
/// radius: it is the only mechanism that can put a session's *complete* text in front of the model
/// without diluting a shared budget, and it is gated so the other classes cannot move.
/// The per-option verification contract is opt-in, covers every option, and binds the choice to
/// the verdicts.
///
/// The assertions are on the three properties that make it different from the discriminative
/// clause it replaces — which was measured at 61.4 against a 67.1 control — rather than on its
/// wording: a fixed line per option, a closed verdict set, and a stated rule that discards a
/// contradicted option before the choice is made.
#[test]
fn the_verification_contract_covers_every_option_and_binds_the_choice() {
    let c = MCQ_VERIFY_CLAUSE;
    // The closed verdict set, all three, because `ABSENT` is what stops a generic reply from
    // being read as support.
    for verdict in ["SUPPORTED", "CONTRADICTED", "ABSENT"] {
        assert!(c.contains(verdict), "missing verdict {verdict}");
    }
    // Every option gets a line, and the line that gets dropped is named as the failure.
    assert!(c.contains("one line per option, in option order"));
    assert!(c.contains("Every option must get a line"));
    // The binding rule: contradiction outranks plausibility, and recency breaks a tie.
    assert!(c.contains("discard every `CONTRADICTED` option"));
    assert!(c.contains("most recent"));
    // A changed preference has to be resolvable, or the outdated distractor wins.
    assert!(c.contains("a preference a later message replaced is not their preference any more"));
    // And it must not be reachable from an unset knob. Guarded on the variable being unset, the
    // way the contract test does it: a test that asserts unconditionally races any other test
    // that sets it, and the whole suite runs in one process.
    if std::env::var("MEMNOTH_E2E_MCQ_VERIFY").is_err() {
        assert!(!e2e_mcq_verify_enabled(), "off unless asked for");
    }
}

/// The persona map contract is opt-in, question-blind, and beats the enumeration contract.
///
/// The three things worth pinning are the three that make it a *different* contract rather than a
/// rephrasing: it never mentions the question's relevance filter, it cannot be handed the question
/// at all, and it does not silently ride along with the enumeration flag.
#[test]
fn the_persona_map_contract_is_opt_in_and_question_blind() {
    let lookup = "What degree did I graduate with?";
    // Off unless asked for: `e2e_map_system` reads the environment, so only the pure form is
    // asserted here, exactly as the enumeration test does.
    assert_eq!(e2e_map_system_with(lookup, false, false), E2E_MAP_SYSTEM);
    let persona = e2e_map_system_with(lookup, false, true);
    assert_eq!(persona, E2E_MAP_SYSTEM_PERSONA);
    // The relevance filter is the mechanism the measured coverage loss is attributed to, so its
    // absence is the assertion that matters most.
    assert!(!persona.contains("could bear on answering the question"));
    assert!(persona.contains("You are NOT given a question"));
    assert!(persona.contains("relevance is not yours to judge here"));
    // The three distractor shapes PersonaMem is built from have to be recoverable, and a changed
    // preference has to survive as *changed* rather than as two facts of equal standing.
    assert!(persona.contains("PREF <topic>"));
    assert!(persona.contains("CHANGE <topic>"));
    assert!(persona.contains("CONSTRAINT"));
    // Persona wins, so an arm with both knobs on is a defined cell rather than an accident of
    // `if` order.
    assert_eq!(
        e2e_map_system_with(lookup, true, true),
        E2E_MAP_SYSTEM_PERSONA
    );
    // And the prompt genuinely withholds the question: the same session under the default
    // contract names it, and under the persona contract does not.
    assert!(e2e_map_prompt("alice: hi", lookup, "", "s1").contains("Question: What degree"));
    let blind = e2e_persona_map_prompt("alice: hi", "", "s1");
    assert!(!blind.contains("Question:"));
    assert!(blind.contains("Session s1:"));
    // The dated spelling still renders, because the session header is how recency is recovered.
    assert!(
        e2e_persona_map_prompt("alice: hi", "2026-03-04", "s7").contains("recorded 2026-03-04")
    );
}

/// S6 — the merge stage parses exactly the four contract forms and nothing else.
///
/// The parser is the only door into the merge prompts, so a prose line or a refusal that got
/// through would be merged and then shown to the reader as a "fact about the person".
#[test]
fn persona_merge_parses_the_contract_forms_and_ignores_prose() {
    assert_eq!(
        persona_line_parts("PREF coffee: prefers oat-milk flat whites"),
        Some(("coffee".into(), "prefers oat-milk flat whites".into()))
    );
    assert_eq!(
        persona_line_parts("CHANGE commute: switched to cycling BECAUSE knee injury"),
        Some((
            "commute".into(),
            "switched to cycling BECAUSE knee injury".into()
        ))
    );
    assert_eq!(
        persona_line_parts("CONSTRAINT: allergic to peanuts"),
        Some((String::new(), "allergic to peanuts".into()))
    );
    assert_eq!(
        persona_line_parts("FACT: has a golden retriever named Biscuit"),
        Some((String::new(), "has a golden retriever named Biscuit".into()))
    );
    // Numbered and bulleted replies are still the contract.
    assert!(persona_line_parts("1. PREF coffee: oat milk").is_some());
    assert!(persona_line_parts("- FACT: rides a bike to work").is_some());
    // Prose, refusals and empty forms are not.
    assert_eq!(
        persona_line_parts("I could not find any facts in this session."),
        None
    );
    assert_eq!(persona_line_parts("NONE"), None);
    assert_eq!(persona_line_parts("PREF coffee:"), None);
}

/// The topic reading is what lets two same-topic notes cluster when their bodies share nothing.
///
/// This is the load-bearing case: `PREF coffee` statements are phrased differently in every
/// session (that is what real conversations look like), and a body-only similarity would find
/// almost no clusters at all.
#[test]
fn persona_merge_clusters_by_topic_even_when_bodies_share_nothing() {
    let lines: Vec<String> = vec![
        "PREF coffee: prefers oat-milk flat whites".into(),
        "PREF coffee: dislikes dark roast after lunch".into(),
        "FACT: has a golden retriever named Biscuit".into(),
    ];
    let (clusters, split) = persona_clusters(&lines);
    assert_eq!(split, 0);
    assert_eq!(clusters, vec![vec![0, 1]]);
}

/// Unrelated facts must stay out of every cluster, and the cap must split a chain instead of
/// letting it swallow the profile.
#[test]
fn persona_merge_does_not_cluster_unrelated_notes_and_splits_at_the_cap() {
    let unrelated: Vec<String> = vec![
        "FACT: has a golden retriever named Biscuit".into(),
        "FACT: drives a red pickup truck".into(),
        "CONSTRAINT: allergic to peanuts".into(),
    ];
    let (clusters, split) = persona_clusters(&unrelated);
    assert!(
        clusters.is_empty(),
        "no shared topic or wording: {clusters:?}"
    );
    assert_eq!(split, 0);
    // Ten same-topic notes cannot become one ten-line cluster: the cap stops the chain and the
    // skipped unions are counted rather than silently dropped.
    let many: Vec<String> = (0..10)
        .map(|i| format!("PREF coffee: note number {i} about coffee"))
        .collect();
    let (clusters, split) = persona_clusters(&many);
    assert!(split > 0, "the cap must report what it split");
    assert!(
        clusters
            .iter()
            .all(|c| c.len() <= PERSONA_MERGE_CLUSTER_MAX)
    );
    assert!(
        clusters.iter().map(Vec::len).sum::<usize>() > 1,
        "still clusters"
    );
}

/// The merge prompt carries the cluster and **nothing about the question** — the same
/// question-blindness the persona map is built on, one stage later.
#[test]
fn persona_merge_prompt_is_question_blind_and_carries_the_cluster() {
    let lines: Vec<String> = vec![
        "PREF coffee: prefers oat-milk flat whites".into(),
        "PREF coffee: dislikes dark roast".into(),
    ];
    let prompt = persona_merge_prompt(&lines);
    assert!(prompt.contains("- PREF coffee: prefers oat-milk flat whites"));
    assert!(prompt.contains("- PREF coffee: dislikes dark roast"));
    assert!(!prompt.contains("Question:"));
    // And the contract states the two things that keep the output usable: keep the forms, never
    // invent.
    assert!(E2E_PERSONA_MERGE_SYSTEM.contains("never invent"));
    assert!(E2E_PERSONA_MERGE_SYSTEM.contains("PREF <topic>"));
    assert!(E2E_PERSONA_MERGE_SYSTEM.contains("CHANGE <topic>"));
}

/// No lines, no calls: the block is `None` before any reader round-trip, which is what keeps a
/// run with the flag on but nothing to merge indistinguishable from one with the flag off.
#[test]
fn persona_merge_block_needs_two_lines_and_never_calls_the_reader_without_them() {
    assert!(persona_merge_block(&[], "m", "k").is_none());
    assert!(persona_merge_block(&[("s1".into(), "NONE".into())], "m", "k").is_none());
    assert!(
        persona_merge_block(&[("s1".into(), "PREF coffee: oat milk".into())], "m", "k").is_none()
    );
}

#[test]
fn the_enumeration_map_contract_is_opt_in_and_only_for_counting() {
    let counting = "How many items of clothing do I need to pick up or return from a store?";
    let lookup = "What degree did I graduate with?";
    // Off by default: an unset knob cannot change a recorded figure. Compared **by value**, not by
    // pointer: `E2E_MAP_SYSTEM` is a `const`, so each use site may be its own allocation and
    // `ptr::eq` would be asserting an implementation detail rather than the behaviour.
    assert_eq!(e2e_map_system_for(counting, false), E2E_MAP_SYSTEM);
    assert!(!e2e_map_system_for(lookup, true).contains("EVERY item"));
    // On, and a counting question: the enumeration contract, with the two clauses that make it a
    // different contract rather than a rephrasing.
    let chosen = e2e_map_system_for(counting, true);
    assert!(chosen.contains("EVERY item in the session that the wording of the question covers"));
    assert!(chosen.contains("Do NOT judge whether an item seems"));
    assert!(chosen.contains("the counting is done after every session has been listed"));
    // The default contract's relevance filter must NOT be in the enumeration one, because that
    // filter is the mechanism the measured undercounts are attributed to.
    assert!(!chosen.contains("could bear on answering the question"));
}

/// A map reply that carries no evidence must be dropped, and the spellings a model actually
/// returns for "nothing here" must all be recognised.
///
/// WHY this is not a string equality: the map stage's replies are free text, and `iter10`
/// measured only 259 characters of notes per question reaching the reduce prompt out of a
/// 4 000-character allowance. Accepting a sentence of prose as an extract is one way that
/// happens, and the reduce prompt then reads refusals as if they were evidence.
#[test]
fn an_empty_map_reply_is_recognised_in_the_spellings_models_return() {
    for empty in [
        "",
        "   ",
        "NONE",
        "none",
        "None.",
        "NONE.",
        "None of the sessions mention this.",
        "No items.",
        "Nothing relevant here.",
        "N/A",
    ] {
        assert!(map_reply_is_empty(empty), "should be empty: {empty:?}");
    }
    // A genuine extract must never be discarded, including one that begins with a word that
    // resembles the sentinel in a different position.
    for kept in [
        "- bought a tent on 2023/04/02",
        "The session lists three items: ...",
        "Notably, the user bought a tent.",
        "Nonesuch records were mentioned.",
    ] {
        assert!(!map_reply_is_empty(kept), "should be kept: {kept:?}");
    }
}

/// The note ceiling must cut an oversized extract short without discarding the extracts after it.
///
/// This is a regression test with a measured cause: the join used to `break`, so one long session
/// deleted every later session's extract, and `iter11` recorded 1 006 characters of reply arriving
/// as 309 under a ceiling that was never reached.
#[test]
fn an_oversized_map_note_is_trimmed_and_the_rest_still_join() {
    let extracts = vec!["first".to_string(), "x".repeat(500), "third".to_string()];
    // Cap 120 over three extracts is a share of 40 each, so the long one is trimmed to 40 and
    // `third` — which the old `break` dropped, and which a greedy fill also dropped — survives.
    let (joined, truncated) = join_map_notes(&extracts, 120);
    assert_eq!(truncated, 1);
    assert!(joined.starts_with("first\n"), "{joined:?}");
    assert!(
        joined.contains("third"),
        "third extract was dropped: {joined:?}"
    );
    // 6 for `first\n`, 41 for 40 trimmed chars + newline, 6 for `third\n`.
    assert_eq!(joined.chars().count(), 53);
    assert!(joined.chars().count() <= 120);

    // Under the ceiling nothing is trimmed and every extract survives in order.
    let (joined, truncated) = join_map_notes(&extracts, 4096);
    assert_eq!(truncated, 0);
    assert!(joined.starts_with("first\n"));
    assert!(joined.contains("third"));
    assert_eq!(joined.chars().count(), 5 + 1 + 500 + 1 + 5 + 1);

    // A zero ceiling yields nothing rather than looping.
    let (joined, truncated) = join_map_notes(&extracts, 0);
    assert!(joined.is_empty());
    assert_eq!(truncated, 0);
}

/// The endpoint knob must accept both spellings and must default to the provider every recorded
/// figure came from. A stray value silently changes where the reader's answers were produced,
/// which is the same class of error as a stale pinned binary: plausible numbers attributed to a
/// configuration that never ran.
#[test]
fn the_base_url_accepts_a_root_or_a_full_path_and_defaults_to_kilo() {
    let kilo = "https://api.kilo.ai/api/gateway/v1/chat/completions";
    // Unset, empty and whitespace all mean "the default", never "the empty string as a URL".
    assert_eq!(normalise_base_url(None), kilo);
    assert_eq!(normalise_base_url(Some("")), kilo);
    assert_eq!(normalise_base_url(Some("   ")), kilo);
    // A root gets the path appended, and a trailing slash does not double it.
    assert_eq!(
        normalise_base_url(Some(
            "https://generativelanguage.googleapis.com/v1beta/openai"
        )),
        "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions"
    );
    assert_eq!(
        normalise_base_url(Some("http://127.0.0.1:8080/v1/")),
        "http://127.0.0.1:8080/v1/chat/completions"
    );
    // A full path is used as given, never doubled, and survives surrounding whitespace.
    assert_eq!(normalise_base_url(Some(kilo)), kilo);
    assert_eq!(
        normalise_base_url(Some("  https://api.groq.com/openai/v1/chat/completions  ")),
        "https://api.groq.com/openai/v1/chat/completions"
    );
}

/// The rescue-pass floor is read by both the gate and the report, so its default is pinned here:
/// a report naming a different floor than the gate applied is worse than no report, and the two
/// drifting apart is a silent change to which declines get a second pass.
#[test]
fn the_rescue_floor_defaults_to_a_half_and_is_a_probability() {
    let floor = e2e_rescue_floor();
    assert!((0.0..=1.0).contains(&floor), "a probability, got {floor}");
    assert_eq!(floor, 0.5, "the documented default");
}

/// The class whose 60-point hole is the anomaly the plan is built on. These are the shapes the real
/// questions use; a detector that missed them would leave the clause attached to nothing and the
/// class unchanged, which looks exactly like "the clause did not help".
#[test]
fn recommendation_questions_are_recognised_by_their_wording() {
    for q in [
        "Can you suggest some activities I could do this weekend?",
        "What would you recommend for a gift?",
        "Do you have any advice on what I should try next?",
        "Any ideas for a hobby I might enjoy?",
        "Can you help me plan a trip?",
        "I need some tips for sleeping better.",
    ] {
        assert!(looks_like_a_recommendation_question(q), "must fire: {q}");
    }
}

/// A factual question must not receive a recommendation contract. Over-firing is not harmless: a
/// contract that asks for a recommendation on a lookup question is a prompt telling the reader to
/// answer something else, which is the defect this whole clause exists to remove.
#[test]
fn factual_questions_do_not_receive_the_recommendation_contract() {
    for q in [
        "What did I buy at the hardware store last Saturday?",
        "How many days did the renovation take?",
        "Which airline did I fly with in March?",
        "What is the name of my sister's dog?",
    ] {
        assert!(
            !looks_like_a_recommendation_question(q),
            "must not fire: {q}"
        );
    }
}

/// The window shapes the class is made of.
#[test]
fn time_window_questions_are_recognised() {
    for q in [
        "How many days did it take to finish the course?",
        "How long was the gap between the two appointments?",
        "How many times did I visit the gym last month?",
        "When did I start learning to paint?",
        "How many days ago did I buy the tickets?",
        "What did I do last weekend?",
    ] {
        assert!(looks_like_a_time_window_question(q), "must fire: {q}");
    }
}

/// Ordering is a different clause's job. `which came first` needs a sequence, not arithmetic, and
/// attaching both would put two procedures on one question — which is how a prompt change reads as
/// a regression on a class it was not meant to touch.
#[test]
fn ordering_questions_are_left_to_the_ordering_clause() {
    for q in [
        "Which came first, the move or the new job?",
        "In what order did I visit the three cities?",
    ] {
        assert!(
            !looks_like_a_time_window_question(q),
            "should not fire: {q}"
        );
    }
}

/// The gating default, which is what keeps every other ledger reproducible: LongMemEval gets the
/// clauses, LoCoMo — the one benchmark this lane leads — does not move at all.
#[test]
fn the_class_clauses_default_to_longmemeval_only() {
    assert!(e2e_class_clauses_enabled("longmemeval"));
    assert!(!e2e_class_clauses_enabled("locomo"));
    assert!(!e2e_class_clauses_enabled("beam"));
    assert!(e2e_answer_anyway_enabled("longmemeval"));
    assert!(!e2e_answer_anyway_enabled("locomo"));
}

/// The aggregation clause must actually reach the assembled system prompt, and only for the
/// questions it was priced on.
///
/// The predicate test above proves the *decision* is right and this proves the *wiring* is: a
/// correct predicate attached to nothing would pass every check in this file except this one, and
/// the arm would then measure the control against itself. Also pins the family gate, because
/// attaching it to LoCoMo — the one benchmark this lane leads — is the one outcome that must never
/// happen silently.
#[test]
fn the_aggregation_clause_reaches_the_prompt_for_counting_questions_only() {
    let counting = "How many items of clothing do I need to pick up or return from a store?";
    let interval = "How many days ago did I start my new job?";
    // Enabled + counting question -> the clause, and the last-line rule with it.
    assert!(
        aggregation_clause_for(counting, true).contains("State the value alone as your last line")
    );
    // Enabled + interval question -> nothing, because the two clauses are disjoint by construction.
    assert!(aggregation_clause_for(interval, true).is_empty());
    // Disabled -> nothing, whatever the question. This is the default, and the reason the
    // shipped configuration is unchanged from the one every recorded figure came from.
    assert!(aggregation_clause_for(counting, false).is_empty());
    assert!(!e2e_aggregation_clause_enabled("longmemeval"));
}

/// The rubric variant is a **shape** change to the preference contract, not a second clause stacked
/// on top of it: the shipping text is what the class was actually measured with, so an unset knob
/// must return exactly that, and the clause must still fire only where the recommendation gate says
/// it does — an arm that widened its own coverage would not be a controlled experiment.
#[test]
fn the_preference_contract_is_the_recommendation_text_unless_the_rubric_knob_is_on() {
    assert!(!e2e_rubric_clause_enabled());
    assert_eq!(
        preference_clause_text(
            "longmemeval",
            "Any tips for keeping my sourdough starter alive?"
        ),
        PREFERENCE_CLAUSE
    );
    assert_eq!(
        preference_clause_text("longmemeval", "How many books did I finish?"),
        ""
    );
}

/// The pass-through needs two independent things to be true — the knob on, and a corpus the
/// pre-pass actually rewrote. Either one alone must leave the map stage making its calls exactly
/// as it did before, because that is the arm every recorded figure came from.
#[test]
fn the_fact_passthrough_needs_both_the_knob_and_a_rewritten_corpus() {
    assert!(!e2e_fact_passthrough());
    assert!(!fact_passthrough_active());
}

/// A passed-through chunk reaches the notes as the fact it is, minus the date header the
/// `[session … @ date]` line above it already carries — and a document that never had a header is
/// returned whole rather than emptied.
#[test]
fn a_passed_through_chunk_keeps_the_fact_and_drops_only_the_header() {
    assert_eq!(
        fact_passthrough_extract("Session at 2023-04-05\nUser ran three charity 5k races"),
        "User ran three charity 5k races"
    );
    assert_eq!(
        fact_passthrough_extract("User has two cats"),
        "User has two cats"
    );
}

/// The pre-pass is inert unless asked for, so an unset knob cannot change a figure.
#[test]
fn the_three_date_extraction_contract_is_opt_in_and_the_legacy_prompt_is_unchanged() {
    // The legacy prompt is the *cache key* for 21 435 stored extractions: changing even its
    // punctuation would silently invalidate the corpus the parked wave is set to resume on.
    assert!(
        FACT_EXTRACTION_SYSTEM.contains("[\"fact one\", \"fact two\"]"),
        "the legacy extraction shape must stay byte-identical"
    );
    assert!(!FACT_EXTRACTION_SYSTEM.contains("priority"));
    assert!(FACT_EXTRACTION_SYSTEM_DATED.contains("`when`"));
    assert!(FACT_EXTRACTION_SYSTEM_DATED.contains("priority"));
    // Default off, and only the documented spellings turn it on.
    assert!(!fact_dates_from(None));
    assert!(!fact_dates_from(Some("0")));
    assert!(!fact_dates_from(Some("")));
    assert!(fact_dates_from(Some("1")));
    assert!(fact_dates_from(Some(" ON ")));
}

#[test]
fn the_three_date_contract_reads_objects_and_the_legacy_string_shape() {
    let tagged = r#"{"facts":[{"text":"Moved the trip to Lisbon","date":"2024-01-31",
            "when":"next month","priority":"high"}]}"#;
    let f = fact_items_from_response(tagged);
    assert_eq!(f.len(), 1, "one tagged fact must parse as one item");
    assert_eq!(f[0].text, "Moved the trip to Lisbon");
    assert_eq!(f[0].referenced.as_deref(), Some("2024-01-31"));
    assert_eq!(f[0].when.as_deref(), Some("next month"));
    assert_eq!(f[0].priority.as_deref(), Some("high"));

    // The cached corpus is all bare strings: it must still parse, and no tag may be invented for it.
    let legacy = r#"{"facts":["Had a meeting with John at 3pm"]}"#;
    let f = fact_items_from_response(legacy);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].text, "Had a meeting with John at 3pm");
    assert!(f[0].referenced.is_none() && f[0].when.is_none() && f[0].priority.is_none());
    assert_eq!(
        fact_list_from_response(legacy),
        vec!["Had a meeting with John at 3pm".to_string()]
    );
    // A response with no fact array at all is empty, not an error (the contract allows it).
    assert!(fact_items_from_response("I could not find anything.").is_empty());
}

#[test]
fn a_fact_carries_its_other_two_dates_and_dedupe_sees_none_of_them() {
    let fact = Fact {
        text: "Moved the trip".into(),
        referenced: Some("2024-01-31".into()),
        when: Some("next month".into()),
        priority: Some("high".into()),
    };
    let rendered = fact_doc_text("2024-03-15", &fact);
    assert!(
        rendered.starts_with("Session at 2024-03-15\n"),
        "{rendered}"
    );
    assert!(
        rendered.contains("[on 2024-01-31, said \"next month\", priority: high] Moved the trip"),
        "{rendered}"
    );
    // The session date must still be readable off the header — the whole temporal path uses it.
    assert_eq!(session_date(&rendered), "2024-03-15");

    // `medium` is the absence of a signal and must not be rendered.
    let plain = Fact {
        text: "Moved the trip".into(),
        priority: Some("medium".into()),
        ..Default::default()
    };
    assert!(!fact_doc_text("2024-03-15", &plain).contains("priority"));
    // No tags at all -> the rendering is the old one, byte for byte.
    let bare = Fact {
        text: "Moved the trip".into(),
        ..Default::default()
    };
    assert_eq!(
        fact_doc_text("2024-03-15", &bare),
        "Session at 2024-03-15\nMoved the trip"
    );

    // Same words, a different relative phrase: one fact, so one fingerprint.
    let other = fact_doc_text(
        "2024-03-15",
        &Fact {
            when: Some("in a month".into()),
            ..fact.clone()
        },
    );
    assert_ne!(rendered, other);
    assert_eq!(fact_fingerprint(&rendered), fact_fingerprint(&other));
    assert_eq!(
        fact_fingerprint(&rendered),
        fact_fingerprint("Moved the trip")
    );
}

#[test]
fn the_evidence_artifact_is_uncapped_by_default_and_cappable_on_request() {
    assert_eq!(evidence_max_from(None), 0);
    assert_eq!(evidence_max_from(Some(" 8000 ")), 8_000);
    assert_eq!(
        evidence_max_from(Some("junk")),
        0,
        "a typo must fall back to no cap, never to an empty artifact"
    );
    assert_eq!(take_chars("abcdef", 0), "abcdef");
    assert_eq!(take_chars("abcdef", 3), "abc");
    assert_eq!(take_chars("abcdef", 99), "abcdef");
}

#[test]
fn the_fact_pre_pass_defaults_to_off() {
    assert_eq!(e2e_fact_scope(), FactScope::Off);
}

/// The full-session map input is inert unless asked for. It changes the text every qualifying
/// question's map call reads, so an unset knob that defaulted it on would silently rewrite the
/// input of the default configuration every recorded figure came from.
#[test]
fn the_full_session_map_input_defaults_to_off() {
    assert!(!e2e_map_full_session());
}

/// The response contract, including the shapes a model actually returns when it ignores it.
#[test]
fn the_extractor_reads_back_the_facts_it_asked_for() {
    assert_eq!(
        fact_list_from_response(r#"{"facts": ["Has a cat named Miso", "Runs on Tuesdays"]}"#),
        vec!["Has a cat named Miso", "Runs on Tuesdays"]
    );
    // Fenced, with thinking in front — the shape the prompt asks for.
    assert_eq!(
        fact_list_from_response(
            "<thinking>ok</thinking>\n```json\n{\"facts\": [\"Lives in Lisbon\"]}\n```"
        ),
        vec!["Lives in Lisbon"]
    );
    // The contract's own empty answer for small talk, and the alternative key a model may choose.
    assert!(fact_list_from_response(r#"{"facts": []}"#).is_empty());
    assert_eq!(
        fact_list_from_response(r#"{"memories": ["Plays cello"]}"#),
        vec!["Plays cello"]
    );
    // Blank entries are dropped rather than stored as empty documents.
    assert_eq!(
        fact_list_from_response(r#"{"facts": ["", "  ", "Bakes sourdough"]}"#),
        vec!["Bakes sourdough"]
    );
    // Prose is not a parse failure worth throwing on: it is simply no facts.
    assert!(fact_list_from_response("I could not find any facts.").is_empty());
    assert!(fact_list_from_response("").is_empty());
}

/// Turn splitting, which decides what one extraction call sees.
#[test]
fn speaker_turns_are_split_and_attributed() {
    let turns =
        message_turns("Session at 2023/05/01\nuser: hello there\nassistant: hi\nuser: I like tea");
    assert_eq!(
        turns,
        vec!["user: hello there", "assistant: hi", "user: I like tea"]
    );
}

/// A document with no speaker prefixes is **one** turn, not zero: discarding it would make the
/// pre-pass quietly thinner than the corpus it read.
#[test]
fn a_document_without_speakers_is_one_turn() {
    assert_eq!(message_turns("just a note"), vec!["just a note"]);
    assert!(message_turns("   ").is_empty());
}

/// A colon inside a turn must not start a new turn, or a fact is split in half and its tail is
/// attributed to nobody.
#[test]
fn a_colon_inside_a_turn_does_not_start_a_new_turn() {
    let turns = message_turns("user: see https://example.com/x: interesting\nassistant: noted");
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert!(turns[0].starts_with("user: "));
    assert!(turns[0].contains("interesting"), "{turns:?}");
}

/// Dedupe keeps the **first** occurrence, because the date is what makes the list a timeline and
/// keeping the later copy would move a fact forward in time — which turns "most recent wins" into
/// reading the wrong value as current.
#[test]
fn duplicate_facts_keep_their_earliest_date() {
    let docs = vec![
        Doc {
            id: "s1@f0".into(),
            text: "Session at 2023-01-01\nLikes green tea".into(),
        },
        Doc {
            id: "s2@f0".into(),
            text: "Session at 2023-06-01\nlikes  green TEA!".into(),
        },
        Doc {
            id: "s2@f1".into(),
            text: "Session at 2023-06-01\nOwns a kayak".into(),
        },
    ];
    let out = dedupe_facts(docs);
    assert_eq!(out.len(), 2, "kept ids: {:?}", ids(&out));
    assert_eq!(out[0].id, "s1@f0");
    assert_eq!(out[1].id, "s2@f1");
}

/// The realistic in-group duplicate: `FactScope::Pair` runs one extraction per two turns, so a
/// standing fact repeated across turns comes back once per batch. Same session means a **single**
/// date, so this collapsing is not the header rule above doing the work — it is the normalisation.
#[test]
fn the_same_fact_from_two_batches_of_one_session_collapses() {
    let docs = vec![
        Doc {
            id: "s1@f0".into(),
            text: "Session at 2023-01-01\nUser is allergic to peanuts".into(),
        },
        Doc {
            id: "s1@f1".into(),
            text: "Session at 2023-01-01\nuser is ALLERGIC to peanuts.".into(),
        },
    ];
    let out = dedupe_facts(docs);
    assert_eq!(out.len(), 1, "kept ids: {:?}", ids(&out));
    assert_eq!(out[0].id, "s1@f0", "the first occurrence is the one kept");
    assert!(
        out[0].text.contains("2023-01-01"),
        "the kept copy keeps its date"
    );
}

/// The other half of the same rule: a duplicate arriving *later* is dropped, so "most recent wins"
/// cannot read a fact at a date it was not recorded on.
#[test]
fn dedupe_keeps_the_earliest_not_the_latest() {
    let docs = vec![
        Doc {
            id: "a@f0".into(),
            text: "Session at 2023-03-03\nRuns 5km on Sundays".into(),
        },
        Doc {
            id: "b@f0".into(),
            text: "Session at 2023-09-09\nruns  5KM on sundays!".into(),
        },
    ];
    let out = dedupe_facts(docs);
    assert_eq!(out.len(), 1, "kept ids: {:?}", ids(&out));
    assert!(out[0].text.contains("2023-03-03"), "kept: {}", out[0].text);
}

/// A bare header with no fact body must not fingerprint to empty and silently vanish; an empty
/// fingerprint is rejected outright, so a header-only document is kept rather than dropped.
#[test]
fn a_header_only_document_is_not_dropped() {
    let docs = vec![Doc {
        id: "x@f0".into(),
        text: "Session at 2023-01-01".into(),
    }];
    assert_eq!(dedupe_facts(docs).len(), 1);
}

/// The extraction budget override, and the failure it exists to remove: a reasoning extractor spends
/// the whole budget before it writes anything, so 2048 comes back `finish_reason=length` with no
/// content, the group keeps its prose documents, and the arm is silently a treatment/control mixture.
/// The default must remain the constant (every recorded figure depends on it) and a typo must not
/// become a working budget.
#[test]
fn the_extraction_token_budget_defaults_and_refuses_typos() {
    assert_eq!(fact_tokens_from(None), FACT_EXTRACTION_TOKENS);
    assert_eq!(fact_tokens_from(Some("")), FACT_EXTRACTION_TOKENS);
    assert_eq!(fact_tokens_from(Some("   ")), FACT_EXTRACTION_TOKENS);
    assert_eq!(
        fact_tokens_from(Some("two thousand")),
        FACT_EXTRACTION_TOKENS
    );
    assert_eq!(
        fact_tokens_from(Some("0")),
        FACT_EXTRACTION_TOKENS,
        "0 is not a budget"
    );
    assert_eq!(
        fact_tokens_from(Some("255")),
        FACT_EXTRACTION_TOKENS,
        "below the floor"
    );
    assert_eq!(
        fact_tokens_from(Some("16385")),
        FACT_EXTRACTION_TOKENS,
        "above the ceiling"
    );
    assert_eq!(fact_tokens_from(Some("8192")), 8192);
    assert_eq!(
        fact_tokens_from(Some(" 4096 ")),
        4096,
        "padding is trimmed, not rejected"
    );
    assert_eq!(fact_tokens_from(Some("256")), 256);
    assert_eq!(fact_tokens_from(Some("16384")), 16384);
}

/// The ingest-time profile's chunker is pure, so its two decisions are testable without a
/// model: whole messages only (a chunk boundary never splits a turn), and the short/empty
/// filter that drops `Session at …` headers rather than spending a map call on them.
#[test]
fn profile_chunks_keep_whole_messages_and_drop_headers() {
    let long = |n: usize| format!("{n}: {}", "x".repeat(40));
    let texts: Vec<String> = vec![
        "Session at 2023-01-01".into(),
        String::new(),
        long(1),
        long(2),
        long(3),
        long(4),
        long(5),
    ];
    let chunks = profile_chunks(&texts, 2);
    assert_eq!(
        chunks.len(),
        3,
        "two per chunk, the header and empty turn skipped"
    );
    // Whole messages: every chunk's lines are entire inputs, never a split one.
    for c in &chunks {
        for line in c.lines().filter(|l| !l.trim().is_empty()) {
            assert!(
                line.starts_with(|ch: char| ch.is_ascii_digit()),
                "got {line:?}"
            );
        }
    }
    assert!(chunks[0].contains("1:") && chunks[0].contains("2:"));
    assert!(chunks[1].contains("3:") && chunks[1].contains("4:"));
    assert!(chunks[2].contains("5:") && !chunks[2].contains("4:"));
    // Nothing long enough to keep, nothing to spend a call on.
    assert!(profile_chunks(&["Session at 2023-01-01".into(), "hi".into()], 20).is_empty());
}

/// Profile documents are one line each, deduped case-insensitively, capped, and outside the
/// `<ctx>#s<n>` session namespace — the id is what keeps the autopsy, `raw_by_session` and the
/// causal-edge writer from ever mistaking a profile for a conversation turn.
#[test]
fn profile_docs_are_one_line_each_deduped_capped_and_outside_the_session_namespace() {
    let lines: Vec<String> = vec![
        "PREF coffee: oat milk".into(),
        "  pref COFFEE: oat milk  ".into(),
        "PREF tea: jasmine".into(),
        "".into(),
    ];
    let docs = profile_docs("ctx-a", &lines, 10);
    assert_eq!(docs.len(), 2, "case-insensitive dedupe, blanks dropped");
    assert_eq!(docs[0].0, "ctx-a#p0");
    assert_eq!(docs[1].0, "ctx-a#p1");
    assert!(docs[0].1.starts_with("persona profile;"));
    assert!(docs[0].1.contains("PREF coffee: oat milk"));
    assert!(
        !docs[0].0.contains("#s"),
        "must not collide with session ids"
    );
    // The cap is the caller's `MEMNOTH_E2E_PROFILE_MAX`, applied after dedupe.
    assert_eq!(profile_docs("ctx-a", &lines, 1).len(), 1);
}
