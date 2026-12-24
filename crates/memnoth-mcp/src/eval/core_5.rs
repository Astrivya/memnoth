fn map_reply_is_empty(reply: &str) -> bool {
    let trimmed = reply.trim();
    if trimmed.is_empty() {
        return true;
    }
    let first = trimmed.split_whitespace().next().unwrap_or("");
    let token: String = first
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase();
    matches!(token.as_str(), "NONE" | "NO" | "NOTHING" | "NA")
}
/// Whether a map chunk is built from the session's **own documents** rather than from the retrieved
/// slice of the vault's extraction-derived entity text (`MEMNOTH_E2E_MAP_FULL`).
///
/// This is the one change that can reach an item the pack budget dropped, and the reason is
/// structural rather than a matter of degree: the map stage is the only place in the pipeline where a
/// session is read **on its own**, and today it reads that session through the *same* truncated hit
/// list the reader was given. A stage that can only see what the reader already saw is incapable of
/// recovering what the reader lost — so raising the pack budget was the only lever, and raising it
/// 3.8x left the wrong-answer count byte-identical (43 of 133 in both arms of `iter10`). Reading the
/// session whole is a different input, not a larger one.
///
/// Measured, and the measurement is why this defaults **OFF**: `MEMNOTH_E2E_MAP_ENUM=1` with 8000-char
/// chunks over 20 sessions scored 64/133 against the control's 72 — more unfiltered text in the map
/// *raised* wrong answers 43 -> 53. So the mode is opt-in, and a run using it is not comparable with
/// any figure already recorded.
fn e2e_map_full_session() -> bool {
    std::env::var("MEMNOTH_E2E_MAP_FULL")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Character ceiling on the joined extracts placed in the reduce prompt. Default 4000,
/// i.e. roughly a tenth of a 4096-token reader budget — the extracts must stay a *digest*
/// so the raw evidence keeps most of the window and the two views stay complementary.
fn e2e_map_notes_chars() -> usize {
    std::env::var("MEMNOTH_E2E_MAP_NOTES_CHARS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(4000)
}
/// Whether the map stage should deliver the pre-pass's facts verbatim, with **no model call**.
///
/// Default **off**, so every figure already in the ledger stays byte-identical and the facts arm can
/// be run with and without it as two clean cells. It is the second half of the pre-pass's own
/// argument: extraction without pass-through hands the items to a summariser that drops most of them,
/// and that drop is measured rather than assumed (see [`E2E_MAP_PASSTHROUGH`]). The reader is then
/// counting dated items rather than reading prose, which is the shape the class needs.
///
/// Active only when the corpus was actually rewritten — see [`fact_passthrough_active`].
fn e2e_fact_passthrough() -> bool {
    std::env::var("MEMNOTH_E2E_FACT_PASSTHROUGH")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Both halves of the pass-through condition in one place, so the map stage reads as one branch and
/// the tests can pin it: the knob is on **and** there are extracted facts on disk to pass through.
fn fact_passthrough_active() -> bool {
    e2e_fact_passthrough() && E2E_FACTS_APPLIED.load(Ordering::SeqCst)
}
/// Map calls in flight per question. Default 4.
///
/// The map stage is network-bound and the sessions are independent, so they overlap; but
/// the worker pool is already parallel, so the product (workers x this) is what the
/// provider actually sees. Four keeps a default 8-worker run inside a kilo key's rate
/// limit while still collapsing eight sequential round-trips into two waves.
fn e2e_map_concurrency() -> usize {
    std::env::var("MEMNOTH_E2E_MAP_CONCURRENCY")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(4)
}
/// Whether the persona map contract is on (`MEMNOTH_E2E_MAP_PERSONA`).
fn e2e_map_persona_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_MAP_PERSONA")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Which map contract this question gets (`MEMNOTH_E2E_MAP_ENUM`).
///
/// Keyed on the **question's wording**, never on the dataset's class label, for the reason stated
/// throughout this file: a clause that fires only on rows the dataset labelled is a clause the shipped
/// pipeline does not have.
fn e2e_map_system(question: &str) -> &'static str {
    let enum_on = std::env::var("MEMNOTH_E2E_MAP_ENUM")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false);
    e2e_map_system_with(question, enum_on, e2e_map_persona_enabled())
}
/// The persona flag is passed in rather than read so the choice is testable without setting an
/// environment variable, the same reason [`e2e_map_system_for`] exists.
///
/// **Persona wins over enumeration** when both are on. They are not composable — one withholds the
/// question and one is defined entirely by the question's wording — so an arm that turned both on
/// would be measuring an undefined combination. Naming the precedence here rather than letting the
/// `if` order decide it silently is the point.
fn e2e_map_system_with(question: &str, enum_on: bool, persona_on: bool) -> &'static str {
    if persona_on {
        E2E_MAP_SYSTEM_PERSONA
    } else if enum_on && looks_like_an_aggregation_question(question) {
        E2E_MAP_SYSTEM_AGGREGATION
    } else {
        E2E_MAP_SYSTEM
    }
}
/// The same selection with the gate passed in rather than read, so the choice is testable without
/// setting an environment variable (every other test in this module reads defaults only, because a
/// test that sets env vars races the harness for them).
fn e2e_map_system_for(question: &str, enum_on: bool) -> &'static str {
    if enum_on && looks_like_an_aggregation_question(question) {
        E2E_MAP_SYSTEM_AGGREGATION
    } else {
        E2E_MAP_SYSTEM
    }
}
/// The map stage's user prompt: one session, plus the question it is being read against.
fn e2e_map_prompt(text: &str, question: &str, date: &str, label: &str) -> String {
    let when = if date.trim().is_empty() {
        String::new()
    } else {
        format!(", recorded {date}")
    };
    format!(
        "Session {label}{when}:\n\n{text}\n\nQuestion: {question}\n\nExtract the facts from \
         this session that bear on the question, one per line, quoting the session."
    )
}
/// The persona map stage's user prompt: one session and **no question**.
///
/// Withholding the question is the substantive part of the persona contract, not a detail of
/// formatting. The default prompt ends with `Question: {question}` followed by *"Extract the facts
/// from this session that bear on the question"*, so the extractor is told what it is looking for and
/// returns only that. The failure is structural rather than a matter of degree: the extractor decides
/// relevance **before** the four options exist, and discriminating between them needs the facts it
/// judged irrelevant. Omitting the line removes the judgement instead of asking the model to resist
/// making it, which is the same reasoning as [`E2E_MAP_SYSTEM_AGGREGATION`]'s *"do not judge whether
/// an item seems relevant enough"* — stated there as an instruction because the count still needs the
/// question's scope, and here as an omission because nothing is scoped to the question at all.
fn e2e_persona_map_prompt(text: &str, date: &str, label: &str) -> String {
    let when = if date.trim().is_empty() {
        String::new()
    } else {
        format!(", recorded {date}")
    };
    format!(
        "Session {label}{when}:\n\n{text}\n\nList every fact about the person stated in this \
         session, one per line, in the PREF/CHANGE/CONSTRAINT/FACT forms."
    )
}
/// Whether the **S6 persona-merge stage** is on (`MEMNOTH_E2E_PERSONA_MERGE`).
///
/// A port of O-Mem's cluster→merge profiling (`memory_chain/persona_memory.py`:
/// `find_top_similar_keys` → `cluster_related_topics` → one LLM merge per cluster) onto this
/// harness's persona-map lines. Off by default: it costs one reader call per cluster, so it has to
/// earn its place against the arm it sits on. Active only together with the persona map
/// (`MEMNOTH_E2E_MAP_PERSONA`) — the notes it merges are what that contract produces.
fn e2e_persona_merge_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_PERSONA_MERGE")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Most merge calls one question may spend (`MEMNOTH_E2E_PERSONA_MERGE_MAX`, default 12).
///
/// A question with a large profile is exactly the one where a merged view pays, but the stage must
/// not run the bill up without bound. Clusters past the cap are **counted**
/// (`persona_merge_skipped`), never silently dropped.
fn e2e_persona_merge_max() -> usize {
    std::env::var("MEMNOTH_E2E_PERSONA_MERGE_MAX")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(12)
}
/// Content tokens of a persona string: lowercased, >2 chars, stopwords dropped, deduplicated.
fn persona_tokens(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in s.split(|c: char| !c.is_alphanumeric()) {
        let w = w.to_ascii_lowercase();
        if w.len() > 2 && !PERSONA_MERGE_STOPWORDS.contains(&w.as_str()) && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}
fn persona_jaccard(a: &[String], b: &[String]) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.iter().filter(|w| b.contains(w)).count();
    (inter as f64) / ((a.len() + b.len() - inter) as f64)
}
/// The clustering similarity between two persona lines: the **better** of topic overlap and body
/// overlap.
///
/// The topic reading is the load-bearing one — two `PREF coffee` notes are the same topic even
/// when their bodies share no words — which is exactly how O-Mem clusters (topic embeddings), and
/// it is why the topic exists in the contract at all.
fn persona_similarity(a: &(Vec<String>, Vec<String>), b: &(Vec<String>, Vec<String>)) -> f64 {
    let topic = if a.0.is_empty() || b.0.is_empty() {
        0.0
    } else {
        persona_jaccard(&a.0, &b.0)
    };
    topic.max(persona_jaccard(&a.1, &b.1))
}
/// O-Mem's `find_top_similar_keys` + `cluster_related_topics`, reshaped for lexical similarity.
///
/// Every pair above [`PERSONA_MERGE_SIM_FLOOR`] is an edge; edges are taken strongest-first and
/// union-found, but a merge that would push a cluster past [`PERSONA_MERGE_CLUSTER_MAX`] is
/// **skipped and counted** rather than allowed to chain the whole profile into one cluster.
/// Returns the clusters (indices into `lines`, each ≥2 long, ordered by first index) and the
/// number of skipped over-size unions.
fn persona_clusters(lines: &[String]) -> (Vec<Vec<usize>>, usize) {
    let n = lines.len();
    let tokens: Vec<(Vec<String>, Vec<String>)> =
        lines.iter().map(|l| persona_line_tokens(l)).collect();
    let mut edges: Vec<(f64, usize, usize)> = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            let sim = persona_similarity(&tokens[i], &tokens[j]);
            if sim >= PERSONA_MERGE_SIM_FLOOR {
                edges.push((sim, i, j));
            }
        }
    }
    edges.sort_by(|x, y| {
        y.0.partial_cmp(&x.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(x.1.cmp(&y.1))
            .then(x.2.cmp(&y.2))
    });

    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }

    let mut parent: Vec<usize> = (0..n).collect();
    let mut sizes: Vec<usize> = vec![1; n];
    let mut split = 0usize;
    for (_, i, j) in edges {
        let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
        if ri == rj {
            continue;
        }
        if sizes[ri] + sizes[rj] > PERSONA_MERGE_CLUSTER_MAX {
            split += 1;
            continue;
        }
        parent[rj] = ri;
        sizes[ri] += sizes[rj];
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> =
        std::collections::BTreeMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut clusters: Vec<Vec<usize>> = groups.into_values().filter(|c| c.len() > 1).collect();
    clusters.sort_by_key(|c| c[0]);
    (clusters, split)
}
/// Whether the **ingest-time persona profile pass** is on (`MEMNOTH_E2E_PROFILE`).
///
/// O-Mem's actual design, moved to where it can help: `persona_memory.py` builds the preference
/// profile from the *episodic memory as it arrives*, and retrieval then matches questions against
/// the profile rather than the raw episodes. This harness had the profile only at question time
/// (the map stage), which cannot recover evidence the search never returned — and the v2 autopsy
/// says 57 % of misses never had the gold span in the window at all. Off by default: it costs
/// (history / chunk) map calls plus merges per persona, once per run.
fn e2e_profile_enabled() -> bool {
    if e2e_profile_dir().is_some() {
        return true;
    }
    std::env::var("MEMNOTH_E2E_PROFILE")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Prebuilt profile lines per persona (`MEMNOTH_E2E_PROFILE_DIR`), or `None` for the live pass.
///
/// When set, the ingest-time profile reads `<dir>/<context_id>.jsonl` — one profile line per
/// file line — instead of spending map calls. Setting it implies [`e2e_profile_enabled`]: the
/// flag's two spellings are "build it now" and "use the one built earlier", and a run that names
/// a directory has unambiguously asked for the second.
fn e2e_profile_dir() -> Option<String> {
    std::env::var("MEMNOTH_E2E_PROFILE_DIR")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}
/// Messages per profile-map call (`MEMNOTH_E2E_PROFILE_CHUNK`, default 20).
///
/// The question-time map reads ~6 messages per question; the whole-history pass at 20 reads an
/// order of magnitude more of the archive, which is the entire point.
fn e2e_profile_chunk() -> usize {
    std::env::var("MEMNOTH_E2E_PROFILE_CHUNK")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(20)
}
/// The model the profile-map calls use (`MEMNOTH_E2E_PROFILE_MODEL`, default: the reader pool's
/// first model).
///
/// **Measured reason, not symmetry with `MEMNOTH_E2E_FACT_MODEL`.** The 135-sample's first smoke
/// spent every profile call on `stealth/space-bunny-alpha` and got nothing back: a 20-message chunk
/// of persona history sends that model into 21 000 characters of reasoning against a 4 096-token
/// budget, so it returns `finish_reason=length` with no content. A non-reasoning or cheaper model
/// can do this extraction — it is a summarisation, not the answer. Empty falls back to the reader.
fn e2e_profile_model(reader_model: &str) -> String {
    std::env::var("MEMNOTH_E2E_PROFILE_MODEL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| reader_model.to_string())
}
/// Split a persona's documents into map-sized chunks of whole messages.
///
/// Pure and text-only, so the chunking (including the "too short to be a message" filter, which
/// skips the `Session at …` headers and empty turns) is testable without a model.
fn profile_chunks(texts: &[String], per_chunk: usize) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut n = 0usize;
    for t in texts {
        let t = t.trim();
        if t.len() < 24 {
            continue;
        }
        if n >= per_chunk && !cur.is_empty() {
            chunks.push(std::mem::take(&mut cur));
            n = 0;
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(t);
        n += 1;
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}
/// Format profile lines as documents: `(doc id, text)`.
///
/// One line per document, deliberately: the vault's retrieval unit is the document, and a merged
/// preference buried in a 3 000-character profile block is indexed but not *matchable*. The `#p`
/// suffix keeps the id outside the `<ctx>#s<index>` session namespace, so nothing downstream (the
/// autopsy, causal edges, `raw_by_session`) ever mistakes a profile for a conversation turn.
fn profile_docs(ctx: &str, lines: &[String], max: usize) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for l in lines {
        let l = l.trim();
        if l.is_empty() || !seen.insert(l.to_ascii_lowercase()) {
            continue;
        }
        out.push((
            format!("{ctx}#p{}", out.len()),
            format!("persona profile; merged from the whole conversation:\n{l}"),
        ));
        if out.len() >= max {
            break;
        }
    }
    out
}
/// The S6 merge call's user prompt: one cluster's lines, nothing else. Keeping the prompt free of
/// the question is the persona contract's whole point — the merge must not learn what the notes
/// are for, or it will drop the facts it judges irrelevant, which is the failure the persona map
/// exists to avoid one stage earlier.
fn persona_merge_prompt(lines: &[String]) -> String {
    let mut p = String::from(
        "Notes about ONE person, each extracted from a different session of their archive:\n",
    );
    for l in lines {
        p.push_str("- ");
        p.push_str(l);
        p.push('\n');
    }
    p.push_str("\nMerge the notes that describe the same thing into one note each, as instructed.");
    p
}
fn persona_merge_block(
    per_session: &[(String, String)],
    model: &str,
    api_key: &str,
) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (_, reply) in per_session {
        for raw in reply.lines() {
            let t = raw.trim();
            if persona_line_parts(t).is_none() {
                continue;
            }
            if seen.insert(t.to_ascii_lowercase()) {
                lines.push(t.to_string());
            }
        }
    }
    E2E_PERSONA_MERGE_LINES_IN.fetch_add(lines.len(), Ordering::Relaxed);
    if lines.len() < 2 {
        return None;
    }
    E2E_PERSONA_MERGE_QUESTIONS.fetch_add(1, Ordering::Relaxed);

    let (merged, stats) = persona_merge_lines(&lines, model, api_key);
    E2E_PERSONA_MERGE_CALLS.fetch_add(stats.calls, Ordering::Relaxed);
    E2E_PERSONA_MERGE_SPLIT.fetch_add(stats.split, Ordering::Relaxed);
    E2E_PERSONA_MERGE_SKIPPED.fetch_add(stats.skipped, Ordering::Relaxed);
    E2E_PERSONA_MERGE_FAILURES.fetch_add(stats.failures, Ordering::Relaxed);
    if merged.is_empty() {
        return None;
    }
    E2E_PERSONA_MERGE_LINES_OUT.fetch_add(merged.len(), Ordering::Relaxed);
    let mut block = String::from(
        "Consolidated persona profile — the same facts merged across the sessions below, \
         most-supported first. The per-session extracts follow and are authoritative where they \
         disagree:\n",
    );
    for m in &merged {
        block.push_str("  ");
        block.push_str(m);
        block.push('\n');
    }
    Some(block.trim_end().to_string())
}
/// The recording date of a retrieved memory, from the `Session at <date>` header both
/// loaders write into the document text. Empty when the header is absent or unparseable.
fn session_date(text: &str) -> String {
    let first_line = text.lines().next().unwrap_or("");
    first_line
        .strip_prefix("Session at ")
        .map(|d| d.trim().to_string())
        .unwrap_or_default()
}
fn e2e_gemini_key() -> Option<String> {
    std::env::var("GEMINI_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
}
/// Whether the inferred-intent clause is appended to the reader's prompt.
/// Default on: it is part of the pipeline the lane reports. `MEMNOTH_E2E_INTENT=0`
/// removes it, which is the only way to attribute the E2E delta to this clause rather
/// than to everything else that changed in the same block.
fn e2e_intent_hint_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_INTENT")
        .map(|v| v != "0")
        .unwrap_or(true)
}
/// The answer contract for a dataset family. One entry point, so a run can never silently use
/// LongMemEval's contract (which permits abstention) on LoCoMo (where abstention loses).
/// Whether the reader is asked to cite the memories it relied on.
///
/// Default **on for the correctness families** (`agentic`, `fama`, `memora`) and off everywhere
/// else, because the clause changes the answer format and every LoCoMo and LongMemEval figure in
/// the ledger was produced without it. `MEMNOTH_E2E_CITATIONS=1` forces it on for any family, which
/// is how the citation-coverage rate can be measured on a family that does not itself need
/// attribution.
///
/// This is the enabling mechanism for FAMA's most diagnostic cell — a *right* answer reached
/// through a memory that was no longer believed. Nothing else can express it: a retrieval score
/// and a match score both look identical to a right answer reached properly, so without citations
/// the penalty is unmeasurable however good the vault's revocation history is.
fn e2e_citations(family: &str) -> bool {
    match std::env::var("MEMNOTH_E2E_CITATIONS") {
        Ok(v) => v != "0",
        Err(_) => matches!(family, "agentic" | "fama" | "memora"),
    }
}
/// Whether the suppression clause is attached (`MEMNOTH_E2E_MCQ_SUPPRESS`).
fn e2e_mcq_suppress_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_MCQ_SUPPRESS")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
/// Whether the stated-condition clause is attached (`MEMNOTH_E2E_MCQ_STATED`).
fn e2e_mcq_stated_enabled() -> bool {
    std::env::var("MEMNOTH_E2E_MCQ_STATED")
        .map(|v| {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        })
        .unwrap_or(false)
}
fn looks_like_a_recommendation_question(question: &str) -> bool {
    let q = question.to_ascii_lowercase();
    [
        "suggest",
        "recommend",
        "recommendation",
        "advice",
        "advise",
        "what should i",
        "should i do",
        "any ideas",
        "ideas for",
        "tips for",
        "help me plan",
        "help me decide",
        "what would you",
        "which would you",
        "can you help me",
    ]
    .iter()
    .any(|cue| q.contains(cue))
}
/// Whether the question turns on **where something sits on the timeline**: an interval, a gap between
/// two events, or a period named relatively.
///
/// Deliberately narrower than "mentions a date". `which came first` and `in what order` are the ordering
/// clause's job ([`looks_like_ordering_question`]) and a bare date is not a computation — a clause that
/// fires on every question containing a month name would attach arithmetic instructions to questions
/// that need a lookup, and a contract that asks for work the question did not ask for is how a prompt
/// change reads as a regression.
fn looks_like_a_time_window_question(question: &str) -> bool {
    let q = question.to_ascii_lowercase();
    const CUES: [&str; 22] = [
        "how many days",
        "how many weeks",
        "how many months",
        "how many years",
        "how long",
        "how many times",
        "how often",
        "how many total",
        "how many",
        "how many ago",
        "when did",
        "when was",
        "when is",
        "what date",
        "which month",
        "how recently",
        "last week",
        "last month",
        "last year",
        "last weekend",
        "this year",
        " days ago",
    ];
    CUES.iter().any(|cue| q.contains(cue))
}
/// The head noun of a `how many …` / `how much …` question, after dropping the qualifiers the reference's
/// own counting rule distinguishes (`more`, `different`, `total`, `of`).
///
/// Split out from the predicate so the **noun** can be tested on its own: whether the question counts
/// discrete things or measures a duration is the single feature that separates this class from
/// `temporal-reasoning` on real data, and it is not visible from the `how many` opening alone — both
/// classes open that way 50.4 % and 41.4 % of the time respectively.
fn aggregation_head(q: &str) -> Option<String> {
    let rest = q
        .strip_prefix("how many")
        .or_else(|| q.strip_prefix("how much"))?;
    let mut rest = rest.trim_start();
    for opt in ["more ", "different ", "total ", "of "] {
        if let Some(r) = rest.strip_prefix(opt) {
            rest = r.trim_start();
        }
    }
    let word = rest
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| c.is_ascii_punctuation());
    if word.is_empty() {
        None
    } else {
        Some(word.to_string())
    }
}
/// Whether the question asks for a **total built out of several memories** — a count, a sum, a
/// difference or an average — rather than for a value that sits in one of them.
///
/// This is the wording predicate for [`AGGREGATION_CLAUSE`], and like every other clause predicate in
/// this file it keys on the **question's words, never on the benchmark's class label**: a clause that
/// fires only on rows the dataset labelled is a clause the shipped pipeline does not have.
///
/// PRICED BEFORE IT WAS WRITTEN, over all 500 questions (`domination-plan/agg-pred2.py`): it fires on
/// **101/133 (75.9 %)** of `multi-session` and on **3/133 (2.3 %)** of `temporal-reasoning`. The
/// duration-head exclusion is what keeps those two apart — a bare `how many` cue would claim 41.4 % of
/// the temporal class as well, and that overlap is a confound this file has already been bitten by
/// once (§ the `e2e_clause_enabled` note).
///
/// KNOWN LEAKAGE, stated rather than hidden: it also fires on 32/78 `knowledge-update` and 14/70
/// `single-session-user`. Those are questions that genuinely ask for a total, so the contract may help
/// them too, but a *full-500* run of this clause is therefore **not** a multi-session-only change —
/// which is exactly why the first arm runs the class in isolation, where the qid filter makes the
/// leakage unobservable.
fn looks_like_an_aggregation_question(question: &str) -> bool {
    let q = question.to_ascii_lowercase();
    // An interval *between two events*, or an ordering, is the temporal clause's job. This exclusion
    // runs first so the two clauses are disjoint by construction: a question is never asked to build a
    // total and to compute a gap at the same time.
    const INTERVAL: [&str; 8] = [
        " ago",
        "between",
        "before",
        "after",
        "how long",
        "how recent",
        "which came first",
        "in what order",
    ];
    if INTERVAL.iter().any(|w| q.contains(w)) {
        return false;
    }
    // Explicit total wording is the highest-precision signal there is: 27.8 % of this class against
    // 1.5 % of `temporal-reasoning`.
    const TOTAL: [&str; 20] = [
        "in total",
        "total number",
        "total amount",
        "total weight",
        "total cost",
        "total distance",
        "total time",
        "total money",
        "total points",
        "total pieces",
        "how much total",
        "how many total",
        "altogether",
        "combined",
        "across all",
        "in all",
        "sum of",
        "cumulative",
        "grand total",
        "total ",
    ];
    if TOTAL.iter().any(|c| q.contains(c)) {
        return true;
    }
    // A count of discrete things: `how many <non-duration noun>`. This is the discriminator that
    // actually separates the classes — 48.1 % of `multi-session` against 0.8 % of `temporal-reasoning`.
    const DURATION_HEADS: [&str; 20] = [
        "day", "days", "week", "weeks", "month", "months", "year", "years", "hour", "hours",
        "minute", "minutes", "long", "time", "times", "older", "younger", "much", "ago", "more",
    ];
    match aggregation_head(&q) {
        Some(h) if !DURATION_HEADS.contains(&h.as_str()) => true,
        // A duration head still aggregates when the question asks for a quantity of what the person
        // *did* rather than for a gap between two events (`how many days did I take breaks in total`)
        // - the reference asks for the inclusive window first in exactly this case.
        Some(h) if DURATION_HEADS.contains(&h.as_str()) => {
            // `"have i "` was in this list and was **removed on measurement**: it fired on
            // "how many weeks have I been doing X since Y", which is a duration from a start point and
            // belongs to the temporal clause. Dropping it cost nothing - multi-session coverage stays
            // 101/133 (the questions it was there for are caught by their `in total` wording) - and cut
            // temporal leakage from 5/133 to 3/133 and knowledge-update leakage from 36/78 to 32/78.
            const DOING: [&str; 7] = [
                "did i ",
                "i spend",
                "i take",
                "do i ",
                "did it take",
                "was i ",
                "am i ",
            ];
            DOING.iter().any(|v| q.contains(v))
        }
        _ => false,
    }
}
/// Whether the question anchors a past event by **how long ago it was**, so that the failure mode is
/// choosing the wrong instance of that event rather than computing badly.
///
/// The cue is the **relative anchor**, not the word "temporal" and not a date in general: a question
/// that merely contains a month name wants a lookup, and one that asks for an order wants
/// `e2e_order_clause`. Ordering is excluded explicitly for exactly that reason.
///
/// PRICED on the dataset before it was written (`tsel-pred.py`): 40/133 `temporal-reasoning`, 8/133
/// `multi-session`, 4/70 `single-session-user`, 2/78 `knowledge-update`, 0/56 and 0/30 of the remaining
/// two — 54 questions across the 500, and 18 of the 36 known temporal misses.
fn looks_like_an_instance_selection_question(question: &str) -> bool {
    let q = question.to_ascii_lowercase();
    // Sequencing and ordering are a different contract's row.
    const ORDERING: [&str; 6] = [
        "in what order",
        "the order of",
        "which came first",
        "who came first",
        "happened first",
        "earliest to latest",
    ];
    if ORDERING.iter().any(|o| q.contains(o)) {
        return false;
    }
    // A point in the past, named relatively, or a superlative over time.
    const ANCHOR: [&str; 15] = [
        " ago",
        "last week",
        "last weekend",
        "last month",
        "last year",
        "last night",
        "the day before",
        "the day after",
        "months ago",
        "weeks ago",
        "days ago",
        "yesterday",
        "the other day",
        "recently",
        "this past",
    ];
    const WEEKDAY: [&str; 7] = [
        "last monday",
        "last tuesday",
        "last wednesday",
        "last thursday",
        "last friday",
        "last saturday",
        "last sunday",
    ];
    ANCHOR.iter().any(|a| q.contains(a)) || WEEKDAY.iter().any(|w| q.contains(w))
}
/// Which families receive the per-class clauses.
///
/// **Default: LongMemEval only, and only there because that is the work.** The clauses are generic
/// English and would not harm another family, but a clause that silently attaches to every benchmark
/// would change several ledgers at once and destroy the attribution of any improvement — and LoCoMo,
/// the one benchmark this lane leads, must not move at all. So the default is the narrowest one that
/// does the job, and `MEMNOTH_E2E_CLASS_CLAUSES=1` widens it deliberately for anyone who wants to
/// measure that.
fn e2e_class_clauses_enabled(family: &str) -> bool {
    match std::env::var("MEMNOTH_E2E_CLASS_CLAUSES") {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        }
        Err(_) => family == "longmemeval",
    }
}
/// Per-clause gate for the three LongMemEval class clauses.
///
/// `MEMNOTH_E2E_CLASS_CLAUSES` remains a **master switch**: `0` turns all three off, which is the
/// setting every recorded `class_clauses=false` arm used, so those figures stay reproducible. But it
/// could not stay the *only* switch, and that was a measured design flaw rather than a guess.
///
/// A paired temporal arm run at `CLASS_CLAUSES=1` versus `0` moved the class by **−3.0 pp**
/// (95/133 → 91/133, our strict judge) with abstentions *rising* (14 → 16) — and the difference could
/// not be attributed, because one flag also attached `ANSWER_ANYWAY_CLAUSE` to **all 133** questions
/// and `TEMPORAL_WINDOW_CLAUSE` to the time-window-shaped ones. The only thing that pair established
/// is that the bundle is worse, which is not enough to act on: it licenses deleting a clause that may
/// have been fine and keeping one that may be the whole harm.
///
/// This file's premise is that a knob able to change an answer must be separately nameable. So each
/// clause has its own variable now. Unset, it follows the family default — which is what keeps the
/// shipped configuration byte-identical to the one every recorded figure came from.
fn e2e_clause_enabled(master_var: &str, own_var: &str, family: &str) -> bool {
    if let Ok(v) = std::env::var(master_var) {
        let v = v.trim().to_ascii_lowercase();
        if v.is_empty() || v == "0" || v == "off" || v == "false" {
            return false;
        }
    }
    match std::env::var(own_var) {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        }
        Err(_) => family == "longmemeval",
    }
}
/// Whether the instance-selection contract is attached (`MEMNOTH_E2E_INSTANCE_CLAUSE`).
///
/// Default OFF for every family, the same discipline as [`AGGREGATION_CLAUSE`]: it is a new contract
/// with a 54-question blast radius, and it is meant to be read against a control rather than folded
/// into the shipped configuration. `family` is accepted and unused so the gate matches its siblings.
fn e2e_instance_clause_enabled(family: &str) -> bool {
    let _ = family;
    if let Ok(v) = std::env::var("MEMNOTH_E2E_CLASS_CLAUSES") {
        let v = v.trim().to_ascii_lowercase();
        if v.is_empty() || v == "0" || v == "off" || v == "false" {
            return false;
        }
    }
    match std::env::var("MEMNOTH_E2E_INSTANCE_CLAUSE") {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "off" || v == "false")
        }
        Err(_) => false,
    }
}
