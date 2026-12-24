/// Resolve an OpenAI-compatible chat-completions URL from a base URL or a full endpoint path.
///
/// Split from the environment read so the rule is testable without setting one: a test that mutates
/// the environment races the rest of the harness for it, which is why every other mode gate in this
/// file is either injected or reads defaults only.
///
/// Both spellings are in the wild, so both are accepted: a root (`.../v1`) gets the path appended, and
/// a full `.../chat/completions` is left alone rather than becoming `.../chat/completions/chat/
/// completions`. A trailing slash is normalised so the join cannot produce a doubled slash.
fn normalise_base_url(raw: Option<&str>) -> String {
    let raw = raw
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("https://api.kilo.ai/api/gateway/v1");
    if raw.ends_with("/chat/completions") {
        raw.to_string()
    } else {
        format!("{}/chat/completions", raw.trim_end_matches('/'))
    }
}
/// The endpoint every reader, judge and map call is sent to (`MEMNOTH_E2E_BASE_URL`).
///
/// Default: the Kilo gateway, so a run with no configuration is comparable with every figure already
/// recorded. The knob exists because this was a **hardcoded literal**, and that is why the free-tier
/// providers are unreachable from here: no value of `MEMNOTH_E2E_MODEL` can select a model the
/// configured provider does not host. Pointing it at an OpenAI-compatible endpoint — Google AI Studio,
/// Groq, Cerebras, GitHub Models, NVIDIA NIM, a local server — is the whole reason it is configurable.
fn e2e_base_url() -> String {
    normalise_base_url(std::env::var("MEMNOTH_E2E_BASE_URL").ok().as_deref())
}
/// Call the configured chat model with a strict JSON contract. Shells out to
/// `curl` (the repo's precedent for provider HTTP in tests — see the embeddings
/// fallback) because `memnoth-mcp` carries no HTTP dependency.
///
/// The default-model entry point, kept beside the parameterised one so a test can
/// pin a model without repeating `E2E_MODEL` at the call site.
#[allow(dead_code)]
fn kilo_chat(api_key: &str, system: &str, user: &str) -> Result<String> {
    kilo_chat_with(api_key, E2E_MODEL, system, user)
}
/// One kilo completion at an explicit token budget. Errors carry the *reason*.
///
/// The reader is a reasoning-style model: it can spend a long time thinking before it
/// emits anything, so a truncated response arrives as `finish_reason=length` with
/// `content=null` and a page of scratch work. Naming that here is what lets the caller
/// treat it as a budget problem (retry bigger) instead of a memory failure (score it).
/// Observed on LoCoMo's enumerated questions: 14,535 characters of reasoning consumed
/// the entire 4096-token budget before a single word of answer.
/// A content-addressed cache of **successful** completions, keyed by (model, system, user,
/// max_tokens).
///
/// WHY: this lane is network-bound — the wall clock is the provider's queue, not our CPU — so the
/// only thing that makes a re-run cheap is not asking the same question twice. An 80-question BEAM
/// screen is 80 reader calls plus one judge call per rubric item, at a measured 15-110 s per
/// question. Re-running an arm after a change that does **not** touch a prompt (a scoring rule, a
/// clause that fires only on another class, a new report field) currently pays that queue time
/// again for an answer already known. The judge is the larger half: across arms, the same
/// (gold, hypothesis) pairs recur, and a judge call is one YES/NO whose answer cannot have changed.
///
/// Errors are **never** cached. Storing a rate limit, an empty completion or a truncated one as an
/// answer would turn a transient provider failure into a permanent, invisible one — the run would
/// keep reporting a score for a reason that no longer exists. Only `Ok` text is written.
///
/// Disabled unless `MEMNOTH_E2E_CACHE` names a file, so every number already in the ledger stays
/// reproducible by leaving the variable unset; `MEMNOTH_E2E_CACHE=off` is also accepted as off.
/// One file shared by an arm's shards is deliberate — the judge calls are the ones worth sharing —
/// and a torn final line from a killed process is skipped on load rather than fatal.
fn cache_file() -> Option<std::path::PathBuf> {
    // **Repetition is a measurement, not a repeat.** `votes` and `judge_runs` re-ask the *identical*
    // prompt at temperature 0 on purpose: the point is to see whether the answer is stable, and the
    // report publishes the spread (`sigma_pp`, judge self-agreement). Serving the second and third
    // calls from the cache would make every repeat unanimous and turn that spread into a fabricated
    // zero — a cached run reporting perfect stability for an answer nobody asked twice. So a run that
    // declares repeats runs uncached, and says so through `llm_cache: "off"`.
    let repeats = |k: &str| {
        std::env::var(k)
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(1)
            > 1
    };
    if repeats("MEMNOTH_E2E_VOTES") || repeats("MEMNOTH_E2E_JUDGE_RUNS") {
        return None;
    }
    std::env::var("MEMNOTH_E2E_CACHE")
        .ok()
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("off"))
        .map(std::path::PathBuf::from)
}
/// Length-prefixed, so a shift of a byte between two fields cannot collide two different prompts
/// onto one key — the failure mode of a cache key that hashes a concatenation.
fn cache_key(model: &str, system: &str, user: &str, max_tokens: u32) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for part in [model, system, user] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.update(max_tokens.to_le_bytes());
    format!("{:x}", h.finalize())
}
fn cache_map() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    use std::sync::OnceLock;
    static MAP: OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
        OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = std::collections::HashMap::new();
        if let Some(p) = cache_file() {
            if let Ok(text) = std::fs::read_to_string(&p) {
                for line in text.lines() {
                    let Ok(v) = serde_json::from_str::<Value>(line) else {
                        continue;
                    };
                    if let (Some(k), Some(v)) = (v["k"].as_str(), v["v"].as_str()) {
                        m.insert(k.to_string(), v.to_string());
                    }
                }
            }
            eprintln!(
                "memnoth e2e: llm cache — {} entry(s) loaded from {}",
                m.len(),
                p.display()
            );
        }
        std::sync::Mutex::new(m)
    })
}
fn cache_get(key: &str) -> Option<String> {
    cache_map().lock().ok()?.get(key).cloned()
}
fn cache_put(key: &str, text: &str) {
    let Some(path) = cache_file() else { return };
    if let Ok(mut m) = cache_map().lock() {
        m.insert(key.to_string(), text.to_string());
    }
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{}", json!({"k": key, "v": text}));
    }
}
/// The cached layer over [`kilo_chat_once`], which is the single choke point for the reader and the
/// judge alike — so one insertion point covers every completion the harness makes.
fn kilo_chat_cached(
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
    timeout_s: u32,
) -> Result<String> {
    let key = cache_key(model, system, user, max_tokens);
    if cache_file().is_some() {
        if let Some(hit) = cache_get(&key) {
            E2E_CACHE_HITS.fetch_add(1, Ordering::SeqCst);
            return Ok(hit);
        }
        E2E_CACHE_MISSES.fetch_add(1, Ordering::SeqCst);
    }
    let text = kilo_chat_once(api_key, model, system, user, max_tokens, timeout_s)?;
    cache_put(&key, &text);
    Ok(text)
}
fn kilo_chat_once(
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    max_tokens: u32,
    timeout_s: u32,
) -> Result<String> {
    let body = json!({
        "model": model,
        "temperature": 0,
        "max_tokens": max_tokens,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": user}
        ]
    });
    let stdout = curl_post_json(
        &e2e_base_url(),
        &[
            "Content-Type: application/json".to_string(),
            format!("Authorization: Bearer {api_key}"),
        ],
        &body,
        timeout_s,
    )?;
    let v: Value =
        serde_json::from_str(stdout.trim()).with_context(|| "kilo chat response was not JSON")?;
    let text = v["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if text.trim().is_empty() {
        // A response with no `choices` at all is not a completion — it is the gateway
        // refusing (rate limit, quota, upstream error). Observed on a 100-question LoCoMo
        // run as 25 "no content (finish_reason=unknown, reasoning_chars=0, max_tokens=4096)"
        // calls, which were recorded as abstentions the memory did not cause. Named here
        // so the caller can retry it as a transport problem.
        if v["choices"]
            .as_array()
            .map(|c| c.is_empty())
            .unwrap_or(true)
        {
            let reason = v["error"]["message"]
                .as_str()
                .or_else(|| v["error"].as_str())
                .or_else(|| v["message"].as_str())
                .unwrap_or("no choices and no error message");
            anyhow::bail!(
                "kilo chat rejected the request: {}",
                reason.chars().take(200).collect::<String>()
            );
        }
        let finish = v["choices"][0]["finish_reason"]
            .as_str()
            .unwrap_or("unknown");
        let reasoning_chars = v["choices"][0]["message"]["reasoning"]
            .as_str()
            .map(str::len)
            .unwrap_or(0);
        anyhow::bail!(
            "kilo chat returned no content (finish_reason={finish}, reasoning_chars={reasoning_chars}, max_tokens={max_tokens})"
        );
    }
    Ok(text)
}
/// Round-robin across several kilo keys so one process is not limited by one key's rate.
///
/// WHY: the E2E lane is network-bound — the wall clock is the provider's queue, not our
/// CPU — so the only lever that shortens a run is more concurrent requests that the
/// provider will actually accept. `MEMNOTH_E2E_KEYS` adds extra keys (comma-separated,
/// primary key first) and calls rotate through them; a run with two keys halves the
/// pressure on either one instead of stalling on the busiest.
fn rotate_api_key(primary: &str) -> String {
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    static CURSOR: AtomicUsize = AtomicUsize::new(0);
    let extra: Vec<String> = std::env::var("MEMNOTH_E2E_KEYS")
        .ok()
        .map(|v| {
            v.split(',')
                .map(|k| k.trim().to_string())
                .filter(|k| !k.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if extra.is_empty() {
        return primary.to_string();
    }
    let slots = extra.len() + 1;
    let pick = CURSOR.fetch_add(1, AtomicOrdering::SeqCst) % slots;
    if pick == 0 {
        primary.to_string()
    } else {
        extra[pick - 1].clone()
    }
}
fn kilo_chat_with(api_key: &str, model: &str, system: &str, user: &str) -> Result<String> {
    let base: u32 = e2e_reader_budget();
    let ceiling: u32 = std::env::var("MEMNOTH_E2E_READER_MAX")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n >= base)
        .unwrap_or(16384);
    kilo_chat_ladder(api_key, model, system, user, base, ceiling)
}
/// Tokens the judge may spend on one verdict.
///
/// WHY THE JUDGE NEEDS ITS OWN ALLOWANCE, and why this is a *scoring* fix rather than a modelling
/// one: `kilo_chat_with` gave every call the **reader's** budget, which is sized for an answer — 600
/// on LoCoMo, 4096 on AMA — while the judge emits one word through a reasoning model. A reasoning
/// model spends the allowance on hidden reasoning before it emits anything, so a tight budget comes
/// back as an empty completion. The harness read that as an *unreadable verdict*, and an unreadable
/// verdict is scored as a **miss**, so the instrument's silence was being reported as the memory's
/// failure. Measured unreadable rates: AMA 12-17%, LME 2-6%, LoCoMo 2.5-4.3%, BEAM 0 (rubric path).
///
/// 2048 rather than the reader's value: a verdict is one boolean, and the headroom exists only so
/// hidden reasoning cannot consume the whole allowance before the JSON is written.
fn e2e_judge_tokens() -> u32 {
    std::env::var("MEMNOTH_E2E_JUDGE_TOKENS")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(2048)
}
/// The judge's ladder: same retry behaviour as the reader, its own starting allowance and ceiling.
fn kilo_chat_judge(api_key: &str, model: &str, system: &str, user: &str) -> Result<String> {
    let base = e2e_judge_tokens();
    let ceiling = std::env::var("MEMNOTH_E2E_JUDGE_MAX")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n >= base)
        .unwrap_or_else(|| base.saturating_mul(4).max(8192));
    kilo_chat_ladder(api_key, model, system, user, base, ceiling)
}
/// The retry ladder, shared by the reader and the judge so neither can drift from the other's
/// behaviour on truncation, refusals and runaway reasoning.
fn kilo_chat_ladder(
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    base: u32,
    ceiling: u32,
) -> Result<String> {
    let mut budget = base;
    let mut last_error: Option<anyhow::Error> = None;
    // **Per-question wall-clock ceiling.** Each attempt may itself take up to its timeout, and the
    // retry ladder therefore bounds a single question at ~7 minutes — which was observed holding an
    // entire 91-question run open on its last question while every other worker sat idle. A question
    // that cannot be answered within this budget is recorded as a *reader error* (never as an
    // abstention the memory earned), and the run moves on. Bounded runs are a correctness property
    // here: an unbounded one cannot be scheduled, and its tail is what makes results arrive late or
    // not at all.
    let deadline_ms: u64 = std::env::var("MEMNOTH_E2E_QUESTION_DEADLINE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(240_000);
    let question_started = Instant::now();
    // 4 attempts, mixing two failure kinds: a truncation earns a bigger budget, a refusal
    // (rate limit / quota / overload) earns a short backoff at the same budget. Both are
    // reader-side. A genuinely broken call still fails loudly after the bound.
    for attempt in 0..4 {
        if attempt > 0 && question_started.elapsed().as_millis() as u64 > deadline_ms {
            break;
        }
        // A bigger budget also needs a longer leash: the timeout is a reader failure
        // if it fires, and 90 s was sized for a 4096-token answer.
        let timeout_s = 90 + attempt * 45;
        match kilo_chat_cached(api_key, model, system, user, budget, timeout_s) {
            Ok(text) => return Ok(text),
            Err(e) => {
                let message = e.to_string();
                let truncated = message.contains("finish_reason=length");
                // A **runaway** truncation is a different failure from a merely tight budget.
                // Observed: 56,556 characters of scratch work on a single LongMemEval question,
                // where doubling the budget makes the loop *longer*, not wiser — six workers sat
                // on it and the run stopped making progress at all. So a truncation whose
                // reasoning already dwarfs any plausible answer is retried at the *base* budget
                // (a fresh, shorter attempt) instead of an even larger one.
                let runaway = message.contains("reasoning_chars=")
                    && message
                        .split("reasoning_chars=")
                        .nth(1)
                        .and_then(|rest| rest.split([',', ')']).next())
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .map(|n| n > 20_000)
                        .unwrap_or(false);
                let refused = message.contains("rejected the request")
                    || message.contains("rate")
                    || message.contains("429")
                    || message.contains("quota")
                    || message.contains("overloaded")
                    || message.contains("timed out")
                    || message.contains("curl http status");
                last_error = Some(e);
                if runaway {
                    budget = base;
                } else if truncated && budget < ceiling {
                    budget = (budget * 2).min(ceiling);
                } else if !truncated && !refused {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(
                    1500 * (attempt as u64 + 1),
                ));
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("kilo chat failed with no error recorded")))
}
/// The Gemini model used for the second judge (see [`E2E_JUDGE2_MODEL`]).
fn e2e_judge2_model() -> String {
    std::env::var("MEMNOTH_E2E_JUDGE2_MODEL")
        .ok()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| E2E_JUDGE2_MODEL.to_string())
}
/// Whether the end-of-run miss listing prints. Default on, `MEMNOTH_E2E_FAILURES=0` off,
/// any other value read as the number of rows to show.
fn e2e_failures_enabled() -> bool {
    !matches!(
        std::env::var("MEMNOTH_E2E_FAILURES")
            .unwrap_or_default()
            .trim(),
        "0" | "false" | "off" | "no"
    )
}
/// Clip to `max` characters on a character boundary. Byte slicing a model reply panics on the
/// first multi-byte character, which is a diagnostic line taking down the run it was meant to
/// explain.
fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}
/// Whether the second (cross-family) judge runs. Default on; `MEMNOTH_E2E_JUDGE2=0` off.
///
/// Off is the correct setting whenever the *reader* is Gemini: the cross-check would be
/// same-family, and on a free tier every cross-check call is a reader call not spent.
fn e2e_judge2_enabled() -> bool {
    match std::env::var("MEMNOTH_E2E_JUDGE2").ok() {
        Some(v) => !matches!(v.trim(), "0" | "false" | "off" | "no"),
        None => true,
    }
}
/// One sentence telling the reader which order its memories are in. Appended to whichever
/// answer contract runs, so the instruction and the assembly can never drift apart.
fn e2e_order_clause(family: &str) -> &'static str {
    if family == "locomo" {
        ""
    } else if e2e_newest_first() {
        "\n\nORDER: the memories are listed NEWEST FIRST, grouped under \
--- date --- headings, each labelled [n]. For a question about a value that changed over \
time, the first memory that answers it is the current one."
    } else {
        "\n\nORDER: the memories are listed OLDEST FIRST, grouped under \
--- date --- headings, each labelled [n]. For a question about a value that changed over \
time, the last memory that answers it is the current one."
    }
}
/// The reader, overridable so the **official protocol** can be run with the same
/// class of model a rival used.
///
/// The default stays the fast free model, because the inner loop has to stay cheap.
/// But an E2E number is a statement about a *pipeline*, and the pipeline includes the
/// reader: publishing 95% from a small free model and calling it a system result would
/// be measuring the model, not the memory. `MEMNOTH_E2E_MODEL` selects the reader and
/// the header prints whichever one ran, so the two are never confused.
fn e2e_model() -> String {
    std::env::var("MEMNOTH_E2E_MODEL")
        .ok()
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| E2E_MODEL.to_string())
}
/// The Gemini reader **pool**: `MEMNOTH_E2E_MODELS_GEMINI` accepts a comma-separated list.
///
/// WHY A POOL AND NOT ONE MODEL. A free-tier key's quota is enforced **per model**, not per
/// account — verified on this key: `gemini-3.5-flash` returned 429 *exceeded your current
/// quota* while `gemini-3.5-flash-lite`, `gemini-3.6-flash` and `gemini-3.1-flash-lite` all
/// answered 200 in the same minute. So a single-model run is capped by the smallest of four
/// independent budgets, while a pool spreads the same questions across all four. That is the
/// difference between measuring a frontier reader on 20 questions and measuring it on the
/// published 500.
///
/// It is also a *quality* mechanism, not only a quota one: the pool is voted on by majority
/// exactly like the kilo fleet, and the reference reader measurements show flash-class models
/// of similar strength fail on different questions.
fn e2e_gemini_models() -> Vec<String> {
    let raw = std::env::var("MEMNOTH_E2E_MODELS_GEMINI")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(e2e_reader_model_gemini);
    let listed: Vec<String> = raw
        .split(',')
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .collect();
    if listed.is_empty() {
        vec![e2e_reader_model_gemini()]
    } else {
        listed
    }
}
/// The reader fleet: `MEMNOTH_E2E_MODEL` accepts a comma-separated list.
///
/// WHY MORE THAN ONE: two readers of similar overall quality fail on *different* questions,
/// so pooling their answers and taking the majority is worth more than any single model's
/// edge — measured here as ling-3.0-flash 92% and nemotron-3-ultra-550b 85% alone, with a
/// majority vote over the pooled answers scoring higher than either. It is the same
/// self-consistency argument as repeated sampling, extended across models instead of across
/// temperature, and it is disclosed in the report as `reader_models`.
fn e2e_models() -> Vec<String> {
    let listed: Vec<String> = e2e_model()
        .split(',')
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty())
        .collect();
    if listed.is_empty() {
        vec![E2E_MODEL.to_string()]
    } else {
        listed
    }
}
/// The judge's user prompt, optionally carrying the retrieved evidence.
///
/// Without evidence the judge can only compare two strings, so an answer that is *better*
/// than the gold answer — more specific, or correct against the memory when the gold answer
/// is oversimplified — is scored wrong. With evidence the reference instruction applies, and
/// it has a direction on purpose: evidence may only **accept**, never reject more strictly.
/// Letting it reject would turn the judge into a second retrieval grader and make a
/// retrieval miss and a wrong answer indistinguishable in the score.
///
/// The evidence is truncated hard. The judge needs enough to corroborate a claim, not the
/// whole window, and an unbounded block would make the judge's cost scale with the answer
/// stage's budget.
fn e2e_judge_prompt(question: &str, gold: &str, candidate: &str, evidence: Option<&str>) -> String {
    match evidence {
        None => format!(
            "Gold answer: {gold}\nCandidate answer: {candidate}{E2E_EQUIVALENT_DENOTATION_CLAUSE}"
        ),
        Some(context) => {
            let shown: String = context.chars().take(8_000).collect();
            format!(
                "Question: {question}\nGold answer: {gold}\nCandidate answer: {candidate}\n\n\
                 Evidence the system retrieved:\n{shown}\n\n\
                 If the evidence supports the candidate answer, it is CORRECT even when it \
                 differs from the gold answer — the gold answer may be oversimplified or \
                 outdated. Use the evidence only to ACCEPT an answer, never to reject one \
                 more strictly.{E2E_EQUIVALENT_DENOTATION_CLAUSE}"
            )
        }
    }
}
/// Pull the answer out of whatever the reader returned.
///
/// The reference harness strips the reasoning block and then takes the text **after the
/// last `ANSWER:` marker**, tolerating prose, a fenced block or a bare final line. This
/// lane required a JSON object and treated anything else as an abstention — so a reader
/// that had the right answer in plain words was scored as having no answer at all. Every
/// such case was recorded as a memory failure, which is the same one-directional
/// under-count the judge contract had.
///
/// The order is deliberate: JSON first (still the contract we ask for), then `ANSWER:`,
/// then a fenced block, then the last *answer-shaped* line. There is no longer a path that
/// returns a line the scan refused, because the old last resort did exactly that: a run
/// whose every line was a bullet, a label or a source citation was judged on that fragment,
/// which manufactures a wrong answer where the run had actually declined to answer. A text
/// with no answer-shaped line is an **abstention** — and that is worth more than it looks:
/// `None` here routes the question into the harness's attempt-before-abstaining retry, so a
/// reader that planned out loud gets a second call instead of being judged on its plan.
fn extract_answer(text: &str) -> Option<String> {
    let visible = strip_mem_thinking(text);
    if visible.trim().is_empty() {
        return None;
    }
    if let Some(v) = parse_model_json(&visible)
        && let Some(found) = v.get("found").and_then(Value::as_bool)
    {
        let said = v
            .get("answer")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if found
            && !said.is_empty()
            && !looks_like_refusal_answer(said)
            && !looks_like_reasoning_not_answer(said)
        {
            return Some(said.to_string());
        }
        // An explicit `found: false` — or an answer that is a refusal in disguise
        // (`{"answer": "None", "found": true}` was a real judged row) — is an
        // abstention and is honoured as one. The tolerant fallbacks below are for
        // *unparsed* output, not for a model that declined.
        //
        // The same is now true of the envelope carrying **reasoning**: this branch is
        // where almost every answer arrives (the reader is asked for exactly this JSON),
        // so a shape check that lived only in the line scanner below was dead code for
        // the run it was written for. It still returns here rather than falling through —
        // the fallbacks scan for an answer-shaped *line*, and the whole JSON document is
        // one line, so falling through would hand the judge `{"answer": "…", …}` itself.
        return None;
        // JSON that is not the answer envelope (a score, a rubric) is not an answer.
    }
    for marker in ["ANSWER:", "Answer:"] {
        if let Some((_, tail)) = visible.rsplit_once(marker) {
            let said = tail.trim().trim_matches('"').trim();
            if !said.is_empty() && !looks_like_refusal_answer(said) {
                return Some(said.chars().take(400).collect());
            }
        }
    }
    if let Some(start) = visible.find("```") {
        let rest = &visible[start + 3..];
        let body = rest.split("```").next().unwrap_or("");
        let body = body.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        let body = body.trim();
        if !body.is_empty() && !looks_like_refusal_answer(body) {
            return Some(body.chars().take(400).collect());
        }
    }
    // Last resort: the last line that *looks like an answer*, not simply the last line.
    //
    // Measured reason. On a 276-question judged run the four most damaging hypotheses were
    // `- using`, `Answer:`, `- Friend` and `- Also from same session: Andrew: "Yup! …` —
    // all four are the fallback above taking a fragment of the reader's prose. They are
    // not memory failures and they are not abstentions: they are the parser scoring its
    // own brittle rule. Scanning backwards for the last *answer-shaped* line keeps the
    // tolerant behaviour (a plain final line is still used) while refusing list bullets,
    // trailing labels and file references that a reader emits mid-reasoning.
    // Whether the model's whole output is one line changes what a line *is*.
    //
    // One line is a quotation: the reader answered with the fact it found, and a speaker
    // prefix or a plan-shaped opener is part of how it said it (`Andrew: That looks
    // delicious! A` is a bad answer, but it *is* the answer this reader chose). Several
    // lines is a transcript of the reader thinking, and a turn or a plan inside that
    // transcript is the parser scraping prose rather than reading an answer.
    let lone_output = visible.lines().filter(|l| !l.trim().is_empty()).count() <= 1;
    let refused = |line: &str| {
        // A refusal is refused unconditionally — one line or twenty, `None` was never an
        // answer, and skipping it lets the scan reach the real answer above it (measured:
        // `The dog is called Coco.` followed by a bare `None` line).
        looks_like_refusal_answer(line)
            || looks_like_answer_fragment(line)
            || (!lone_output && looks_like_scraped_prose(line))
            // **Anything that opens with `{` is the contract's own output, and the contract's own
            // output was already given its chance above**: `parse_model_json` refused it, or it
            // parsed and was not the envelope. Accepting it here scores the harness's own format as
            // the answer — the comment above the fallback has said this was impossible since the
            // branch was written; it was not, and `{"answer": "…` is how it was observed.
            || line.trim_start().starts_with('{')
    };
    visible
        .lines()
        .rev()
        .map(|l| l.trim().trim_matches('"').trim())
        // **A truncated envelope is salvaged before it is refused.** A completion that opens with
        // `{"answer": "…` and does not parse hit the token ceiling *inside* the JSON it was asked
        // to emit, so the last-resort scan would otherwise accept the envelope itself as the answer.
        // Measured on BEAM's first screen: `1M_4_q1_information_extraction` was judged on the
        // literal string `{"answer": "Use MyDataset to load images and their associated
        // descriptions, feed via PyTorch DataLoader (batch`. The text inside is a real, partial
        // answer — refusing the row would manufacture an abstention where the reader did answer —
        // so the value is taken and the syntax dropped.
        .map(|l| salvage_truncated_envelope(l).unwrap_or_else(|| l.to_string()))
        .find(|l| !l.is_empty() && !refused(l))
        .map(|l| l.chars().take(400).collect::<String>())
        .filter(|a| !a.is_empty())
        // An answer-shaped refusal is a refusal. It reaches the retry path instead of the
        // judge, which is the whole difference between "declined" and "answered wrong".
        .filter(|a| !looks_like_refusal_answer(a))
}
/// Whether an extracted answer is a **refusal wearing an answer's clothes**.
///
/// Measured: `conv-42-q14` was judged on the literal string `None` while the gold was `Jo`.
/// A model that writes `None`, `N/A` or `not specified` has declined, and the difference
/// from a wrong answer is not cosmetic here — the refusal path **retries the reader with the
/// evidence re-offered**, where a wrong answer is final.
///
/// Deliberately narrow. A bare `no` is *not* on the list: a yes/no question's correct answer
/// can be `No`, and this set has one. The phrase checks are refusal *sentences* rather than
/// prefixes, so "No, he did not" and "Noah" survive while "The information is not present
/// in memory" does not.
fn looks_like_refusal_answer(text: &str) -> bool {
    let t = text
        .trim()
        .trim_matches(['.', '!', '"', '\''])
        .trim()
        .to_ascii_lowercase();
    if t.is_empty() {
        return true;
    }
    const BARE: &[&str] = &[
        "none",
        "n/a",
        "na",
        "null",
        "nil",
        "unknown",
        "nothing",
        "unclear",
        "not mentioned",
        "not specified",
        "not stated",
        "not available",
        "not applicable",
        "no information",
        "no answer",
        "cannot determine",
        "can't determine",
        "insufficient information",
        "not enough information",
    ];
    const PHRASES: &[&str] = &[
        "not present in memory",
        "information is not available",
        "no information about",
        "cannot determine from",
        "not mentioned in the",
        "no mention of",
    ];
    // The sentence form — `Not specified in the memories.` — with a length guard, because
    // a *long* text that opens with a refusal marker is usually a real answer explaining
    // what was absent. The openers are also specific rather than a bare `not `: one gold
    // answer in this very set is `Not being able to find pet friendly spots.`, and a
    // prefix rule on `not ` would throw it away.
    const OPENERS: &[&str] = &[
        "not mentioned",
        "not specified",
        "not stated",
        "not available",
        "not applicable",
        "no information",
        "cannot determine",
        "can't determine",
        "insufficient information",
        "not enough information",
        "no answer",
        "nothing about",
    ];
    BARE.contains(&t.as_str())
        || (t.split_whitespace().count() <= 10 && OPENERS.iter().any(|p| t.starts_with(p)))
        || PHRASES.iter().any(|p| t.contains(p))
}
/// Whether a line is clearly *not* an answer, from the shapes a reasoning reader emits.
///
/// Every rule here comes from a hypothesis this lane actually scored wrong: bullets
/// (`- using`, `- Friend`), a trailing label (`Answer:` with nothing after it), a source
/// reference (`conv-44-s11@p1.md: Session at …`), and hedge/lead-in prose that ends in a
/// colon. The function is deliberately *narrow*: it may only reject a line that carries no
/// answer-shaped content, because a false rejection converts a real answer into an
/// abstention, and abstentions are the one error this lane must never manufacture.
fn looks_like_answer_fragment(line: &str) -> bool {
    let t = line.trim().trim_start_matches(['-', '*', '•']).trim();
    if t.is_empty() {
        return true;
    }
    // A bullet marker plus a sentence fragment, or a bare label left behind by a marker
    // that matched with an empty tail.
    if line.trim_start().starts_with(['-', '*', '•']) && t.split_whitespace().count() <= 2 {
        return true;
    }
    // **A bullet leader with a short phrase and no list in it.** The measured row is
    // `- with a fellow volunteer` (gold `homeless shelter, gym, church`) — a subordinate clause the
    // reader wrapped, not an answer. The two-word rule above misses it and the previous stage left the
    // test asserting it must be refused without a rule that does so, which is how it was found: the
    // test failed on first run. The comma exemption is load bearing — a real bulleted list answer
    // (`- hiking, swimming`) has one — and the word budget keeps the rule off prose that merely
    // begins with a dash.
    if line.trim_start().starts_with(['-', '*', '•'])
        && !t.contains(',')
        && t.split_whitespace().count() <= 6
    {
        return true;
    }
    // A bullet cut off mid-phrase is a wrap of the reader's prose, not a line it chose to
    // answer with. Two measured rows make the rule: `- Motivation (maybe motivation`
    // (unbalanced paren) and `- Sam: "Sam: That looks great! Where did you get the idea
    // for` (unbalanced quote). A complete answer balances its own delimiters, so this only
    // fires on a phrase that was still being written when the line ended.
    if line.trim_start().starts_with(['-', '*', '•']) && has_unpaired_delimiters(t) {
        return true;
    }
    if t.ends_with(':') {
        return true;
    }
    // Ordered-list markers and markdown headings are structure, not content.
    if t.starts_with('#') {
        return true;
    }
    // An **ordered-list marker** (`1.`) is structure; a bare numeral is an answer. The
    // distinction is the trailing dot, and getting it wrong either way costs a question:
    // the gold for one LoCoMo question is literally `2020`, and for another it is `three`.
    let marker: String = t
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if marker.ends_with('.') && t[marker.len()..].trim_start().is_empty() {
        return true;
    }
    // A source quote such as `conv-44-s11@p1.md: Session at 9:48 am …` — the reader is
    // citing where it looked, not answering. The `@p` marker alone is enough: the
    // `Sam asked about watercolor painting (s01@p7). Evan responded: …` row carries a
    // page reference without a filename, and requiring both let it through.
    if t.contains("@p") || t.contains(".md:") || looks_like_session_reference(t) {
        return true;
    }
    if looks_like_evidence_echo(t) {
        return true;
    }
    // Finally: a line with almost no letters **and** no digit carries no answer — the rule
    // exists to catch a bare `...` or a stray bullet remnant. Digits count as content, so
    // `2020` and `1` stay answers, and the threshold is **two** letters rather than three,
    // because a two-letter answer is a real answer in this dataset: `conv-42-q14`'s gold is
    // the name `Jo`, which a three-letter threshold silently refused. Letting a stray `ok`
    // through is the cheaper of the two mistakes.
    let alpha = t.chars().filter(|c| c.is_alphabetic()).count();
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    alpha < 2 && digits == 0
}
/// Whether a line is the reader **echoing the evidence back instead of answering**.
///
/// Three shapes, all measured on real runs, none of them caught by the `@p` rule above:
///
/// * `0#s20.md#0: step 20 action: right 1 lines, 4e573218…` — the AMA `top_n=120` arm answered with a
///   whole evidence row, id and content hash included. The `@p` rule does not fire (there is no page
///   marker) and `.md:` / `.md#` only appear *after* the extension: the row's own id is `…s20.md#0:`,
///   which contains `.md#`, not `.md:`.
/// * `[[memory:156#s27.md]]` — the citation form the FAMA/agentic citation clause produces, returned
///   as the answer with no claim attached to it.
/// * `1M_4@p778.md#0: user: I'm trying to implement a caching mechanism …` — the BEAM row that
///   motivated the funnel guard; it carries `@p` **and** `.md#`, so it is refused twice over, which is
///   the point of stating the shapes rather than one example.
///
/// `#s<digits>.md` is the agentic document-id form (`{task}#s{index}.md`) and cannot occur in an
/// answer that is not quoting one: a real answer that names a file says `README.md`, with no `#s12`
/// in front of it.
fn looks_like_evidence_echo(line: &str) -> bool {
    let t = line.trim();
    if t.contains(".md#") || t.contains("[[memory:") {
        return true;
    }
    // `#s12.md` anywhere. Scanned rather than regexed because the pattern is fixed-shape and this
    // file's other shape rules are all hand-rolled for the same reason: no dependency for one test.
    let bytes = t.as_bytes();
    for i in 0..bytes.len().saturating_sub(5) {
        if bytes[i] == b'#' && bytes[i + 1] == b's' {
            let digits = bytes[i + 2..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
            if digits > 0 && t[i + 2 + digits..].starts_with(".md") {
                return true;
            }
        }
    }
    t.starts_with('[') && t.contains("] source:")
}
/// Whether a line opens with one of the loader's own **session references** — `conv-30-s19:`.
///
/// Measured: `conv-30-s19: Gina: "Hah, yeah!) But really having a creative space for dancers is
/// so important …" No.` was judged against the gold `happy`. It is a citation of the same kind
/// the `@p` rule catches, in the form this dataset's loader writes, and it carries no `@p` page
/// marker — which is exactly why the existing citation rule walked past it.
fn looks_like_session_reference(line: &str) -> bool {
    let head: String = line.chars().take(24).collect();
    line.starts_with("conv-") && head.contains(": ")
}
