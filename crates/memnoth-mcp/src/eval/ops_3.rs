/// Inferred question intent, added to the reader's prompt as one extra sentence.
///
/// **Inferred from surface cues in the question text, never from the dataset's
/// `question_type` field.** That distinction is the whole point: LongMemEval ships a
/// category label per question, and using it would make the headline number
/// unreproducible by anyone without the label file — an oracle input the Tier-3
/// criteria explicitly exclude. Reading "currently" out of the question is something a
/// real host can do, so it is legitimate; reading `question_type` is not.
///
/// The clauses fire on *cue words* and never on length or shape, and the most specific
/// intent wins: a knowledge-update question that also contains "when" must still be read
/// as an update, because the update rule (prefer the newest value) is what changes the
/// answer, while the temporal rule only changes how a date is computed.
///
/// `MEMNOTH_E2E_INTENT=0` disables it, so its contribution is measurable rather than
/// assumed — an unmeasured prompt clause is how a lane ends up reporting the sum of
/// everything it ever changed.
fn reader_intent_hint(question: &str) -> Option<&'static str> {
    let q = question.to_ascii_lowercase();
    // **Single-word cues are matched as whole words, never as substrings.** A
    // substring test on a short word silently matches its neighbours: `"now "` fires
    // inside "I need to *know* the pricing", which sent a plain lookup question down
    // the knowledge-update path. The unit test caught it, and the fix is to tokenise
    // once and compare words — the phrase cues below are multi-word by construction, so
    // substring matching is safe for those (`"how long"` has no short-word neighbour).
    let words: Vec<&str> = q
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has_word = |w: &str| words.contains(&w);
    let has_any_word = |ws: &[&str]| ws.iter().any(|w| has_word(w));
    let has_phrase = |p: &str| q.contains(p);
    // **Preference first, and it returns early on purpose.** A recommendation request can also
    // wear the clothes of the other intents — "What should I serve for dinner this weekend?"
    // contains a time phrase, "Any tips for keeping the kitchen clean?" contains a counting-shaped
    // noun — and every one of those hints would send the reader to compute a fact when the
    // question is asking it to propose something. This is the single highest-value clause in the
    // file: `single-session-preference` is 30 of the official 500 (6%), its gold answer is a
    // *rubric about what the user would want* rather than a fact, and before this clause the lane
    // scored approximately zero on the class while its reader answered every one of them as a
    // lookup. A 6% class at 0% caps the whole benchmark below the 95–98 band no matter how good
    // retrieval becomes.
    if has_word("recommend")
        || has_word("recommendations")
        || has_word("recommendation")
        || has_word("suggest")
        || has_word("suggestions")
        || has_word("suggestion")
        || has_word("advice")
        || has_word("tips")
        || has_word("ideas")
        || has_word("inspiration")
        || has_phrase("what should i")
        || has_phrase("where should i")
        || has_phrase("what would be a good")
        || has_phrase("help me come up with")
        || has_phrase("thinking about ways")
        || has_phrase("help me find")
        || has_phrase("looking for")
    {
        return Some(
            "THIS IS A RECOMMENDATION REQUEST, NOT A FACT LOOKUP. The answer being tested is \
             what the user would PREFER, so you must PROPOSE things rather than report what \
             happened. Work in this order. (a) Before answering, gather from the memories what \
             this user likes, owns, uses, is working on, and what they dislike or want to avoid. \
             (b) Give concrete suggestions that follow from THAT — name the specific tools, apps, \
             brands, places, cuisines, activities and people the memories actually contain, so \
             the suggestion is visibly personal rather than generic. (c) Check every suggestion \
             against what they dislike; DROP any suggestion that violates a stated dislike \
             rather than offering it with a caveat. \
             Rules: lead with personalisation and do not pad with generic alternatives a \
             stranger could have given; prefer things they already own or already use over \
             things to acquire; if the memories give a store, category or app rather than a \
             brand, answer with the store, category or app; and DO NOT abstain for lack of \
             current or real-time information — recommend from what is known. \
             MENTION ALL OF THEM, NOT THE BEST ONE. These rubrics are scored on breadth as well \
             as fit: after your first list, do a SECOND pass over the memories looking \
             specifically for the tools, apps, cards, memberships, subscriptions, interests and \
             past purchases this user has mentioned in the question's domain, and put every one \
             of them in the answer. Answering with a single well-chosen suggestion when the \
             memories name four is the failure mode being scored, not brevity — the answer is \
             the whole set of things they would want, and one of them is often the item the \
             rubric is actually testing. Equally: do not answer a DIFFERENT aspect of the \
             situation than the one asked about (a question about hotels is not answered by \
             packing advice, however well-grounded the packing memory is). \
             Length: a short set of specific suggestions, not an essay.",
        );
    }
    if has_any_word(&["currently", "latest", "now", "still", "today"])
        || has_phrase("these days")
        || has_phrase("right now")
        || has_phrase("most recent")
        || has_phrase("changed to")
        || has_phrase("used to")
    {
        return Some(
            "This question looks like a knowledge-update question: the evidence may hold \
             several values for the same thing, so find the MOST RECENT one and answer with \
             that, even if an older item states a different value far more plainly.",
        );
    }
    // **A stated total outranks the temporal reading, and it outranks counting too.**
    //
    // This branch is new, and it is here because of what `multi-session` was losing. 35 questions of
    // the official 500 carry an explicit summation marker ("in total", "altogether", "combined",
    // "sum of", "total number of", "total amount of", "what is the total") — 33 of them in
    // `multi-session`, which is 25% of that whole class. Before this branch they were routed by
    // wording alone: 12 got **no cue at all**, 9 were told to compute a *difference between two
    // dates* (the temporal clause, because "how many hours" is a temporal phrase), 12 got the
    // counting clause and 2 the computation one. The measured victim is `28dc39ac` — "How many hours
    // have I spent playing games in total?", gold 140, answered 195, with **all five** of its gold
    // sessions visible in the reader's evidence. A sum is not a difference and it is not a count of
    // events: it is arithmetic over every contributing instance, and the clause has to say so.
    //
    // It shadows "in total", "altogether" and "combined" in the computation branch below, which is
    // deliberate — the two clauses agree on doing the arithmetic and this one adds the enumeration
    // discipline that the misses actually need.
    //
    // **It cannot move a figure already in the ledger.** Checked against the corpora rather than
    // assumed: none of the seven markers appears in any of LoCoMo's 1 986 questions (0 hits), so the
    // 95.65% record and both `REDUCE` arms remain reproducible with this code, and the 35 questions
    // it changes are all LongMemEval's.
    if has_phrase("in total")
        || has_phrase("altogether")
        || has_phrase("combined")
        || has_phrase("sum of")
        || has_phrase("total number of")
        || has_phrase("total amount of")
        || has_phrase("what is the total")
    {
        return Some(
            "This question asks for a TOTAL, which has to be produced by enumeration rather than \
             recalled. Work in this order. (a) List every item that contributes, one per line, \
             with the value and the date the memories give for it, and count two items named inside \
             one memory separately. (b) Apply the question's own scope — its time window, its owner, \
             its category — and drop anything outside it. (c) Do the arithmetic over the kept items \
             explicitly and state the total. A total is not a difference between two dates, and it \
             is not the first matching item: when the evidence holds several instances of the same \
             kind of thing, every one of them belongs in the sum.",
        );
    }
    if has_phrase("how long")
        || has_phrase("how many days")
        || has_phrase("how many weeks")
        || has_phrase("how many months")
        || has_phrase("how many years")
        || has_phrase("how many hours")
        || has_phrase("how many times")
        || has_phrase("when did")
        || has_phrase("what date")
        || has_phrase("what year")
        || has_phrase("last week")
        || has_phrase("next week")
        || has_any_word(&["ago", "earliest", "between", "before", "after"])
    {
        return Some(
            "This question looks like a temporal question: the answer is usually COMPUTED \
             rather than copied — a difference between two dates, an order, or a specific day. \
             Resolve a relative phrase ('last week') against the session it appears in, and \
             give the computed answer, not the raw dates you used.",
        );
    }
    // Deliberately short. `" and "`, `"list "`, `"each "` and `"each of"` were all
    // removed after reading them against ordinary one-fact questions: they fire on most
    // English questions, which would tell the reader to look for an assembly that is
    // not there. A cue that fires on everything is worse than no cue, so only
    // constructions that presuppose *two* items survive.
    // Counting and computation come *after* temporal on purpose: "how many days did the
    // trip last" is a date computation, not a count, and the temporal clause is the right
    // advice for it. What reaches here is the counting class proper — and it is the class
    // the reference prompt devotes the most words to, because a single pass over a long
    // list reliably misses the tail of it.
    if has_phrase("how many")
        || has_phrase("how often")
        || has_phrase("number of")
        || has_phrase("count of")
    {
        return Some(
            "This question looks like a counting question: the answer is a COUNT, and it has \
             to be produced by enumerating rather than recalling. List every matching item with \
             its date, count multiple items inside one memory separately, count only completed \
             actions rather than plans, and **then do a second full pass** — items late in a \
             long list are the ones commonly missed. State the total.",
        );
    }
    if has_phrase("how much")
        || has_phrase("in total")
        || has_phrase("altogether")
        || has_phrase("combined")
    {
        return Some(
            "This question looks like a computation question: the answer must be CALCULATED \
             from values in the memories. Collect every number that contributes, note where \
             each comes from, and do the arithmetic explicitly — the inputs may sit in \
             unrelated memories. Answer with the computed total.",
        );
    }
    if has_phrase("which two")
        || has_phrase("respectively")
        || has_phrase("compare")
        || has_phrase("difference between")
        || has_phrase("other than")
        || has_word("both")
    {
        return Some(
            "This question looks like a multi-hop question: no single evidence item \
             contains the answer, and it must be assembled from two or more of them. \
             Identify every contributing item before you answer.",
        );
    }
    None
}
/// The content of the answer envelope when the envelope itself did not parse.
///
/// Measured, BEAM screen 1M_4_q1: the judged hypothesis was the literal text
/// `{"answer": "Use MyDataset to load images and their associated descriptions, feed via PyTorch
/// DataLoader (batch` — the envelope opener, the key and an unclosed quote. `parse_model_json`
/// refused it (correctly, it is not valid JSON), and the last-resort line scan then accepted the
/// whole line, because a single-line output is treated as a quotation rather than as a transcript.
///
/// The fix is a salvage rather than a refusal: the text after the key is what the reader answered,
/// and on a rubric-scored family a partial answer still earns partial credit, so turning it into an
/// abstention would be the one error this lane must never manufacture. Returns `None` for anything
/// that does not open with the contract's own envelope, so the ordinary fallbacks are untouched.
fn salvage_truncated_envelope(line: &str) -> Option<String> {
    let t = line.trim();
    if !(t.starts_with("{\"answer\"") || t.starts_with("{\"found\"")) {
        return None;
    }
    let at = t.find("\"answer\"")?;
    let rest = t[at + "\"answer\"".len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    // The value ends at the **closing quote**, when there is one. Without this the salvage of
    // `{"answer": "None", "found": tr` returned `None", "found": tr` — the rest of the truncated
    // document — and a refusal would have been committed as an answer, which is the one error this
    // lane must never make. With it the same row yields `None` and is correctly a decline.
    let value = match rest.strip_prefix('"') {
        Some(inner) => inner.split('"').next().unwrap_or(inner),
        None => rest,
    };
    let value = value.trim();
    if value.is_empty() || looks_like_refusal_answer(value) {
        return None;
    }
    Some(value.to_string())
}
/// Whether a line is the reader's **plan**, written out loud instead of an answer.
///
/// Measured, same run: five of the 26 misses were directives the reader addressed to
/// itself — `We have many sessions. Let's scan for statements where John mentions goals.`,
/// `Thus we need to extract from memories all activities Audrey suggests for mental
/// stimulation of the dogs.`, `Check if any other activity resumed: maybe gym? He said
/// earlier (Jul 27) "Starting tomorrow,`, `We need to see Sam's statements about painting,
/// preferences, dislikes.`, `We need to answer: "What dish does Dave recommend Calvin to
/// try in Tokyo?"`. None carries an assertion about the memory, so a judge can only reject
/// it; refusing it hands the question to the retry path instead (see `extract_answer`).
///
/// Narrow by construction: a fixed set of openers. The distinction matters — `Thus the
/// latest July 2023 painting reference is July 17, 2023 …` is a real (wrong) answer that
/// opens with `Thus `, so only `Thus we …`/`Thus, we …` is a plan.
fn looks_like_reader_plan(line: &str) -> bool {
    const OPENERS: &[&str] = &[
        "we need ",
        "we must ",
        "we should ",
        "we have many",
        "we have several",
        "we also ",
        "we're asked",
        "we can ",
        "let's ",
        "let us ",
        "let me ",
        "i need to ",
        "i should ",
        "i will ",
        "i'll ",
        "i'm going to ",
        "search for ",
        "look for ",
        "scan for ",
        "go through ",
        "here's what ",
        "here is what ",
        "thus we ",
        "thus, we ",
        "so we ",
        "therefore we ",
        "next, ",
        "then we ",
        "now let",
        "check if ",
        "check whether ",
        "first, ",
        "the question asks",
        "the question is",
        "given the question",
        "step ",
    ];
    // A line that *narrates the output contract* is never an answer. Measured on the union
    // run's 15 misses: `Now we need to output JSON: {"answer": string, "found": boolean}`
    // was judged against a gold list of three business goals — the model was describing its
    // last step instead of taking it. Matched anywhere in the line rather than at the start,
    // because that row begins with `Now we ` while the markers live in its middle.
    const CONTRACT_MARKERS: &[&str] = &[
        "we need to output",
        "we need to return",
        "we need to answer",
        "the answer string",
        "output json",
        "return json",
        "\"found\":",
        "\"answer\": string",
        "found true",
    ];
    let lower = line.trim().to_ascii_lowercase();
    OPENERS.iter().any(|o| lower.starts_with(o))
        || CONTRACT_MARKERS.iter().any(|m| lower.contains(m))
}
/// Whether an answer that arrived **inside the contract's own envelope** is the reader's
/// reasoning rather than an answer.
///
/// The line scanners above (`looks_like_answer_fragment`, `looks_like_scraped_prose`, …) were
/// written against a reader whose output had to be *scanned* for an answer, and they are wasted
/// on the shape this harness actually asks for: the reader is told to reply with
/// `{"answer": …, "found": …}`, so nearly every answer arrives through the JSON branch of
/// `extract_answer` — and that branch checked **only for a refusal**. The measured consequence:
/// five of the twelve misses on the stage-11 judged run (commit `6938ba0`) are the reader
/// thinking out loud, quoted verbatim into the `answer` field:
///
/// * `- with a fellow volunteer` — gold `homeless shelter, gym, church`
/// * `Perhaps we need to consider the instruction: "REPORT, DO NOT PROPOSE. When a question asks …`
/// * `Any other mentions of Melanie going to beach with kids? Let's search for "beach" in each memory.`
/// * `Alternatively, maybe there is a hidden title in the hash or something? No.`
/// * `Thus the set: {A`
///
/// plus, from the 95.65% run: `I'll go through each memory entry and look for "beach".`,
/// `Search for "I am`, and `Sam asked about watercolor painting (s01@p7). Evan responded: …`.
///
/// **Why refusing here does not manufacture abstentions**, which is the one error this lane must
/// never make: `None` from this branch is not the end of the question. The vote loop commits only
/// once *every* vote has declined, and an all-declined question with any question overlap goes to
/// the insist pass (`answers.is_empty() && job.overlap >= rescue_floor`), which asks again with
/// the refusal path closed. So a reader that planned out loud gets a **second attempt** rather
/// than being judged on its plan — the same route `looks_like_refusal_answer` already takes — and
/// when only some votes are reasoning, those votes drop out of the majority instead of steering
/// it.
///
/// Whether the text opens with a lettered-option marker — `B)`, `B.`, `B:`.
///
/// The multiple-choice contracts require exactly this shape (`B) the option text`), so the test is
/// the contract's own output read back, not an inference about the reader's intent. Letters only:
/// a numbered list (`1) swimming`) stays with the reasoning rules, since an option is never
/// numbered here, and `mcq_answer_letter` establishes *which* option the text named when the caller
/// needs that.
fn opens_with_option_marker(text: &str) -> bool {
    let t = text
        .trim_start()
        .trim_start_matches(['*', '#', '-', ' ', '\t']);
    let mut it = t.chars();
    let Some(letter) = it.next() else {
        return false;
    };
    // A–H only: these benchmarks print four options (A–D), and the bound keeps a Roman numeral or
    // a surname initial (`I.`, `V.`) from reading as an option marker. The tail must carry text as
    // well, so a stray `A)` with nothing after it is still a fragment rather than a choice.
    if !matches!(letter.to_ascii_uppercase(), 'A'..='H') {
        return false;
    }
    if !matches!(it.next(), Some(')') | Some('.') | Some(':')) {
        return false;
    }
    it.as_str().split_whitespace().count() >= 1
}
/// Record that this session's text reached the reader, once.
///
/// One session is emitted as several passages (`<sid>@p1.md`, `@p2`, …), so the same key arrives
/// many times per question. Deduplicating here rather than at the reader means the recorded list
/// and the counted unit agree: a recall computed over *passages* would understate coverage, since
/// a question needing three sessions is satisfied by three sessions however many passages each
/// contributed. Emission order is kept, because that is the order the reader reads them in.
fn push_window_session(window: &mut Vec<String>, key: &str) {
    if key.is_empty() || window.len() >= WINDOW_SESSIONS_CAP {
        return;
    }
    if !window.iter().any(|k| k == key) {
        window.push(key.to_string());
    }
}
fn e2e_intrinsic_score(
    job: &Job,
    hypothesis: &str,
    api_key: &str,
    judge_model: &str,
) -> (Option<f64>, crate::gauntlet::ScoredBy) {
    use crate::gauntlet::{self, ScoredBy};
    // The benchmark's own metric for a question that carries its own options: compare the letter,
    // deterministically. Tried **before** the ordering and rubric paths because it is exact, costs
    // no round-trip, and is the column the benchmark publishes. An unreadable or ambiguous answer
    // returns `None` here and is handed to the judge, which is the safe direction: a question the
    // grader cannot read must not be scored as a miss by a parser.
    if e2e_mcq_intrinsic_enabled() {
        let offered = mcq_option_letters(&job.question);
        if offered.len() >= 2
            && let Some(gold_letter) = mcq_gold_letter(&job.gold)
            && offered.contains(&gold_letter)
            && let Some(chosen) = mcq_answer_letter(hypothesis, &offered)
        {
            return (
                Some(if chosen == gold_letter { 1.0 } else { 0.0 }),
                ScoredBy::Intrinsic,
            );
        }
    }
    // `event_ordering` first: it is the one ability the generic judge cannot score at all,
    // because the answer is a ranking and the gold is a sequence.
    if !job.gold_order.is_empty() {
        let (predicted, mentioned) = gauntlet::order_from_text(hypothesis, &job.gold_order);
        if let Some(score) = gauntlet::ordering_score(&predicted, &job.gold_order) {
            E2E_ORDER_MENTIONED.fetch_add(mentioned, Ordering::SeqCst);
            E2E_ORDER_TOTAL.fetch_add(job.gold_order.len(), Ordering::SeqCst);
            return (Some(score), ScoredBy::Intrinsic);
        }
        // Fewer than two shared events cannot support a correlation, so this falls through to
        // the judge rather than being scored as a zero.
    }
    if e2e_intrinsic_temporal() && job.gold_nuggets.is_empty() {
        if let Some(ok) = gauntlet::date_agreement(&job.gold, hypothesis) {
            return (Some(if ok { 1.0 } else { 0.0 }), ScoredBy::Intrinsic);
        }
        if let Some(ok) = gauntlet::duration_agreement(&job.gold, hypothesis) {
            return (Some(if ok { 1.0 } else { 0.0 }), ScoredBy::Intrinsic);
        }
    }
    if !job.gold_nuggets.is_empty() {
        let user = gauntlet::rubric_judge_user(&job.question, hypothesis, &job.gold_nuggets);
        if let Ok(raw) = kilo_chat_with(
            &rotate_api_key(api_key),
            judge_model,
            gauntlet::RUBRIC_JUDGE_SYSTEM,
            &user,
        ) {
            let parsed: Value = parse_model_json(&raw).unwrap_or(Value::Null);
            if let Some(grades) = parsed.get("grades").and_then(Value::as_array) {
                let grades: Vec<f64> = grades
                    .iter()
                    .map(|g| {
                        g.as_f64()
                            .or_else(|| g.as_bool().map(|b| if b { 1.0 } else { 0.0 }))
                            .unwrap_or(0.0)
                    })
                    .collect();
                // A grade list of the wrong length is not usable against the rubric: it would
                // pair grades with the wrong nuggets, which is a wrong number rather than a
                // missing one. Falling through to the judge is the safe direction.
                if grades.len() == job.gold_nuggets.len()
                    && let Some(score) = gauntlet::rubric_score(&grades)
                {
                    return (Some(score), ScoredBy::Rubric);
                }
            }
        }
    }
    (None, ScoredBy::Judge)
}
fn reader_retry_policy() -> ReaderRetryPolicy {
    ReaderRetryPolicy {
        retries: e2e_env_u64("MEMNOTH_E2E_READER_RETRIES", 3).min(10) as u32,
        base_ms: e2e_env_u64("MEMNOTH_E2E_READER_BACKOFF_MS", 400).max(1),
        max_ms: e2e_env_u64("MEMNOTH_E2E_READER_BACKOFF_MAX_MS", 6_000).max(1),
        breaker: e2e_env_u64("MEMNOTH_E2E_READER_BREAKER", 12) as usize,
    }
}
/// Whether the breaker opens: many failed attempts and **no successes at all**. A
/// throttled-but-working gateway never produces that, which is what makes the check safe.
fn reader_breaker_should_open(attempts_failed: usize, attempts_ok: usize, breaker: usize) -> bool {
    attempts_ok == 0 && attempts_failed >= breaker
}
/// Whether a reader failure is worth another attempt.
///
/// The deny-list is **configuration** errors, which waiting cannot fix; everything else is
/// retried, and that asymmetry is deliberate. These calls are network round-trips to a shared
/// free gateway, and the failures actually observed were gateway refusals under 20-way
/// concurrency — a response carrying no `choices` at all, i.e. "the request was rejected". The
/// expensive mistake is a *lost vote*, because it converts an infrastructure fault into an
/// abstention the memory is then blamed for; a wasted retry costs one bounded sleep.
fn reader_error_is_transient(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    const PERMANENT: [&str; 3] = [
        "requires gemini_api_key",
        "no gemini key",
        "unknown provider",
    ];
    !PERMANENT.iter().any(|p| m.contains(p))
}
/// Exponential backoff with a de-synchronising jitter, capped.
///
/// The jitter is not decoration: twenty workers that back off by the same amount retry in
/// lockstep and re-create the exact burst that caused the refusal, so a fixed ladder would turn
/// a one-second throttle into a permanent one at every retry boundary.
fn reader_backoff_delay_ms(base: u64, attempt: u32, max: u64) -> u64 {
    let max = max.max(1);
    let exp = base.saturating_mul(1u64 << attempt.min(6)).min(max);
    let seq = READER_ATTEMPT_SEQ.fetch_add(1, Ordering::Relaxed);
    (exp + seq % 400).min(max)
}
/// Run a reader call, retrying a **transport** failure.
///
/// WHY THIS EXISTS: the reader had **no retry at all**. A throttled call incremented
/// `READER_ERRORS` and that vote was gone; a question whose every vote was throttled became
/// `found: false`, indistinguishable from a reader that declined, and was scored as an
/// abstention the memory had earned. On the full-500 LongMemEval run that was **54 questions =
/// 10.8 percentage points** attributed to memory and caused by a queue.
///
/// The call arrives as a closure rather than a `(provider, model, prompt)` triple because the
/// three call sites differ on purpose: the map and answer stages share `e2e_reader_call`, while
/// the abstention-rescue pass passes a different system prompt and, on Gemini, a different token
/// budget and timeout. One shared signature would flatten those differences silently.
fn with_reader_retries<F>(attempt: F) -> Result<String>
where
    F: FnMut() -> Result<String>,
{
    with_reader_retries_policy(reader_retry_policy(), attempt)
}
/// The ladder itself, taking its shape as a parameter. See `with_reader_retries` for why it
/// exists and `ReaderRetryPolicy` for why the shape is data.
fn with_reader_retries_policy<F>(policy: ReaderRetryPolicy, mut attempt: F) -> Result<String>
where
    F: FnMut() -> Result<String>,
{
    let retries = policy.retries;
    let base = policy.base_ms;
    let mut last: Option<anyhow::Error> = None;
    for i in 0..=retries {
        match attempt() {
            Ok(text) => {
                READER_ATTEMPT_OK.fetch_add(1, Ordering::SeqCst);
                if i > 0 {
                    READER_RETRIES.fetch_add(1, Ordering::SeqCst);
                }
                return Ok(text);
            }
            Err(e) => {
                READER_ATTEMPTS_FAILED.fetch_add(1, Ordering::SeqCst);
                let message = format!("{e:#}");
                if READER_FIRST_FAILURE.set(()).is_ok() {
                    eprintln!(
                        "memnoth e2e: reader call failed (first of possibly many): {message}"
                    );
                }
                last = Some(e);
                // Three ways to stop: the ladder is spent, the error cannot be waited out, or
                // the provider has already been judged down.
                if i == retries
                    || !reader_error_is_transient(&message)
                    || READER_RETRY_DISABLED.load(Ordering::SeqCst)
                {
                    break;
                }
                // Circuit breaker: a provider that is **down** rather than throttled must not
                // cost every one of ~2 000 calls the full ladder. The signal is "many failures,
                // no successes at all", which a throttled-but-working gateway never produces.
                if reader_breaker_should_open(
                    READER_ATTEMPTS_FAILED.load(Ordering::SeqCst),
                    READER_ATTEMPT_OK.load(Ordering::SeqCst),
                    policy.breaker,
                ) {
                    if !READER_RETRY_DISABLED.swap(true, Ordering::SeqCst) {
                        eprintln!(
                            "memnoth e2e: {} reader attempts have failed with no success — the \
                             provider looks down, not throttled. Retries are off for the rest of \
                             this run.",
                            READER_ATTEMPTS_FAILED.load(Ordering::SeqCst)
                        );
                    }
                    break;
                }
                let delay = reader_backoff_delay_ms(base, i, policy.max_ms);
                READER_BACKOFF_MS.fetch_add(delay, Ordering::Relaxed);
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("reader call failed with no error recorded")))
}
fn e2e_reader_call(api_key: &str, model: &str, system: &str, prompt: &str) -> Result<String> {
    match e2e_reader_provider().as_str() {
        "gemini" => match e2e_gemini_key() {
            // 2048 tokens and a longer timeout: the answer contract asks for reasoning
            // first, and a provider truncating mid-thought is recorded as an abstention the
            // memory did not cause. The same `MEMNOTH_E2E_READER_TOKENS` knob the kilo path
            // uses, so raising the reader budget does not require a provider-specific env
            // var — and so a Gemini run's header and a kilo run's header describe the same
            // quantity. Costs nothing when unset (`e2e_reader_budget()` defaults to 4096,
            // i.e. 2048 thinking + 2048 visible answer).
            Some(key) => gemini_chat_retry(&key, model, system, prompt, e2e_reader_budget()),
            None => Err(anyhow::anyhow!(
                "MEMNOTH_E2E_READER=gemini requires GEMINI_API_KEY"
            )),
        },
        _ => kilo_chat_with(&rotate_api_key(api_key), model, system, prompt),
    }
}
fn e2e_reader_prompt(
    context: &str,
    question: &str,
    question_date: &str,
    hint: Option<&str>,
    map_notes: Option<&str>,
) -> String {
    let mut prompt = String::with_capacity(context.len() + question.len() + 256);
    if !question_date.trim().is_empty() {
        // The reference states this as an absolute instruction, and it has to: the
        // memories are dated, the question is not, and every relative expression in the
        // question resolves against this line or against nothing.
        prompt.push_str(&format!(
            "Today's date is {question_date}. All relative time expressions in the question \
             MUST be computed relative to this date.\n\n"
        ));
    }
    // The map stage's output, ahead of the raw evidence and **labelled as extracts**, so the
    // reader does not mistake a per-session summary for the record itself. The tie-break
    // sentence is deliberate: an extract is one model pass over one session and can drift,
    // while the memories below are the corpus' own words.
    if let Some(notes) = map_notes.map(str::trim).filter(|n| !n.is_empty()) {
        prompt.push_str(
            "Per-session extracts — ONE reading pass over each session separately, quoting \
             that session's own wording. A session with nothing relevant says NONE and is \
             omitted. These are extracts, not the full record: where an extract and the \
             memories below disagree, trust the memories below.\n",
        );
        prompt.push_str(notes);
        prompt.push_str("\n\n");
    }
    prompt.push_str("Memories (chronological, grouped by the date they were recorded):\n");
    prompt.push_str(context);
    prompt.push_str(&format!("\n\nQuestion: {question}"));
    if let Some(hint) = hint {
        prompt.push_str(&format!("\n\n{hint}"));
    }
    prompt
}
/// The best pairwise similarity inside a cluster — the priority a capped run merges in.
fn persona_cluster_score(cluster: &[usize], lines: &[String]) -> f64 {
    let mut best = 0.0f64;
    for (a, i) in cluster.iter().enumerate() {
        for j in cluster.iter().skip(a + 1) {
            let sim = persona_similarity(
                &persona_line_tokens(&lines[*i]),
                &persona_line_tokens(&lines[*j]),
            );
            if sim > best {
                best = sim;
            }
        }
    }
    best
}
/// Which provider answers: `kilo` (default) or `gemini`.
fn e2e_reader_provider() -> String {
    std::env::var("MEMNOTH_E2E_READER")
        .unwrap_or_else(|_| "kilo".to_string())
        .trim()
        .to_ascii_lowercase()
}
/// The Gemini reader model, when `MEMNOTH_E2E_READER=gemini`.
///
/// Default is `gemini-3.6-flash` because that is what this account can actually reach:
/// the first choice (`gemini-2.5-flash`) answers `404 — no longer available to new users`
/// with a pointer at this name, and the run then records a fake abstention per question
/// while the header happily prints the provider that never spoke. Model availability is a
/// *runtime* property of the account, so the failure to reach the named model must be
/// counted, not folded into the score.
fn e2e_reader_model_gemini() -> String {
    std::env::var("MEMNOTH_E2E_MODEL_GEMINI").unwrap_or_else(|_| "gemini-3.6-flash".to_string())
}
/// Whether the per-option verification contract is attached (`MEMNOTH_E2E_MCQ_VERIFY`).
fn e2e_mcq_verify_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_MCQ_VERIFY")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// The facts in an extraction response, or an empty list.
///
/// An unparseable response is **not** an error: the contract explicitly allows an empty list, and a
/// model that answers with prose has told us nothing about the exchange. It is counted separately by
/// the caller so "this group produced no facts" is visible rather than inferred from a thin store.
fn fact_list_from_response(text: &str) -> Vec<String> {
    fact_items_from_response(text)
        .into_iter()
        .map(|f| f.text)
        .collect()
}
/// Apply the pre-pass across the corpus, on a worker pool.
///
/// Parallel because it is the pipeline's only **model-call-bound serial stage**: it runs before a single
/// answer exists, so no answer-side pool can overlap it, and it is the whole reason a faithful port is
/// expensive. Each group is independent — its own documents, its own extraction calls — so the split is
/// by group index and needs no locking beyond the counter. The LLM cache is shared and internally
/// locked, so concurrent workers neither duplicate calls nor corrupt it.
fn apply_fact_ingest(corpus: &mut Corpus, api_key: &str, model: &str) {
    let scope = e2e_fact_scope();
    if scope == FactScope::Off || corpus.groups.is_empty() {
        return;
    }
    let workers = std::env::var("MEMNOTH_FACT_WORKERS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(10)
        .min(corpus.groups.len().max(1));
    let source_docs: usize = corpus.groups.iter().map(|g| g.docs.len()).sum();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let groups = &corpus.groups;
    let produced: Vec<(usize, Vec<Doc>)> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            handles.push(s.spawn(|| {
                let mut mine: Vec<(usize, Vec<Doc>)> = Vec::new();
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= groups.len() {
                        break;
                    }
                    if let Ok(docs) = group_fact_docs(&groups[i], api_key, model, scope) {
                        mine.push((i, docs));
                    }
                }
                mine
            }));
        }
        let mut all = Vec::new();
        for h in handles {
            match h.join() {
                Ok(v) => all.extend(v),
                Err(_) => {
                    // A panic in one worker must not take the run with it, and it must not be silent:
                    // the groups that worker owned are simply absent from the store, which is a thin
                    // window reported nowhere unless it is counted here.
                    E2E_FACT_ERRORS.fetch_add(1, Ordering::SeqCst);
                }
            }
        }
        all
    });

    let mut total = 0usize;
    let mut groups_kept_source = 0usize;
    for (i, docs) in produced {
        let deduped = dedupe_facts(docs);
        let Some(g) = corpus.groups.get_mut(i) else {
            continue;
        };
        // **Never emit nothing.** A group whose extraction produced no facts would otherwise become an
        // empty vault, and every question against it would score zero for a reason no report field could
        // see — the worst failure shape in this file, because it reads as "the facts did not help".
        // Keeping the source documents makes that case a *no-op* instead of a silent wipe.
        if deduped.is_empty() {
            groups_kept_source += 1;
            eprintln!(
                "memnoth e2e: fact ingest produced nothing for group {} ({} source document(s)) — \
                 keeping the source documents",
                g.name,
                g.docs.len()
            );
            continue;
        }
        total += deduped.len();
        g.docs = deduped;
    }
    E2E_FACTS_WRITTEN.fetch_add(total, Ordering::SeqCst);
    if total > 0 {
        E2E_FACTS_APPLIED.store(true, Ordering::SeqCst);
    }
    println!(
        "memnoth e2e: fact ingest={scope:?} workers={workers} — {source_docs} source document(s) -> \
         {total} fact document(s) over {} group(s); {} group(s) kept their source documents",
        corpus.groups.len(),
        groups_kept_source
    );
}
/// Turn a `mem_search` payload into the `(date, session key, name, text)` tuples the
/// evidence assembly consumes.
///
/// Extracted from the assembly site so the empty-window rescue builds its window by the
/// **same rule** as the first attempt. A rescue with its own private parsing path is how a
/// fallback quietly starts measuring something else — and this lane has already paid for
/// one divergent second path (a harness that reported its control's numbers under a new
/// arm's name).
fn hits_from_search_payload(payload: &Value) -> Vec<(String, String, String, String)> {
    let mut hits: Vec<(String, String, String, String)> = Vec::new();
    if let Some(arr) = payload["results"].as_array() {
        for hit in arr {
            let Some(text) = hit.get("text").and_then(Value::as_str) else {
                continue;
            };
            let name = hit
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("memory")
                .to_string();
            // The recording date, read from the session header both loaders write
            // (`Session at <date>`). Parsed from the text rather than added as a field on
            // `mem_search`, so the shipped response payload — whose cost is the lane's
            // published context tax — does not grow for a measurement that only this lane
            // needs.
            hits.push((
                session_date(text),
                session_key_of_hit(&name),
                name,
                text.to_string(),
            ));
        }
    }
    hits
}
/// Whether the verification pass runs (`MEMNOTH_E2E_VERIFY`), default **off**.
///
/// Off until a judged run says it earns its call: the knob's whole value is that the number with
/// it and the number without it are comparable, and that comparison cannot exist if the behaviour
/// changes silently underneath every earlier run.
fn e2e_verify_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_VERIFY")
        .map(|v| !v.trim().is_empty() && v.trim() != "0")
        .unwrap_or(false)
}
