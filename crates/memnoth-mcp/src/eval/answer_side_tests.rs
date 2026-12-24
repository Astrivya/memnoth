use super::*;

/// A completion cut off **inside the contract's own envelope** keeps its answer.
///
/// Measured row: BEAM `1M_4_q1_information_extraction` was judged on the literal text
/// `{"answer": "Use MyDataset to load images and their associated descriptions, feed via
/// PyTorch DataLoader (batch`. The envelope does not parse (it is truncated mid-string), so the
/// last-resort scan saw one line, treated it as a quotation, and accepted the envelope itself.
/// Refusing it would be worse than salvaging: the reader did answer, and the text after the key
/// is that answer.
#[test]
fn a_truncated_answer_envelope_keeps_its_answer_instead_of_being_judged_as_json() {
    let truncated = "{\"answer\": \"Use MyDataset to load images and their associated \
                         descriptions, feed via PyTorch DataLoader (batch";
    let got = extract_answer(truncated).expect("a truncated envelope must still yield an answer");
    assert_eq!(
        got,
        "Use MyDataset to load images and their associated descriptions, feed via \
                         PyTorch DataLoader (batch"
    );
    assert!(
        !got.contains('{') && !got.contains("answer"),
        "the envelope syntax must not survive into the hypothesis: {got:?}"
    );
    // The same shape with a closing brace and quote, as a model that stopped mostly-clean emits.
    let closed = "{\"answer\": \"port 4000\", \"found\": true}";
    assert_eq!(extract_answer(closed).as_deref(), Some("port 4000"));
    // A truncated envelope carrying a **refusal** is a decline, not a salvaged answer.
    assert_eq!(extract_answer("{\"answer\": \"None\", \"found\": tr"), None);
    // And the salvage must not touch anything that is not the envelope: an ordinary last line is
    // still read by the ordinary path, unchanged.
    assert_eq!(
        extract_answer("The answer is Rio.").as_deref(),
        Some("The answer is Rio.")
    );
    assert_eq!(extract_answer("{\"unrelated\": 1}"), None);
}

/// A lettered selection is an answer even when the option it quotes is itself a question.
///
/// MEASURED: 53 of PersonaMem's 589 rows were recorded as abstentions while the reader had in
/// fact chosen an option, worst on `provide_preference_aligned_recommendations` (22 of 55), whose
/// options *are* suggestions and so carry a question mark of their own. The reader text below is
/// quoted from that run's cache, verbatim; the rest of the test pins the rule's edges.
#[test]
fn a_lettered_selection_is_an_answer_even_when_the_option_is_a_question() {
    let said = "{\"answer\":\"C) Why not try a weekend pottery class? It's a hands-on way to \
                    relax and express your creativity by molding clay into beautiful pieces of \
                    art.\",\"found\":true}";
    let got = extract_answer(said).expect("a lettered option must survive the shape filters");
    assert!(
        got.starts_with("C) Why not try a weekend pottery class?"),
        "the chosen option must reach the grader whole: {got:?}"
    );
    assert!(
        !looks_like_reasoning_not_answer(&got),
        "an interior question mark must not turn a chosen option into reasoning"
    );
    // The rule this replaces still stands for text that is *not* a selection: a reader asking
    // itself and carrying on is refused, question mark and all.
    assert!(looks_like_reasoning_not_answer(
        "Which sessions mention the pottery class? Let's search the memory for it."
    ));
    // A numbered list is not an option marker, and neither is a stray marker with no tail.
    assert!(!opens_with_option_marker("1) swimming, 2) hiking"));
    assert!(!opens_with_option_marker("A."));
    assert!(!opens_with_option_marker("I) an initial, not an option"));
    assert!(opens_with_option_marker("D) the option text"));
    assert!(opens_with_option_marker("**B) bolded option**"));
}

/// The dataset's timestamp format, in the one form the reference prompt expects.
#[test]
fn question_dates_become_the_reference_human_form() {
    assert_eq!(
        human_question_date("2023/05/01 (Mon) 21:05"),
        "Monday, May 01, 2023"
    );
    assert_eq!(
        human_question_date("2024/01/31 (Wed)"),
        "Wednesday, January 31, 2024"
    );
    // Unparseable input is returned unchanged, not blanked: a reader given an odd
    // date is better off than one given no anchor.
    assert_eq!(
        human_question_date("sometime late spring"),
        "sometime late spring"
    );
    assert_eq!(human_question_date(""), "");
}

