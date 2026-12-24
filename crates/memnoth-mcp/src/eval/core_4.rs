/// Whether a line's own delimiters fail to pair up — the mark of a phrase the reader was
/// still writing when the line ended.
///
/// Measured: `Also "helping dancers" (Jon` was judged against a gold list of business goals. The
/// bullet rule already refused a wrapped *bullet*, and this row was not one — the rule was scoped
/// to the wrong shape, so the check now also runs under the scraped-prose condition. It stays
/// narrow by testing *pairing* rather than punctuation: real answers contain parentheses that
/// close (`a photo of a desk (notebook, monitor)`), and none of them end mid-phrase.
fn has_unpaired_delimiters(text: &str) -> bool {
    text.matches('(').count() != text.matches(')').count() || text.matches('"').count() % 2 == 1
}
/// Whether a line is a *quoted transcript turn* rather than an answer.
///
/// Measured, not imagined: three of the 26 misses on the 276-question judged run were
/// turns the scan scraped out of the reader's prose — `Tim: Wow! Love the way you go for
/// it. Don't ever quit on what you love. I will always`, `Andrew: That looks delicious!
/// A`, `Andrew: No,`. They are shaped the same way (a short capitalized prefix, a colon, a
/// tail) and none of them is an answer to a memory question.
///
/// The rule must not eat real answers, so two shapes are exempt. `CS:GO` reads as prefix
/// `CS` plus tail `GO`, and a gold answer in this set contains it verbatim — an all-caps
/// tail of four characters or fewer is treated as an acronym continuation. A numeric
/// prefix never matches either, because `9:48 am` has no word that begins with a letter at
/// all. The prefix needs *one* capitalized word rather than all of them, because a
/// reporting frame counts as a turn: `He says: "My dance moves get me pumped …"` is the
/// reader quoting a statement it found, and it was one of the run's judged misses.
fn looks_like_speaker_turn(line: &str) -> bool {
    let Some((prefix, tail)) = line.split_once(':') else {
        return false;
    };
    let prefix = prefix.trim();
    let tail = tail.trim();
    if tail.is_empty() {
        return false;
    }
    let acronym_tail = tail.chars().count() <= 4 && !tail.chars().any(|c| c.is_lowercase());
    if acronym_tail {
        return false;
    }
    let words: Vec<&str> = prefix.split_whitespace().collect();
    if words.is_empty() || words.len() > 3 || prefix.chars().count() > 22 {
        return false;
    }
    words
        .iter()
        .any(|w| w.starts_with(|c: char| c.is_uppercase()))
}
/// Whether a line is a **quoted memory** rather than an answer.
///
/// Measured on the union run's misses: `- Memory at 6 July 2023: "Here's a pic of my family
/// camping at the beach." That's a beach camping trip.` was judged against the gold `once
/// or twice a year`. The reader is showing its working — a dated memory reference plus a
/// quotation — and the evidence it is quoting is already in front of it, so the line adds
/// no answer, only noise between the reader and the judge.
///
/// Refused under the same condition as a transcript turn: a whole output that *is* one
/// quoted memory is the reader's chosen answer, while a quotation inside a transcript of
/// reasoning is the parser scraping prose.
fn looks_like_quoted_memory(line: &str) -> bool {
    let t = line.trim().trim_start_matches(['-', '*', '•']).trim();
    [
        "Memory at ",
        "Memory from ",
        "From memory",
        "Memory:",
        "Memories at ",
    ]
    .iter()
    .any(|prefix| t.starts_with(prefix))
}
/// The shapes that are the *parser scraping the reader's prose* rather than reading
/// an answer. Kept apart from `looks_like_answer_fragment` because refusal is conditional
/// on there being other lines to look at: see `extract_answer`.
///
/// **A numbered list is deliberately NOT one of them**, and that is a measured decision rather
/// than an omission. Refusing numbered options looked right: `8. Book about small changes making
/// big differences` was judged against the gold `"A Dance with Dragons"`, and the rule won that
/// question. It also lost two others *by mechanism* — with the list refused, the backwards scan
/// fell through to whatever prose sat above it, so `conv-49-q120` was judged on `That's 17 items.
/// Might be okay.` and `conv-50-q72` on `But to be safe, we could add "especially the Tokyo music
/// festival". However`. One fix and two leaks from the same rule, on a shape that a *list
/// question's* real answer also wears: reverted.
fn looks_like_scraped_prose(line: &str) -> bool {
    looks_like_speaker_turn(line)
        || looks_like_reader_plan(line)
        || looks_like_quoted_memory(line)
        || looks_like_wrapped_prose(line)
        || looks_like_page_reference(line)
}
/// Narrow on purpose, and every rule is a measured row: a false rejection costs a second reader
/// call, and a second call is only free until it declines. Three shapes are deliberately **not**
/// rules here, each because a real answer wears it: a numbered list (`1) swimming, 2) hiking`),
/// a quoted phrase with balanced quotes (`"A Dance with Dragons"`), and an answer that *ends* in
/// a question mark (the contract does not promise the gold is never a question).
fn looks_like_reasoning_not_answer(answer: &str) -> bool {
    let t = answer.trim();
    if t.is_empty() {
        return true;
    }
    // **An answer that opens with the option it selected is an answer, whatever else it contains.**
    // MEASURED, and it cost 53 of 589 rows on PersonaMem: the question mark rule below was written
    // for a reader *asking itself and carrying on* (`... going to beach with kids? Let's search ...`),
    // and it fires on the interior `?` of a legitimate selection. PersonaMem's options are
    // conversational replies, so a large share of them are questions in their own right:
    //
    //   `{"answer":"C) Why not try a weekend pottery class? It's a hands-on way to relax and
    //     express your creativity ...","found":true}`
    //
    // The reader chose option C, the row was marked an abstention, and the printed refusal replaced
    // the answer at the funnel. It was worst on exactly the type this benchmark was chosen to fix:
    // `provide_preference_aligned_recommendations` — where the options *are* suggestions — abstained
    // 22 of 55 times, and its accuracy among the rows that were kept is 72.7 %, above the published
    // best for that type. The marker is the contract's own output shape (`B) the option text`), so
    // testing it here is testing the contract rather than guessing at intent.
    if opens_with_option_marker(t) {
        return false;
    }
    // The line scanner's shape rules, reused verbatim: a bullet, a bare label, an ordered marker
    // with nothing after it, a citation (`@p`, `.md:`, `conv-nn-sn:`), a transcript turn.
    if looks_like_answer_fragment(t) || looks_like_speaker_turn(t) {
        return true;
    }
    // A question mark with text after it is the reader **asking itself and carrying on** —
    // `… going to beach with kids? Let's search …`, `… in the hash or something? No.`. A question
    // that ends the answer is left alone, so this cannot reject a legitimate question-shaped gold.
    if let Some(at) = t.find('?')
        && !t[at + 1..].trim().is_empty()
    {
        return true;
    }
    // The plan verbs, matched **anywhere** rather than only at the start: two of the measured
    // rows open with `Any other mentions …` and `Perhaps we need to …`, so an opener test (which
    // is how `looks_like_reader_plan` works, for the line-scanning path) walks straight past them.
    let lower = t.to_ascii_lowercase();
    const PLAN_PHRASES: &[&str] = &[
        "let's ",
        "let us ",
        "let me ",
        "i'll ",
        "i'm going to ",
        "we need to ",
        "search for ",
        "look for ",
        "scan for ",
        "go through ",
        "do not propose",
        "the instruction:",
        "output json",
        "return json",
    ];
    if PLAN_PHRASES.iter().any(|p| lower.contains(p)) {
        return true;
    }
    // Unclosed braces and brackets, which the line scanner's pair check does not cover (it counts
    // parentheses and quotes): the measured row is `Thus the set: {A` — a set the reader was still
    // assembling when its output ended.
    if t.matches('{').count() != t.matches('}').count()
        || t.matches('[').count() != t.matches(']').count()
    {
        return true;
    }
    false
}
/// Whether a line is a phrase the reader never finished writing — an unclosed quote or bracket.
///
/// The measured row (`Also "helping dancers" (Jon`) has **two** quotes and one bracket, so the
/// signal here is the bracket; the quote check catches the variant where the quotation itself was
/// left open. Both are counts of pairing rather than of punctuation, and one exclusion is load
/// bearing: a leading enumerator (`3) kayaking`) is a list marker, not a bracket the reader failed
/// to close, and the previous stage established that a numbered list must survive the scan.
fn looks_like_wrapped_prose(line: &str) -> bool {
    let t = line.trim();
    let opens = t.matches('(').count();
    // An enumerator's own bracket is list structure, not an unclosed one: `3) kayaking` and
    // `1) swimming, 2) hiking (both outdoors)` are answers, and a plain count refuses both.
    let closes = t.matches(')').count().saturating_sub(count_enumerators(t));
    t.matches('"').count() % 2 == 1 || opens != closes
}
/// How many enumerator markers (`3)` — digits at a word boundary, then a bracket) a line carries.
fn count_enumerators(t: &str) -> usize {
    let mut count = 0usize;
    let mut rest = t;
    let mut offset = 0usize;
    while let Some(pos) = rest.find(|c: char| c.is_ascii_digit()) {
        let at = offset + pos;
        let digits_end = rest[pos..]
            .find(|c: char| !c.is_ascii_digit())
            .map(|i| pos + i)
            .unwrap_or(rest.len());
        let after = &rest[digits_end..];
        let boundary = at == 0 || t[..at].chars().last().is_some_and(char::is_whitespace);
        if boundary && after.starts_with(')') {
            count += 1;
        }
        offset += digits_end;
        rest = after;
    }
    count
}
/// Whether a line carries a bare **page reference** such as `from p07` or `(p3)`.
///
/// Measured: `- Feel harmony in music -> from p07` was judged against the gold `to stay true to
/// himself and sound unique`. The citation rule catches `@p` and `.md:`, and this row has
/// neither — the reader had abbreviated the same reference. Narrow: a `p` followed by digits, at a
/// word boundary, with a leading `from `/`(` or a leading `p` so that a word like `p7` inside real
/// prose (`the p7 protein`) is the only thing at risk, and that phrase appears in no gold here.
fn looks_like_page_reference(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let digits_after = |at: usize| at < bytes.len() && bytes[at].is_ascii_digit();
    let mut from = 0usize;
    while let Some(found) = lower[from..].find('p') {
        let at = from + found;
        // `at - 5` is NOT a char boundary in general — `to_ascii_lowercase` keeps multi-byte
        // characters intact, so `&lower[at - 5..at]` panicked on a row whose text held an
        // en-dash (`start byte index 28 is not a char boundary; it is inside '–'`) and took a
        // whole 27-question shard down with it. `ends_with` compares chars, so it cannot
        // split one.
        let preceded_by_from = lower[..at].ends_with("from ");
        let preceded_by_open = at > 0 && matches!(bytes[at - 1], b'(' | b'[' | b'@');
        let at_word_start = at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
        if (preceded_by_from || preceded_by_open) && digits_after(at + 1) && at_word_start {
            return true;
        }
        from = at + 1;
    }
    false
}
/// Remove the reader's `<mem_thinking>` reasoning block, keeping what a user would see.
///
/// The reference prompt asks the model to reason inside these tags and then strips them
/// before judging. Two things made that necessary here as well: the JSON parser was
/// picking up a quoted object from the *reasoning* rather than the answer, and the
/// reasoning text is exactly where the counting and date arithmetic show up — so it
/// inflates a hypothesis score while being invisible to a real user.
///
/// Both tag spellings are handled (`<mem_thinking>` and `[mem_thinking]`), because the
/// reference harness strips both and a model that emits the bracket form would otherwise
/// leak its whole chain of thought into the judged answer.
fn strip_mem_thinking(text: &str) -> String {
    // Opening and closing tags are carried as **pairs**, so a crossed form
    // (`<mem_thinking> ... [/mem_thinking]`) cannot be matched against the wrong close
    // tag — which is exactly what an index-only version of this does.
    const PAIRS: &[(&str, &str)] = &[
        ("<mem_thinking>", "</mem_thinking>"),
        ("[mem_thinking]", "[/mem_thinking]"),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let found = PAIRS
            .iter()
            .filter_map(|(open, close)| rest.find(open).map(|i| (i, *open, *close)))
            .min_by_key(|(i, _, _)| *i);
        let Some((open_at, open_tag, close_tag)) = found else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..open_at]);
        let after_open = &rest[open_at + open_tag.len()..];
        match after_open.find(close_tag) {
            Some(close_at) => rest = &after_open[close_at + close_tag.len()..],
            // An unterminated block means the model was cut off mid-thought: drop the
            // remainder rather than judging a truncated chain of thought as an answer.
            None => break,
        }
    }
    out.trim().to_string()
}
/// The reader prompt, in the reference prompt's shape: date, memories, question, hint.
/// Whether the deterministic date/duration comparison replaces the judge.
///
/// Default **off**, unlike the BEAM instruments, and the reason is comparability rather than
/// caution: every LoCoMo and LongMemEval figure in the ledger was produced with the judge, and
/// silently changing those families' scorer would leave old and new numbers in the same table
/// while measuring different things. BEAM has never been run, so its instruments default on —
/// there is no history to keep comparable.
///
/// When it is on it is strictly better where it applies: the comparison is integer arithmetic
/// (LoCoMo grants ±14 days on a date and 50% on a duration), so it removes judge variance
/// instead of averaging it away, and it cannot be talked into a verdict by a confident answer.
fn e2e_intrinsic_temporal() -> bool {
    std::env::var("MEMNOTH_E2E_INTRINSIC_TEMPORAL")
        .map(|v| v != "0")
        .unwrap_or(false)
}
/// The instant a question was asked, as an epoch, for the as-of and reliance checks.
///
/// Falls back to the run's own clock when the dataset carries no question date, and the fallback is
/// *stated* rather than silent: a family with no dates (LoCoMo) resolves every relative expression
/// against nothing, so a reliance check on it compares against the ingest moment. That is still the
/// right comparison — such a question is asked at the end of the corpus — but it is a different
/// measurement from a dataset that ships dates.
fn e2e_question_time(question_date: &str, now: i64) -> i64 {
    crate::gauntlet::parse_date(question_date).unwrap_or(now)
}
/// Build the fact history FAMA's reliance check needs, from the vault's **as-of** state.
///
/// WHY THE VAULT IS THE TRUTH SOURCE: whether a belief was still held at a given moment is a
/// property of *our* memory, not of the benchmark. The benchmark asks whether the answer rested on
/// something we had already stopped believing, and `entity_at(id, t)` is the as-of query that
/// answers it — the same call a host would make, so this measures the shipped behaviour rather than
/// a harness-only shadow copy of it.
///
/// The **fact id is the name shown in the evidence**, not an internal row id, because that name is
/// what a citation quotes. Keying by row id would make every citation miss and report a forgetting
/// rate of zero — a clean bill of health produced entirely by the harness.
fn fact_history_for_hits(
    engine: &MemoryEngine,
    hits: &[(String, String, String, String)],
    asked_at: i64,
    now: i64,
) -> Vec<crate::gauntlet::FactRecord> {
    use crate::gauntlet::FactRecord;
    let mut out: Vec<FactRecord> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (_, _, name, _) in hits {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(entity) = engine
            .find_entities_by_name(name, now)
            .ok()
            .and_then(|found| found.into_iter().next())
        else {
            continue;
        };
        let mut record = FactRecord::new(name, name, entity.valid_from);
        if entity.valid_from > asked_at {
            // Not yet opened at the question's time. Citing it later is not a stale belief, and
            // `believed_at` already returns false for it, so the reason is what differs here.
            record = record.revoked(asked_at, "not yet valid at the question");
        } else if engine
            .entity_at(entity.id, asked_at)
            .ok()
            .flatten()
            .is_none()
        {
            record = record.revoked(asked_at, "revoked before the question");
        }
        out.push(record);
    }
    out
}
/// Read an external instrument's outcome log: MemoryArena's per-task success records.
///
/// WHY A FILE AND NOT AN IN-PROCESS LOOP: MemoryArena is scored by **running an environment**, and
/// the environment is not the memory system. Its harness executes a task, observes whether the
/// task succeeded and writes that down. A memory engine computing its own success verdict would be
/// grading itself on a task it never ran, so the harness consumes the outcomes and supplies the
/// benchmark's own metric — the same split the official-judge seam already uses for LongMemEval,
/// and for the same reason: the instrument stays external so the number is not self-reported.
///
/// Accepts a JSON array or one object per line. An unknown domain is an **error** rather than a
/// skip, because dropping a domain lowers the suite mean (an unrun domain counts as 0.0) and would
/// silently misreport which domain is failing.
fn arena_outcomes_from_file(path: &str) -> Result<Vec<crate::gauntlet::ArenaOutcome>> {
    use crate::gauntlet::ArenaDomain;
    let raw = std::fs::read_to_string(path)?;
    let trimmed = raw.trim();
    let values: Vec<Value> = if trimmed.starts_with('[') {
        serde_json::from_str::<Value>(trimmed)?
            .as_array()
            .cloned()
            .unwrap_or_default()
    } else {
        trimmed
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect()
    };
    let mut out = Vec::with_capacity(values.len());
    for (i, v) in values.iter().enumerate() {
        let domain_token = v.get("domain").and_then(Value::as_str).unwrap_or_default();
        let Some(domain) = ArenaDomain::ALL
            .iter()
            .copied()
            .find(|d| d.name().eq_ignore_ascii_case(domain_token))
        else {
            anyhow::bail!("arena outcome {i} names unknown domain `{domain_token}`");
        };
        let success = v
            .get("success")
            .and_then(Value::as_bool)
            .context("arena outcome has no boolean `success` field")?;
        out.push(crate::gauntlet::ArenaOutcome {
            task_id: v
                .get("task_id")
                .and_then(crate::gauntlet::scalar_string)
                .unwrap_or_else(|| format!("arena-{i}")),
            domain,
            success,
        });
    }
    Ok(out)
}
/// A numeric environment override, or `default` when unset or unparsable.
fn e2e_env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(default)
}
/// Passages allowed per session in the reader's context.
///
/// Chunked ingest plus a relevance-ordered list is a concentration machine: the top 40
/// passages can easily be 40 slices of two sessions, because a session that shares
/// vocabulary with the question keeps winning. Capping instead spends the remaining slots
/// on *other* sessions, which is what a multi-session question needs.
///
/// Default 4: enough for a question whose two or three evidence sessions each need a
/// couple of adjacent passages (the interval and counting classes), small enough that the
/// forty slots still reach ten or more sessions.
fn e2e_per_session() -> usize {
    std::env::var("MEMNOTH_E2E_PER_SESSION")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(4)
}
fn e2e_per_session_key() -> PerSessionKey {
    match std::env::var("MEMNOTH_E2E_PER_SESSION_KEY")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "session" | "conversation" => PerSessionKey::Session,
        "doc" | "passage" => PerSessionKey::Doc,
        _ => PerSessionKey::Auto,
    }
}
/// Resolve [`PerSessionKey::Auto`] for one group: cap on the passage iff every document in
/// the group belongs to the same session.
///
/// Computed per **group** and from `group.docs`, not from the retrieved hits: the question
/// "is this corpus one-session-per-group?" has one answer per group, and deciding it from
/// the hits would make the cap flip between questions of the same group and turn a window
/// property into a per-question accident.
fn cap_keys_on_passage(key: PerSessionKey, group_sessions: usize) -> bool {
    match key {
        PerSessionKey::Doc => true,
        PerSessionKey::Session => false,
        PerSessionKey::Auto => group_sessions <= 1,
    }
}
/// How many of the group's **most recent** documents are always placed in the window,
/// regardless of what the ranking returned. Zero by default, so every figure recorded before
/// this knob existed stays byte-identical with it in place.
///
/// **Why it exists — the official harness has a tier we do not.** BEAM's own context is a
/// recent *working-memory* tier plus a query-filtered scratchpad; ours was ranking only. That
/// omission is not neutral, it is biased in one direction: a similarity ranking returns the
/// passage whose *wording* matches the question, and for the two classes that ask about the
/// current state of something — `knowledge_update` ("what is my current…") and
/// `contradiction_resolution` ("which is correct?") — the older statement of a pair is as
/// likely to match as the newer one. Those are exactly the classes sitting at 0 of 8. Recency
/// is orthogonal to relevance: a tail of the conversation belongs in the window because it is
/// recent, not because it scored, and no prompt clause can recover material the window never
/// held.
///
/// Documents rather than tokens, because the loaders chunk at a near-constant size and a
/// document count is the unit the official tier is stated in.
fn e2e_recent_docs() -> usize {
    std::env::var("MEMNOTH_E2E_RECENT")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0)
}
/// Whether the **step-reference pin** runs (`MEMNOTH_E2E_PIN`), default **off**.
///
/// **Why it exists — the rival's own diagnosis, ported.** AMA-Agent's `retrieve.py` stage 1b pins the
/// turns a question references by number, and says why in a comment: *"The compressed state memory
/// often disagrees with the raw turn — for point-lookup questions ('at step N, what action…?') the raw
/// turn is authoritative."* Its pinned block is labelled `TRUST THIS OVER STATE MEMORY`. That is a
/// 57.22 % system describing a defect we have too: one of our recorded AMA declines was answered with
/// `0#s20.md#0: step 20 action: right 1 lines, …` — the *evidence row itself* returned as the answer,
/// content hash and all, which is what a reader does when the window is full of near-duplicate
/// extraction output and none of it is the turn the question named.
///
/// Off by default, so every figure recorded before this knob exists stays byte-identical with it in
/// place — the pin changes which passages occupy the top of the window, and a switch that silently
/// reorders evidence would invalidate the ledger.
fn e2e_pin_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_PIN")
        .map(|v| !v.trim().is_empty() && v.trim() != "0")
        .unwrap_or(false)
}
/// Neighbours either side of a pinned step, in document order.
///
/// Two, matching the reference's own radius. A step is not self-contained — the observation of turn 7
/// only means something next to the action that caused it — but the point of pinning is precision, and
/// a radius wide enough to be safe is a radius wide enough to bury the pinned step again.
fn e2e_pin_radius() -> usize {
    std::env::var("MEMNOTH_E2E_PIN_RADIUS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(2)
}
/// Whether evidence is re-sorted chronologically with date headers.
///
/// On by default, and `MEMNOTH_E2E_CHRONO=0` turns it off, because this is the one
/// answer-side change that could plausibly *hurt*: a question whose answer sits at rank 1
/// is helped by relevance order and can only be diluted by chronology. The knob exists so
/// the two orderings are comparable rather than argued about.
fn e2e_chronological() -> bool {
    std::env::var("MEMNOTH_E2E_CHRONO")
        .map(|v| v != "0")
        .unwrap_or(true)
}
/// Whether evidence is assembled from the **verbatim corpus text** rather than from the
/// vault's extraction-derived entity text.
///
/// Default **off**, so every number recorded before this path existed stays comparable —
/// a switch that silently changes what the reader sees would invalidate the ledger.
///
/// Why it exists, in three findings that converged on one mechanism:
///
/// - our `single-session-assistant` class scores **35.7%**, and **every miss is an
///   abstention** — the reader could not find what the assistant had actually said;
/// - MemPalace measured **96.6 R@5 on LongMemEval storing raw text with no extraction at
///   all**, and argues the field over-engineers extraction because it is lossy;
/// - HaluMem's contribution is that hallucinations are *created at the extraction stage*
///   and then propagate to QA.
///
/// So the corpus documents are handed over as they were written (`speaker: text`, with
/// their session date), whole. `MEMNOTH_E2E_VERBATIM=1` turns it on.
fn e2e_verbatim() -> bool {
    std::env::var("MEMNOTH_E2E_VERBATIM")
        .map(|v| v != "0")
        .unwrap_or(false)
}
/// The target the `single-session-assistant` gate is measured against.
///
/// The default is the target this workstream exists to reach: the class is 56 of the
/// official 500, the platform's own memory system scores 100 on it, and ours scored 35.7
/// with every miss an abstention. A gate that merely prints a number is a report; this one
/// returns a verdict so a run can be read as pass or fail without interpretation.
fn e2e_ss_assistant_gate() -> f64 {
    std::env::var("MEMNOTH_E2E_GATE_SS_ASSISTANT")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| (0.0..=100.0).contains(v))
        .unwrap_or(85.0)
}
/// The target the `multi-session` gate is measured against. Default 90.
///
/// This is the class the map stage exists to move: 133 of 500 questions, our weakest at
/// 57.9%, and the one whose failures are *wrong answers* rather than abstentions — i.e. the
/// evidence arrived and was not reasoned over, which is an answer-side defect. Tracking it
/// as a gate rather than only as a row in the table is deliberate: the headline number can
/// rise on the strength of the other four classes while this one stays flat, and that
/// would read as progress toward Tier 3 when it is the opposite.
fn e2e_multi_session_gate() -> f64 {
    std::env::var("MEMNOTH_E2E_GATE_MULTI_SESSION")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| (0.0..=100.0).contains(v))
        .unwrap_or(90.0)
}
/// Whether the map stage runs. Default **on**: unlike `e2e_verbatim` this does not change
/// what text the reader sees, it adds a second view of the same evidence, and the class it
/// targets is the largest single loss on the board. `MEMNOTH_E2E_REDUCE=0` restores the
/// single-pass path so the two are directly comparable.
fn e2e_reduce_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_REDUCE")
        .map(|v| v != "0")
        .unwrap_or(true)
}
/// Sessions to map over, at most. Default 8: past that the extracts themselves reach the
/// reduce call's budget and the marginal session stops adding anything distinct.
fn e2e_reduce_sessions() -> usize {
    std::env::var("MEMNOTH_E2E_REDUCE_SESSIONS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(8)
}
/// Distinct sessions of evidence below which the map stage is skipped. Default 3.
///
/// A question whose evidence is one or two sessions is already fully visible to the
/// one-shot reader; mapping it would spend model calls to restate text the reader can see
/// whole. Three is the smallest count at which the flat budget starts truncating.
fn e2e_reduce_min_sessions() -> usize {
    std::env::var("MEMNOTH_E2E_REDUCE_MIN")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(3)
}
/// Characters of one session handed to its map call. Default 1600 — a session's relevant
/// turns, not its full transcript, because the map call is asked for facts and not for a
/// summary and a longer chunk dilutes what it quotes.
fn e2e_reduce_chars() -> usize {
    std::env::var("MEMNOTH_E2E_REDUCE_CHARS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(1600)
}
/// Whether a map reply carries no evidence, so it is dropped rather than handed to the reduce stage
/// as if it were content.
///
/// The contract's sentinel is the bare word `NONE`, but the reply is free text, so a model that
/// complies in a sentence (`"None of the sessions mention this."`) has its prose accepted as an
/// extract and quoted to the reduce prompt as evidence. This reads the reply's **first token**
/// rather than the whole string, which keeps the sentinel working in every spelling a model returned
/// in `iter10` without discarding a genuine enumeration that merely starts with a common word.
/// Join the map extracts into the reduce prompt's note block, under a character ceiling.
///
/// Returns the block and how many extracts it had to cut short. Extracted into a function so the
/// ceiling's behaviour is testable rather than buried in the worker: the first version **`break`ed** at
/// the first extract that would breach the ceiling, and that one word silently deleted every later
/// session's extract as well. `iter11` measured the cost — 1 006 characters of reply per question
/// reaching the prompt as 309, against a ceiling that was never reached.
///
/// The ceiling is divided into an equal **share per session** rather than filled greedily, and that is
/// the substantive choice in here. The questions this stage exists for are counts: an item in the sixth
/// session counts exactly as much as one in the first, so a block that spends its whole allowance on
/// the first two sessions is worse than useless — it is an undercount with a citation. Greedy filling
/// also had the defect it was meant to fix: an extract trimmed to fill the remaining room leaves none
/// for the sessions after it, so they vanished exactly as they did under the original `break`.
fn join_map_notes(extracts: &[String], cap: usize) -> (String, usize) {
    if cap == 0 || extracts.is_empty() {
        return (String::new(), 0);
    }
    let share = (cap / extracts.len()).max(1);
    let mut joined = String::new();
    let mut used = 0usize;
    let mut truncated = 0usize;
    for extract in extracts {
        let room = cap.saturating_sub(used);
        // The newline has to fit too, so a single character of room is not enough.
        if room <= 1 {
            break;
        }
        let allowance = share.min(room - 1);
        let length = extract.chars().count();
        let take = length.min(allowance);
        if take < length {
            truncated += 1;
        }
        if take == 0 {
            continue;
        }
        joined.extend(extract.chars().take(take));
        joined.push('\n');
        used += take + 1;
    }
    (joined, truncated)
}
/// Whether the deterministic counting pass is on (`MEMNOTH_E2E_TALLY=1`).
///
/// WHY THIS EXISTS, in measurements rather than in principle. `multi-session` is not a comprehension
/// class: **111 of its 133 questions (83.5 %) are "how many" questions**, and 103 have a gold that is
/// a number. Recall is not the loss either — the answer session is inside the retrieval window **96 %**
/// of the time (47/49 and 48/50 on two arms), and 15 of 16 abstentions were holding the evidence when
/// they declined. What is left is the addition: **every** numeric miss on the best arm lands *below*
/// the gold value (3 -> 2, 4 -> 3, 15 -> 1, 140 -> 70, 185 -> 40, 2 500 -> 800). A reader that never
/// over-counts is not miscounting; it is faithfully summing a set that is short, because the map
/// stage, the reduce stage and the reader all see the sessions one at a time and the arithmetic is
/// left to a language model. This pass does the arithmetic in Rust.
///
/// Why it is a reader-side change and nothing else: the map contract, the retrieval arm and the
/// budget are all held fixed, so an arm with the pass on against a control differs in exactly one
/// variable — the appended tally — and the comparison is not confounded by a prompt rewrite. The
/// enumeration contract (`MEMNOTH_E2E_MAP_ENUM`) was falsified twice (wrong 43 -> 53, then 44 -> 47)
/// precisely because it changed what the model was asked to *produce*; this changes only who performs
/// the sum.
fn e2e_tally_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_TALLY")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Whether `word` occurs in `hay` as a whole word. ASCII-only, which is all the question text needs.
fn contains_word(hay: &str, word: &str) -> bool {
    let bytes = hay.as_bytes();
    let mut start = 0usize;
    while let Some(pos) = hay[start..].find(word) {
        let i = start + pos;
        let after = i + word.len();
        let before_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        let after_ok = after >= bytes.len() || !bytes[after].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = i + 1;
    }
    false
}
/// Whether the question asks for a count.
///
/// These are the same four probes the audit used to find that 111 of the 133 multi-session questions
/// are counting questions, so the pass fires on exactly the class it was measured on rather than on a
/// different, hand-picked subset. `total` is matched as a whole word so "totally" does not qualify.
fn is_counting_question(question: &str) -> bool {
    let q = question.to_ascii_lowercase();
    q.contains("how many")
        || q.contains("how much")
        || q.contains("number of")
        || contains_word(&q, "total")
}
/// The map reply's item lines: the map contract is one fact per line, so the number of usable lines is
/// the number of instances that session contributed.
///
/// Session headers are dropped (they are labels, not items), a bare `NONE` is dropped (it is the
/// contract's sentinel for an irrelevant session), and a line needs at least two words to count — a
/// lone word is a heading, not an instance.
fn tally_items(reply: &str) -> Vec<String> {
    reply
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter(|l| !l.starts_with('['))
        .filter(|l| !map_reply_is_empty(l))
        .map(strip_item_bullet)
        .filter(|l| l.chars().any(|c| c.is_alphanumeric()))
        .filter(|l| l.split_whitespace().count() >= 2)
        .collect()
}
fn tally_tokens(item: &str) -> std::collections::BTreeSet<String> {
    item.to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() > 1)
        .filter(|w| !TALLY_STOPWORDS.contains(w))
        .map(str::to_string)
        .collect()
}
/// Collapse item lines that are the same instance described twice.
///
/// Two sessions of a multi-session question can both mention the same object, and the raw line count
/// would then exceed the answer. Two lines are one instance when the smaller token set is at least
/// 80 % contained in the larger (the same object reworded) or the sets overlap by at least 60 % of
/// their union. A line with no distinctive tokens cannot be collapsed at all, so it is kept rather
/// than silently merged into an unrelated item.
fn tally_distinct(items: &[String]) -> usize {
    let mut kept: Vec<std::collections::BTreeSet<String>> = Vec::new();
    for item in items {
        let toks = tally_tokens(item);
        if toks.is_empty() {
            continue;
        }
        let duplicate = kept.iter().any(|k| {
            let inter = k.intersection(&toks).count() as f64;
            if inter == 0.0 {
                return false;
            }
            let union = k.union(&toks).count() as f64;
            let smaller = k.len().min(toks.len()) as f64;
            inter / smaller >= 0.8 || inter / union >= 0.6
        });
        if !duplicate {
            kept.push(toks);
        }
    }
    kept.len()
}
/// The block appended to the reader prompt: the addition, already done.
///
/// `per_session` is `(label, reply)` for every session whose map call returned usable text, in the
/// order the context already has. Returns `None` when nothing was counted, so a question whose map
/// stage said nothing is left byte-identical to a run without the pass.
///
/// Counted from `per_session` rather than from the joined notes on purpose: the note block is capped
/// and the cap trims it, so a tally taken after the join would inherit the very shortfall it exists
/// to remove. The tally is the true count over everything the map said; the block below it is what
/// fitted in the prompt.
fn e2e_tally_block(per_session: &[(String, String)]) -> Option<(String, usize, usize)> {
    if per_session.is_empty() {
        return None;
    }
    let mut lines: Vec<(String, usize)> = Vec::with_capacity(per_session.len());
    let mut all: Vec<String> = Vec::new();
    for (label, reply) in per_session {
        let items = tally_items(reply);
        lines.push((label.clone(), items.len()));
        all.extend(items);
    }
    let raw: usize = lines.iter().map(|(_, n)| *n).sum();
    if raw == 0 {
        return None;
    }
    let distinct = tally_distinct(&all);
    let mut block = String::with_capacity(256);
    block.push_str(
        "Deterministic tally \u{2014} counted in code from the extract lines above (the map contract is \
         one fact per line). The addition is already done: do not re-count, and do not sum the \
         sessions yourself.\n",
    );
    for (label, n) in &lines {
        block.push_str(&format!("  session {label}: {n}\n"));
    }
    block.push_str(&format!(
        "  line total: {raw}   distinct items once repeats are collapsed: {distinct}\n"
    ));
    block.push_str(&format!(
        "For a \"how many\" question, answer with {distinct} unless the memories below plainly \
         contradict the extracts.\n"
    ));
    Some((block, raw, distinct))
}
/// The map stage's final note block: the capped extracts, then the counting pass's tally if it ran.
///
/// Pulled out of the worker so the "an empty map stage leaves the reader prompt unchanged" property is
/// a function rather than a branch: with no tally this returns `joined` untouched, so a run with the
/// pass off produces a byte-identical prompt to one recorded before it existed.
fn merged_notes(joined: String, tally: Option<String>) -> String {
    match tally {
        Some(t) if !t.trim().is_empty() => {
            if joined.trim().is_empty() {
                t
            } else {
                format!("{joined}\n{t}")
            }
        }
        _ => joined,
    }
}
