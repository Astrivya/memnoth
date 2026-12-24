/// Parse a `MEMNOTH_E2E_QIDS` spec into the set of question ids to run.
///
/// One parser for both forms — a comma-separated list *and* one-id-per-line with `#` comments —
/// because the list is written by hand in the plan directory and then either pasted into the
/// environment or pointed at as a file. Splitting on both separators means a file that happens to
/// hold one comma-separated line still works, and a list pasted with newlines works too, which is
/// exactly the mistake that would otherwise produce a filter matching nothing.
///
/// Split out from the call site so it can be tested without touching the process environment:
/// a filter that silently drops the whole corpus is the failure mode worth a unit test, and
/// `std::env::set_var` in a test races with every other test in the binary.
fn parse_question_id_list(text: &str) -> std::collections::HashSet<String> {
    text.lines()
        .flat_map(|l| l.split(','))
        // The comment marker is stripped anywhere in the line, so a trailing `# why` does not
        // turn an id into an unmatchable `abc # why`. Nothing in these datasets' ids contains
        // `#`, so this cannot eat a real id.
        .map(|s| s.split('#').next().unwrap_or("").trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}
/// Collapse every group's documents and questions into **one** haystack.
///
/// This reproduces the shape the third-party harness runs (`bm-bench`)
/// horizontally: its LoCoMo corpus is a single flat directory of 272 documents and
/// every query searches all of them. The per-group mode is the datasets' own
/// isolation semantics; this mode is the one whose numbers can be placed beside
/// `baseline-grep`'s. Both are kept because they answer different questions —
/// "can the retriever rank" and "can it find a document in a crowd" — and a change
/// that helps one can hurt the other.
fn apply_flat_mode(corpus: &mut Corpus) {
    if std::env::var("MEMNOTH_EVIDENCE_FLAT").is_err() || corpus.groups.len() <= 1 {
        return;
    }
    let docs: Vec<Doc> = corpus.groups.iter().flat_map(|g| g.docs.clone()).collect();
    let questions: Vec<Question> = corpus
        .groups
        .iter()
        .flat_map(|g| g.questions.clone())
        .collect();
    let flat = "flat (one haystack for every question)";
    corpus.dataset = format!("{} — {flat}", corpus.dataset);
    corpus.groups = vec![Group {
        name: "flat".to_string(),
        docs,
        questions,
    }];
}
/// One question, answered through the **public `tools/call` path** — so the
/// measurement covers the shipping retrieval stack (exact FTS, the per-token
/// fallback, fusion order, and the optional rerank), not just the engine call
/// underneath it. Measuring the engine directly is how an earlier run of this
/// harness reported 0% recall while the tool answered fine.
/// Every value is already in scope at the one call site, and a struct would be a second name
/// for the same eight things.
#[allow(clippy::too_many_arguments)]
fn tool_search(
    engine: &MemoryEngine,
    coord: &Coord,
    vault: &Path,
    query: &str,
    limit: usize,
    rerank: Option<&str>,
    fusion: Option<&str>,
    relaxed: bool,
) -> Result<Vec<String>> {
    // `fusion` and `relaxed` are off-schema knobs the server still accepts, which
    // is what lets the arena drive every variant through the same public
    // dispatch path a host uses — instead of calling an internal function and
    // measuring something no host can reach.
    // An arm naming a fusion the server cannot parse would silently measure
    // `DEFAULT_FUSION` — that fall-back is deliberate for *hosts*, whose typo must not
    // fail a search, and it is exactly wrong for an arm, which would then publish a copy
    // of its own control as a measurement. This is not hypothetical: it happened during
    // the wave when a new arm was added to the arena but not yet built into the binary
    // the arena was running, and only the arm's `adds` sentence said what it claimed to
    // be. An arm that cannot be addressed fails here instead.
    if let Some(name) = fusion
        && crate::Fusion::parse(name).is_none()
    {
        anyhow::bail!(
            "arena arm requests fusion {name:?}, which no `Fusion` variant parses — it would \
             silently measure the default fusion instead, so the arm is refused. Rebuild the \
             binary the arena runs (cargo test -p memnoth-mcp --lib --no-run) and check \
             `Fusion::ALL`."
        );
    }
    // The mode is omitted when `None` because "rerank off" and "no rerank argument"
    // are the same request to the server, and saying nothing is the shape a real host
    // sends for the default.
    let mut arguments = json!({"query": query, "limit": limit});
    if let Some(mode) = rerank {
        arguments["rerank"] = json!(mode);
    }
    if let Some(fusion) = fusion {
        arguments["fusion"] = json!(fusion);
    }
    if !relaxed {
        arguments["relaxed"] = json!(false);
    }
    let resp = crate::handle_message_for_profile(
        engine,
        coord,
        crate::Profile::Memory,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "mem_search", "arguments": arguments}
        }),
        None,
        Some(vault),
    )
    .ok_or_else(|| anyhow::anyhow!("mem_search produced no response"))?;
    if let Some(err) = resp.get("error") {
        anyhow::bail!("mem_search errored: {err}");
    }
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_default();
    let parsed: Value = serde_json::from_str(text)?;
    Ok(parsed["results"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|r| r["name"].as_str().map(doc_id_of))
                .collect()
        })
        .unwrap_or_default())
}
/// Write a group's haystack to disk and ingest it through `mem_ingest` — the
/// tool a host calls. Returns the ingest wall time, because the write path is
/// half of the cost a host feels and rivals publish search latency only.
fn ingest_group(
    engine: &MemoryEngine,
    coord: &Coord,
    vault: &Path,
    group: &Group,
    docs_dir: &Path,
) -> Result<(f64, usize)> {
    std::fs::create_dir_all(docs_dir)?;
    let mut chars = 0usize;
    for doc in &group.docs {
        // Plain text under a `.md` name and no `#` heading on purpose: a heading
        // named after the doc id would become a searchable concept entity and
        // hand the harness a free exact match, which would measure the filename
        // convention instead of whether the *content* was remembered.
        std::fs::write(docs_dir.join(format!("{}.md", doc.id)), &doc.text)?;
        chars += doc.text.chars().count();
    }
    let started = Instant::now();
    let resp = crate::handle_message_for_profile(
        engine,
        coord,
        crate::Profile::Memory,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {"name": "mem_ingest", "arguments": {
                "path": docs_dir.to_string_lossy()
            }}
        }),
        None,
        Some(vault),
    )
    .ok_or_else(|| anyhow::anyhow!("mem_ingest produced no response"))?;
    let ingest_ms = started.elapsed().as_secs_f64() * 1000.0;
    if let Some(err) = resp.get("error") {
        anyhow::bail!("mem_ingest errored: {err}");
    }
    // Causal edges, written **after** the documents exist, because the writer resolves both
    // endpoints by name and can only do that once `mem_ingest` has created them.
    //
    // Unconditional rather than gated on a family: a group that is not a trajectory has no
    // `<id>#s<n>` documents, so this returns immediately. A gate here would be a second place that
    // has to know what a trajectory looks like, and the two would drift.
    write_group_causal_edges(engine, group, memnoth_engine::now_ms())?;
    Ok((ingest_ms, chars))
}
/// Write one trajectory group's causal edges into the vault.
///
/// **Rebuilt from the ingested documents**, not carried down from the loader. The reason is
/// identity: `mem_ingest` creates the entities from what it read, and the loader's
/// `TrajectoryStep`s do not survive it — so an edge list held only in the loader would be a list of
/// indices pointing at nothing. The doc id (`<task>#s<index>`) and the rendered header are what is
/// genuinely in the vault, and those are what the edges are built from.
///
/// The count is printed, including the unresolved half. That is not decoration: an earlier arm in
/// this lane (`bm25_graph`) ran, produced numbers identical to its control to the digit, and nobody
/// noticed because nothing counted it. A capability that executes and is never counted reads as a
/// capability that does nothing.
fn write_group_causal_edges(engine: &MemoryEngine, group: &Group, now: i64) -> Result<()> {
    // `(index, doc id, kind)` for the documents that actually are trajectory steps.
    let mut steps: Vec<(usize, String, crate::gauntlet::StepKind)> = Vec::new();
    for doc in &group.docs {
        let Some((_, right)) = doc.id.rsplit_once("#s") else {
            continue;
        };
        let Ok(index) = right.parse::<usize>() else {
            continue;
        };
        let Some(kind) = crate::gauntlet::kind_from_rendered(&doc.text) else {
            continue;
        };
        steps.push((index, doc.id.clone(), kind));
    }
    if steps.len() < 2 {
        return Ok(());
    }
    // Sorted by the trace's own order, because the derivation is a **chronological** rule: an
    // effect links to the cause-capable step before it, and deriving over docs in directory order
    // would invent causalities the trace never recorded.
    steps.sort_by_key(|(index, _, _)| *index);
    let names: Vec<String> = steps.iter().map(|(_, id, _)| id.clone()).collect();
    let raw: Vec<crate::gauntlet::TrajectoryStep> = steps
        .iter()
        .map(|(index, _, kind)| crate::gauntlet::TrajectoryStep {
            kind: *kind,
            // Unused by the derivation, which reads kinds and order only. Carrying the id here
            // instead of the text keeps this a *reconstruction of structure*, not of content.
            text: String::new(),
            index: *index,
            turn: None,
            at: None,
            session: None,
        })
        .collect();
    let triples: Vec<(String, String, &'static str)> = crate::gauntlet::derive_causal_edges(&raw)
        .into_iter()
        .filter_map(|e| {
            // Positional, and the two vecs are built in the same order two lines apart. A miss is
            // dropped rather than guessed: an edge to the wrong step is worse than no edge.
            let from = names.get(e.from)?.clone();
            let to = names.get(e.to)?.clone();
            Some((from, to, e.kind.relation_kind()))
        })
        .collect();
    if triples.is_empty() {
        return Ok(());
    }
    let (written, unresolved) = crate::write_causal_relations_by_name(engine, &triples, now)?;
    println!(
        "  causal edges [{}]: {written} written, {unresolved} unresolved of {} derived",
        group.name,
        triples.len()
    );
    Ok(())
}
/// Score one ranked result list against a question's evidence and fold it in.
fn score(tally: &mut Tally, question: &Question, ranked: &[String], latency_ms: f64) {
    tally.latencies.push(latency_ms);
    tally.questions += 1;

    let first = question
        .gold
        .iter()
        .filter_map(|g| ranked.iter().position(|n| same_evidence(n, g)))
        .min();
    if let Some(pos) = first {
        tally.rr_sum += 1.0 / (pos as f64 + 1.0);
        for k in pos + 1..=tally.depth {
            tally.any_at[k] += 1;
        }
    }
    // `all@k`: every gold document must be inside the cut. Strict, and the
    // stricter of the two conventions these datasets are quoted under.
    let last = question
        .gold
        .iter()
        .filter_map(|g| ranked.iter().position(|n| same_evidence(n, g)))
        .max();
    if let Some(pos) = last
        && question
            .gold
            .iter()
            .all(|g| ranked.iter().any(|n| same_evidence(n, g)))
    {
        for k in pos + 1..=tally.depth {
            tally.all_at[k] += 1;
        }
    }
    // Ranked entries are identifiers and paths — JSON-shaped text, so they are
    // priced at the JSON ratio, not the prose one (W6.2).
    tally.payload_tokens += ranked.iter().map(|n| tokens_json(n)).sum::<f64>();
}
/// Ingest one group **once**, then answer every question under both rankings
/// against that same vault.
///
/// Sharing the vault is not only twice as fast on the datasets where ingestion
/// dominates (LongMemEval-S is ~25x ingest over search): it also removes a
/// confound, because two passes that each rebuilt the store were measuring a
/// cold store against a warm one and dressing the difference up as a ranking
/// result.
fn measure_group(root: &Path, index: usize, group: &Group) -> Result<(Tally, Tally, f64)> {
    let dir = root.join(format!("g{index}"));
    std::fs::create_dir_all(&dir)?;
    let db = dir.join("vault.db");
    let engine = memnoth_engine::open_vault(&db)?;
    let coord = Coord::open(&db)?;

    let (ingest_ms, _chars) = ingest_group(&engine, &coord, &db, group, &dir.join("docs"))?;

    let depth = top_k();
    let mut plain = Tally::at_depth(depth);
    let mut reranked = Tally::at_depth(depth);
    for question in &group.questions {
        for (rerank, tally) in [(None, &mut plain), (Some("mmr"), &mut reranked)] {
            let started = Instant::now();
            let ranked = tool_search(
                &engine,
                &coord,
                &db,
                &question.text,
                depth,
                rerank,
                None,
                true,
            )?;
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            score(tally, question, &ranked, elapsed);
        }
    }

    drop(engine);
    drop(coord);
    let _ = std::fs::remove_dir_all(&dir);
    Ok((plain, reranked, ingest_ms))
}
/// The whole corpus, one ingestion per group. Returns both rankings' metrics,
/// the ingest wall time, and the per-document corpus size for the tax block.
fn measure(root: &Path, corpus: &Corpus) -> Result<(Retrieval, Retrieval, f64, usize)> {
    let depth = top_k();
    let mut plain = Tally::at_depth(depth);
    let mut reranked = Tally::at_depth(depth);
    let mut ingest_ms = 0.0f64;
    for (index, group) in corpus.groups.iter().enumerate() {
        let (p, r, ms) = measure_group(root, index, group)?;
        merge(&mut plain, p);
        merge(&mut reranked, r);
        ingest_ms += ms;
    }
    Ok((plain.finish(), reranked.finish(), ingest_ms, corpus.docs()))
}
/// Per-category recall, measured on the **shipping fusion-only** configuration
/// (the one the headline uses) so a category number cannot describe a config no
/// host runs. Same `mem_search` path, same ingest, same scoring as `measure`.
fn measure_by_category(root: &Path, corpus: &Corpus) -> Result<Vec<(u32, Retrieval, usize)>> {
    let mut by_cat: std::collections::BTreeMap<u32, Tally> = std::collections::BTreeMap::new();
    // The per-category lane measures whichever arm the operator names, so a lever can
    // be attributed to the *class* it fixes rather than argued about in aggregate.
    // Unset means the shipping configuration, which is the default reading.
    let cat_fusion = std::env::var("MEMNOTH_CATEGORY_FUSION").ok();
    let cat_rerank = std::env::var("MEMNOTH_CATEGORY_RERANK").ok();
    for (index, group) in corpus.groups.iter().enumerate() {
        // Only pay for groups that actually carry a category.
        if !group.questions.iter().any(|q| q.category.is_some()) {
            continue;
        }
        let dir = root.join(format!("cat{index}"));
        std::fs::create_dir_all(&dir)?;
        let db = dir.join("vault.db");
        let engine = memnoth_engine::open_vault(&db)?;
        let coord = Coord::open(&db)?;
        ingest_group(&engine, &coord, &db, group, &dir.join("docs"))?;
        for question in &group.questions {
            let Some(cat) = question.category else {
                continue;
            };
            let started = Instant::now();
            let ranked = tool_search(
                &engine,
                &coord,
                &db,
                &question.text,
                top_k(),
                cat_rerank.as_deref(),
                cat_fusion.as_deref(),
                true,
            )?;
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            score(
                by_cat
                    .entry(cat)
                    .or_insert_with(|| Tally::at_depth(top_k())),
                question,
                &ranked,
                elapsed,
            );
        }
        drop(engine);
        drop(coord);
        let _ = std::fs::remove_dir_all(&dir);
    }
    Ok(by_cat
        .into_iter()
        .map(|(cat, t)| {
            let n = t.questions;
            (cat, t.finish(), n)
        })
        .collect())
}
/// Ingest one group **once**, then answer every question under every arm against
/// that same vault.
///
/// Sharing the vault is what makes a 7-arm sweep affordable — ingestion dominates
/// on LongMemEval (~53 sessions per question) and seven separate passes would pay
/// it seven times. It also removes a confound: passes that each rebuilt the store
/// would compare a cold store against a warm one and dress the difference up as a
/// ranking result.
fn measure_group_arena(
    root: &Path,
    index: usize,
    group: &Group,
    selected: &Option<Vec<usize>>,
) -> Result<Vec<Tally>> {
    let dir = root.join(format!("g{index}"));
    std::fs::create_dir_all(&dir)?;
    let db = dir.join("vault.db");
    let engine = memnoth_engine::open_vault(&db)?;
    let coord = Coord::open(&db)?;

    ingest_group(&engine, &coord, &db, group, &dir.join("docs"))?;

    let mut tallies = vec![Tally::at_depth(top_k()); ARMS.len()];
    for question in &group.questions {
        for (arm_index, (arm, tally)) in ARMS.iter().zip(tallies.iter_mut()).enumerate() {
            // A skipped arm is left with **zero observations**, never a zero score: the
            // report then omits it, instead of printing 0.0% for an arm that was never
            // run and inviting the reader to conclude it failed.
            if let Some(sel) = selected
                && !sel.contains(&arm_index)
            {
                continue;
            }
            let started = Instant::now();
            // Over-fetch when ingest is chunked, because collapsing passages to sessions
            // consumes rows: requesting exactly `top_k` would return far fewer than
            // `top_k` distinct sessions and turn a depth-10 measurement into a shallower
            // one wearing its name. 8x is the chunk length's own order of magnitude plus
            // slack for repeated sessions at the top of the list.
            let ask = if chunk_turns() == 0 {
                top_k()
            } else {
                (top_k() * 8).clamp(top_k(), 400)
            };
            let raw = tool_search(
                &engine,
                &coord,
                &db,
                &question.text,
                ask,
                arm.rerank,
                arm.fusion,
                arm.relaxed,
            )?;
            let ranked = collapse_to_sessions(&raw, top_k());
            let elapsed = started.elapsed().as_secs_f64() * 1000.0;
            score(tally, question, &ranked, elapsed);
        }
    }

    drop(engine);
    drop(coord);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(tallies)
}
/// First file in `dir` named `{prefix}*{suffix}`, deterministically.
///
/// Used to find PersonaMem's sibling context file. When more than one matches — the
/// benchmark ships 32k and 128k variants side by side — the choice is announced rather
/// than made silently, because the two are different measurements.
fn find_sibling(dir: &Path, prefix: &str, suffix: &str) -> Option<PathBuf> {
    let mut hits: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|f| f.to_str())
                .map(|f| f.starts_with(prefix) && f.ends_with(suffix))
                .unwrap_or(false)
        })
        .collect();
    hits.sort();
    if hits.len() > 1 {
        eprintln!(
            "memnoth: {} files match {prefix}*{suffix}; using {} — the version is part of the measurement",
            hits.len(),
            hits[0].display()
        );
    }
    hits.into_iter().next()
}
/// Dataset loader, dispatched on **input shape** and then on the fields present in the
/// first record.
///
/// Shape first, because the benchmarks do not agree on a container: LoCoMo/LongMemEval
/// are JSON arrays, MemoryArena and HaluMem are JSONL, and PersonaMem is a CSV with a
/// sibling JSONL. Field detection then picks the corpus builder, so a mislabelled file is
/// a loud error rather than a silently different corpus.
fn load_dataset(path: &str) -> Result<Corpus> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".csv") {
        return load_personamem(path);
    }
    let items: Vec<Value> = if lower.ends_with(".jsonl") {
        read_jsonl(path)?
    } else {
        let raw = std::fs::read_to_string(path)?;
        let parsed: Value = serde_json::from_str(&raw)?;
        parsed
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("dataset must be a JSON array"))?
            .clone()
    };
    let first = items
        .first()
        .ok_or_else(|| anyhow::anyhow!("dataset is empty"))?;

    if first.get("haystack_sessions").is_some() {
        load_longmemeval(&items, path)
    } else if first.get("probing_questions").is_some() {
        // BEAM: one conversation per group, ten ability classes, rubric-scored.
        load_beam(&items, path)
    } else if first.get("uuid").is_some() && first.get("sessions").is_some() {
        // HaluMem: one user per group; operation-level scoring is separate.
        load_halumem(&items, path)
    } else if first.get("questions").is_some() && first.get("answers").is_some() {
        // MemoryArena: one file per domain, one interdependent task per record.
        load_memoryarena(&items, path)
    } else if first.get("conversation").is_some() && first.get("qa").is_some() {
        load_locomo(&items, path)
    } else if first.get("steps").is_some()
        || first.get("trajectory").is_some()
        || first.get("episode").is_some()
    {
        // The agentic trio: a recorded trajectory, ingested as first-class steps. Checked late on
        // purpose — every branch above is a more specific shape, and a trajectory record is the
        // most permissive of them.
        load_trajectory(&items, path)
    } else {
        load_flat(&items, path)
    }
}
/// **The agentic trio** — a recorded agent trajectory, ingested as first-class steps.
///
/// AMA-Bench, MemoryAgentBench and MemoryArena all ask about what an agent *did*, and the point of
/// this loader is that the trace arrives as structured steps rather than as a transcript: the kind
/// of each step is what makes "which action caused this failure" a question the corpus can answer
/// at all. `gauntlet::load_trajectory_record` refuses an unknown kind, so a schema change is loud
/// rather than silently re-typing the causal chain.
///
/// Questions come from the record's own `questions` array when it carries one; a record with none
/// contributes **documents only**, which is what the retrieval lanes need. A dataset that yields no
/// questions is therefore not an error here — the E2E lane prints `asked=0` — but a record that
/// yields no documents is, because a success rate computed over an empty corpus is not a
/// measurement.
fn load_trajectory(items: &[Value], path: &str) -> Result<Corpus> {
    let mut groups = Vec::new();
    // The causal graph, counted as it is built. This is deliberately here and not only in a tool:
    // the lesson from our own retrieval arena was that `bm25_graph` ran, produced byte-identical
    // numbers to plain `bm25`, and nobody noticed the capability was invisible — because nothing
    // counted it. A run over agentic data must say out loud whether causal structure exists in it.
    let mut causal_edges = 0usize;
    let mut causal_annotated = 0usize;
    // AMA task types with no class number. Collected rather than printed per question (one AMA
    // episode carries dozens of questions) and reported once, so the first run over the dataset
    // writes out the complete list instead of leaving a class silently called `unknown`.
    let mut unknown_task_types: Vec<String> = Vec::new();
    // AMA's per-question `type` (`A`/`B`/`C`/`D`), counted so the run log states the vocabulary of
    // the dimension this harness does not have a class slot for.
    let mut qa_types: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    // Turn-shaped steps the dataset shipped empty on both sides (AMA-Bench's `spider2` opens each
    // episode with two). Skipped by the loader and totalled here, because the count is the only
    // evidence that this run read the file it thinks it did — see `Trajectory::empty_turns`.
    let mut empty_turns = 0usize;
    for (idx, item) in items.iter().enumerate() {
        let traj = crate::gauntlet::load_trajectory_record(item, idx)?;
        empty_turns += traj.empty_turns;
        // `causal_relations` is the `(from, to, kind)` triples the ingest would write with
        // `MemoryEngine::add_relation`; taking them here is what keeps the join from being a
        // declared-but-uncalled function. `causal_edges` is its first step, so both are reached.
        causal_edges += traj.causal_relations().len();
        if traj.causal_is_annotated() {
            causal_annotated += 1;
        }
        let docs: Vec<Doc> = traj
            .steps
            .iter()
            .map(|s| Doc {
                id: format!("{}#s{}", traj.task_id, s.index),
                text: s.render(),
            })
            .collect();
        let mut questions = Vec::new();
        // **`qa_pairs`, not only `questions`.** AMA-Bench names its question list `qa_pairs`, and
        // without this alternative every AMA episode loaded as a trace with **zero questions** — a
        // corpus that ingests fine, reports no classes, and scores nothing. That is the quiet
        // failure shape this lane keeps hitting: the run looks like it worked.
        //
        // The class is the **episode's** `task_type` (babaisai, crafter, swebench, spider2, …),
        // because AMA's leaderboard slices by domain and task type and because the per-question
        // `type` (`mcq` / `openend`) is constant within one of their two dataset files — a class
        // that cannot vary inside a run cannot explain a run's misses. It is carried for
        // **reporting only**, never to choose a prompt or a budget, exactly like LME's
        // `question_type`.
        let episode_task_type = item
            .get("task_type")
            .or_else(|| item.get("domain"))
            .and_then(crate::gauntlet::scalar_string);
        // Only warn for the AMA shape: another benchmark's `domain` shares the field name but not
        // the vocabulary, and a warning that fires on every run is a warning nobody reads.
        if item.get("qa_pairs").is_some()
            && let Some(t) = episode_task_type.as_deref()
            && ama_category(t).is_none()
            && !unknown_task_types.iter().any(|u| u == t)
        {
            unknown_task_types.push(t.to_string());
        }
        for (qi, q) in item
            .get("questions")
            .or_else(|| item.get("qa_pairs"))
            .and_then(Value::as_array)
            .iter()
            .flat_map(|qs| qs.iter().enumerate())
        {
            let Some(text) = q
                .get("question")
                .or_else(|| q.get("query"))
                .or_else(|| q.get("text"))
                .and_then(crate::gauntlet::scalar_string)
                .filter(|t| !t.trim().is_empty())
            else {
                continue;
            };
            let answer = q
                .get("answer")
                .or_else(|| q.get("expected"))
                .or_else(|| q.get("gold"))
                .and_then(crate::gauntlet::scalar_string);
            // A dataset-supplied question id when there is one (`question_uuid`), so a
            // submission can be joined back to its own judge row; a positional id otherwise.
            if let Some(t) = q
                .get("type")
                .or_else(|| q.get("qa_type"))
                .and_then(crate::gauntlet::scalar_string)
                .filter(|t| !t.trim().is_empty())
            {
                *qa_types.entry(t).or_insert(0) += 1;
            }
            let question_id = q
                .get("question_uuid")
                .or_else(|| q.get("question_id"))
                .or_else(|| q.get("id"))
                .and_then(crate::gauntlet::scalar_string)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("{}-q{qi}", traj.task_id));
            questions.push(Question {
                question_id,
                text,
                gold: Vec::new(),
                answer,
                question_date: String::new(),
                category: episode_task_type.as_deref().and_then(ama_category),
                gold_nuggets: Vec::new(),
                gold_order: Vec::new(),
            });
        }
        if questions.is_empty() {
            // A trace with no questions is a corpus that silently measures nothing; the run must
            // say so at load time rather than finish with a clean 0-of-0.
            println!(
                "agentic: WARNING — {} loaded with 0 questions (looked for `questions` and \
                 `qa_pairs`); it will contribute no measurement",
                traj.task_id
            );
        }
        if docs.is_empty() {
            anyhow::bail!("trajectory {} produced no documents", traj.task_id);
        }
        groups.push(Group {
            name: traj.task_id,
            docs,
            questions,
        });
    }
    if groups.is_empty() {
        anyhow::bail!("trajectory dataset produced no groups");
    }
    println!(
        "agentic causal graph: {causal_edges} edge(s) over {} trace(s) · {causal_annotated} \
         annotated by the dataset, {} derived from step kinds",
        groups.len(),
        groups.len().saturating_sub(causal_annotated),
    );
    if !unknown_task_types.is_empty() {
        println!(
            "agentic: WARNING — {} task type(s) have no AMA class number and will be reported as \
             `unknown`: {}\n           (add them to AMA_TASK_TYPES: the class is the axis this benchmark's \
             leaderboard slices by)",
            unknown_task_types.len(),
            unknown_task_types.join(", ")
        );
    }
    if empty_turns > 0 {
        println!(
            "agentic: {empty_turns} turn-shaped step(s) carried no text on either side and were \
             skipped (a placeholder turn, not an unknown kind). The published AMA-Bench open-ended \
             set has exactly 102 of these — two per `spider2` episode — so a different count means \
             either a different dataset version or a shape this loader no longer reads."
        );
    }
    if !qa_types.is_empty() {
        // **The second axis, stated rather than silently dropped.** AMA's own report slices by
        // domain, task type *and* qa type. This harness carries one class per question, and the
        // class it carries is `task_type` (twelve mechanisms, and the axis that changes what
        // retrieval has to do). The qa type still varies inside a task type — measured on the
        // published set: A 839, B 596, C 647, D 414, and reading them shows they are four different
        // *question mechanisms* (A: the causal relation between two named steps; B: a counterfactual
        // about an alternative action; C: infer the direction of movement from a change in the
        // observation; D: which action in a sequence was the critical one). Printing the counts keeps
        // the axis visible in the run log, so a follow-up can split by it once there is a run to
        // split.
        let mut pairs: Vec<_> = qa_types.iter().collect();
        pairs.sort_by_key(|(k, _)| k.as_str());
        let rendered: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}={v}")).collect();
        println!(
            "agentic qa types (reporting only, not the class axis): {}",
            rendered.join(" ")
        );
    }
    Ok(Corpus {
        dataset: dataset_name(path, "agent trajectory"),
        groups,
    })
}
/// **PersonaMem-v2** — `questions_*.csv` plus a sibling `shared_contexts_*.jsonl`.
///
/// Both files are required. The CSV carries the question, its options, the answer, the
/// `shared_context_id` it is answered against and `end_index_in_shared_context`; the
/// JSONL carries the conversation itself. Memnoth's `single-session-preference` result
/// (50.0) and the field's own numbers (agentmemory 83.3 R@5; frontier LLMs 37-48% on
/// implicit preferences) all point at the same weakness, and this is the benchmark that
/// measures it directly.
///
/// **Grouping is by `(shared_context_id, end_index)`, not by context alone.** The two
/// together define the haystack: the same context truncated at 32 sessions and at 128
/// sessions is two different questions about two different amounts of evidence, and
/// merging them would answer the small one with the big one's evidence.
fn load_personamem(path: &str) -> Result<Corpus> {
    let raw = std::fs::read_to_string(path)?;
    let questions = crate::gauntlet::load_personamem_csv(&raw)?;

    let dir = Path::new(path).parent().unwrap_or_else(|| Path::new("."));
    let contexts_path = std::env::var("MEMNOTH_PERSONAMEM_CONTEXTS")
        .ok()
        .map(PathBuf::from)
        .or_else(|| find_sibling(dir, "shared_contexts", ".jsonl"))
        .ok_or_else(|| {
            anyhow::anyhow!(
                "PersonaMem needs shared_contexts_*.jsonl beside {path} (or set MEMNOTH_PERSONAMEM_CONTEXTS)"
            )
        })?;
    let contexts_raw = std::fs::read_to_string(&contexts_path)?;
    let contexts = crate::gauntlet::load_personamem_contexts_jsonl(&contexts_raw)?;

    let mut buckets: std::collections::BTreeMap<
        (String, Option<usize>),
        Vec<&crate::gauntlet::PersonaMemQuestion>,
    > = std::collections::BTreeMap::new();
    for q in &questions {
        buckets
            .entry((q.shared_context_id.clone(), q.end_index_in_shared_context))
            .or_default()
            .push(q);
    }

    let mut groups = Vec::new();
    for ((context_id, end_index), qs) in buckets {
        let Some(sessions) = contexts.get(&context_id) else {
            anyhow::bail!(
                "PersonaMem: {} question(s) reference shared context `{context_id}`, which is absent from {} — refusing to answer against an empty haystack",
                qs.len(),
                contexts_path.display()
            );
        };
        // The benchmark's own truncation: `context[:end_index]`, counted in sessions.
        let in_scope = end_index
            .map(|n| n.min(sessions.len()))
            .unwrap_or(sessions.len());
        let mut docs = Vec::new();
        for (si, spans) in sessions.iter().take(in_scope).enumerate() {
            let turns: Vec<(String, String)> = spans
                .iter()
                .map(|s| {
                    (
                        s.speaker.clone().unwrap_or_else(|| "speaker".to_string()),
                        s.text.clone(),
                    )
                })
                .collect();
            push_chunks(&mut docs, &format!("{context_id}#s{si}"), "", &turns);
        }
        if docs.is_empty() {
            anyhow::bail!(
                "PersonaMem context `{context_id}` truncated to {in_scope} session(s) produced no documents"
            );
        }

        let mut questions_out = Vec::new();
        for q in qs {
            let letters: Vec<String> = q
                .options
                .iter()
                .enumerate()
                .map(|(i, o)| format!("{}) {o}", (b'A' + i as u8) as char))
                .collect();
            let correct = format!(
                "{}) {}",
                (b'A' + q.answer_index as u8) as char,
                q.options.get(q.answer_index).cloned().unwrap_or_default()
            );
            questions_out.push(Question {
                question_id: q.question_id.clone(),
                text: format!("{}\nOptions:\n{}", q.question, letters.join("\n")),
                gold: Vec::new(),
                answer: Some(correct),
                question_date: String::new(),
                // PersonaMem reports per-category; carried through as a label only.
                category: q.category.as_ref().map(|_| PERSONAMEM_CATEGORY),
                gold_nuggets: Vec::new(),
                gold_order: Vec::new(),
            });
        }
        groups.push(Group {
            name: format!("{context_id}#{in_scope}"),
            docs,
            questions: questions_out,
        });
    }
    if groups.is_empty() {
        anyhow::bail!("PersonaMem yielded no groups");
    }
    Ok(Corpus {
        dataset: dataset_name(path, "PersonaMem-v2"),
        groups,
    })
}