/// The four hypotheses that a 276-question judged run scored wrong were *fragments of
/// the reader's prose*, not memory failures: `- using`, `Answer:`, `- Friend`, and a
/// session citation. Each must be refused by the fragment filter, and each must still
/// leave the run with a readable answer when a real one is present in the same text.
#[test]
fn answer_shaped_lines_survive_a_prose_tail() {
    for fragment in [
        "- using",
        "Answer:",
        "- Friend",
        "* processed food",
        "conv-44-s11@p1.md: Session at 9:48 am on 8 July, 2023",
        "# Session notes",
        "1.",
    ] {
        assert!(
            looks_like_answer_fragment(fragment),
            "{fragment:?} is a fragment and must not become a hypothesis"
        );
    }
    // The reader rambles, then lands the answer on its own line: the answer is what
    // the judged run should see, and before this change the run saw the bullet.
    let rambling =
        "Let me check the sessions.\n- Also from same session: Andrew: \"Yup!\"\n\nchicken";
    assert_eq!(extract_answer(rambling).as_deref(), Some("chicken"));
    // A short, real answer must never be mistaken for a fragment.
    for answer in ["two", "June, 2023", "flavored seltzer water", "2020"] {
        assert!(
            !looks_like_answer_fragment(answer),
            "{answer:?} is a real answer and must survive"
        );
    }
    // And a `ANSWER:` marker still wins over everything, fragments or not.
    let marked = "reasoning here\n- using\nANSWER: salmon";
    assert_eq!(extract_answer(marked).as_deref(), Some("salmon"));
}

/// The turn and plan shapes, taken verbatim from the 276-question run's own miss rows —
/// eight of its 26 misses were the parser scoring the reader's prose instead of an
/// answer. Each real row must be refused, and every nearby real answer must survive.
#[test]
fn quoted_turns_and_the_readers_own_plan_are_not_answers() {
    for scraped in [
        "Tim: Wow! Love the way you go for it. Don't ever quit on what you love. I will always",
        "Andrew: That looks delicious! A",
        "Andrew: No,",
        "He says: \"My dance moves get me pumped to tackle my business goals\"",
        "We have many sessions. Let's scan for statements where John mentions goals.",
        "Thus we need to extract from memories all activities Audrey suggests for mental stimulation of dogs.",
        "Check if any other activity resumed: maybe gym? He said earlier (Jul 27) \"Starting tomorrow,",
        "We need to see Sam's statements about painting, preferences, dislikes.",
        "We need to answer: \"What dish does Dave recommend Calvin to try in Tokyo?\"",
        // From the union run's miss set: a narrated output contract, and a quoted memory.
        "Now we need to output JSON: {\"answer\": string, \"found\": boolean}. The answer string should be our suggestions. found true if memories bear on question.",
        "- Memory at 6 July 2023: \"Here's a pic of my family camping at the beach.\" That's a beach camping trip.",
        // From the votes=3 run's miss set: a plan and a search directive. (The numbered
        // option that sat beside them is listed under the *guards* below instead — the
        // refusal of numbered lines was reverted after it leaked two prose lines.)
        "I'll go through each memory entry and look for \"beach\".",
        "Search for \"I am",
    ] {
        assert!(
            looks_like_scraped_prose(scraped),
            "{scraped:?} is scraped prose and must not become a hypothesis"
        );
    }
    // The false-rejection guards. A gold answer in this set contains `CS:GO`; a time
    // answer starts with a digit; and a real assertion may open with `Thus `.
    for answer in [
        "CS:GO",
        "9:48 am",
        "John's favorite game is CS:GO, and James's is Apex Legends.",
        "Thus the latest July 2023 painting reference is July 17, 2023 (since July 20 has no painting).",
        "The week before 25 August 2023",
        "improve shooting percentage, win a championship",
    ] {
        assert!(
            !looks_like_scraped_prose(answer),
            "{answer:?} is a real answer and must survive"
        );
    }
    // A refusal is not scraped prose but it is still not an answer; and the contract
    // markers must not catch an answer that merely mentions JSON in passing.
    assert!(looks_like_reader_plan(
        "We need to return the answer as text"
    ));
    assert!(!looks_like_reader_plan("Acrylic paints, brushes, canvas"));
    // A page reference is refused with or without a filename — `(s01@p7)` was a real
    // miss row, and requiring `.md` let it through.
    assert!(looks_like_answer_fragment(
        "Sam asked about watercolor painting (s01@p7)"
    ));
    // A page reference in the abbreviated form the reader actually wrote.
    assert!(looks_like_scraped_prose(
        "- Feel harmony in music -> from p07"
    ));
    // A wrapped line that is not a bullet is refused too — this row was judged against a
    // gold list of business goals.
    assert!(looks_like_scraped_prose("Also \"helping dancers\" (Jon"));
    // …but only on the quote, not on a bracket: a numbered list answer wears brackets.
    assert!(!looks_like_scraped_prose("3) kayaking"));
    assert!(!looks_like_scraped_prose(
        "1) swimming, 2) hiking (both outdoors)"
    ));
    assert!(!looks_like_scraped_prose("He said \"yes\" and she agreed"));
    // Guards: real answers may carry balanced delimiters, and prose may contain a `p`.
    assert!(!looks_like_scraped_prose(
        "a photo of a desk with a notebook (and a monitor)"
    ));
    assert!(!looks_like_scraped_prose("the p7 protein was mentioned"));
    // The dataset's own session-reference form is a citation too.
    assert!(looks_like_answer_fragment(
        "conv-30-s19: Gina: \"Hah, yeah!) But really having a creative space for dancers is so important.\" No."
    ));
    // A numbered line is NOT refused — measured: refusing it fixed one row and leaked two
    // prose lines underneath the list. A real list answer must survive the scan.
    assert!(!looks_like_answer_fragment(
        "8. Book about small changes making big differences"
    ));
    assert!(!looks_like_scraped_prose("3) kayaking"));
    // A bullet that ran out mid-phrase is refused too — both rows are from the same run.
    for wrapped in [
        "- Motivation (maybe motivation",
        "- Sam: \"Sam: That looks great! Where did you get the idea for",
    ] {
        assert!(
            looks_like_answer_fragment(wrapped),
            "{wrapped:?} is a wrapped bullet and must not become a hypothesis"
        );
    }
}

