/// Deepest rank scored. 10 keeps the table narrow and matches the R@10 rivals
/// publish; `any@10` is the ceiling any figure below is measured against.
///
/// W1.3 asks for the sweep (10 / 20 / 50) we had never run while shipping
/// `top_k = 10` — and the strongest rival in this lane publishes `top_k = 20`,
/// which makes the value a *comparability* decision as much as a quality one. The
/// default stays 10; `MEMNOTH_EVIDENCE_TOP_K` produces the other points through
/// the shipping code path rather than a second copy of it.
fn top_k() -> usize {
    std::env::var("MEMNOTH_EVIDENCE_TOP_K")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|k| *k > 0)
        .unwrap_or(TOP_K)
}
/// The built-in corpus: `entities` documents, `questions` questions, each with a
/// gold document whose name tokens are shared with a dozen distractors.
fn synthetic_corpus(entities: usize, questions: usize, seed: u64) -> Corpus {
    let mut rng = Rng::new(seed);
    let mut docs: Vec<Doc> = Vec::with_capacity(entities);
    let mut qs: Vec<Question> = Vec::with_capacity(questions);
    for i in 0..entities {
        let topic = TOPICS[i % TOPICS.len()];
        // The gold discriminator is the trailing number, and the topic is shared
        // with every document on it — so only recall@k, never a lucky
        // exact-match, can separate them.
        let id = format!("{}-{:03}", topic.replace(' ', "-"), i / TOPICS.len());
        let text: Vec<String> = (0..3)
            .map(|f| {
                format!(
                    "{} instance-{:03} {} (run {})",
                    topic,
                    i / TOPICS.len(),
                    DETAILS[(i + f) % DETAILS.len()],
                    rng.below(1000)
                )
            })
            .collect();
        docs.push(Doc {
            id,
            text: text.join("\n"),
        });
    }
    for q in 0..questions {
        let gold_index = q % entities.max(1);
        let topic = TOPICS[gold_index % TOPICS.len()];
        // The question repeats the topic (so distractors compete) and adds one
        // detail that only the gold document carries.
        qs.push(Question {
            question_id: format!("synth-q{}", qs.len()),
            question_date: String::new(),
            category: None,
            gold_nuggets: Vec::new(),
            gold_order: Vec::new(),
            text: format!(
                "what does {} instance-{:03} do",
                topic,
                gold_index / TOPICS.len()
            ),
            gold: vec![docs[gold_index].id.clone()],
            answer: None,
        });
    }
    Corpus {
        dataset: "built-in synthetic corpus (regression baseline)".to_string(),
        groups: vec![Group {
            name: "synthetic".to_string(),
            docs,
            questions: qs,
        }],
    }
}
/// Mean and sample standard deviation, or `None` for fewer than two samples.
///
/// W6.3 needs this and `percentile` does not provide it: a judge repeat count buys
/// nothing unless the *spread* across repeats is reported, because an 88% and a
/// 91% score are the same number when the instrument's own σ is two points.
fn mean_and_sd(values: &[f64]) -> Option<(f64, f64)> {
    if values.len() < 2 {
        return None;
    }
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0);
    Some((mean, variance.sqrt()))
}
/// The most common string, ties broken by the order the votes arrived (which is the
/// order they were asked, and therefore stable across runs).
///
/// Used for reader self-consistency. Exact-match rather than fuzzy on purpose: two
/// votes that differ only in wording are a *formatting* difference, and counting them
/// as disagreement would overstate instability while counting them as agreement would
/// hide a genuinely different answer.
fn majority(votes: &[String]) -> Option<String> {
    if votes.is_empty() {
        return None;
    }
    let mut best: Option<(usize, &String)> = None;
    for (index, candidate) in votes.iter().enumerate() {
        let count = votes.iter().filter(|v| *v == candidate).count();
        let better = match best {
            None => true,
            Some((best_count, _)) => count > best_count,
        };
        if better {
            // Earlier index wins ties, so the choice does not depend on hash order.
            let _ = index;
            best = Some((count, candidate));
        }
    }
    best.map(|(_, winner)| winner.clone())
}
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}
/// Estimated tokens in **prose** (documents, evidence text, answers).
fn tokens(text: &str) -> f64 {
    text.chars().count() as f64 / CHARS_PER_TOKEN_PROSE
}
/// A retrieved entity name back to the doc id ground truth speaks in: the
/// haystack is written as `{id}.md`, and `mem_ingest` names the file entity by
/// its path, so the stem *is* the evidence id.
fn doc_id_of(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string())
}
fn merge(into: &mut Tally, from: Tally) {
    for (a, b) in into.any_at.iter_mut().zip(from.any_at) {
        *a += b;
    }
    for (a, b) in into.all_at.iter_mut().zip(from.all_at) {
        *a += b;
    }
    // W1.3: the depth travels with the counts. Merging a `top_k=50` group into a
    // `top_k=10` accumulator would read `any_at[50]` as if it were `any_at[10]`,
    // which is the exact class of error the sweep exists to avoid — so the wider of
    // the two wins and the report names it.
    into.depth = into.depth.max(from.depth);
    into.rr_sum += from.rr_sum;
    into.questions += from.questions;
    into.latencies.extend(from.latencies);
    into.payload_tokens += from.payload_tokens;
}
/// Map a `question_type` string to its category number.
///
/// `None` for an unknown class rather than a default: a class added in a future revision
/// must show up as unlabelled, not borrow another class's name (or its gate).
fn lme_category(question_type: &str) -> Option<u32> {
    LME_CATEGORIES
        .iter()
        .position(|c| *c == question_type.trim())
        .map(|i| LME_CATEGORY_BASE + i as u32)
}
fn ama_category(task_type: &str) -> Option<u32> {
    let t = task_type
        .trim()
        .to_ascii_lowercase()
        .replace([' ', '-'], "_");
    AMA_TASK_TYPES
        .iter()
        .position(|c| *c == t)
        .map(|i| AMA_CATEGORY_BASE + i as u32)
}
/// The published targets for one benchmark family, as `(metric, target, what it is)`.
///
/// Empty for an unrecognised dataset: a verdict is not printed rather than guessed,
/// because a target applied to the wrong benchmark is worse than no line at all.
///
/// The third column exists because `any@5`, `any@10` and `any@1` are **not**
/// interchangeable — rivals publish "R@5" under at least three incompatible readings,
/// and `any@1` has no published counterpart at all. Naming what each row is makes a
/// printed verdict impossible to quote against the wrong metric by accident.
fn tier_targets(family: &str) -> &'static [(&'static str, f64, &'static str)] {
    match family {
        "locomo" => &[
            ("any@5", 95.0, "the metric rivals publish as R@5"),
            ("any@10", 98.0, "the ceiling — no ordering rule can beat it"),
            ("any@1", 95.0, "strict internal; no rival publishes it"),
        ],
        "longmemeval" => &[
            ("any@5", 98.0, "the metric rivals publish as R@5"),
            ("any@10", 99.0, "the ceiling — no ordering rule can beat it"),
            ("any@1", 95.0, "strict internal; no rival publishes it"),
        ],
        _ => &[],
    }
}
/// The published **E2E** targets, as `(tier, target, what it is)`.
///
/// Separate from the retrieval targets because the two halves have different
/// populations and different failure modes: a retrieval target is bounded by a ceiling
/// that can be computed from the run, while an E2E target is bounded by a *reader* and
/// a *judge*, neither of which the run can bound for itself. Keeping them apart is what
/// stops a strong retrieval number from being quoted as an E2E result.
fn e2e_tier_targets(family: &str) -> &'static [(&'static str, f64, &'static str)] {
    match family {
        "locomo" => &[
            ("tier 2", 90.0, "credible end-to-end answering"),
            ("tier 3", 95.0, "the line this lane is chasing"),
        ],
        "longmemeval" => &[
            ("tier 2", 92.0, "at the published frontier"),
            ("tier 3", 95.0, "the line this lane is chasing"),
        ],
        _ => &[],
    }
}
/// The E2E tier verdict, as lines of data.
///
/// The one hard rule is the **full-run gate**: a tier is a statement about the whole
/// set, and a rate from a sampled run is a *different measurement*. The eligible count
/// is passed in rather than hard-coded to 500, so a dataset that grows cannot silently
/// turn a full run into a "sampled" one or a sample into a "full" one — the gate
/// tracks the loader, which is the only thing that knows how many questions exist.
///
/// The variance line is printed either way. A tier met at one judge run and one reader
/// vote is met by a coin as much as by the system, and shipping the point estimate
/// without the spread is how a published number becomes unreproducible.
fn e2e_tier_verdict(
    family: &str,
    asked: usize,
    eligible: usize,
    accuracy_pct: f64,
    sigma_pct: Option<f64>,
) -> Vec<String> {
    let targets = e2e_tier_targets(family);
    if targets.is_empty() {
        // **A stated absence, not an empty list.** This used to return `Vec::new()`, and the caller
        // writes its report *only when the verdict is non-empty* — so every benchmark with no
        // published target (BEAM, the agentic families, PersonaMem) printed its whole per-class
        // table and then saved **nothing**: no `by_class`, no `per_question`, no provenance. The
        // hypotheses artifact still landed, which is what made the loss quiet. BEAM's first smoke
        // run was exactly this: a 20-question table on stdout and an empty `beam-reports/`.
        return vec![format!(
            "  verdict WITHHELD: no published target is defined for family `{family}` — the class \
             table above is this run's measurement, and there is nothing on record to compare it \
             to. This line exists so the run still writes its report."
        )];
    }
    if asked == 0 {
        // Same reason: a run that asked nothing is a fact worth persisting, not a reason to write
        // no report at all.
        return vec![
            "  verdict WITHHELD: 0 question(s) asked — a run that measured nothing has no rate to \
             compare to any target"
                .to_string(),
        ];
    }
    if eligible == 0 || asked < eligible {
        return vec![format!(
            "  verdict WITHHELD: {asked} of {eligible} eligible questions asked — a tier is a \
             full-set statement, and a sampled rate is a different measurement"
        )];
    }
    let mut out: Vec<String> = targets
        .iter()
        .map(|(tier, target, what)| {
            format!(
                "  {tier:<7} E2E target >= {target:>5.1}   got {accuracy_pct:>5.1}%   {:<5} {what}",
                if accuracy_pct >= *target {
                    "MET"
                } else {
                    "MISS"
                }
            )
        })
        .collect();
    out.push(match sigma_pct {
        Some(s) => format!(
            "  variance: sigma {s:.2} pp across judge runs — quote this beside the figure, \
             never instead of it"
        ),
        None => "  variance: NOT MEASURED (1 judge run and 1 reader vote). Set \
                 MEMNOTH_E2E_JUDGE_RUNS=3 and MEMNOTH_E2E_VOTES=3 before quoting any figure."
            .to_string(),
    });
    out
}
/// The tier verdict, as **lines of data** rather than printed text, so the arithmetic
/// can be asserted in a test.
///
/// Three properties are enforced here and each one is a claim this project has already
/// got wrong by hand once:
///
/// 1. **A capped run may not claim a tier.** The fast inner loop samples 60 groups;
///    a target measured on 60 is a different measurement, and the line says so.
/// 2. **The targets are defined at `top_k = 10`.** The depth sweep runs the same arms
///    at other depths, and comparing those to a `10` target would report an artefact of
///    the sweep as a retrieval result.
/// 3. **The ceiling is printed beside every target.** `any@1 ≤ any@5 ≤ any@10`, so a
///    target above the best measured `any@10` is unreachable by reranking at all — the
///    pool has to gain candidates first. That is the whole reason the union arm exists,
///    and it is the single thing a reader of the table is most likely to miss.
fn tier_verdict(family: &str, top_k: usize, capped: bool, measured: &[ArmMetrics]) -> Vec<String> {
    let targets = tier_targets(family);
    if targets.is_empty() || measured.is_empty() {
        return Vec::new();
    }
    if top_k != 10 {
        return vec![format!(
            "  verdict WITHHELD: the published targets are defined at top_k=10 and this run \
             used top_k={top_k} — a sweep is not a target measurement"
        )];
    }
    let value = |m: &ArmMetrics, metric: &str| match metric {
        "any@1" => m.any1,
        "any@5" => m.any5,
        _ => m.any10,
    };
    let ceiling = measured.iter().map(|m| m.any10).fold(0.0_f64, f64::max);
    let mut out = vec![format!(
        "  ceiling (best any@10 over {} arms) {ceiling:.1}% — a target above this cannot be \
         reached by any ordering rule; it needs new candidates",
        measured.len()
    )];
    for (metric, target, what) in targets {
        let best = measured
            .iter()
            .max_by(|a, b| {
                value(a, metric)
                    .partial_cmp(&value(b, metric))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .expect("measured is non-empty");
        let got = value(best, metric);
        out.push(format!(
            "  {metric:<7} target >= {target:>5.1}   best {got:>5.1}%  ({:<20}) {:<5} {what}{}",
            best.name,
            if got >= *target { "MET" } else { "MISS" },
            if got < *target && *target > ceiling {
                "  [UNREACHABLE by reranking]"
            } else {
                ""
            }
        ));
    }
    if capped {
        out.push(
            "  SAMPLED RUN — the lines above are per-sample rates, not a tier claim. Re-run \
             uncapped on the full dataset before publishing any of them."
                .to_string(),
        );
    }
    out
}
/// The retrieval arena: every fusion variant and the control, on the same corpus,
/// the same questions, and one shared vault per group.
///
/// `#[ignore]`d like the evidence run, because it is a measurement and not an
/// assertion. The rule it enforces is the one that matters to a leaderboard claim:
/// no variant is accepted as *the* ranker — including the one this lane ships as
/// the default — without this table having been run first.
/// `(shard, shards)` for splitting the CPU-bound arena across processes.
///
/// WHY: the arena is a single-threaded sweep, so on a 16-core box it used one core and a
/// full LoCoMo pass took tens of minutes. `MEMNOTH_EVIDENCE_SHARDS=n` plus
/// `MEMNOTH_EVIDENCE_SHARD=i` scores a disjoint 1/n slice, so N processes finish in ~1/N
/// the wall clock. The corpus is still ingested in full by every shard — only which groups
/// are *scored* differs — so recall stays comparable and the shard tables sum to the whole.
fn evidence_shards() -> (usize, usize) {
    let shards = std::env::var("MEMNOTH_EVIDENCE_SHARDS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 1)
        .unwrap_or(1);
    let shard = std::env::var("MEMNOTH_EVIDENCE_SHARD")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(shards.saturating_sub(1));
    (shard, shards)
}
/// The selector's decision, as a function of the name and the three needle classes.
///
/// Split out of `selected_arms` so it can be tested without the process environment: `set_var` is
/// process-global and would race every other test in this binary, which is precisely why the
/// exact-needle bug shipped — the only way to exercise the selector was an env var and a
/// 20-minute sweep, so nothing exercised it.
fn arm_matches(name: &str, includes: &[&str], exacts: &[&str], excludes: &[&str]) -> bool {
    let display = name.to_ascii_lowercase();
    let label = arm_label(name).to_ascii_lowercase();
    // Exclusion first, and against both forms, so `bm25,!llm` reads as "the bm25 family, but not
    // the arms that call a model" whichever form the exclusion was written against.
    if excludes
        .iter()
        .any(|x| display.contains(*x) || label.contains(*x))
    {
        return false;
    }
    // An exact needle selects only on equality. It deliberately does **not** fall back to
    // substring, or `=prf` would silently select the two LLM arms it exists to avoid.
    if exacts.iter().any(|x| label == *x || display == *x) {
        return true;
    }
    includes.iter().any(|n| display.contains(n))
}
fn selected_arms() -> Option<Vec<usize>> {
    let raw = std::env::var("MEMNOTH_ARMS").ok()?;
    let needles: Vec<String> = raw
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if needles.is_empty() {
        return None;
    }
    let includes: Vec<&str> = needles
        .iter()
        .filter(|n| !n.starts_with('=') && !n.starts_with('!'))
        .map(String::as_str)
        .collect();
    let exacts: Vec<&str> = needles.iter().filter_map(|n| n.strip_prefix('=')).collect();
    let excludes: Vec<&str> = needles.iter().filter_map(|n| n.strip_prefix('!')).collect();
    Some(
        ARMS.iter()
            .enumerate()
            .filter(|(_, a)| arm_matches(a.name, &includes, &exacts, &excludes))
            .map(|(i, _)| i)
            .collect(),
    )
}
#[test]
#[ignore = "retrieval arena; run explicitly with --ignored --nocapture"]
fn evidence_fusion_arena() -> Result<()> {
    let dataset = std::env::var("MEMNOTH_EVIDENCE_DATASET").ok();
    let group_cap: Option<usize> = std::env::var("MEMNOTH_EVIDENCE_GROUPS")
        .ok()
        .and_then(|v| v.parse().ok());
    let mut corpus = match dataset.as_deref() {
        Some(path) => load_dataset(path)?,
        None => synthetic_corpus(
            std::env::var("MEMNOTH_EVIDENCE_ENTITIES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(400usize),
            std::env::var("MEMNOTH_EVIDENCE_QUESTIONS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(100usize),
            std::env::var("MEMNOTH_EVIDENCE_SEED")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0xE71D_E5CE),
        ),
    };
    let available_groups = corpus.groups.len();
    if let Some(cap) = group_cap
        && cap < available_groups
    {
        // Stride, not truncate: see the evidence run for why a prefix would
        // sample one question type and call it the dataset.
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

    // Arm selection. Resolved before any work so an unmatched selector fails immediately
    // rather than after a 20-minute run that produces an empty table.
    let selected = match selected_arms() {
        Some(sel) if sel.is_empty() => anyhow::bail!(
            "MEMNOTH_ARMS={:?} matched none of the {} arms — forms are `label` (substring), \
             `=label` (exact match on the label half of the display name) and `!text` (exclude)",
            std::env::var("MEMNOTH_ARMS").unwrap_or_default(),
            ARMS.len()
        ),
        other => other,
    };

    let root = std::env::temp_dir().join(format!("memnoth-mcp-arena-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;

    println!("\n=== memnoth retrieval arena ===");
    println!("dataset: {}", corpus.dataset);
    println!(
        "config: groups={}/{} documents={} questions={} top_k={} seed={}",
        corpus.groups.len(),
        available_groups,
        corpus.docs(),
        corpus.questions(),
        top_k(),
        std::env::var("MEMNOTH_EVIDENCE_SEED").unwrap_or_else(|_| "default".into())
    );
    println!(
        "arms: {}/{} — {}",
        selected.as_ref().map(|s| s.len()).unwrap_or(ARMS.len()),
        ARMS.len(),
        match &selected {
            None => "all (set MEMNOTH_ARMS to measure one component)".to_string(),
            Some(sel) => sel
                .iter()
                .map(|i| ARMS[*i].name)
                .collect::<Vec<_>>()
                .join(", "),
        }
    );

    let mut totals = vec![Tally::at_depth(top_k()); ARMS.len()];
    let started = Instant::now();
    let (shard, shards) = evidence_shards();
    let scored_total = corpus
        .groups
        .iter()
        .enumerate()
        .filter(|(i, _)| shards <= 1 || i % shards == shard)
        .count();
    let mut scored = 0usize;
    for (index, group) in corpus.groups.iter().enumerate() {
        if shards > 1 && index % shards != shard {
            continue;
        }
        scored += 1;
        let tallies = measure_group_arena(&root, index, group, &selected)?;
        for (into, from) in totals.iter_mut().zip(tallies) {
            merge(into, from);
        }
        // A multi-minute run with no output is indistinguishable from a hang; one
        // line per group is the cheapest proof the harness is alive. The shard is
        // named in every line so N parallel logs stay tellable apart.
        println!(
            "  [shard {shard}/{shards}] group {scored}/{scored_total} #{} {} — {:.1}s",
            index + 1,
            group.name,
            started.elapsed().as_secs_f64()
        );
    }
    if shards > 1 {
        println!(
            "NOTE: shard {shard} of {shards} — scored {scored_total}/{} groups with the full corpus \
             ingested; only the *scored* slice differs, so recall is comparable across shards.",
            corpus.groups.len()
        );
    }

    println!(
        "\n{:<20} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>6} {:>7} {:>7} {:>9}",
        "arm",
        "any@1",
        "any@3",
        "any@5",
        "any@10",
        "all@3",
        "all@10",
        "MRR",
        "p50ms",
        "p95ms",
        "payload"
    );
    for (arm, tally) in ARMS.iter().zip(&totals) {
        // An arm with no observations was not selected. Omitting it is the honest
        // presentation: a 0.0% row would read as a catastrophic result.
        if tally.questions == 0 {
            continue;
        }
        let m = tally.clone().finish();
        println!(
            "{:<20} {:>6.1}% {:>6.1}% {:>6.1}% {:>6.1}% {:>6.1}% {:>6.1}% {:>6.3} {:>7.2} {:>7.2} {:>9.0}",
            arm.name,
            m.any1 * 100.0,
            m.any3 * 100.0,
            m.any5 * 100.0,
            m.any_k * 100.0,
            m.all3 * 100.0,
            m.all_k * 100.0,
            m.mrr,
            m.p50,
            m.p95,
            m.avg_payload_tokens
        );
    }
    // ---- tier verdict ---------------------------------------------------------
    // Printed, and computed from *this run's* numbers, because the arithmetic is the
    // argument: `any@1 ≤ any@5 ≤ any@10`, so a metric can only reach its target if the
    // ceiling is already above it, and a table whose any@5 exceeds its any@10 is a bug
    // rather than a result. See `tier_verdict` for what it refuses to claim.
    {
        let measured: Vec<ArmMetrics> = ARMS
            .iter()
            .zip(&totals)
            .filter(|(_, tally)| tally.questions > 0)
            .map(|(arm, tally)| {
                let m = tally.clone().finish();
                ArmMetrics {
                    name: arm.name,
                    any1: m.any1 * 100.0,
                    any5: m.any5 * 100.0,
                    any10: m.any_k * 100.0,
                }
            })
            .collect();
        let capped = corpus.groups.len() < available_groups;
        let lines = tier_verdict(corpus.family(), top_k(), capped, &measured);
        if !lines.is_empty() {
            println!(
                "\ntier verdict — retrieval half · {} · groups {}/{} · questions {} · top_k {}",
                corpus.dataset,
                corpus.groups.len(),
                available_groups,
                corpus.questions(),
                top_k()
            );
            for line in &lines {
                println!("{line}");
            }
        }
        // The machine-readable half. The table above is for a human reading a run; this
        // is for the ledger and for anyone re-checking the claim, and it carries the
        // dataset hash and every MEMNOTH_* knob that was set.
        let arms: Vec<Value> = ARMS
            .iter()
            .zip(&totals)
            .map(|(arm, tally)| {
                let m = tally.clone().finish();
                json!({
                    "arm": arm.name,
                    "fusion": arm.fusion,
                    "rerank": arm.rerank,
                    "relaxed": arm.relaxed,
                    "any@1": m.any1 * 100.0,
                    "any@3": m.any3 * 100.0,
                    "any@5": m.any5 * 100.0,
                    "any@top_k": m.any_k * 100.0,
                    "all@3": m.all3 * 100.0,
                    "all@top_k": m.all_k * 100.0,
                    "mrr": m.mrr,
                    "p50_ms": m.p50,
                    "p95_ms": m.p95,
                    "avg_payload_tokens": m.avg_payload_tokens,
                })
            })
            .collect();
        let mut metrics = json!({
            "groups": corpus.groups.len(),
            "groups_available": available_groups,
            "documents": corpus.docs(),
            "questions": corpus.questions(),
            "top_k": top_k(),
            "arms": arms,
            "tier_verdict": lines,
        });
        if top_k() != 10 {
            // Recorded beside the numbers, not only printed: a results file that omits
            // this is the file a future reader compares against a top_k=10 baseline.
            metrics["note"] = json!("top_k != 10: the published targets are defined at 10");
        }
        record_report("retrieval_arena", &corpus.dataset, metrics)?;
    }

    println!("\nwhat each arm adds over the one above it:");
    for arm in ARMS {
        println!("  {:<20} {}", arm.name, arm.adds);
    }
    println!("=== end arena ===\n");

    assert!(corpus.questions() >= 1, "too few questions to report");
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
/// Names in a `mem_search` payload, in rank order.
fn hit_names(payload: &Value) -> Vec<String> {
    payload["results"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|r| r["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}
fn ratio(part: usize, base: usize) -> String {
    if base == 0 {
        return "n/a".to_string();
    }
    format!("{:.1}%", part as f64 / base as f64 * 100.0)
}
