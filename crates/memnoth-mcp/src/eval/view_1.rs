/// `"2023/05/01 (Mon) 21:05"` → `"Monday, May 01, 2023"`.
///
/// The dataset's own timestamp format, converted to the form the reference answer prompt
/// states as "today's date". Unparseable input is returned unchanged rather than dropped:
/// a reader given an odd-looking date is better off than one given no anchor at all.
fn human_question_date(raw: &str) -> String {
    // Find the date and the time by shape rather than by position: the weekday token in
    // the middle (`(Mon)`) is the only thing that varies, and splitting on it is what
    // made the first attempt at this function wrong twice.
    let date = raw
        .split_whitespace()
        .find(|t| t.matches('/').count() == 2)
        .map(str::to_string);
    let Some(date) = date else {
        return raw.to_string();
    };
    let time = raw
        .split_whitespace()
        .find(|t| t.len() == 5 && t.matches(':').count() == 1)
        .map(str::to_string);
    if let Some(time) = time
        && let Ok(dt) =
            chrono::NaiveDateTime::parse_from_str(&format!("{date} {time}"), "%Y/%m/%d %H:%M")
    {
        return dt.format("%A, %B %d, %Y").to_string();
    }
    if let Ok(d) = chrono::NaiveDate::parse_from_str(&date, "%Y/%m/%d") {
        return d.format("%A, %B %d, %Y").to_string();
    }
    // Unparseable is returned as-is: a reader given an odd-looking date is better off
    // than one given no anchor at all.
    raw.to_string()
}
/// Estimated tokens in **JSON** (tool schemas, result payloads, ranked names).
fn tokens_json(text: &str) -> f64 {
    text.chars().count() as f64 / CHARS_PER_TOKEN_JSON
}
/// Human label for a question's class, across every benchmark the harness knows.
fn class_label(cat: u32) -> &'static str {
    if cat == PERSONAMEM_CATEGORY {
        return "personamem";
    }
    if let Some((_, name)) = LOCOMO_CATEGORIES.iter().find(|(c, _)| *c == cat) {
        return name;
    }
    // Checked **before** the BEAM branch: the numbering spaces are disjoint but both are
    // `>= 100`, so a range test alone would send a LongMemEval class through the BEAM table
    // and report `unknown` for a class we know the name of.
    if cat >= LME_CATEGORY_BASE {
        let idx = (cat - LME_CATEGORY_BASE) as usize;
        if let Some(name) = LME_CATEGORIES.get(idx) {
            return name;
        }
    }
    if cat >= BEAM_CATEGORY_BASE {
        let idx = (cat - BEAM_CATEGORY_BASE) as usize;
        if let Some(ability) = crate::gauntlet::BeamAbility::ALL.get(idx) {
            return ability.name();
        }
    }
    if cat >= AMA_CATEGORY_BASE {
        let idx = (cat - AMA_CATEGORY_BASE) as usize;
        if let Some(task_type) = AMA_TASK_TYPES.get(idx) {
            return task_type;
        }
    }
    "unknown"
}
/// Which arms to run, from `MEMNOTH_ARMS` — comma-separated, case-insensitive needles;
/// `None` means all of them.
///
/// Three forms, and the two new ones exist because of a measured failure:
///
/// | needle | meaning |
/// |---|---|
/// | `bm25` | substring include (the original behaviour, unchanged) |
/// | `=rrf_idf` | **exact** label match |
/// | `!llm` | exclude any arm whose label contains this |
///
/// Naming nine arms by substring selected **sixteen**, because `prf` also matches
/// `prf + llm (assisted)` and `rrf_idf` also matches `rrf_idf_norm`. Two of the extras make a
/// **model call per query**, so sixteen shards competing for them stalled a full sweep at group 3
/// of 31 while looking exactly like a hang — the second time this instrument has been lost to that
/// mechanism (`SPEED-AND-ITERATION-LOG` section 0). Substring matching is right for "measure
/// everything about bm25" and wrong for "measure these nine arms"; the fix is a syntax rather than
/// a change of default, so every existing invocation keeps its meaning.
///
/// The arena default (every arm) is right for a leaderboard and wrong for measuring one
/// component. One arm here is an **LLM-assisted rerank that spawns a subprocess**, so a
/// full-arena run over 500 groups pays hundreds of model calls to re-measure components
/// nobody asked about — and, in practice, stalls long enough to look like a hang, which is
/// exactly what happened the first time this was run to measure the dense arm.
///
/// Returns the **indices** into `ARMS`, in arena order, so the caller can keep the
/// `totals` vector aligned with `ARMS` while skipping the rest. An empty result means the
/// selector matched nothing, which the caller turns into an error: a table with no rows is
/// not a measurement.
/// The label half of an arm's display name.
///
/// Arm names are `"<token> <label>"` — `"B bm25"`, `"H rrf_idf_no_graph"`, `"R prf + llm
/// (assisted)"` — because the report sorts and cross-references rows by that token. An **exact**
/// needle must therefore be compared against the label, not the display name: `=bm25` tested
/// against `"b bm25"` is false. That is not a hypothetical, it is what happened — every shard of
/// the first corrected sweep exited in 0.25 s with an empty table, and the ledger's proposed
/// `=graph_reserve` needle could never have matched for a second reason as well (see
/// `every_fusion_variant_has_an_arm`).
///
/// The token is recognised by shape rather than by position alone, so a name that was never given
/// one (`"best + mmr"`) keeps its whole text instead of losing its first word.
fn arm_label(name: &str) -> &str {
    match name.split_once(' ') {
        Some((token, rest))
            if token.len() <= 2 && token.chars().all(|c| c.is_ascii_alphanumeric()) =>
        {
            rest
        }
        _ => name,
    }
}
/// Call any tool through the public dispatch path and parse its JSON payload.
///
/// The three benchmarks below all go through here rather than through an internal
/// function, for the same reason the retrieval harness does: a number produced by
/// calling something a host cannot call is not evidence about the server.
fn tool_json(
    engine: &MemoryEngine,
    coord: &Coord,
    vault: &Path,
    profile: crate::Profile,
    name: &str,
    arguments: Value,
) -> Result<(Value, f64)> {
    let started = Instant::now();
    let resp = crate::handle_message_for_profile(
        engine,
        coord,
        profile,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
        None,
        Some(vault),
    )
    .ok_or_else(|| anyhow::anyhow!("{name} produced no response"))?;
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    if let Some(err) = resp.get("error") {
        anyhow::bail!("{name} errored: {err}");
    }
    let result = &resp["result"];
    if result["isError"] == json!(true) {
        anyhow::bail!(
            "{name} returned isError: {}",
            result["content"][0]["text"].as_str().unwrap_or_default()
        );
    }
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    let parsed =
        serde_json::from_str(text).with_context(|| format!("{name} payload was not JSON"))?;
    Ok((parsed, elapsed))
}
/// Does `needle` appear anywhere in this payload, whatever shape it has?
///
/// Deliberately key-agnostic: the claim being measured is "the vault can still
/// produce this text", and asserting on a specific path would silently start
/// passing if the shape changed while the content stayed.
fn json_mentions(value: &Value, needle: &str) -> bool {
    match value {
        Value::String(s) => s.contains(needle),
        Value::Array(items) => items.iter().any(|v| json_mentions(v, needle)),
        Value::Object(map) => map.values().any(|v| json_mentions(v, needle)),
        _ => false,
    }
}
/// The evidence run. `#[ignore]`d because it is a measurement, not an
/// assertion: it must never fail a build for being slow or for reporting a
/// recall number someone dislikes. `--nocapture` prints the table.
#[test]
#[ignore = "evidence measurement; run explicitly with --ignored --nocapture"]
fn evidence_retrieval_latency_and_context_tax() -> Result<()> {
    let entities = std::env::var("MEMNOTH_EVIDENCE_ENTITIES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(400usize);
    let questions = std::env::var("MEMNOTH_EVIDENCE_QUESTIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100usize);
    let seed: u64 = std::env::var("MEMNOTH_EVIDENCE_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0xE71D_E5CE);
    let dataset = std::env::var("MEMNOTH_EVIDENCE_DATASET").ok();
    let group_cap: Option<usize> = std::env::var("MEMNOTH_EVIDENCE_GROUPS")
        .ok()
        .and_then(|v| v.parse().ok());

    let mut corpus = match dataset.as_deref() {
        Some(path) => load_dataset(path).with_context(|| {
            format!("MEMNOTH_EVIDENCE_DATASET={path} could not be loaded as LoCoMo or LongMemEval")
        })?,
        None => synthetic_corpus(entities, questions, seed),
    };
    let available_groups = corpus.groups.len();
    if let Some(cap) = group_cap
        && cap < available_groups
    {
        // A cap must not silently become a biased sample. LongMemEval is
        // ordered by question type, so keeping the first N would measure one
        // type and call it the dataset; a deterministic stride spans all of
        // them, and the note below says the run was capped.
        let stride = available_groups.div_ceil(cap.max(1));
        corpus.groups = corpus
            .groups
            .iter()
            .step_by(stride)
            .take(cap)
            .cloned()
            .collect();
    }

    apply_flat_mode(&mut corpus);

    // Shards split **which groups are scored**, exactly as they do in the arena: every
    // group is ingested into its own vault, so the corpus a scored group sees is the
    // same in a shard as in the whole run — only the slice differs. That is what makes a
    // 500-group LME-S measurement runnable as 5 parallel processes (the single-process
    // run of it was killed by memory pressure on this box) and what makes any arm's
    // **per-class** numbers obtainable in minutes rather than in one long serial pass.
    let (shard, shards) = evidence_shards();
    if shards > 1 {
        let before = corpus.groups.len();
        corpus.groups = corpus
            .groups
            .iter()
            .enumerate()
            .filter(|(i, _)| i % shards == shard)
            .map(|(_, g)| g.clone())
            .collect();
        println!(
            "NOTE: shard {shard} of {shards} — scoring {} of {before} groups; the corpus each \
             scored group sees is identical to the whole run's (one vault per group).",
            corpus.groups.len()
        );
    }
    if corpus.groups.is_empty() {
        anyhow::bail!(
            "shard {shard} of {shards} scored no groups — with {shards} shards there are only \
             {before} groups to split",
            before = available_groups
        );
    }

    let root = std::env::temp_dir().join(format!("memnoth-mcp-evidence-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;

    let (plain, reranked, ingest_ms, docs) = measure(&root, &corpus)?;
    let by_category = measure_by_category(&root, &corpus)?;

    let corpus_tokens = corpus
        .groups
        .iter()
        .flat_map(|g| g.docs.iter())
        .map(|d| tokens(&d.text))
        .sum::<f64>();
    let schema_tokens = crate::visible_tools(crate::Profile::Memory)
        .iter()
        .map(|t| tokens_json(&serde_json::to_string(t).unwrap_or_default()))
        .sum::<f64>();
    let questions = corpus.questions();

    println!("\n=== memnoth evidence run ===");
    println!("dataset: {}", corpus.dataset);
    // The exact arm, printed and **validated**, before a single query runs.
    //
    // `active_fusion` deliberately falls back to the default when the env var does not
    // parse — right for an operator typo mid-search, catastrophic for a measurement: a
    // run pinned to `causal_soft` was once measured against a test binary built before
    // that arm existed, so `Fusion::parse` returned `None`, the run silently used
    // `bm25_graph`, and it reported its control's numbers to four digits under the new
    // arm's name. A silent fallback in a measurement path is a wrong answer that looks
    // like a result, so here an unparseable arm is a hard error instead.
    match std::env::var("MEMNOTH_MCP_FUSION")
        .ok()
        .as_deref()
        .map(str::trim)
    {
        Some(v) if !v.is_empty() && crate::Fusion::parse(v).is_none() => {
            anyhow::bail!(
                "MEMNOTH_MCP_FUSION={v} is not a known arm — the search would silently fall \
                 back to the default and this run would measure its control. Known arms: {}",
                crate::Fusion::ALL
                    .iter()
                    .map(|f| f.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        _ => {}
    }
    println!(
        "arm: {} (default when unset; MEMNOTH_MCP_FUSION pins one)",
        crate::active_fusion(None).label()
    );
    println!(
        "config: groups={}/{} documents={} questions={} seed={:#x} top_k={} chars_per_token prose={} json={} (measured, tiktoken cl100k_base)",
        corpus.groups.len(),
        available_groups,
        corpus.docs(),
        questions,
        seed,
        top_k(),
        CHARS_PER_TOKEN_PROSE,
        CHARS_PER_TOKEN_JSON
    );
    println!(
        "lane: RETRIEVAL — mode=raw (no model in the path: recall and latency are \
         reproducible without an API key)"
    );
    if let Some(cap) = group_cap {
        println!(
            "NOTE: capped to {cap} groups by MEMNOTH_EVIDENCE_GROUPS, sampled with a stride \
             across the whole set — not the full dataset"
        );
    }
    println!(
        "corpus: {:.0} tokens across {} documents; ingest {:.1} ms total, {:.2} ms/document",
        corpus_tokens,
        docs,
        ingest_ms,
        ingest_ms / docs.max(1) as f64
    );
    // W1.3: the last three columns are named for the depth this run used, so a
    // `MEMNOTH_EVIDENCE_TOP_K=20` sweep cannot be misread as a `top_k=10` figure.
    println!(
        "\nretrieval recall        any@1   any@3   any@5  any@{k:<3}  all@3  all@{k:<3}    MRR",
        k = plain.k
    );
    println!(
        "  fusion only          {:6.1}% {:6.1}% {:6.1}% {:6.1}% {:6.1}% {:6.1}%  {:.3}",
        plain.any1 * 100.0,
        plain.any3 * 100.0,
        plain.any5 * 100.0,
        plain.any_k * 100.0,
        plain.all3 * 100.0,
        plain.all_k * 100.0,
        plain.mrr
    );
    println!(
        "  + mmr rerank         {:6.1}% {:6.1}% {:6.1}% {:6.1}% {:6.1}% {:6.1}%  {:.3}",
        reranked.any1 * 100.0,
        reranked.any3 * 100.0,
        reranked.any5 * 100.0,
        reranked.any_k * 100.0,
        reranked.all3 * 100.0,
        reranked.all_k * 100.0,
        reranked.mrr
    );
    if !by_category.is_empty() {
        println!("\nrecall by category (fusion only — LoCoMo's own classes)");
        println!("  class           n   any@1   any@3   any@k    all@3     MRR");
        for (cat, r, n) in &by_category {
            let name = class_label(*cat);
            println!(
                "  {:<12} {n:>4} {:6.1}% {:6.1}% {:6.1}% {:6.1}%  {:.3}",
                name,
                r.any1 * 100.0,
                r.any3 * 100.0,
                r.any_k * 100.0,
                r.all3 * 100.0,
                r.mrr
            );
        }
        // The number that decides where the next optimization goes: how much of
        // the achievable ceiling each class actually converts into rank 1.
        println!("  conversion any@1/ceiling (ranking efficiency, not recall):");
        for (cat, r, _) in &by_category {
            let name = class_label(*cat);
            println!(
                "    {name:<12} {:5.1}%   (ceiling any@{} {:.1}%, ranking loses {:.1} pp)",
                r.k,
                r.any1 / r.any_k.max(1e-9) * 100.0,
                r.any_k * 100.0,
                (r.any_k - r.any1) * 100.0
            );
        }
    }
    println!(
        "\nlatency (ms)            p50     p95     p99   (n={})",
        questions
    );
    println!(
        "  search (rerank off)  {:6.2} {:7.2} {:7.2}",
        plain.p50, plain.p95, plain.p99
    );
    println!(
        "  search (rerank on)   {:6.2} {:7.2} {:7.2}",
        reranked.p50, reranked.p95, reranked.p99
    );
    println!(
        "\ncontext tax (tokens, memory profile = {} tools)",
        crate::Profile::Memory.tool_names().len()
    );
    println!("  whole corpus in prompt   {:>10.0}", corpus_tokens);
    println!("  tool schema              {:>10.0}", schema_tokens);
    // Named for what it is: `mem_search` returns entity names and scores, so
    // this is the cost of the *result list*, not of the documents behind it. A
    // host that then reads a hit pays that document's text on top — measured
    // here as the corpus figure divided by the documents retrieved.
    println!(
        "  result list (any@10, reranked) {:>6.0}  names+scores only",
        reranked.avg_payload_tokens
    );
    let carried = schema_tokens + reranked.avg_payload_tokens;
    println!(
        "  schema + payload         {:>10.0}   ({:.2}% of the corpus, {:.0}x smaller)",
        carried,
        carried / corpus_tokens.max(1.0) * 100.0,
        corpus_tokens / carried.max(1.0)
    );
    println!("=== end evidence run ===\n");

    // A measurement that silently produced nothing is worse than no measurement.
    assert!(questions >= 1, "too few questions to report: {questions}");
    assert!(corpus.docs() >= 1, "empty corpus");
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
/// Read a JSONL file: one `Value` per non-empty line.
///
/// MemoryArena and HaluMem both ship `.jsonl`. Feeding them to the JSON-array path
/// fails on the first byte with a parse error that names the wrong cause, so JSONL is a
/// first-class input shape here rather than something the array path is stretched to fit.
fn read_jsonl(path: &str) -> Result<Vec<Value>> {
    let raw = std::fs::read_to_string(path)?;
    let mut out = Vec::new();
    for (n, line) in raw.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let value: Value = serde_json::from_str(line)
            .map_err(|e| anyhow::anyhow!("{path}: line {} is not JSON: {e}", n + 1))?;
        out.push(value);
    }
    if out.is_empty() {
        anyhow::bail!("{path} yielded no records");
    }
    Ok(out)
}
/// Turn a session's turns into the document body written to disk.
fn doc_text(turns: impl IntoIterator<Item = (String, String)>) -> String {
    turns
        .into_iter()
        .map(|(speaker, text)| format!("{speaker}: {text}"))
        .collect::<Vec<_>>()
        .join("\n")
}
/// Write a machine-readable report when `MEMNOTH_EVAL_REPORT` names a path.
///
/// Off by default: the fast inner loop prints and exits. Named on the runs whose numbers
/// are meant to leave this machine, which is the only place provenance earns its cost.
/// Per-question detail, optional. Flat aggregates say a run scored 92%; only the rows say
/// *which* questions failed and whether the reader abstained or answered wrong, which is
/// the difference between tuning the retrieval and tuning the contract.
fn record_report_rows(kind: &str, dataset: &str, metrics: Value, rows: Value) -> Result<()> {
    let mut metrics = metrics;
    metrics["per_question"] = rows;
    record_report(kind, dataset, metrics)
}
fn record_report(kind: &str, dataset: &str, metrics: Value) -> Result<()> {
    let Some(path) = std::env::var("MEMNOTH_EVAL_REPORT")
        .ok()
        .filter(|p| !p.trim().is_empty())
    else {
        return Ok(());
    };
    let mut body = run_provenance(dataset);
    body["kind"] = json!(kind);
    body["metrics"] = metrics;
    // A report carrying a manifest is a publishable result: refuse to write it
    // if any required field is missing or a secret escaped redaction. Reports
    // with no manifest (the fast inner loop) are unaffected.
    for pointer in ["/eval_manifest", "/metrics/eval_manifest"] {
        if let Some(manifest) = body.pointer(pointer) {
            guard_publishable_manifest(manifest)?;
        }
    }
    // **Create the parent rather than trusting it to exist.** Measured the hard way: an arm launched
    // with a *relative* artifact directory ran its whole 48-question shard and then died here with
    // `os error 3`, because the harness executes with its cwd at the repo root while the shell had
    // created the directory beside the launcher. Every question of a 25-minute run was lost to a
    // missing `mkdir` in a path the operator had already created — the artifacts are the only copy
    // of a run's evidence, so the writer is the wrong place to be strict about the filesystem.
    if let Some(parent) = std::path::Path::new(&path).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(&body)?))?;
    println!("report: wrote {path} (kind={kind})");
    Ok(())
}
/// `kilo_chat` against a named model.
///
/// Split out so the *reader* and the *judge* can be different models without either
/// becoming unnameable. A pipeline whose answerer and judge are both "some model" is
/// not a reproducible result, so both names are printed and both are selectable.
/// POST a JSON body to `url` via curl, **through a temp file**.
///
/// This function exists because of a bug that silently shaped today's results: every
/// provider call passed the request body as a curl **argument**, and Windows caps a single
/// process command line near 32K characters (`CreateProcess` → `WinError 206: The filename
/// or extension is too long`). A 6K-character context worked; the moment the evidence
/// budget reached the reference harness's shape (~160K chars), *every* reader call failed
/// before it left the machine — and was recorded as an abstention.
///
/// A body passed with `--data-binary @file` has no such limit. The file is unique per call
/// (pid + a counter) so concurrent workers cannot overwrite each other's requests.
pub(crate) fn curl_post_json(
    url: &str,
    headers: &[String],
    body: &Value,
    timeout_s: u32,
) -> Result<String> {
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "memnoth-e2e-body-{}-{}.json",
        std::process::id(),
        SEQ.fetch_add(1, AtomicOrdering::SeqCst)
    ));
    std::fs::write(&path, body.to_string())
        .with_context(|| "failed to stage the request body for curl")?;
    let mut cmd = std::process::Command::new("curl.exe");
    cmd.arg("-s").arg("-m").arg(timeout_s.to_string());
    for h in headers {
        cmd.arg("-H").arg(h);
    }
    cmd.arg("--data-binary")
        .arg(format!("@{}", path.display()))
        .arg(url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let out = cmd.output();
    // The body file is staging, not a record: removed whether the call succeeded or not.
    let _ = std::fs::remove_file(&path);
    let out = out?;
    if !out.status.success() {
        anyhow::bail!("curl http status {}", out.status);
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}
/// Drop a line's list marker so `- Zara boots` and `2. Zara boots` compare equal.
fn strip_item_bullet(line: &str) -> String {
    let t = line.trim_start_matches(|c: char| {
        matches!(
            c,
            '-' | '*' | '\u{2022}' | '\u{00b7}' | '\u{2013}' | '\u{2014}'
        )
    });
    let t = t.trim_start();
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty() {
        let rest = &t[digits.len()..];
        if let Some(after) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')')) {
            return after.trim_start().to_string();
        }
    }
    t.to_string()
}
/// A persona-map line split for clustering: `(topic, body)`.
///
/// The persona contract emits `PREF <topic>: …`, `CHANGE <topic>: … BECAUSE …`, `CONSTRAINT: …`,
/// `FACT: …`. The topic is empty for the last two (they are attributes, not topics), and the body
/// is everything after the form word. `None` when the line is not one of the four forms — the
/// caller must never feed a prose line or a refusal into the clustering.
fn persona_line_parts(line: &str) -> Option<(String, String)> {
    let mut t = line
        .trim()
        .trim_start_matches(|c: char| c == '-' || c == '*' || c.is_whitespace())
        .trim();
    // Tolerate an enumerated reply ("1. PREF coffee: …"): the contract asks for one line per
    // fact, and a model that numbers its lines is still speaking the contract.
    if let Some((first, rest)) = t.split_once(char::is_whitespace)
        && !rest.trim().is_empty()
        && first
            .trim_end_matches('.')
            .chars()
            .all(|c| c.is_ascii_digit())
        && first
            .trim_end_matches('.')
            .chars()
            .any(|c| c.is_ascii_digit())
    {
        t = rest.trim();
    }
    let (form, rest) = match t.split_once(char::is_whitespace) {
        Some((f, r)) if !f.contains(':') => (f.to_string(), r.trim().to_string()),
        _ => {
            let (f, r) = t.split_once(':')?;
            (f.to_string(), r.trim().to_string())
        }
    };
    if rest.is_empty() {
        return None;
    }
    match form.to_ascii_uppercase().as_str() {
        "PREF" | "CHANGE" => {
            let (topic, body) = rest.split_once(':').unwrap_or(("", rest.as_str()));
            let body = body.trim();
            // A form with no statement is not mergeable material — `PREF coffee:` carries no fact,
            // and letting it cluster would put it in a merge prompt as if it said something.
            if body.is_empty() {
                return None;
            }
            Some((topic.trim().to_string(), body.to_string()))
        }
        "CONSTRAINT" | "FACT" => Some((String::new(), rest)),
        _ => None,
    }
}
/// A line's `(topic tokens, body tokens)`; on an unparseable line both are empty so it can never
/// match anything.
fn persona_line_tokens(line: &str) -> (Vec<String>, Vec<String>) {
    match persona_line_parts(line) {
        Some((topic, body)) => (persona_tokens(&topic), persona_tokens(&body)),
        None => (Vec::new(), Vec::new()),
    }
}
/// Most profile documents one persona may contribute (`MEMNOTH_E2E_PROFILE_MAX`, default 60).
fn e2e_profile_max_lines() -> usize {
    std::env::var("MEMNOTH_E2E_PROFILE_MAX")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(60)
}
/// O-Mem's merge half (`preference_persona` / `attr_persona` generation): one LLM call per cluster,
/// strongest cluster first, capped. Returns the merged lines and the cost.
fn persona_merge_lines(lines: &[String], model: &str, api_key: &str) -> (Vec<String>, MergeStats) {
    let mut stats = MergeStats::default();
    let (clusters, split) = persona_clusters(lines);
    stats.split = split;
    if clusters.is_empty() {
        return (Vec::new(), stats);
    }
    let mut order: Vec<(f64, usize)> = clusters
        .iter()
        .enumerate()
        .map(|(ci, c)| (persona_cluster_score(c, lines), ci))
        .collect();
    order.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.1.cmp(&b.1))
    });

    let max_calls = e2e_persona_merge_max();
    let mut merged: Vec<String> = Vec::new();
    let mut seen_merged = std::collections::HashSet::new();
    for (_, ci) in order {
        if stats.calls >= max_calls {
            stats.skipped += 1;
            continue;
        }
        let cluster_lines: Vec<String> = clusters[ci].iter().map(|i| lines[*i].clone()).collect();
        let prompt = persona_merge_prompt(&cluster_lines);
        stats.calls += 1;
        match with_reader_retries(|| {
            e2e_reader_call(api_key, model, E2E_PERSONA_MERGE_SYSTEM, &prompt)
        }) {
            Ok(reply) => {
                for raw in reply.lines() {
                    let t = raw.trim();
                    if map_reply_is_empty(t) || persona_line_parts(t).is_none() {
                        continue;
                    }
                    if seen_merged.insert(t.to_ascii_lowercase()) {
                        merged.push(t.to_string());
                    }
                }
            }
            Err(_) => {
                stats.failures += 1;
            }
        }
    }
    (merged, stats)
}
/// The ingest-time profile: read the persona's whole history in chunks under the persona contract,
/// dedup the lines across chunks, then cluster→merge them into consolidated profile lines.
///
/// Returns merged lines **and** the unmerged originals: the merged statements are the better
/// retrieval surface, but a line no cluster claimed is still evidence and must stay searchable in
/// its own words. The document cap (`MEMNOTH_E2E_PROFILE_MAX`) is applied by [`profile_docs`].
fn persona_profile_lines(group: &Group, model: &str, api_key: &str) -> Vec<String> {
    let texts: Vec<String> = group.docs.iter().map(|d| d.text.clone()).collect();
    let chunks = profile_chunks(&texts, e2e_profile_chunk());
    if chunks.is_empty() {
        return Vec::new();
    }
    E2E_PROFILE_GROUPS.fetch_add(1, Ordering::Relaxed);
    // The map concurrency, not a second smaller constant: the 135-sample's 106 personas are 2 548
    // chunks, and at 8 in flight that is ~2 h of ingest before the first question is asked. The
    // question-time map already runs at this width, so the provider has been asked for it before.
    let concurrency = e2e_map_concurrency().clamp(1, 16);
    let mut lines: Vec<String> = Vec::new();
    for batch in chunks.chunks(concurrency) {
        let replies: Vec<Option<String>> = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .iter()
                .map(|chunk| {
                    let prompt = e2e_persona_map_prompt(chunk, "", "whole-history");
                    let model = model.to_string();
                    let key = api_key.to_string();
                    scope.spawn(move || {
                        E2E_PROFILE_CALLS.fetch_add(1, Ordering::Relaxed);
                        with_reader_retries(|| {
                            e2e_reader_call(&key, &model, E2E_MAP_SYSTEM_PERSONA, &prompt)
                        })
                        .ok()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().ok().flatten())
                .collect()
        });
        for r in replies.into_iter().flatten() {
            for raw in r.lines() {
                let t = raw.trim();
                if map_reply_is_empty(t) || persona_line_parts(t).is_none() {
                    continue;
                }
                lines.push(t.to_string());
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut uniq: Vec<String> = Vec::new();
    for l in lines {
        if seen.insert(l.to_ascii_lowercase()) {
            uniq.push(l);
        }
    }
    E2E_PROFILE_LINES.fetch_add(uniq.len(), Ordering::Relaxed);
    if uniq.len() < 2 {
        return uniq;
    }
    let (merged, st) = persona_merge_lines(&uniq, model, api_key);
    E2E_PROFILE_MERGE_CALLS.fetch_add(st.calls, Ordering::Relaxed);
    E2E_PROFILE_SPLIT.fetch_add(st.split, Ordering::Relaxed);
    E2E_PROFILE_SKIPPED.fetch_add(st.skipped, Ordering::Relaxed);
    E2E_PROFILE_FAILURES.fetch_add(st.failures, Ordering::Relaxed);
    let mut out = merged;
    out.extend(uniq);
    out
}
/// What the reader line should say. **This is not cosmetic.** With
/// `MEMNOTH_E2E_READER=gemini` the banner used to print `e2e_model()` — the *kilo* default —
/// because that is the variable the kilo branch reads. A run answered entirely by Gemini then
/// opened with a header naming a Klein model it never called, and a header that names the
/// wrong reader makes the whole row unreproducible. Same class of defect as printing
/// `numbered` evidence for a run that omitted the numbers.
fn e2e_reader_label() -> String {
    // The whole pool, joined, because a header that names one of three readers is as
    // misleading as one that names none of them.
    e2e_reader_pool().join("+")
}
/// Whether the **question is asking for a recommendation** — a judgement about wording, never about
/// the benchmark's class label.
///
/// The label rule is the same one [`sweep_applies`] and `Job::category` follow: a clause that fires
/// only on rows the dataset has labelled is a clause the shipped pipeline does not have, and the
/// label is only known because the dataset said so. Wording generalises; a label does not.
/// The preference contract for one question: the shipping recommendation text, or its rubric-shaped
/// variant when `MEMNOTH_E2E_RUBRIC_CLAUSE` is on.
///
/// The gate is deliberately the **shipping** gate — same family switch, same recommendation
/// recognition — so an arm that turns the variant on changes the text and nothing else, and the two
/// arms cover exactly the same questions. A variant that also widened its own coverage would be two
/// changes in one cell, which is how this lane has twice read a prompt change as a regression.
fn preference_clause_text(family: &str, question: &str) -> &'static str {
    if !(e2e_preference_clause_enabled(family) && looks_like_a_recommendation_question(question)) {
        return "";
    }
    if e2e_rubric_clause_enabled() {
        PREFERENCE_RUBRIC_CLAUSE
    } else {
        PREFERENCE_CLAUSE
    }
}
/// The reader-facing text of one fact: the session's date as the header (unchanged — both the reader
/// and [`session_date`] read it there), then **one** bracketed group carrying the fact's other two
/// dates, then the fact's own words.
///
/// One group, not two, and on one line on purpose: [`fact_core`] strips it for duplicate detection, so
/// the same fact said twice with a different `when` still collapses to one item.
fn fact_doc_text(date: &str, fact: &Fact) -> String {
    let mut tags: Vec<String> = Vec::new();
    if let Some(r) = &fact.referenced {
        tags.push(format!("on {r}"));
    }
    if let Some(w) = &fact.when {
        tags.push(format!("said \"{w}\""));
    }
    // `medium` is the absence of a signal, so rendering it would put a tag on nearly every item and
    // dilute the two that carry information.
    if let Some(p) = &fact.priority {
        let p = p.to_ascii_lowercase();
        if p == "high" || p == "low" {
            tags.push(format!("priority: {p}"));
        }
    }
    let body = if tags.is_empty() {
        fact.text.trim().to_string()
    } else {
        format!("[{}] {}", tags.join(", "), fact.text.trim())
    };
    with_session_date(date, body)
}
/// The speaker of a `speaker: text` line, when the line is one.
///
/// Bounded to a short head so a line that *contains* a colon - a URL, a timestamp, a list - cannot be
/// mistaken for a new turn, which would split a fact in half and attribute the tail to nobody.
fn split_speaker_line(line: &str) -> Option<(&str, &str)> {
    let (head, rest) = line.split_once(':')?;
    if head.len() > 16 || head.contains("  ") {
        return None;
    }
    let h = head.trim().to_ascii_lowercase();
    matches!(
        h.as_str(),
        "user" | "assistant" | "human" | "ai" | "system" | "speaker" | "party" | "agent"
    )
    .then_some((head.trim(), rest))
}