/// Scraped prose is refused only when there is another line to answer with. A single-line
/// output is a quotation, and the scan has nothing else to look at.
#[test]
fn scraped_prose_is_refused_only_when_another_line_can_answer() {
    let turn_after_prose = "The dog's name is Coco.\nTim: Wow! Love the way you go for it. Don't ever quit on what you love. I will always";
    assert_eq!(
        extract_answer(turn_after_prose).as_deref(),
        Some("The dog's name is Coco.")
    );
    let plan_after_answer = "John wants to improve shooting percentage and win a championship.\nWe have many sessions. Let's scan for statements where John mentions goals.";
    assert_eq!(
        extract_answer(plan_after_answer).as_deref(),
        Some("John wants to improve shooting percentage and win a championship.")
    );
    // One line only: the reader is quoting, not being scraped.
    assert_eq!(
        extract_answer("Andrew: That looks delicious! A").as_deref(),
        Some("Andrew: That looks delicious! A")
    );
    assert_eq!(
        extract_answer("We need to answer the question about ramen.").as_deref(),
        Some("We need to answer the question about ramen.")
    );
}

/// A run whose every line is structure or scratch has not answered. The old last-resort
/// returned such a line and hid a real abstention behind a fabricated hypothesis; here it
/// must abstain, because `None` is what routes the question into the attempt-before-
/// abstaining retry.
#[test]
fn a_reader_that_only_planned_abstains_instead_of_fabricating_an_answer() {
    let only_plan = "We need to see Sam's statements about painting, preferences, dislikes.\nCheck if any other activity resumed: maybe gym? He said earlier (Jul 27) \"Starting tomorrow,";
    assert_eq!(extract_answer(only_plan), None);
    assert_eq!(extract_answer("- using\nAnswer:"), None);
    // A refusal to answer stays a refusal, and a truncated reasoning block is not an answer.
    assert_eq!(
        extract_answer("<mem_thinking>we need to scan</mem_thinking>"),
        None
    );
}

