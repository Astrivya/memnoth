/// Whether the **window itself** contains two statements that disagree about the same subject.
///
/// Keyed on the evidence, never on the benchmark's class label, and that is the whole point. The
/// class label is only known because the dataset says so; a clause that fires only on labelled rows
/// is a clause the shipped pipeline does not have. `Job::category` says as much in its own comment
/// — "never read to choose behaviour" (`eval.rs:6939-6941`).
///
/// Why this exists, measured: BEAM's `contradiction_resolution` scores **0.031** (1/32) and has
/// scored 0.062 or below on every arm ever taken. mem0's own BEAM-1M run scores **0.357** on the
/// same ability — their *worst* class, and still **11.5x** ours (`RIVAL-ALGORITHMS.md` §1.2). The
/// clause that was supposed to close that gap fires on the *question's* vocabulary
/// ([`question_is_about_a_conflict`]: "contradict", "conflict", "which is correct", …), and the
/// class's questions do not use that vocabulary. Their shape is a plain factual question whose
/// answer the store contradicts:
///
/// > *"Have I ever worked on solving partial derivative problems before?"*
///
/// against a store holding both *"you have never solved any partial derivative problems"* and
/// *"completed 6 practice problems with 5 correct answers"*. Nothing there is a conflict cue. The
/// conflict is in the memories, so that is where it has to be detected.
///
/// The rule: a line carrying a negation cue, and another line without one, must share **two**
/// content words of four or more characters. Two because one word is a topic, not a claim — "never
/// been to Paris" and "been to Paris twice" share exactly one, and firing on that would put this
/// clause in front of every question about a named entity, which is where the entity-mismatch rule
/// earns its score. Deliberately lexical: it is a *cue*, not a verdict, and a false positive costs
/// one sentence of prompt rather than a wrong answer.
fn evidence_contains_a_conflict(context: &str) -> bool {
    if std::env::var("MEMNOTH_E2E_EVIDENCE_CONFLICT").is_ok_and(|v| v == "0") {
        return false;
    }
    let mut negated: Vec<Vec<String>> = Vec::new();
    let mut plain: Vec<Vec<String>> = Vec::new();
    for line in context.lines() {
        let lower = line.to_ascii_lowercase();
        // Skip the harness's own scaffolding — a row label is not a claim, and a date rule is not a
        // claim either.
        //
        // Matched by **shape** (`[3] source: …`), not by a leading `[`. The broad form was not merely
        // imprecise, it was load-bearing-wrong in one direction: any memory whose text begins with a
        // bracket — a code snippet, a JSON fragment, a markdown link, and every row in the window a
        // caller assembles label-and-text-on-one-line — was dropped from the conflict check. Silently:
        // the clause simply never fired, which is exactly how a capability that runs and does nothing
        // reads as evidence that it does not help.
        if lower.trim().is_empty() || lower.starts_with("---") || is_evidence_row_label(&lower) {
            continue;
        }
        let words = conflict_words(&lower);
        if words.len() < 3 {
            continue;
        }
        if CONFLICT_NEGATIONS.iter().any(|n| lower.contains(n)) {
            negated.push(words);
        } else {
            plain.push(words);
        }
    }
    for n in &negated {
        for p in &plain {
            let shared = n.iter().filter(|w| p.contains(w)).count();
            if shared >= 2 {
                return true;
            }
        }
    }
    false
}
/// Whether the question asks for a **sequence of events** rather than a fact.
///
/// Checked against all three corpora rather than assumed, because a clause that fires on a question
/// in an archived run turns a ledger figure into a number nothing on disk can reproduce:
///
/// | corpus | questions matching these cues |
/// |---|---|
/// | LoCoMo | **0** of 1 986 |
/// | LongMemEval-S | **0** of 500 |
/// | BEAM screen (4 conversations) | **8** of 80 — exactly its `event_ordering` block |
///
/// So this reaches one ability on BEAM and cannot move any figure already in the ledger.
fn looks_like_ordering_question(question: &str) -> bool {
    let q = question.to_ascii_lowercase();
    [
        "in order",
        "timeline",
        "reconstruct the sequence",
        "chronological",
        "first mentioned",
        // **Step references, added for AMA.** Measured: the agentic family's worst class is spider2
        // (20.8%, 5/24) and its golds are ordered action lists — "Between step 71 and step 76, the
        // agent performed the following actions: at step 71, look; at step 72, go to cabinet 2; …" —
        // while the reader answers about the task in general. None of the five cues above appears in
        // such a question, so the ordering contract never reached them: the clause was correct and
        // the predicate never fired. These phrases are the shapes the failure transcripts actually
        // use. The clause only adds *format* instructions (one item per line, numbered, in the order
        // asked for), so a false positive costs little and a miss costs the whole question.
        "at step",
        "between step",
        "step by step",
        "which actions",
        "what actions",
        "list the actions",
        "actions did the agent",
        "sequence of actions",
    ]
    .iter()
    .any(|p| q.contains(p))
}
/// Fraction of the question's content words that appear in the assembled evidence.
///
/// WHY THIS EXISTS: an ungated "answer anyway" pass looked obviously right — LongMemEval's
/// unanswerable class is ~6% of the set while one run abstained on 12% — and **cost about 4 pp**
/// on a 91-question measurement. The mechanism is that LongMemEval *rewards a correct refusal*: for
/// a question whose subject appears nowhere in memory, the refusal is the right answer, and forcing
/// an attempt replaces a correct refusal with a wrong guess. So the rescue is gated on whether the
/// question's own vocabulary is present in the evidence at all — memory that never mentions the
/// subject has nothing to reason from, and memory that mentions it should not be refused.
/// The question-overlap floor above which an all-declined row earns the refusal-closed second pass.
///
/// A named function rather than an inline `env::var` because two places now need the same value —
/// the gate and the report — and a report that names a different floor than the gate used is worse
/// than no report at all.
fn e2e_rescue_floor() -> f64 {
    std::env::var("MEMNOTH_E2E_RESCUE_OVERLAP")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.5)
}
fn question_overlap(question: &str, context: &str) -> f64 {
    let haystack = context.to_ascii_lowercase();
    let mut words: Vec<String> = question
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|w| w.to_ascii_lowercase())
        .filter(|w| w.len() > 2 && !E2E_STOPWORDS.contains(&w.as_str()))
        .collect();
    words.sort();
    words.dedup();
    if words.is_empty() {
        // A question with no content words gives no signal; treat it as answerable rather than
        // silently skipping the rescue on a technicality.
        return 1.0;
    }
    let hits = words
        .iter()
        .filter(|w| haystack.contains(w.as_str()))
        .count();
    hits as f64 / words.len() as f64
}
/// Knobs that belong to the other half of the harness, named on the run that cannot honour them.
///
/// The two fusion knobs are one letter apart (`MEMNOTH_MCP_FUSION` for the MCP search path and the
/// arena, `MEMNOTH_E2E_FUSION` for this judged path), an unset knob is never an error, and an
/// unrecognised *name* cannot be detected from inside the process that never reads it. What can be
/// detected is the case that actually happened: the other path's knob is set while this path's is
/// not, which means the run is about to measure the shipping default while the operator believes it
/// is measuring a named arm. A warning is the right weight — the environment may legitimately
/// carry both — and it is printed **before** the run rather than inferred afterwards from a header.
fn unrelated_knob_notes() -> Vec<String> {
    let set = |name: &str| {
        std::env::var(name)
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    };
    let mut notes = Vec::new();
    if set("MEMNOTH_MCP_FUSION") && !set("MEMNOTH_E2E_FUSION") {
        notes.push(
            "MEMNOTH_MCP_FUSION is set but this judged path reads MEMNOTH_E2E_FUSION — the \
             retrieval arm named for MCP is NOT in effect here. Set MEMNOTH_E2E_FUSION to pin an \
             arm for an E2E run (the header's `fusion=` prints what actually ran)."
                .to_string(),
        );
    }
    notes
}
fn e2e_judge_system(family: &str) -> &'static str {
    if family == "locomo" {
        LOCOMO_JUDGE_SYSTEM
    } else {
        E2E_JUDGE_SYSTEM
    }
}
/// Extract the first JSON object from a model reply. The fixed model reasons
/// in prose first and fences or prefixes its JSON, so a bare `from_str` on the
/// trimmed text failed on every second reply — counted as an abstain it did
/// not earn. Find the first balanced `{...}` block and parse that.
/// The judge's verdict as a **tri-state**: `Some(true)` match, `Some(false)` not a match, and
/// `None` when the response carried no usable verdict at all.
///
/// WHY THREE STATES AND NOT TWO. The scoring path read `pv["match"].as_bool().unwrap_or(false)`,
/// which collapses two different events into "not a match": the judge saying **no**, and the
/// judge saying nothing we could read. A model that answers in prose, gets cut off, or spells the
/// verdict `"match": "yes"` instead of `true` was scored as a miss — so the number understated,
/// and the judge's own variance absorbed the difference. `None` sends the caller back for another
/// attempt and, failing that, into the `JUDGE_UNREADABLE` count where it belongs.
fn judge_match(text: &str) -> Option<bool> {
    if let Some(parsed) = parse_model_json(text) {
        // No judge prompt standardises the key, and a model that answers `{"verdict": "yes"}` has
        // given a verdict. Reading only `match` counted those as **unreadable**, and an unreadable
        // verdict was then scored as a miss — measured at 25 of 144 questions (17.4%) on one AMA arm,
        // 12.0% on another, 2-6% on LongMemEval and 2.5-4.3% on LoCoMo, with BEAM's rubric path at 0.
        // Those points were the instrument's silence attributed to the memory.
        for key in [
            "match", "matches", "is_match", "isMatch", "verdict", "result", "answer", "correct",
        ] {
            if let Some(m) = parsed.get(key).and_then(judge_bool) {
                return Some(m);
            }
        }
    }
    // Verdict-first prose: `Yes, the hypothesis matches the reference answer.` The verdict is the
    // **first** word in every shape measured, and requiring it to be first is what keeps a sentence
    // that merely contains "yes" — "the hypothesis does not say yes to that" — from being read as a
    // yes. Leading markup (`**Yes**`, `` `yes` ``) is stripped rather than rejected.
    let head = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    let first = head
        .split(|c: char| !c.is_alphanumeric())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match first.as_str() {
        "yes" | "true" => Some(true),
        "no" | "false" => Some(false),
        _ => None,
    }
}
/// One verdict, in any of the shapes a model writes it.
///
/// Split out so the key list above and the value vocabulary below are each stated once: `1`, `yes`,
/// `"true"` and `match` are the same verdict, and mis-reading one of them is a scoring error rather
/// than a modelling one.
fn judge_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n
            .as_i64()
            .map(|i| i != 0)
            .or_else(|| n.as_f64().map(|f| f != 0.0)),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "y" | "1" | "match" | "matches" | "correct" => Some(true),
            "false" | "no" | "n" | "0" | "no match" | "not match" | "mismatch" | "incorrect" => {
                Some(false)
            }
            _ => None,
        },
        _ => None,
    }
}
/// Call the fixed Gemini judge. `maxOutputTokens` needs headroom: at 32 the
/// model spent its budget on hidden reasoning and returned `MAX_TOKENS` with
/// empty text (probed before locking — same failure mode that cost the first
/// E2E model its JSON).
fn gemini_chat(api_key: &str, system: &str, user: &str) -> Result<String> {
    gemini_chat_with(api_key, &e2e_judge2_model(), system, user, 512, 45)
}
/// Gemini reader with the transient-failure retry the kilo path has always had.
///
/// **Why this exists, measured.** A 20-question smoke against `gemini-3.8-flash` recorded 36
/// reader failures in 72 seconds and scored 20% — every one of them a `503 high demand` or a
/// quota refusal. The counter did its job (the run said the reader failed instead of the memory),
/// but the score was still destroyed by a transient condition: a free-tier endpoint that returns
/// 503 under load is not a memory failure, and treating one over-loaded instant as an unanswerable
/// question makes every Gemini-provider number a lottery on that instant's load. So the same
/// distinction the kilo ladder makes is made here: **refusal/overload** earns a short backoff and
/// another try at the same budget; a genuine 404/400 fails immediately and loudly, because retrying
/// an unavailable model name just burns the daily quota on the same error.
fn gemini_chat_retry(
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
) -> Result<String> {
    let mut last: Option<anyhow::Error> = None;
    // Six attempts, and **the backoff is sized to the limit that produced the error**.
    //
    // WHY (measured). The free tier enforces quota per model *per minute*, and the refusal
    // names its own limit: `generate_content_free_tier_requests, limit: 5, model:
    // gemini-3.6-flash`. The previous ladder waited 1.5-4.5 s — every attempt landed inside
    // the *same* minute that had just refused it, so all four failed and the harness
    // recorded them as reader errors. That is how a 5-shard run accumulates 20+ errors per
    // 100 questions while the model itself is perfectly healthy, and it silently converts a
    // quota problem into a memory result. A quota refusal has to wait for the window to
    // roll, so it gets tens of seconds; a genuine overload (503, timeout) is an
    // instantaneous condition and still gets a short wait.
    for attempt in 0..6u64 {
        match gemini_chat_with(api_key, model, system, user, max_tokens, 120) {
            Ok(text) => return Ok(text),
            Err(e) => {
                let message = e.to_string();
                let quota = message.contains("429")
                    || message.contains("quota")
                    || message.contains("RESOURCE_EXHAUSTED");
                let transient = quota
                    || message.contains("high demand")
                    || message.contains("UNAVAILABLE")
                    || message.contains("503")
                    || message.contains("overloaded")
                    || message.contains("timed out")
                    || message.contains("curl http status");
                if !transient {
                    return Err(e);
                }
                last = Some(e);
                if attempt < 5 {
                    let ms = if quota {
                        // 10 s, 15 s, 20 s, 25 s, 30 s — one of these crosses the minute
                        // boundary, which is what a per-minute quota actually requires.
                        10_000 + 5_000 * attempt
                    } else {
                        1_500 * (attempt + 1)
                    };
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                }
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("gemini reader failed without an error")))
}
/// Gemini with an explicit model, token budget and timeout.
///
/// Split out of [`gemini_chat`] because the same provider now serves two roles with
/// opposite budgets: the judge needs a short verdict, while the **reader** must fit the
/// `<mem_thinking>` reasoning scaffold plus a full evidence block — and a reader truncated
/// at 512 tokens is recorded as an abstention, which reads as a memory failure rather
/// than as a budget mistake.
fn gemini_chat_with(
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
    timeout_s: u32,
) -> Result<String> {
    // thinkingConfig, not just a bigger maxOutputTokens: on the 3.x generation the model
    // spends the output budget *thinking first*, and a 100-token cap returned only the
    // opening of a fenced block (observed: literal `"```json"` as the entire text). The
    // budget is split deliberately — the thinking budget plus the output cap — because the
    // visible answer is what gets parsed, and truncation there was previously recorded as
    // an abstention the memory did not cause.
    let body = json!({
        "contents": [{
            "role": "user",
            "parts": [{"text": format!("{system}\n\n{user}")}]
        }],
        "generationConfig": {
            "temperature": 0,
            "maxOutputTokens": max_tokens,
            "thinkingConfig": {"thinkingBudget": (max_tokens / 2).max(1)}
        }
    });
    let stdout = curl_post_json(
        &format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent?key={api_key}"
        ),
        &["Content-Type: application/json".to_string()],
        &body,
        timeout_s,
    )?;
    let v: Value =
        serde_json::from_str(stdout.trim()).with_context(|| "gemini response was not JSON")?;
    if let Some(err) = v.get("error") {
        // Surfaced, not swallowed: a 404 model name or a quota error is a *reader*
        // failure, and the run must be able to say so rather than score it as silence.
        anyhow::bail!(
            "gemini api error: {}",
            err.get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        );
    }
    // Parts are concatenated rather than indexed: with `thinkingConfig` the response can
    // carry the reasoning and the answer as separate parts, and taking only `[0]` returned
    // the opening of the fenced block as the entire text.
    let text = v["candidates"][0]["content"]["parts"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<String>()
        })
        .unwrap_or_default();
    if text.trim().is_empty() {
        anyhow::bail!(
            "gemini returned no content: {}",
            serde_json::to_string(&v)
                .unwrap_or_default()
                .chars()
                .take(300)
                .collect::<String>()
        );
    }
    Ok(text)
}
/// The rescue ladder for a question whose first search came back with nothing usable:
/// `(fusion override, limit multiple)` triples, tried in order until one yields text.
///
/// Widening first and fanning out second, because that is the cheap-to-expensive order:
/// the same arm at double depth is one more pass over indexes already warm, while `union`
/// fans out across every source it has (and is the arm whose own doc comment says a member
/// that errors contributes an empty list, so it is defined by what its members *do*
/// return — which is exactly the shape a rescue wants). The empty string means "keep the
/// arm this run was configured with", so the ladder never silently changes the arm a
/// measurement is attributed to.
fn empty_window_rescue_ladder(top_n: usize) -> [(&'static str, usize); 3] {
    [("", top_n * 2), ("union", top_n), ("union", top_n * 2)]
}
/// The group's documents that the question **names by step number**, plus `radius` neighbours
/// either side in document order — ready to be spliced onto the front of `hits`.
///
/// **Why it parses the text and not the id.** The document id is `{task}#s{index}` where `index` is
/// the position in the flattened step list, while the *rendered* header is `step {n}` with `n` the
/// dataset's own step clock — and the question quotes the clock. One turn produces two steps (action
/// and observation), so the observation of turn 7 is index 15 but renders as `step 7`. Matching the
/// question's number against the id would therefore pin the wrong line, and matching by hand-built
/// turn arithmetic would be a second implementation of a rule the loader already applies. Reading the
/// number back out of the ingested text is the same choice `write_group_causal_edges` makes for step
/// kinds, for the same reason: the rendering is what actually survives into the vault.
///
/// Order is document order, which is the loader's own order and therefore the trace's chronology. An
/// empty result means the question names no step, *or* names one this corpus does not hold — and the
/// caller reports that as zero rather than as evidence that pinning does not help.
fn pinned_step_docs(
    group: &Group,
    question: &str,
    radius: usize,
) -> Vec<(String, String, String, String)> {
    // `(document position, the number the document shows)` for every rendered step.
    let mut numbered: Vec<(usize, i64)> = Vec::new();
    for (pos, doc) in group.docs.iter().enumerate() {
        if let Some(n) = crate::gauntlet::rendered_step_no(&doc.text) {
            numbered.push((pos, n));
        }
    }
    // A corpus with no rendered steps has nothing to pin, and that is not an error: the same
    // branch runs for LoCoMo and LongMemEval, whose documents are chat turns, not trace steps.
    let Some(max) = numbered.iter().map(|(_, n)| *n).max() else {
        return Vec::new();
    };
    let wanted = crate::gauntlet::referenced_steps(question, Some(max));
    if wanted.is_empty() {
        return Vec::new();
    }
    let last = group.docs.len().saturating_sub(1);
    let mut take: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    for (pos, n) in &numbered {
        if !wanted.contains(n) {
            continue;
        }
        for k in pos.saturating_sub(radius)..=(pos + radius).min(last) {
            take.insert(k);
        }
    }
    take.into_iter()
        .map(|i| {
            let doc = &group.docs[i];
            (
                session_date(&doc.text),
                evidence_base(&doc.id).to_string(),
                doc.id.clone(),
                doc.text.clone(),
            )
        })
        .collect()
}
/// What the verification pass adds to the reader prompt: the candidates, and an instruction to
/// *check* a specific kind of detail rather than restate a favourite.
///
/// The three detail classes named in the text are the ones the residual misses actually failed on:
/// a count, a yes/no polarity, and a name or date. Asking for "the right answer" again would just
/// re-roll the same sample; naming the detail is what turns a re-ask into a check.
fn verification_suffix(candidates: &str) -> String {
    format!(
        "\n\nThree independent attempts at this question produced these candidate answers:\n\
         {candidates}\n\n\
         Only one of them can be right. Re-check the memories for the specific detail the question \
         asks for — the count, the yes/no polarity, or the exact name or date — and reply with the \
         candidate the memories support. If all three are wrong, reply with the corrected answer. \
         Reply with the same JSON object as before."
    )
}
fn e2e_top_n() -> usize {
    std::env::var("MEMNOTH_E2E_TOP_N")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(E2E_TOP_N_DEFAULT)
}
fn e2e_per_hit() -> usize {
    std::env::var("MEMNOTH_E2E_PER_HIT")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(E2E_PER_HIT_DEFAULT)
}
/// A question carrying **no** class is not swept once a filter is set: the filter is an intention
/// about which classes to expand, and an unclassifiable question is not one of them.
fn sweep_applies(sel: &SweepClasses, cat: Option<u32>) -> bool {
    match cat {
        Some(c) => sweep_applies_to_label(sel, class_label(c)),
        None => matches!(sel, SweepClasses::All),
    }
}
fn e2e_sweep_classes() -> SweepClasses {
    std::env::var("MEMNOTH_E2E_SWEEP_CLASSES")
        .map(|v| parse_class_list(&v))
        .unwrap_or(SweepClasses::All)
}
/// The raw spec, persisted into the report so an arm says which filter produced it.
fn e2e_sweep_classes_spec() -> String {
    std::env::var("MEMNOTH_E2E_SWEEP_CLASSES").unwrap_or_default()
}
fn e2e_sweep() -> usize {
    std::env::var("MEMNOTH_E2E_SWEEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}
/// Self-consistency votes per question.
///
/// At temperature 0 this is *not* free -- it is the only honest way to see whether a
/// borderline answer is stable. 1 keeps the inner loop cheap; the official run uses 3,
/// matching `MEMNOTH_E2E_JUDGE_RUNS`, so both halves of the pipeline report a spread.
fn e2e_votes() -> usize {
    std::env::var("MEMNOTH_E2E_VOTES")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(1)
}
/// The retrieval configuration the E2E lane reads its evidence with.
///
/// Separate from the arena on purpose: an end-to-end number is a statement about the
/// **pipeline we would ship**, so the lane has to be able to run the best retrieval
/// configuration the arena found rather than the built-in default. `None` means the
/// shipping default, which is the honest baseline for a before/after comparison.
fn e2e_fusion() -> Option<String> {
    std::env::var("MEMNOTH_E2E_FUSION")
        .ok()
        .filter(|v| !v.trim().is_empty())
}
fn e2e_rerank() -> Option<String> {
    std::env::var("MEMNOTH_E2E_RERANK")
        .ok()
        .filter(|v| !v.trim().is_empty())
}
fn e2e_judge_model() -> String {
    std::env::var("MEMNOTH_E2E_JUDGE_MODEL")
        .ok()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| E2E_MODEL.to_string())
}
