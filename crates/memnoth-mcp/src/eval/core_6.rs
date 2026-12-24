/// The instance-selection clause for one question, with the gate passed in rather than read, so the
/// composition is testable without mutating process-global state.
fn instance_clause_for(question: &str, enabled: bool) -> &'static str {
    if enabled && looks_like_an_instance_selection_question(question) {
        INSTANCE_SELECTION_CLAUSE
    } else {
        ""
    }
}
/// Whether the aggregation contract is attached (`MEMNOTH_E2E_AGGREGATION_CLAUSE`).
///
/// **Default OFF, unlike the other three clauses — and that is a measurement, not a preference.**
/// The counting contract this clause expresses is **already in the pipeline** under another name:
/// `reader_intent_hint` has a counting branch (*"list every matching item with its date, count multiple
/// items inside one memory separately, count only completed actions rather than plans, and then do a
/// second full pass — items late in a long list are the ones commonly missed. State the total."*) plus a
/// computation branch for `how much` / `in total` / `altogether` / `combined`, and it is **on by
/// default** (`e2e_intent_hint_enabled`). The S40 full run recorded `intent_hint = True` in every
/// shard's metrics, and `multi-session` still scored 67/133 with 38 numeric undercounts. So the
/// instruction already existed and did not work, and shipping a second copy of it default-on would
/// change the shipped configuration for every future figure without a measurement behind it.
///
/// What is genuinely new here, and the reason this is kept rather than deleted, is the three things the
/// existing hint does **not** say: that the value is usually written nowhere and must be computed; that
/// finding the items is enough to answer, so *no single memory stating the sum* is not grounds to
/// decline (14 of the 66 misses declined with all their evidence present); and the last-line rule that
/// keeps a scratchpad from being truncated or read as reasoning. Those are worth their own arm — with
/// the knob turned **on explicitly**, against a control that leaves it off.
///
/// `family` is accepted and deliberately unused so the gate has the same shape as its three siblings and
/// can be driven from the same per-family test loop. The default is off for every family.
fn e2e_aggregation_clause_enabled(family: &str) -> bool {
    let _ = family;
    if let Ok(v) = std::env::var("MEMNOTH_E2E_CLASS_CLAUSES") {
        let v = v.trim().to_ascii_lowercase();
        if v.is_empty() || v == "0" || v == "off" || v == "false" {
            return false;
        }
    }
    match std::env::var("MEMNOTH_E2E_AGGREGATION_CLAUSE") {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        }
        Err(_) => false,
    }
}
/// The aggregation clause for one question, with the gate passed in rather than read.
///
/// Split from the assembly so the composition is testable **without setting an environment variable**:
/// every other test in this module deliberately reads defaults only, because a test that sets env vars
/// races the harness for them. A correct predicate wired to nothing would otherwise pass every check in
/// this file except one that has to mutate global state to see it.
fn aggregation_clause_for(question: &str, enabled: bool) -> &'static str {
    if enabled && looks_like_an_aggregation_question(question) {
        AGGREGATION_CLAUSE
    } else {
        ""
    }
}
/// Whether the recommendation contract is attached (`MEMNOTH_E2E_PREFERENCE_CLAUSE`).
/// Whether the preference contract is stated as a rubric rather than as a recommendation
/// (`MEMNOTH_E2E_RUBRIC_CLAUSE`).
///
/// Opt-in for **every** family, unlike the class clauses. Those fall through to
/// `family == "longmemeval"` when unset (see [`e2e_clause_enabled`]), and a new clause inheriting that
/// behaviour would silently rewrite a prompt in every future LME run while looking, in the metrics,
/// exactly like the shipping configuration.
fn e2e_rubric_clause_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_RUBRIC_CLAUSE")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// The option letters a question offers, in the order it prints them - **empty when the question is
/// not multiple choice.**
///
/// A line opening `A)`, `B) -` or `C:` is what a multiple-choice option looks like from inside the
/// prompt, and it is also what [`load_personamem`] prints (it renders `{letter}) {text}` itself, so
/// the letters the reader sees are the harness's, not the dataset's). Two or more distinct letters
/// is the threshold: a single sentence that happens to open with `A)` is not a question with
/// options, and treating it as one would score a prose answer by a letter that was never offered.
fn mcq_option_letters(question: &str) -> Vec<char> {
    let mut out: Vec<char> = Vec::new();
    for line in question.lines() {
        let trimmed = line
            .trim_start()
            .trim_start_matches(['*', '#', '-', ' ', '\t']);
        let mut it = trimmed.chars();
        let Some(letter) = it.next() else { continue };
        if !letter.is_ascii_uppercase() {
            continue;
        }
        if !matches!(it.next(), Some(')') | Some('.') | Some(':')) {
            continue;
        }
        if !out.contains(&letter) {
            out.push(letter);
        }
    }
    out
}
/// Whether the question carries its own options - i.e. whether [`MCQ_ANSWER_CONTRACT`] applies and
/// whether the letter comparison is the benchmark's own metric for it.
fn looks_like_a_multiple_choice_question(question: &str) -> bool {
    mcq_option_letters(question).len() >= 2
}
/// The letter the gold answer names, when the gold is written as one of the options.
///
/// PersonaMem's gold is exactly this shape (`"D) the option text"`, built by [`load_personamem`]), and
/// requiring the marker is what keeps the deterministic grader away from every other family: a
/// sentence-shaped gold returns `None` and the question is scored the way it always was.
fn mcq_gold_letter(gold: &str) -> Option<char> {
    let mut it = gold.trim_start().chars();
    let letter = it.next()?;
    if !letter.is_ascii_uppercase() {
        return None;
    }
    match it.next() {
        Some(')') | Some('.') | Some(':') => Some(letter),
        _ => None,
    }
}
/// The letter a candidate answer names, when it names **exactly one** of the offered options.
///
/// Only the head of the answer is read (600 chars). An answer that states its choice past that has
/// not followed the contract, and scanning the whole text would start matching letters inside the
/// option text it quotes back. **Two different letters is `None`, not a coin flip**: an ambiguous
/// answer falls through to the judge rather than being scored by a guess about which one was meant.
/// For the same reason a letter that was never offered is not returned - `E)` on a four-option
/// question is a wrong answer, and the judge is the path that says so.
fn mcq_answer_letter(answer: &str, offered: &[char]) -> Option<char> {
    let head: String = answer.chars().take(2000).collect();
    // **The contract's own last line first.** A stepwise answer lists options while it works, so the
    // choice is whatever the line that *opens* with the word `answer` says, read from the end because
    // that is where the contract puts it. Only a line whose first word is `answer` is read this way:
    // a sentence that merely mentions the word (`the answer is not A, but B)`) is ambiguous prose and
    // belongs to the judge, not to a parser guessing which half was meant.
    for line in head.lines().rev() {
        let trimmed = line
            .trim_start()
            .trim_start_matches(['*', '#', '-', ' ', '\t']);
        if !trimmed.to_ascii_lowercase().starts_with("answer") {
            continue;
        }
        // Scanned from *after* the keyword, or the `A` of `ANSWER` would itself be read as option A.
        let chars: Vec<char> = trimmed.chars().collect();
        for j in "answer".len()..chars.len() {
            let c = chars[j];
            if !offered.contains(&c) {
                continue;
            }
            // A letter standing on its own, not the first letter of a word.
            if chars
                .get(j + 1)
                .map(|n| !n.is_alphanumeric())
                .unwrap_or(true)
            {
                return Some(c);
            }
        }
    }
    let mut found: Vec<char> = Vec::new();
    for line in head.lines() {
        let trimmed = line
            .trim_start()
            .trim_start_matches(['*', '#', '-', ' ', '\t']);
        let mut it = trimmed.chars();
        let Some(letter) = it.next() else { continue };
        if !offered.contains(&letter) {
            continue;
        }
        // `B) ...`, `B. ...`, `B: ...`, or the bare letter alone on its line.
        match it.next() {
            Some(')') | Some('.') | Some(':') | None => {}
            _ => continue,
        }
        if !found.contains(&letter) {
            found.push(letter);
        }
    }
    // A *second* offered letter carrying its own marker anywhere in the head is a second choice,
    // even when it does not start a line: `A) early, or maybe B) late` names two options, and
    // scoring it as the first would be a coin flip dressed as a reading. Only the option markers
    // count - a bare capital inside a word or an acronym is not a choice.
    if !found.is_empty() {
        let others: Vec<char> = offered
            .iter()
            .copied()
            .filter(|c| !found.contains(c))
            .collect();
        let chars: Vec<char> = head.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            if !others.contains(c) {
                continue;
            }
            let starts_token = i == 0 || !chars[i - 1].is_alphanumeric();
            if starts_token && matches!(chars.get(i + 1), Some(')') | Some('.') | Some(':')) {
                return None;
            }
        }
    }
    if found.len() == 1 {
        Some(found[0])
    } else {
        None
    }
}
/// Whether the multiple-choice letter is scored **deterministically** instead of by the judge
/// (`MEMNOTH_E2E_MCQ_INTRINSIC`).
///
/// Opt-in, and deliberately not default-on, for the reason every other new instrument in this file
/// is opt-in: a scoring path that attached itself to every family would move several recorded
/// ledgers at once, and this lane reads its history through those ledgers.
///
/// What it buys is not only speed. PersonaMem's published column is **exact-match accuracy over its
/// options**, so comparing the chosen letter with the gold letter *is* the benchmark's own metric -
/// deterministic, with no judge variance to average away - where the generic judge scores a
/// neighbouring, noisier statistic. It also removes a round-trip per question, which is the same
/// lever as the rest of this iteration: the smoke run paid 220 reader/judge calls for 10 questions.
/// It can never fire outside a question that prints its own lettered options *and* a gold written as
/// one of them, so no non-MCQ family can reach it.
fn e2e_mcq_intrinsic_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_MCQ_INTRINSIC")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Whether the multiple-choice answer contract is attached (`MEMNOTH_E2E_MCQ_CONTRACT`).
///
/// Same default and same reasoning as [`e2e_mcq_intrinsic_enabled`]: opt-in, so an arm that turns it
/// on is one variable against a control that did not have it.
fn e2e_mcq_contract_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_MCQ_CONTRACT")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Whether the **discriminative** contract is used instead (`MEMNOTH_E2E_MCQ_DISCRIMINATE`).
///
/// Separate from `MEMNOTH_E2E_MCQ_CONTRACT` rather than a mode of it: the two are different answers
/// to the same question (*"what is being asked here?"*), the measured failure that motivated the
/// second is not the one the first fixed, and an arm that could not tell them apart could not show
/// which one moved the number.
fn e2e_mcq_discriminate_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_MCQ_DISCRIMINATE")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
fn e2e_preference_clause_enabled(family: &str) -> bool {
    e2e_clause_enabled(
        "MEMNOTH_E2E_CLASS_CLAUSES",
        "MEMNOTH_E2E_PREFERENCE_CLAUSE",
        family,
    )
}
/// Whether the date-arithmetic contract is attached (`MEMNOTH_E2E_TEMPORAL_CLAUSE`).
fn e2e_temporal_clause_enabled(family: &str) -> bool {
    e2e_clause_enabled(
        "MEMNOTH_E2E_CLASS_CLAUSES",
        "MEMNOTH_E2E_TEMPORAL_CLAUSE",
        family,
    )
}
/// Whether the default-answer clause is attached (`MEMNOTH_E2E_ANSWER_ANYWAY`).
///
/// Same default and same reasoning as [`e2e_class_clauses_enabled`], and a separate knob because this
/// is the one clause that can **lower** a score: it trades refusals for attempts, and on a question
/// whose gold answer is a refusal an attempt is wrong. It is kept separable so that trade is measurable
/// on its own rather than bundled into "the class clauses".
fn e2e_answer_anyway_enabled(family: &str) -> bool {
    // Now goes through the shared gate so the **master switch is honoured explicitly** rather than by
    // the caller remembering to nest the check. It always was nested in the caller; making it part of
    // the predicate means the reported value and the applied value cannot drift apart.
    e2e_clause_enabled(
        "MEMNOTH_E2E_CLASS_CLAUSES",
        "MEMNOTH_E2E_ANSWER_ANYWAY",
        family,
    )
}
fn e2e_fact_scope() -> FactScope {
    match std::env::var("MEMNOTH_E2E_FACTS")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "pair" => FactScope::Pair,
        "session" | "on" | "1" | "yes" | "true" => FactScope::Session,
        _ => FactScope::Off,
    }
}
/// Whether the three-date extraction contract is in effect (`MEMNOTH_E2E_FACT_DATES`), default off.
fn e2e_fact_dates() -> bool {
    fact_dates_from(std::env::var("MEMNOTH_E2E_FACT_DATES").ok().as_deref())
}
/// Pure core of [`e2e_fact_dates`].
fn fact_dates_from(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|v| v.trim().to_ascii_lowercase()).as_deref(),
        Some("1") | Some("on") | Some("yes") | Some("true")
    )
}
/// The extraction system prompt for this run. One name, so a call site cannot pick the wrong one.
fn fact_extraction_system() -> &'static str {
    if e2e_fact_dates() {
        FACT_EXTRACTION_SYSTEM_DATED
    } else {
        FACT_EXTRACTION_SYSTEM
    }
}
/// The extraction call's token budget, overridable so that a **reasoning** extractor can be used at all.
///
/// The default is the constant above, unchanged, so every figure already in the ledger stays
/// byte-identical. `MEMNOTH_E2E_FACT_TOKENS` exists because a reasoning model spends the budget *before*
/// it writes anything, and the failure is invisible in the score: measured 2026-10-01 with
/// `stepfun/step-3.7-flash:free` as the extractor, `reasoning_chars` of 8600–9500 against this 2048 cap
/// produced `finish_reason=length` with **no content**, so the call consumed all five attempts, failed,
/// and the group kept its source documents — i.e. precisely the "arm silently becomes a mixture of
/// treatment and control" defect the retry ladder below was added to prevent, arriving by a new route.
/// A non-reasoning extractor needs no override; a reasoning one needs roughly 4x. Out-of-range values
/// are ignored rather than clamped, so a typo cannot quietly become a 1-token or 1M-token budget.
fn e2e_fact_tokens() -> u32 {
    fact_tokens_from(std::env::var("MEMNOTH_E2E_FACT_TOKENS").ok().as_deref())
}
/// Pure core of [`e2e_fact_tokens`]: absent, unparseable or out-of-range -> the default constant.
fn fact_tokens_from(raw: Option<&str>) -> u32 {
    raw.map(str::trim)
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|n| (256..=16384).contains(n))
        .unwrap_or(FACT_EXTRACTION_TOKENS)
}
/// Which model extracts facts. Default: the reader, because the two tasks were the same model on
/// every recorded figure and changing the default would silently break their comparability.
///
/// Separable anyway, and deliberately: extraction is a *distinct* task from answering (a list of short
/// strings, not a composed answer), and tying it to the reader couples two independent failure
/// domains to one provider. Measured 2026-09-29: the reader's provider was returning
/// `Service temporarily overloaded` for the whole time the multi-session facts arm was in flight, so
/// an arm that could not name its own extractor had no way to route around it.
fn e2e_fact_model(reader_model: &str) -> String {
    std::env::var("MEMNOTH_E2E_FACT_MODEL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| reader_model.to_string())
}
/// The tagged facts in an extraction response.
fn fact_items_from_response(text: &str) -> Vec<Fact> {
    let Some(v) = parse_model_json(text) else {
        return Vec::new();
    };
    for key in ["facts", "memories", "items"] {
        if let Some(arr) = v.get(key).and_then(Value::as_array) {
            return arr.iter().filter_map(fact_from_value).collect();
        }
    }
    Vec::new()
}
/// One array element as a [`Fact`], accepting the tagged object **and** the bare string.
///
/// The bare-string arm is not politeness: every extraction already cached is of that shape and the
/// cache is content-addressed, so a parser that only understood objects would silently pay to
/// re-extract the whole corpus in order to be told the same thing.
fn fact_from_value(v: &Value) -> Option<Fact> {
    if let Some(s) = v.as_str() {
        let s = s.trim();
        return (!s.is_empty()).then(|| Fact {
            text: s.to_string(),
            ..Default::default()
        });
    }
    let Some(obj) = v.as_object() else {
        // Any other scalar keeps the previous behaviour rather than dropping the item.
        return crate::gauntlet::scalar_string(v)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(|text| Fact {
                text,
                ..Default::default()
            });
    };
    let pick = |k: &str| -> Option<String> {
        obj.get(k)
            .and_then(crate::gauntlet::scalar_string)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let text = ["text", "fact", "content", "statement"]
        .iter()
        .find_map(|k| pick(k))?;
    Some(Fact {
        text,
        referenced: pick("date")
            .or_else(|| pick("referenced"))
            .or_else(|| pick("referenced_date")),
        when: pick("when").or_else(|| pick("relative")),
        priority: pick("priority"),
    })
}
/// The fact text with its leading `Session at <date>` header removed.
///
/// Stripped for **fingerprinting only**. The question a fingerprint answers is "is this the same
/// fact?", and a fact does not become a different fact because it was recorded on another day — so
/// leaving the timestamp in makes the fingerprint answer the narrower and unintended "same fact on the
/// same day?", and any duplicate that survived would occupy a window slot twice. That matters here
/// because a group holds several documents (one per chunk of a session, in BEAM one per page) and
/// `with_session_date` writes each chunk's own date onto the facts it produces, so a session spanning
/// two days yields two different headers over the same extracted fact.
///
/// The *stored* document keeps its date; only this comparison drops it, because the reader reads a
/// fact's date from that first line and a fact with no date is invisible to every temporal rule.
///
/// Dedupe is **per group**, not global. The same fact appearing in two different sessions is left in
/// both on purpose: the two dates are themselves evidence for the temporal classes, and collapsing
/// them would destroy a count that the reader can still do.
/// The extract a pass-through contributes for one chunk: the fact as the pre-pass wrote it, with its
/// leading `Session at <date>` header removed.
///
/// The header is dropped for the same reason the extract line carries a date of its own — the map
/// stage glues `[session <label> @ <date>]` above every reply, so keeping the header would count it
/// twice and spend a line of the notes ceiling on a duplicate. [`fact_body`] is reused rather than
/// reimplemented so that pass-through and duplicate-detection agree on where a fact begins.
fn fact_passthrough_extract(text: &str) -> String {
    fact_body(text).trim().to_string()
}
fn fact_body(text: &str) -> &str {
    match text.split_once('\n') {
        Some((first, rest)) if first.trim_start().starts_with("Session at ") => rest,
        _ => text,
    }
}
/// Chars of a string, or all of it when `max == 0`.
///
/// `0` is the "no cap" value and the **default** for the evidence artifact since 2026-10-06: every
/// stored row used to be truncated to exactly 8 000 chars, which made every offline coverage number
/// computed on the artifact wrong (all 147 rows measured exactly 8 000). A cap is still available for
/// size-conscious runs, because a full-window artifact on a 500-question corpus is a large file.
fn take_chars(text: &str, max: usize) -> String {
    if max == 0 {
        text.to_string()
    } else {
        text.chars().take(max).collect()
    }
}
/// How many chars of the retrieved window the evidence artifact may carry (`MEMNOTH_E2E_EVIDENCE_MAX`).
/// Unset, unparseable or `0` all mean the whole window.
fn e2e_evidence_max() -> usize {
    evidence_max_from(std::env::var("MEMNOTH_E2E_EVIDENCE_MAX").ok().as_deref())
}
/// Pure core of [`e2e_evidence_max`]: absent, unparseable or `0` -> no cap.
fn evidence_max_from(raw: Option<&str>) -> usize {
    raw.map(str::trim)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
}
/// The fact's own words, with the leading temporal-tag group removed.
///
/// Why this exists: the tags are *metadata the reader needs* and *noise to duplicate detection*. Two
/// extractions of the same sentence with different `when` values are one fact said twice, and a
/// fingerprint over the rendered text would call them two — which is precisely the failure that
/// silently inflates the store and pushes the real items out of the window.
fn fact_core(text: &str) -> &str {
    let mut body = fact_body(text).trim_start();
    while body.starts_with('[') {
        match body.find(']') {
            Some(i) => body = body[i + 1..].trim_start(),
            None => break,
        }
    }
    body
}
/// Drop facts whose normalised text has already appeared, keeping the **first** occurrence.
///
/// First and not last, because the facts arrive in conversation order and the date is what makes the
/// list a timeline: keeping the later copy would move a fact forward in time, and "most recent wins"
/// (the reference's own rule 2) then reads the wrong value as current.
///
/// **This is not the reference's reconciliation step and the difference is stated rather than hidden.**
/// Their `get_update_memory_messages` asks a model to label each new fact ADD / UPDATE / DELETE / NONE
/// against its nearest stored neighbours, so a *contradiction* is resolved at write time and only the
/// surviving fact is stored. This does exact-normalised dedupe and lets both sides of a contradiction
/// through, which is a strictly weaker guarantee — and the weaker one is deliberate: reconciliation is a
/// second model call per batch (roughly doubling a pre-pass that is already the most expensive stage in
/// the pipeline) and its failure mode is silent, since a fact wrongly DELETEd is simply absent later. It
/// is left as the next fidelity step once the cheap version has been measured.
fn dedupe_facts(docs: Vec<Doc>) -> Vec<Doc> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<Doc> = Vec::with_capacity(docs.len());
    let mut dropped = 0usize;
    for doc in docs {
        let fp = fact_fingerprint(&doc.text);
        if fp.is_empty() || !seen.insert(fp) {
            dropped += 1;
            continue;
        }
        out.push(doc);
    }
    E2E_FACTS_DEDUPED.fetch_add(dropped, Ordering::SeqCst);
    out
}
/// Rewrite one group's documents into dated atomic facts.
///
/// The id keeps the source session as its base (`{session}@f{n}`) so two things that depend on it keep
/// working untouched: `session_key_of_hit` still groups by conversation, and `raw_by_session` in the
/// verbatim path still resolves a row to that session's original words. The date header is written onto
/// every fact, because the reader reads the date from the first line of each item and a fact with no
/// date is invisible to every temporal rule above.
fn group_fact_docs(
    group: &Group,
    api_key: &str,
    model: &str,
    scope: FactScope,
) -> Result<Vec<Doc>> {
    let mut out: Vec<Doc> = Vec::new();
    for doc in &group.docs {
        let date = session_date(&doc.text);
        let base = evidence_base(&doc.id).to_string();
        let turns = message_turns(&doc.text);
        let batches: Vec<Vec<String>> = match scope {
            FactScope::Pair => turns.chunks(2).map(|c| c.to_vec()).collect(),
            _ => vec![turns],
        };
        for batch in batches {
            if batch.iter().all(|t| t.trim().is_empty()) {
                continue;
            }
            let user = format!(
                "Exchange:\n{}\n\nReturn the facts now, as JSON.",
                batch.join("\n")
            );
            // Cached through the same content-addressed store as every other call, which is what makes
            // this pre-pass affordable to iterate on: the second run over the same corpus is free.
            //
            // Retried on the same reasoning as the reader path, and this is the one stage where a
            // missing retry is not merely slower: a group whose extraction fails keeps its *source*
            // documents, so the group silently rejoins the control arm and the measured effect is a
            // blend of treatment and control with nothing in the score to mark the seam.
            let mut facts: Vec<Fact> = Vec::new();
            let mut last_err: Option<String> = None;
            for attempt in 0..=FACT_EXTRACTION_RETRIES {
                E2E_FACT_CALLS.fetch_add(1, Ordering::SeqCst);
                match kilo_chat_cached(
                    &rotate_api_key(api_key),
                    model,
                    fact_extraction_system(),
                    &user,
                    e2e_fact_tokens(),
                    120,
                ) {
                    Ok(text) => {
                        if attempt > 0 {
                            E2E_FACT_RETRIES.fetch_add(1, Ordering::SeqCst);
                        }
                        facts = fact_items_from_response(&text);
                        last_err = None;
                        break;
                    }
                    Err(e) => {
                        last_err = Some(format!("{e:#}"));
                        if attempt < FACT_EXTRACTION_RETRIES {
                            let wait = FACT_EXTRACTION_BACKOFF_MS << attempt;
                            std::thread::sleep(std::time::Duration::from_millis(wait));
                        }
                    }
                }
            }
            if let Some(e) = last_err {
                E2E_FACT_ERRORS.fetch_add(1, Ordering::SeqCst);
                eprintln!(
                    "memnoth e2e: fact extraction failed for {base} after {} attempt(s): {e}",
                    FACT_EXTRACTION_RETRIES + 1
                );
            }
            for fact in facts {
                let n = out.len();
                out.push(Doc {
                    id: format!("{base}@f{n}"),
                    text: fact_doc_text(&date, &fact),
                });
            }
        }
    }
    Ok(out)
}
fn e2e_answer_system(family: &str, rubric_items: usize, question: &str) -> String {
    e2e_answer_system_over(family, rubric_items, question, "")
}
/// [`e2e_answer_system`] with the evidence in hand, so the contract can respond to what the window
/// actually contains rather than only to how the question is worded.
///
/// `evidence` is the assembled window as the reader receives it. An empty string is the old
/// behaviour exactly, which is why every existing caller and test still compiles and still produces
/// the byte-identical prompt — the addition is unreachable unless a caller passes text.
fn e2e_answer_system_over(
    family: &str,
    rubric_items: usize,
    question: &str,
    evidence: &str,
) -> String {
    let base = if family == "locomo" {
        LOCOMO_ANSWER_SYSTEM
    } else {
        E2E_ANSWER_SYSTEM
    };
    let agentic = if family == "agentic" {
        AGENTIC_ANSWER_CLAUSE
    } else {
        ""
    };
    // The ordering sentence comes from the same predicate that orders the evidence, so the
    // contract can never describe an order the reader was not given.
    //
    // The citation clause goes **last** so it is the final instruction the reader sees: it is an
    // output-format requirement, and a format requirement placed in front of a long reasoning
    // contract is the one a model is most likely to drop.
    let citations = if e2e_citations(family) {
        crate::gauntlet::CITATION_CLAUSE
    } else {
        ""
    };
    let rubric = if rubric_items > 0 {
        RUBRIC_BREADTH_CLAUSE
    } else {
        ""
    };
    let ordering = if looks_like_ordering_question(question) {
        ORDERING_CLAUSE
    } else {
        ""
    };
    // A question **about** a conflict cannot be answered with either side of it: the rubric wants the
    // conflict named. Keyed on the question's own vocabulary so it reaches every family that asks one
    // — BEAM's `contradiction_resolution` (0.062 and never higher on any arm), LongMemEval's
    // knowledge-update, and any AMA question about a plan that changed.
    let conflict = if question_is_about_a_conflict(question) {
        CONTRADICTION_CLAUSE
    } else {
        ""
    };
    // The evidence-side conflict clause, and **not** for LoCoMo. LoCoMo is the one benchmark this
    // lane leads (95.65%, S5) and its adversarial class is built from questions whose *premise*
    // is false rather than from memories that disagree, so a clause telling the reader to name a
    // contradiction is the wrong instruction there. Family-gated like every other clause, and
    // additive to `conflict` rather than a replacement: a question that *asks* about a conflict
    // still gets `CONTRADICTION_CLAUSE`, and a window that *contains* one gets this even when the
    // question never mentions it.
    let evidence_conflict = if family != "locomo" && evidence_contains_a_conflict(evidence) {
        EVIDENCE_CONFLICT_CLAUSE
    } else {
        ""
    };
    // ---- the per-class clauses (see the block above [PREFERENCE_CLAUSE]) --------------------
    //
    // Each is keyed on the **question's wording**, not on the benchmark's class label, for the reason
    // `Job::category` states in its own comment: a clause that fires only on rows the dataset labelled is
    // a clause the shipped pipeline does not have.
    //
    // Order matters and is chosen so the *latest* instruction is the most specific: the class clauses sit
    // after the generic contract and the question-conditioned ones, and `ANSWER_ANYWAY_CLAUSE` sits
    // **last of the semantic clauses** because it is the one that decides whether there is an answer at
    // all - the brevity and citation clauses still follow it, since they govern shape rather than
    // substance and a shape requirement placed after a substantive one is the one a model follows.
    // Each clause is gated **separately** — see [`e2e_clause_enabled`] for the measured reason. The
    // master switch still turns all three off at once, so a recorded `class_clauses=false` arm is
    // reproducible, but a `class_clauses=true` arm is no longer the only way to reach any one of them.
    // One variable at a time: the shipping gate, with only the *shape* of the contract swappable —
    // see [`PREFERENCE_RUBRIC_CLAUSE`] for why the shape is the suspect.
    let preference = preference_clause_text(family, question);
    let temporal =
        if e2e_temporal_clause_enabled(family) && looks_like_a_time_window_question(question) {
            TEMPORAL_WINDOW_CLAUSE
        } else {
            ""
        };
    // Gated on the window being non-empty, which is the one condition under which "answer anyway" is
    // honest advice: with an empty window there is nothing to answer from, and a clause telling the
    // reader to answer would be instructing it to invent. An empty window is a *separate* defect with
    // its own rescue ladder (`empty_window_rescue_ladder`).
    // Inserted between `temporal` and `answer_anyway` on purpose: it is a *substantive* clause, so it
    // belongs with the other per-class contracts and **before** the clause that decides whether there is
    // an answer at all. The two are disjoint by construction (`looks_like_an_aggregation_question`
    // excludes every interval wording), so no question is ever given both.
    let instance = instance_clause_for(question, e2e_instance_clause_enabled(family));
    let aggregation = aggregation_clause_for(question, e2e_aggregation_clause_enabled(family));
    // The multiple-choice contract sits **last of the semantic clauses**, immediately before
    // `answer_anyway`, because it is the most specific shape instruction in the file: it is only
    // attached when the question prints its own options, and when it is attached it governs the
    // answer's form as well as its content. It carries its own anti-abstention rule rather than
    // relying on `ANSWER_ANYWAY_CLAUSE`, which is gated to LongMemEval's classes and is off here.
    // The two contracts answer the same question differently - *"what is being asked of me?"* - so
    // they are alternatives, not layers: the discriminative one already carries the shape rule, and
    // attaching both would put two different answer formats in one prompt.
    let mcq = if looks_like_a_multiple_choice_question(question) {
        // Verification wins over both, and the three are alternatives rather than layers: they answer
        // the same question ("what is being asked of me?") differently, and two of them carry their
        // own answer format, so attaching two would put two formats in one prompt.
        if e2e_mcq_verify_enabled() {
            MCQ_VERIFY_CLAUSE
        } else if e2e_mcq_discriminate_enabled() {
            MCQ_DISCRIMINATIVE_CLAUSE
        } else if e2e_mcq_contract_enabled() {
            MCQ_ANSWER_CONTRACT
        } else {
            ""
        }
    } else {
        ""
    };
    let answer_anyway = if e2e_answer_anyway_enabled(family) && !evidence.trim().is_empty() {
        ANSWER_ANYWAY_CLAUSE
    } else {
        ""
    };
    // The suppression clause is a **layer**, not an alternative: it adds two eliminative rules and
    // does not touch the answer format, so it composes with whichever MCQ contract was chosen
    // above. It sits after `mcq` so the format instruction it must not contradict comes first, and
    // before the shape clauses so the answer still ends in the required final line.
    let suppress = if e2e_mcq_suppress_enabled() && looks_like_a_multiple_choice_question(question)
    {
        MCQ_SUPPRESSION_CLAUSE
    } else {
        ""
    };
    // The stated-condition clause is the third layer and the one the health rows need: it says a
    // recorded condition is evidence rather than a population prior, which is the exact inversion
    // the reader makes on those rows. Same placement rules as the suppression clause.
    let stated = if e2e_mcq_stated_enabled() && looks_like_a_multiple_choice_question(question) {
        MCQ_STATED_CLAUSE
    } else {
        ""
    };
    format!(
        "{base}{agentic}{}{ordering}{conflict}{evidence_conflict}{rubric}{preference}{temporal}\
         {instance}{aggregation}{answer_anyway}{mcq}{suppress}{stated}{E2E_BREVITY_CLAUSE}{citations}",
        e2e_order_clause(family)
    )
}
/// Whether the question is *about* a conflict rather than about a fact.
///
/// MEASURED: BEAM's `contradiction_resolution` has scored 0.062 on every arm ever taken (0/8 each
/// time) and never moved. The failures are not missing evidence — the window held both statements —
/// they are answers that pick one side and report it as the truth. The rubric for those questions
/// asked for the contradiction itself, e.g. *"there is contradictory information ... you said you
/// have never encountered any CUDA out of memory errors"*, and the system answered *"No, you have
/// never encountered CUDA out of memory errors"* — which is one half of the truth scored as none of
/// it. A question about a conflict is the one case where naming both sides **is** the answer.
fn question_is_about_a_conflict(question: &str) -> bool {
    let q = question.to_ascii_lowercase();
    [
        "contradict",
        "conflict",
        "inconsisten",
        "disagree",
        "change their mind",
        "changed their mind",
        "change your mind",
        "changed your mind",
        "which is correct",
        "which one is right",
    ]
    .iter()
    .any(|cue| q.contains(cue))
}
fn conflict_words(line: &str) -> Vec<String> {
    line.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| w.len() >= 4)
        .map(|w| w.to_ascii_lowercase())
        .filter(|w| !CONFLICT_STOPWORDS.contains(&w.as_str()))
        .collect()
}