/// **The measured bug this pair of tests exists for.** The reader is asked to answer inside a
/// JSON envelope, so nearly every answer takes that branch — and the branch checked only for a
/// *refusal*, which left every shape rule in the line scanner as dead code for the run it was
/// written for. Five of the twelve misses on the stage-11 judged run are the reader's own
/// reasoning quoted into the `answer` field.
#[test]
fn reasoning_quoted_into_the_answer_field_is_not_an_answer() {
    for said in [
        // stage 11 (`6938ba0`), 5 of its 12 misses — this run's own numbers:
        "- with a fellow volunteer",
        "Perhaps we need to consider the instruction: \"REPORT, DO NOT PROPOSE. When a question asks what someone recommends, the answer",
        "Any other mentions of Melanie going to beach with kids? Let's search for \"beach\" in each memory.",
        "Alternatively, maybe there is a hidden title in the hash or something? No.",
        "Thus the set: {A",
        // the 95.65% run's rows of the same shape:
        "I'll go through each memory entry and look for \"beach\".",
        "Search for \"I am",
        "Tim: Wow! Love the way you go for it. Don't ever quit on what you love. I will always",
        "Sam asked about watercolor painting (s01@p7). Evan responded: \"My friend got",
    ] {
        let envelope = json!({"answer": said, "found": true}).to_string();
        assert_eq!(
            extract_answer(&envelope),
            None,
            "reasoning in the envelope must reach the retry path, not the judge: {said:?}"
        );
    }
}

/// The other half of the same rule, and the half that decides whether it is safe to ship: a
/// real answer in the same envelope must come out **unchanged**. These are golds from both
/// datasets, plus the two shapes the rule was deliberately *not* given — a numbered list and a
/// balanced quotation — each because a real answer wears it.
#[test]
fn real_answers_survive_the_envelope_rule() {
    for said in [
        "2020",
        "three",
        "Jo",
        "No",
        "chicken",
        "20 dozen",
        "2 miles per gallon",
        "GPS system issue",
        "last week of May 2023",
        "Acrylic paints, brushes, canvas/paper, palette",
        "\"A Dance with Dragons\"",
        "3) kayaking",
        "1) swimming, 2) hiking (both outdoors)",
        "I currently own 4 musical instruments.",
    ] {
        let envelope = json!({"answer": said, "found": true}).to_string();
        assert_eq!(
            extract_answer(&envelope).as_deref(),
            Some(said),
            "a real answer must survive the envelope rule: {said:?}"
        );
    }
}

/// A question that *ends* the answer is left alone: the contract does not promise the gold is
/// never a question, and this rule must not be able to reject one. The mid-sentence `?` is the
/// signal — the reader asking itself and carrying on.
#[test]
fn a_trailing_question_mark_is_not_reasoning_but_a_mid_answer_one_is() {
    assert!(!looks_like_reasoning_not_answer(
        "What time is the meeting?"
    ));
    assert!(looks_like_reasoning_not_answer(
        "Any other mentions of beach with kids? Let's search each memory."
    ));
}

/// The verification suffix is what makes a re-ask a *check*: it must carry the candidates and
/// name the detail classes the residual misses failed on, or it is just a fourth sample.
#[test]
fn the_verification_suffix_carries_the_candidates_and_names_the_detail() {
    let suffix = verification_suffix("3\nonce or twice a year\nthree");
    assert!(suffix.contains("once or twice a year"), "{suffix}");
    assert!(suffix.contains("Only one of them can be right"), "{suffix}");
    // The three detail classes are the measured failure kinds, named so the model can check
    // them rather than re-answer in general.
    for detail in ["count", "polarity", "name or date"] {
        assert!(suffix.contains(detail), "{suffix}");
    }
    // A corrected answer has to be allowed: all three candidates can be wrong.
    assert!(suffix.contains("all three are wrong"), "{suffix}");
}

/// A refusal written as an answer must reach the retry path rather than the judge — and
/// the guard must not eat the answers that merely share a word with a refusal.
#[test]
fn refusals_dressed_as_answers_route_to_the_retry_path() {
    for refusal in [
        "None",
        "none.",
        "N/A",
        "null",
        "not mentioned",
        "Not specified in the memories.",
        "no information",
        "cannot determine",
        "The information is not present in memory",
        "There is no mention of that in the sessions",
    ] {
        assert_eq!(
            extract_answer(refusal),
            None,
            "{refusal:?} is a refusal, not an answer"
        );
        // And the same refusal inside the JSON envelope the contract asks for.
        assert_eq!(
            extract_answer(&format!("{{\"answer\": \"{refusal}\", \"found\": true}}")),
            None,
            "{refusal:?} in the JSON envelope is still a refusal"
        );
    }
    // The false-rejection guards. `No` is a real answer to a yes/no question in this
    // set, `Noah` merely starts with the same two letters, and the rest are answers.
    for answer in [
        "No",
        "Noah",
        "None of the above",
        "2020",
        "the week of August 18-24, 2023",
        // A real gold answer in this set that opens with `Not `: the opener list is
        // specific for exactly this reason.
        "Not being able to find pet friendly spots.",
        // A long explanation that mentions absence is still an answer.
        "Not mentioned by John, but Maria said she had already booked the tickets for both of them that winter",
    ] {
        assert!(
            !looks_like_refusal_answer(answer),
            "{answer:?} is a real answer and must survive"
        );
    }
    assert_eq!(extract_answer("No").as_deref(), Some("No"));
    // Two-letter answers are answers: `Jo` is this dataset's gold for `conv-42-q14`,
    // and a three-letter minimum silently refused it.
    assert_eq!(extract_answer("Jo").as_deref(), Some("Jo"));
    assert_eq!(
        extract_answer("The dog is called Coco.\nJo").as_deref(),
        Some("Jo")
    );
    // A refusal among real prose still leaves the prose: the filter applies to what
    // was *extracted*, and extraction already prefers answer-shaped lines.
    assert_eq!(
        extract_answer("The dog is called Coco.\nNone").as_deref(),
        Some("The dog is called Coco.")
    );
}

/// The evidence window is what an answer is computed *from*, so both failure shapes
/// need pinning: a payload row without text is not evidence, an empty-text row is a
/// window that must trigger the rescue, and the ladder has to widen before it fans out
/// while never replacing the arm the run is attributed to on its first attempt.
#[test]
fn search_payloads_become_evidence_rows_and_the_empty_window_ladder_is_ordered() {
    assert!(hits_from_search_payload(&json!({"results": []})).is_empty());
    assert!(hits_from_search_payload(&json!({})).is_empty());
    let payload = json!({"results": [
        {"name": "conv-47-s1@p1.md", "text": ""},
        {"name": "conv-47-s1@p2.md", "text": "Session at 2023/05/01 (Mon) 21:05\nJohn: I worry about my weight"},
        {"name": "no-text-field-here"},
    ]});
    let hits = hits_from_search_payload(&payload);
    // The row with no `text` key is dropped; the row whose text is *empty* is kept,
    // because "a window that exists but carries nothing" is the fact the rescue reads
    // (`hits.iter().all(|h| h.3.trim().is_empty())`), and dropping it here would hide
    // exactly the case the rescue exists for.
    assert_eq!(
        hits.len(),
        2,
        "rows without a text field are not evidence: {hits:?}"
    );
    assert_eq!(hits[0].3, "");
    assert_eq!(hits[1].0, "2023/05/01 (Mon) 21:05");
    assert!(hits[1].3.contains("my weight"));
    // Widening first: the run's own arm at double depth, then the fan-out arm at the
    // asked depth, then both. `""` means the configured arm, so attempt one can never
    // silently change what the number is attributed to.
    assert_eq!(
        empty_window_rescue_ladder(20),
        [("", 40), ("union", 20), ("union", 40)]
    );
    assert_eq!(
        empty_window_rescue_ladder(1),
        [("", 2), ("union", 1), ("union", 2)]
    );
}

/// The reasoning block must be removed, including the bracket spelling and the
/// unterminated case, and the answer outside it must survive intact.
#[test]
fn reasoning_is_stripped_and_the_answer_survives() {
    let tagged =
        "<mem_thinking>count them one by one</mem_thinking>{\"answer\": \"7\", \"found\": true}";
    assert_eq!(
        strip_mem_thinking(tagged),
        "{\"answer\": \"7\", \"found\": true}"
    );
    // A quoted object *inside* the reasoning is the bug this exists to prevent:
    // `parse_model_json` found `{"answer": "3"}` in the scratch work first.
    let decoy = "<mem_thinking>maybe {\"answer\": \"3\", \"found\": true}</mem_thinking>{\"answer\": \"7\", \"found\": true}";
    let visible = strip_mem_thinking(decoy);
    assert!(!visible.contains('3'), "the decoy must be gone: {visible}");
    assert!(visible.contains("7"));
    // The bracket spelling, which the reference harness also strips.
    assert_eq!(
        strip_mem_thinking("[mem_thinking]hmm[/mem_thinking]{\"answer\": \"x\"}"),
        "{\"answer\": \"x\"}"
    );
    // Cut off mid-thought: the remainder is dropped rather than judged.
    assert_eq!(
        strip_mem_thinking("{\"answer\": \"a\"}<mem_thinking>and then I"),
        "{\"answer\": \"a\"}"
    );
    // No tags at all is a pass-through.
    assert_eq!(strip_mem_thinking("plain"), "plain");
}

/// **The test that matters most in this file.** Chunked ingest names a retrieved
/// document `{session}@p{n}` while a question's evidence is stated at session level, so
/// a grader that compares the two as strings scores **zero** for a correct answer. The
/// failure would look like a retrieval regression, and the chunking that caused it
/// would be blamed and reverted.
#[test]
fn a_chunk_of_the_gold_session_counts_as_the_gold_session() {
    assert_eq!(evidence_base("conv-26-s01@p3"), "conv-26-s01");
    assert_eq!(evidence_base("answer_280352e9@p0"), "answer_280352e9");
    // Unchunked ids pass through, so the same grader serves both configurations.
    assert_eq!(evidence_base("conv-26-s01"), "conv-26-s01");
    assert!(same_evidence("conv-26-s01@p7", "conv-26-s01"));
    assert!(same_evidence("conv-26-s01", "conv-26-s01"));
    // A *different* session must never be credited.
    assert!(!same_evidence("conv-26-s02@p1", "conv-26-s01"));
    assert!(!same_evidence("conv-26-s011", "conv-26-s01"));
    // The hit-name path: `mem_search` names an entity by its file path.
    assert_eq!(session_key_of_hit("docs/conv-26-s01@p3.md"), "conv-26-s01");
    assert_eq!(
        session_key_of_hit("answer_280352e9@p0.md"),
        "answer_280352e9"
    );
}

/// Collapsing passages to sessions keeps the best position and the caller's depth, so
/// `any@k` stays the session-level quantity the published figures report.
#[test]
fn collapsing_passages_keeps_order_depth_and_the_best_position() {
    let raw: Vec<String> = ["a@p0", "b@p0", "a@p1", "c@p0", "b@p1", "d@p0"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    // One row per session, in first-appearance order: the ordering *is* the ranking.
    assert_eq!(collapse_to_sessions(&raw, 10), vec!["a", "b", "c", "d"]);
    // Depth is honoured, and shrinking to fewer rows is the caller's problem — which
    // is why the arena over-fetches before calling this.
    assert_eq!(collapse_to_sessions(&raw, 2), vec!["a", "b"]);
    // Unchunked ids are already unique, so the collapse is a no-op there and the same
    // code path serves both configurations.
    let plain: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
    assert_eq!(collapse_to_sessions(&plain, 10), plain);
    assert!(collapse_to_sessions(&[], 10).is_empty());
}

/// Chunking has to preserve two things the reader depends on: the session id as the
/// base of every chunk id, and the **date header on every chunk** — a timeline visible
/// only on the first passage of a session is not a timeline.
#[test]
fn chunking_keeps_dates_on_every_chunk_and_ids_stable() {
    let turns: Vec<(String, String)> = (0..5)
        .map(|i| ("user".to_string(), format!("turn {i}")))
        .collect();
    let mut docs = Vec::new();
    push_chunks(&mut docs, "s1", "2023/05/01 (Mon) 21:05", &turns);
    assert_eq!(docs.len(), 3, "5 turns at 2 per chunk is 3 documents");
    assert_eq!(docs[0].id, "s1@p0");
    assert_eq!(docs[2].id, "s1@p2");
    for doc in &docs {
        assert!(
            doc.text.starts_with("Session at 2023/05/01"),
            "every chunk needs the date header, or the sort and the reader both lose the timeline: {}",
            doc.text
        );
        assert_eq!(session_date(&doc.text), "2023/05/01 (Mon) 21:05");
        assert_eq!(evidence_base(&doc.id), "s1");
    }
    // A session at or under the chunk size stays a single document with its own id, so
    // short sessions are neither renamed nor split.
    let short: Vec<(String, String)> = vec![("user".to_string(), "only turn".to_string())];
    let mut one = Vec::new();
    push_chunks(&mut one, "s2", "2020/01/01", &short);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].id, "s2");
    // An empty session contributes nothing rather than an empty document that would
    // occupy a retrieval slot and a rerank budget.
    let mut none = Vec::new();
    push_chunks(&mut none, "s3", "2020/01/01", &[]);
    assert!(none.is_empty());
}

/// The judge prompt, in both protocols, and the direction of the evidence clause.
#[test]
fn the_judge_prompt_carries_evidence_only_when_it_should() {
    let plain = e2e_judge_prompt("q", "gold", "cand", None);
    assert!(plain.contains("Gold answer: gold"));
    assert!(!plain.contains("Evidence"));
    let aware = e2e_judge_prompt("q", "gold", "cand", Some("a retrieved memory"));
    assert!(aware.contains("a retrieved memory"));
    assert!(
        aware.contains("only to ACCEPT"),
        "the clause must be directional, or the judge becomes a second retrieval grader: {aware}"
    );
    // The evidence block is bounded: the judge's cost must not scale with the answer
    // stage's budget.
    let huge = "x".repeat(50_000);
    let bounded = e2e_judge_prompt("q", "g", "c", Some(&huge));
    assert!(
        bounded.chars().count() < 9_000,
        "{} chars",
        bounded.chars().count()
    );
}

/// Answer extraction must read what a user would read. The old path required a JSON
/// object and counted every other reply as an abstention, which scored correct
/// plain-text answers as failures.
#[test]
fn answers_are_extracted_tolerantly_without_inventing_them() {
    assert_eq!(
        extract_answer("{\"answer\": \"7 books\", \"found\": true}").as_deref(),
        Some("7 books")
    );
    // The reference's own marker form.
    assert_eq!(
        extract_answer("<mem_thinking>counting</mem_thinking>\nANSWER: 7 books").as_deref(),
        Some("7 books")
    );
    // A fenced block.
    assert_eq!(
        extract_answer("Here you go:\n```\n7 books\n```").as_deref(),
        Some("7 books")
    );
    // Last non-empty line, which is what a host would show.
    assert_eq!(
        extract_answer("I checked everything.\n7 books").as_deref(),
        Some("7 books")
    );
    // A deliberate abstention is honoured, not overridden by the fallbacks.
    assert_eq!(extract_answer("{\"answer\": \"\", \"found\": false}"), None);
    assert_eq!(extract_answer("<mem_thinking>hmm</mem_thinking>"), None);
    assert_eq!(extract_answer("   "), None);
}

/// The date header is what the chronological sort keys on, so its parse has to be
/// exact — a wrong date silently misorders a timeline.
#[test]
fn session_dates_are_read_from_the_header_the_loaders_write() {
    assert_eq!(
        session_date("Session at 2023/05/01 (Mon) 21:05\nuser: hello"),
        "2023/05/01 (Mon) 21:05"
    );
    assert_eq!(session_date("no header here"), "");
    assert_eq!(session_date(""), "");
    // A date appearing later in the body must not be mistaken for the header.
    assert_eq!(session_date("body first\nSession at 2020/01/01"), "");
}

/// A page reference is refused, and a word that merely *contains* `p<digits>` is not.
#[test]
fn page_references_are_refused_and_ordinary_words_are_not() {
    assert!(looks_like_page_reference(
        "- Feel harmony in music -> from p07"
    ));
    assert!(looks_like_page_reference("seen in (p3)"));
    assert!(looks_like_page_reference("@p3"));
    assert!(!looks_like_page_reference("the p7 protein binds it"));
    assert!(!looks_like_page_reference("a happy day with you"));
    assert!(!looks_like_page_reference("open p4 in the morning"));
    assert!(!looks_like_page_reference(""));
    assert!(!looks_like_page_reference("p"));
}

/// **Regression: an en-dash in the line must not panic the filter.**
///
/// `looks_like_page_reference` used to test `&lower[at - 5..at] == "from "`, and `at - 5`
/// is a byte offset that can land *inside* a multi-byte character. This exact shape — an
/// en-dash at bytes 27..30 with a `p` at byte 33 — panicked with `start byte index 28 is
/// not a char boundary; it is inside '–'`, killed the worker thread, and took a whole
/// 27-question shard down with it (`EXIT=101`, no report written). The line is built from
/// bytes rather than written literally so the offsets cannot drift with an edit.
#[test]
fn prose_containing_multi_byte_characters_never_panics_the_filters() {
    let crashing = format!("{}\u{2013}{}p07", "a".repeat(27), "xyz");
    assert_eq!(
        crashing.find('p'),
        Some(33),
        "the `p` must sit 5 bytes past the boundary"
    );
    assert!(
        !crashing.is_char_boundary(28),
        "the fixture is only a regression fixture while `at - 5` lands inside the en-dash"
    );
    // The offending call, and every other answer-side filter, on the same text.
    assert!(!looks_like_page_reference(&crashing));
    for f in [
        looks_like_page_reference as fn(&str) -> bool,
        looks_like_wrapped_prose,
        looks_like_quoted_memory,
        looks_like_speaker_turn,
        looks_like_reader_plan,
        looks_like_scraped_prose,
        has_unpaired_delimiters,
    ] {
        let _ = f(&crashing);
        let _ = f(&format!("{crashing} — an em-dash and “smart quotes” 中文"));
    }
    let _ = extract_answer(&crashing);
    let _ = count_enumerators(&crashing);
}

/// **Regression: a report must never carry a credential.**
///
/// `MEMNOTH_E2E_KEYS` is a comma-joined list of *live* Kilo keys, and it matches the blanket
/// `MEMNOTH_*` capture that exists so a knob added later cannot go unrecorded. The doc
/// comment on `run_provenance` promised keys would be booleans; the filter did not deliver
/// them, and every report this loop wrote held five keys in cleartext — in files that are
/// meant to be committed. This is the assertion that keeps it from happening again.
#[test]
fn provenance_records_a_credential_as_its_length_and_never_its_content() {
    let secret = "eyJhbGciOiJIUzI1NiJ9.aaaa.bbbb,eyJhbGciOiJIUzI1NiJ9.cccc.dddd";
    let text = provenance_value("MEMNOTH_E2E_KEYS", secret)
        .as_str()
        .unwrap_or_default()
        .to_string();
    for leak in ["eyJhbGci", "aaaa", "bbbb"] {
        assert!(
            !text.contains(leak),
            "the key list reached the report: {text}"
        );
    }
    assert_eq!(text, format!("<redacted:{} chars>", secret.chars().count()));
    // A knob is still recorded in full: the point is to lose the secret, not the setting.
    assert_eq!(
        provenance_value("MEMNOTH_E2E_FUSION", "union").as_str(),
        Some("union")
    );
    for name in [
        "MEMNOTH_E2E_KEYS",
        "MEMNOTH_MCP_HTTP_TOKEN",
        "KILOCODE_API_KEY",
        "MEMNOTH_CLOUD_SECRET",
    ] {
        assert!(
            is_secret_env(name),
            "{name} is a credential and must be redacted"
        );
    }
    for name in [
        "MEMNOTH_E2E_FUSION",
        "MEMNOTH_EVIDENCE_DATASET",
        "MEMNOTH_E2E_VOTES",
        "MEMNOTH_E2E_JUDGE_RUNS",
        // Contains `TOKEN` and holds a budget: the one false positive the broad
        // name test produces, and the reason redaction is an exemption list and not
        // just a substring match.
        "MEMNOTH_E2E_READER_TOKENS",
    ] {
        assert!(
            !is_secret_env(name),
            "{name} is a setting and must be recorded"
        );
    }
}
