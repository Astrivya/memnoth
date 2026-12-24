#[test]
#[ignore = "E2E QA measurement; run explicitly with --ignored --nocapture and KILOCODE_API_KEY set"]
fn evidence_e2e_qa() -> Result<()> {
    let Some(api_key) = std::env::var("KILOCODE_API_KEY")
        .ok()
        .or_else(|| std::env::var("KILO_API_KEY").ok())
        .filter(|k| !k.trim().is_empty())
    else {
        println!("E2E QA: NOT-RUN — no KILOCODE_API_KEY/KILO_API_KEY in env");
        return Ok(());
    };
    let dataset = std::env::var("MEMNOTH_EVIDENCE_DATASET")
        .unwrap_or_else(|_| "datasets/locomo10.json".into());
    let group_cap: Option<usize> = std::env::var("MEMNOTH_EVIDENCE_GROUPS")
        .ok()
        .and_then(|v| v.parse().ok());
    // **Phase-1 sharding.** Ingest + context assembly is the serial, CPU-and-disk-bound
    // half of a LongMemEval run: it happens before any model call is issued, so no worker
    // pool can overlap it, and it is what makes a 500-question run take tens of minutes
    // before the first answer exists. The group loop is per-group independent — each group
    // gets a fresh vault and its own jobs — so the cheap way to parallelise it is *process
    // level*: `MEMNOTH_EVIDENCE_GROUP_OFFSET` skips the first N groups before the existing
    // stride is applied, and S processes run offsets 0..S over the same stride. That is
    // exactly a disjoint partition (offset o with stride S takes groups o, o+S, o+2S, ...),
    // so the shard tables union to the whole set and no group is scored twice. Chosen over
    // a thread pool because the vault engine is SQLite-backed and separate processes also
    // get separate page caches, which is where the win is on a disk-bound phase.
    let group_offset: usize = std::env::var("MEMNOTH_EVIDENCE_GROUP_OFFSET")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max_q: usize = std::env::var("MEMNOTH_E2E_MAX_Q")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(50);
    let budget = e2e_context_budget();
    let top_n = e2e_top_n();
    let per_hit = e2e_per_hit();
    // Named in the report because it decides *what the window is*: with `session` the window
    // is capped at `per_session` passages of the conversation, with `doc` the budget is the
    // only cap. Two runs at identical knobs but different values here are not comparable, so
    // the value travels with every figure. See [`PerSessionKey`].
    let per_session_key_label = match e2e_per_session_key() {
        PerSessionKey::Doc => "doc",
        PerSessionKey::Session => "session",
        PerSessionKey::Auto => "auto",
    };
    let votes = e2e_votes();
    let reader_provider = e2e_reader_provider();
    let reader_model = e2e_model();
    let judge_model = e2e_judge_model();
    // The model the *banner* names: the kilo fleet by default, the Gemini model when Gemini
    // is the provider. See `e2e_reader_label`.
    let reader_label = e2e_reader_label();
    let mut corpus = load_dataset(&dataset)?;
    // **Question-id allowlist — the subset instrument.**
    //
    // Why it exists: the reader-intent router branch fires on the 35 official LongMemEval
    // questions that carry an explicit summation marker, and the capped six-class sample drew
    // only **3** of them. A paired diff over 3 questions, where both arms score 0, is not a
    // measurement — it is the absence of one, and it reads identically to "the clause did
    // nothing". Sharding by `cap` cannot fix that, because the stride is computed from the
    // corpus, so the only honest way to read a clause that reaches 7% of the questions is to
    // run exactly those questions.
    //
    // `MEMNOTH_E2E_QIDS` takes either a comma-separated id list or a path to a file with one id
    // per line (blank lines and `#` comments skipped), so the list can live in the plan
    // directory next to the arm that needs it. Applied **before** the group cap and the
    // question stride, so the subset is a corpus of its own: groups left with no matching
    // question are dropped, which is also what makes a 35-question arm cheap — only the groups
    // that actually hold those questions are ingested. Unset, the branch does not run and every
    // existing figure stays reproducible byte for byte.
    if let Some(spec) = std::env::var("MEMNOTH_E2E_QIDS")
        .ok()
        .filter(|s| !s.trim().is_empty())
    {
        let text = if spec.contains(',') || !std::path::Path::new(&spec).exists() {
            spec.clone()
        } else {
            std::fs::read_to_string(&spec)
                .with_context(|| format!("reading MEMNOTH_E2E_QIDS={spec}"))?
        };
        let wanted = parse_question_id_list(&text);
        let qs_before = corpus.questions();
        let groups_before = corpus.groups.len();
        let mut kept = 0usize;
        corpus.groups.retain_mut(|g| {
            g.questions.retain(|q| wanted.contains(&q.question_id));
            kept += g.questions.len();
            !g.questions.is_empty()
        });
        println!(
            "memnoth e2e: QID filter kept {kept}/{qs_before} question(s) in {}/{} group(s) — {} id(s) listed",
            corpus.groups.len(),
            groups_before,
            wanted.len(),
        );
        // A filter that matches nothing must not quietly become a run: it would score zero rows
        // and report a plausible-looking 0%, which is the one outcome indistinguishable from a
        // real failure of the thing being read.
        if kept == 0 {
            anyhow::bail!(
                "MEMNOTH_E2E_QIDS matched no question in {dataset} — check the ids against the \
                 dataset's own `question_id` values"
            );
        }
    }
    if let Some(cap) = group_cap
        && cap < corpus.groups.len()
    {
        let stride = corpus.groups.len().div_ceil(cap.max(1));
        corpus.groups = corpus
            .groups
            .iter()
            .skip(group_offset)
            .step_by(stride)
            .take(cap)
            .cloned()
            .collect();
    }

    // **The atomic-fact pre-pass, after the filters and before the loop.**
    //
    // Placed here rather than at load time because it is the most expensive stage in the pipeline
    // (model calls before any answer exists), so it must run on the corpus the run will *actually use*:
    // the QID allowlist and the group cap above have already narrowed it, and a subset arm should pay
    // for its few groups and not for all 500. `MEMNOTH_E2E_FACTS` unset makes this a no-op, which is why
    // every figure already in the ledger stays byte-identical.
    // The extractor is selectable independently of the reader: see [`e2e_fact_model`] for the measured
    // reason (the reader's provider was overloaded for the whole of the first facts arm).
    let fact_model = e2e_fact_model(&reader_model);
    apply_fact_ingest(&mut corpus, &api_key, &fact_model);

    // Deterministic stride over questions: same shape as the retrieval lanes.
    // Two phases, because the model calls are where the minutes live and they
    // are independent once each question's context is assembled: phase 1
    // ingests each group and builds every job serially (retrieval is ~4 ms,
    // so this is seconds); phase 2 fans the model calls out over a worker
    // pool (`MEMNOTH_E2E_WORKERS`, default 8) — ~5x wall-clock on 50 questions.
    let root = std::env::temp_dir().join(format!("memnoth-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;

    let mut jobs: Vec<Job> = Vec::new();
    // Every question the loader produced **with a gold answer** — the denominator the
    // full-run gate is measured against. Counted here, before the `max_q` break, so a
    // capped run is visibly capped rather than silently scoring a smaller population.
    let mut eligible = 0usize;
    // Passages dropped by the per-session cap, summed over the run. Reported because it
    // is the number that says whether the cap is doing anything: zero means retrieval was
    // already diverse and the cap is inert, and a large number means the ranking is
    // concentrating and the cap is carrying the multi-session class.
    let mut concentration_omitted = 0usize;
    // Whole verbatim spans dropped because they would not fit the remaining budget. Not a
    // failure state: it is the price of never cutting a span in half, and it is reported so
    // the trade is visible instead of hiding as a smaller context.
    let mut verbatim_skipped = 0usize;
    // Hits whose session could not be resolved to a corpus document, so verbatim mode fell
    // back to the extraction for them. **Counted rather than silent**: a non-zero value means
    // the switch did nothing for those items, and without the count a run could attribute a
    // change to verbatim text when the verbatim path never fired at all.
    let mut verbatim_fallbacks = 0usize;
    // Mean question-word coverage of the assembled evidence. Printed because it is the number that
    // says whether abstentions are a retrieval problem (low coverage) or a reader problem (high
    // coverage, still refused) — two different fixes that a single abstention count cannot tell apart.
    let mut words_seen_total = 0.0f64;
    for group in &corpus.groups {
        let group_dir = root.join(&group.name);
        std::fs::create_dir_all(&group_dir)?;
        let db = group_dir.join("vault.db");
        let engine = memnoth_engine::open_vault(&db)?;
        let coord = Coord::open(&db)?;
        let now = memnoth_engine::now_ms();
        let _ = ingest_group(&engine, &coord, &db, group, &group_dir.join("docs"))?;
        // ---- the ingest-time persona profile (S6 phase 2, O-Mem's real design) ----------
        //
        // Runs once per group, immediately after the raw history is in the vault, because the v2
        // autopsy says 57 % of misses are evidence the *search* never returned — a question-time
        // stage cannot reach that, only a new **document** can, and these are the only documents
        // this run adds. `MEMNOTH_E2E_PROFILE` unset makes this a no-op, so every figure already
        // in the ledger stays byte-identical.
        //
        // PersonaMem buckets by `(context_id, end_index)` and `prep-v2.py` sets the index to the
        // whole history, so one persona is one group: the profile is built once per person, not
        // once per question. The pass is serial here (the worker pool below is for questions), so
        // its map calls are the ones that overlap each other and nothing else.
        if e2e_profile_enabled() {
            let ctx = group
                .name
                .split('#')
                .next()
                .unwrap_or(&group.name)
                .to_string();
            // **Cached mode** (`MEMNOTH_E2E_PROFILE_DIR`): read the persona's profile lines from
            // `<dir>/<ctx>.jsonl` instead of spending map calls at ingest. Why this mode exists is
            // measured, not stylistic: every free model this gateway serves burns its whole output
            // budget on reasoning for a 20-message chunk (four models probed; the fastest that
            // finished took 43 s for 74 lines), so a live 135-question profile arm is ~2 548 calls
            // and hours before its first question. The profile is a *fixture* for the retrieval
            // question — does a consolidated document set help the search bucket? — and building
            // it once, off the clock, answers that without paying the extraction on every arm.
            // The lines are deduped and capped by the same functions the live path uses.
            let mut lines: Vec<String> = Vec::new();
            if let Some(dir) = e2e_profile_dir() {
                let path = std::path::Path::new(&dir).join(format!("{ctx}.jsonl"));
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        for line in text.lines() {
                            let t = line.trim();
                            if !t.is_empty() && persona_line_parts(t).is_some() {
                                lines.push(t.to_string());
                            }
                        }
                    }
                    Err(e) => {
                        E2E_PROFILE_SKIPPED.fetch_add(1, Ordering::Relaxed);
                        eprintln!(
                            "memnoth e2e: profile cache MISS for {ctx} ({}): {e}",
                            path.display()
                        );
                    }
                }
                let mut seen = std::collections::HashSet::new();
                lines.retain(|l| seen.insert(l.to_ascii_lowercase()));
                E2E_PROFILE_LINES.fetch_add(lines.len(), Ordering::Relaxed);
            } else {
                let profile_model = e2e_profile_model(
                    &e2e_reader_pool()
                        .into_iter()
                        .next()
                        .unwrap_or_else(e2e_model),
                );
                lines = persona_profile_lines(group, &profile_model, &api_key);
            }
            let docs = profile_docs(&ctx, &lines, e2e_profile_max_lines());
            if !docs.is_empty() {
                let profile_group = Group {
                    name: format!("{}#profile", group.name),
                    docs: docs
                        .iter()
                        .map(|(id, text)| Doc {
                            id: id.clone(),
                            text: text.clone(),
                        })
                        .collect(),
                    questions: Vec::new(),
                };
                E2E_PROFILE_DOCS.fetch_add(profile_group.docs.len(), Ordering::Relaxed);
                println!(
                    "memnoth e2e: profile [{}] — {} line(s) → {} document(s), ingesting",
                    ctx,
                    lines.len(),
                    profile_group.docs.len()
                );
                // The same tool a host calls, on a directory holding only the profile documents:
                // the point of this arm is to demonstrate the real write path, not a side door
                // into the index.
                let _ = ingest_group(
                    &engine,
                    &coord,
                    &db,
                    &profile_group,
                    &group_dir.join("profile_docs"),
                )?;
            }
        }
        // Spine 2's source index: session id → that session's corpus documents, verbatim.
        //
        // The corpus documents *are* the original words (the loaders write `speaker: text`
        // lines), and the vault's per-entity text is derived from them by extraction. This
        // map lets the evidence path hand the reader the first instead of the second.
        //
        // Built once per **group**, not per question: a LoCoMo group runs ~200 questions
        // through this loop and rebuilding the index per question would be pure waste.
        let raw_by_session: HashMap<String, Vec<String>> = {
            let mut map: HashMap<String, Vec<String>> = HashMap::new();
            for doc in &group.docs {
                map.entry(evidence_base(&doc.id).to_string())
                    .or_default()
                    .push(doc.text.clone());
            }
            map
        };
        // How many sessions this group's documents actually span, and therefore whether the
        // per-session cap is a diversity mechanism or a pure truncation. `raw_by_session` is
        // keyed by `evidence_base`, so its length *is* the distinct-session count. See
        // [`PerSessionKey`] — on BEAM this reads 1 and is the single reason every window was
        // 4 passages long.
        let group_sessions = raw_by_session.len();
        let cap_by_passage = cap_keys_on_passage(e2e_per_session_key(), group_sessions);
        // The stride is what makes a capped run a *spread* sample rather than the first page
        // of each conversation (`MEMNOTH_E2E_Q_STRIDE` overrides it). Overriding matters more
        // than it looks: a screen that computes its own stride samples a **disjoint** set from
        // the full run it is screening for — stride 25 against stride 8 shares only the first
        // question per conversation — so the two numbers are not paired and a screen cannot
        // attribute a change. Pinning the stride to a multiple of the full run's makes every
        // screen question a member of the full set, which is what makes 90 seconds of screen
        // evidence about a 10-minute run.
        let q_stride: usize = std::env::var("MEMNOTH_E2E_Q_STRIDE")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or_else(|| {
                group
                    .questions
                    .len()
                    .div_ceil(max_q.min(group.questions.len()).max(1))
            });
        for q in group.questions.iter().step_by(q_stride) {
            if jobs.len() >= max_q {
                break;
            }
            let Some(gold_answer) = q.answer.as_deref().map(str::trim).filter(|a| !a.is_empty())
            else {
                continue;
            };
            eligible += 1;
            // Evidence retrieval for the *reader*: `top_n` items, each capped at
            // `per_hit`, so one long session cannot consume the whole window and a
            // multi-hop question still has its second fact in the list.
            //
            // `fusion`/`rerank` default to the shipping configuration ("None" omits
            // the key so the server's own default applies) and are selectable so this
            // lane can score the retrieval configuration the arena chose, rather than
            // whatever happened to be default on the day.
            let mut search_args = json!({
                "query": search_query_for(&q.text),
                "limit": top_n,
                "text_chars": per_hit,
            });
            if let Some(fusion) = e2e_fusion() {
                search_args["fusion"] = json!(fusion);
            }
            if let Some(rerank) = e2e_rerank() {
                search_args["rerank"] = json!(rerank);
            }
            let (payload, _ms) = tool_json(
                &engine,
                &coord,
                &db,
                crate::Profile::Memory,
                "mem_search",
                // Cloned, not moved: the empty-window rescue below re-issues this exact
                // request with one field changed, and it must start from the args this
                // question was actually asked with.
                search_args.clone(),
            )?;
            // Assemble evidence text up to the stated budget: the same
            // frontier the context-tax lane measured as the knee. Rows are
            // already ranked, so fill greedily and truncate the row that
            // crosses the line. (The first cut of this loop broke on a row
            // whose byte length exceeded the budget — `str::len` is bytes,
            // `text_chars` is chars — which emptied the context whenever a
            // chat transcript carried one emoji, and the model correctly
            // abstained on nothing. Counted in chars ever since.)
            // Numbered, labelled evidence rather than bare concatenation. The reader
            // is told to assemble answers *across* items and to prefer the later of two
            // conflicting ones, and neither instruction is followable if the items run
            // together: `[3]` is something a model can cite and reason about, and the
            // source name is what lets it tell two sessions apart when their text is
            // similar. The budget is spent **per item** so an early long item cannot
            // starve the items behind it.
            // (date, session key, source name, text)
            // The server's own packing report, folded into this run's counters. Recorded here rather
            // than only in the shipped payload because the shipped payload is not what is being
            // read: the question a window measurement has to answer is "was the ceiling the ranking
            // or the budget?", and that is a property of the run. See `E2E_PACK_OVER`.
            if let Some(p) = payload.get("packing") {
                if p.get("over_budget")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    E2E_PACK_OVER.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(t) = p.get("tokens").and_then(Value::as_u64) {
                    E2E_PACK_TOKENS.fetch_add(t as usize, Ordering::SeqCst);
                }
            }
            let mut hits: Vec<(String, String, String, String)> =
                hits_from_search_payload(&payload);
            // ---- the empty window, and its rescue ------------------------------------
            //
            // A window with no usable text is not a weak answer, it is a **guaranteed
            // abstention**, and it was the whole abstention class of the last two
            // 276-question runs (4 questions, identical across both runs, so this is
            // deterministic rather than reader noise). The cost of the check is a scan of
            // at most `top_n` rows; the cost of not having it is 1.45 pp of score that no
            // reader, prompt or judge change can reach.
            if hits.iter().all(|h| h.3.trim().is_empty()) {
                E2E_EMPTY_WINDOWS.fetch_add(1, Ordering::SeqCst);
                let first_rows = hits.len();
                let asked = search_args["limit"].as_u64().unwrap_or(top_n as u64);
                let mut rescued = 0usize;
                for (arm, limit) in empty_window_rescue_ladder(asked as usize) {
                    let mut retry_args = search_args.clone();
                    retry_args["limit"] = json!(limit);
                    if !arm.is_empty() {
                        retry_args["fusion"] = json!(arm);
                    }
                    let Ok((retry, _)) = tool_json(
                        &engine,
                        &coord,
                        &db,
                        crate::Profile::Memory,
                        "mem_search",
                        retry_args,
                    ) else {
                        continue;
                    };
                    let candidate = hits_from_search_payload(&retry);
                    if candidate.iter().any(|h| !h.3.trim().is_empty()) {
                        hits = candidate;
                        rescued = hits.len();
                        break;
                    }
                }
                if rescued > 0 {
                    E2E_EMPTY_RESCUED.fetch_add(1, Ordering::SeqCst);
                }
                // Printed per question rather than only summed, because the interesting
                // question about a rescue is *which* retry worked, and a total cannot say.
                eprintln!(
                    "memnoth e2e: empty-window rescue {} — first search returned {} row(s) with no \
                     text; after widening: {} row(s)",
                    q.question_id, first_rows, rescued
                );
            }
            // The ranked retrieval result, snapshotted **before** the recency tier and the sweep
            // append to `hits` and before the char budget drops anything from the window. Captured
            // by session (the unit an autopsy can resolve back to the dataset), first occurrence
            // wins so the list stays in rank order; see `E2eRow::retrieved_sessions`.
            let retrieved_sessions: Vec<String> = {
                let mut seen = std::collections::HashSet::new();
                hits.iter()
                    .map(|h| h.1.clone())
                    .filter(|k| seen.insert(k.clone()))
                    .collect()
            };
            // ---- the working-memory tier ----------------------------------------------
            //
            // Added **before** the sweep so the sweep's dedupe set already contains these rows
            // and cannot spend budget re-showing a document the recency tier put in front of the
            // reader. See [`e2e_recent_docs`] for why the tier exists and why its absence biased
            // exactly the two classes that were scoring zero.
            let recent = e2e_recent_docs();
            if recent > 0 && !group.docs.is_empty() {
                // The **session**, not the passage, is the key — so `window_sessions` stays a
                // list of conversations rather than of page numbers, and verbatim mode can still
                // resolve the row through `raw_by_session`. The name stays the document id
                // because that is what tells the reader which page it is looking at.
                let seen: std::collections::HashSet<String> =
                    hits.iter().map(|h| h.2.clone()).collect();
                let mut added = 0usize;
                for doc in group.docs.iter().rev() {
                    if added >= recent {
                        break;
                    }
                    if doc.text.trim().is_empty() || seen.contains(doc.id.as_str()) {
                        continue;
                    }
                    added += 1;
                    hits.push((
                        session_date(&doc.text),
                        evidence_base(&doc.id).to_string(),
                        doc.id.clone(),
                        doc.text.clone(),
                    ));
                }
                E2E_RECENT.fetch_add(added, Ordering::SeqCst);
                eprintln!(
                    "memnoth e2e: recency {} — {} of {} document(s) appended for {}",
                    q.question_id,
                    added,
                    group.docs.len(),
                    corpus.family(),
                );
            }
            // ---- the coverage sweep ---------------------------------------------------
            //
            // Appended to `hits` **before** the emission loop, so the ranked rows and the swept
            // rows travel through exactly the same path: same per-item cap, same budget check,
            // same numbering, same `window_sessions` record, and — when the reduce stage is on —
            // the same map input. A separate emission path for swept material would make the two
            // kinds of evidence non-comparable and the map stage blind to all of it.
            //
            // Skipped when the document is already present, by session key or by name, because the
            // point is coverage: re-adding a retrieved passage spends budget without showing the
            // reader anything new.
            // **Per class.** Uniform expansion was measured as a trade (see [`SweepClasses`]): the
            // abilities that need the whole conversation are not the ones that need the right
            // passage. With the filter unset this is byte-for-byte the earlier sweep arms.
            let sweep = {
                let raw = e2e_sweep();
                if raw > 0 && !sweep_applies(&e2e_sweep_classes(), q.category) {
                    E2E_SWEEP_SKIPPED.fetch_add(1, Ordering::SeqCst);
                    0
                } else {
                    raw
                }
            };
            if sweep > 0 && !group.docs.is_empty() {
                // Owned, not borrowed: the loop below pushes onto `hits`, and a `HashSet<&str>`
                // taken from it would hold the vector borrowed for the whole body.
                let seen: std::collections::HashSet<String> = hits
                    .iter()
                    .flat_map(|h| [h.1.clone(), h.2.clone()])
                    .collect();
                let stride = group.docs.len().div_ceil(sweep).max(1);
                let mut added = 0usize;
                for doc in group.docs.iter().step_by(stride) {
                    if added >= sweep {
                        break;
                    }
                    if doc.text.trim().is_empty() || seen.contains(doc.id.as_str()) {
                        continue;
                    }
                    added += 1;
                    hits.push((
                        String::new(),
                        doc.id.clone(),
                        doc.id.clone(),
                        doc.text.clone(),
                    ));
                }
                E2E_SWEPT.fetch_add(added, Ordering::SeqCst);
                eprintln!(
                    "memnoth e2e: sweep {} — {} of {} document(s) added (stride {}) for {}",
                    q.question_id,
                    added,
                    group.docs.len(),
                    stride,
                    corpus.family(),
                );
            }
            // **Chronological, with date headers** — the reference prompt's shape.
            //
            // Relevance order is right for *finding* an answer and wrong for
            // *computing* one: counting, "how long between", and "which came first" all
            // need the timeline, and a list sorted by score destroys it. Evidence whose
            // date could not be read keeps its relevance position at the end rather than
            // being given an invented date, because a fabricated timeline is worse than
            // an unordered tail.
            //
            // `MEMNOTH_E2E_ORDER=newest` reverses the *dated* run while still leaving
            // undated items last: the published LongMemEval prompt hands the model its
            // memories newest-first, and whether that helps or hurts is measured (see
            // `e2e_newest_first`). Undated items stay at the tail in both directions —
            // promoting an item with no date to the top of a recency-ordered list would
            // assert a recency it does not have.
            if e2e_chronological() {
                let newest = e2e_newest_first();
                hits.sort_by(|a, b| match (a.0.is_empty(), b.0.is_empty()) {
                    (false, false) => {
                        if newest {
                            b.0.cmp(&a.0)
                        } else {
                            a.0.cmp(&b.0)
                        }
                    }
                    (false, true) => std::cmp::Ordering::Less,
                    (true, false) => std::cmp::Ordering::Greater,
                    (true, true) => std::cmp::Ordering::Equal,
                });
            }
            // ---- the explicit step-reference pin --------------------------------------
            //
            // Placed **after** the ordering sort and **before** the cap, so the pinned rows occupy
            // the front of the window whatever the ranking thought — and spliced rather than
            // appended, because a pinned turn that lands at position 40 is not pinned. Any pinned
            // document the ranking had already returned is *promoted*, not duplicated: leaving the
            // original in place would spend two slots and two budget allocations on one passage,
            // and `mem_search` overlapping its own top-k is the common case at `top_n` = 200.
            //
            // See [`e2e_pin_enabled`] for why this exists and [`pinned_step_docs`] for why it matches
            // on the rendered step number rather than the document id.
            let pin_radius = e2e_pin_radius();
            if e2e_pin_enabled() && !group.docs.is_empty() {
                let pinned = pinned_step_docs(group, &q.text, pin_radius);
                if !pinned.is_empty() {
                    let names: std::collections::HashSet<String> =
                        pinned.iter().map(|p| p.2.clone()).collect();
                    let before = hits.len();
                    hits.retain(|h| !names.contains(&h.2));
                    let promoted = before.saturating_sub(hits.len());
                    let added = pinned.len();
                    hits.splice(0..0, pinned);
                    E2E_PINNED.fetch_add(added, Ordering::SeqCst);
                    eprintln!(
                        "memnoth e2e: pin {} — {} referenced step document(s) pinned to the front \
                         (radius {pin_radius}, {promoted} promoted out of the ranking)",
                        q.question_id, added
                    );
                }
            }
            // Per-session cap. Chunked ingest makes it possible for all 40 retrieved
            // items to be 40 passages of two sessions — which is *concentration*, not
            // recall, and it would gut exactly the class the reference harness shows as
            // weakest (`multi-session`, 86.5%). The cap is applied after the chronological
            // sort so it spreads across distinct sessions wherever they sit in the list,
            // and the items it skips are skipped rather than counted against the budget,
            // so later sessions still get their slots.
            let per_session = e2e_per_session();
            // Resolved once per question, so a mid-loop change of the environment cannot
            // make the header describe a different run than the evidence did.
            let verbatim = e2e_verbatim();
            let mut per_session_seen: HashMap<String, usize> = HashMap::new();
            let mut context = String::new();
            let mut context_chars = 0usize;
            let mut current_date = String::new();
            // `shown`, not the loop index: capping removes items from the middle of the
            // list, and numbering the reader's items `[1] [3] [4]` invites it to conclude
            // that something was hidden from it. The evidence is what is in front of it.
            let mut shown = 0usize;
            let mut omitted_for_concentration = 0usize;
            // Distinct session ids that got at least one passage into the window. Collected here
            // rather than from `hits` because `hits` is *pre*-cap: a session skipped by
            // `per_session`, or cut off by the budget, is a session the reader never saw, and
            // counting it would report a recall the reader did not have.
            let mut window_sessions: Vec<String> = Vec::new();
            for (date, key, name, text) in hits.iter() {
                let remaining = budget.saturating_sub(context_chars);
                if remaining == 0 {
                    break;
                }
                let seen = per_session_seen
                    .entry(if cap_by_passage {
                        // Passage-level key: `{session}@p{n}` is unique per document, so the
                        // cap stops removing material while still deduplicating a passage
                        // that arrived twice through two fusion members.
                        name.clone()
                    } else {
                        key.clone()
                    })
                    .or_insert(0);
                if *seen >= per_session {
                    omitted_for_concentration += 1;
                    continue;
                }
                *seen += 1;
                // What this hit contributes: in verbatim mode, the retrieved session's
                // **own documents, whole**; otherwise one truncated slice of the vault's
                // (extraction-derived) entity text.
                //
                // Verbatim mode applies the same per-session cap as the default path, so
                // the two are comparable item-for-item — the change is *which text* reaches
                // the reader, not how much of the ranking does.
                let items: Vec<String> = if verbatim {
                    match raw_by_session.get(key.as_str()) {
                        Some(pieces) if !pieces.is_empty() => {
                            pieces.iter().take(per_session).cloned().collect()
                        }
                        // A session that cannot be resolved falls back to the vault text.
                        // This path exists to *add* the original words, never to emit
                        // nothing — an empty context would score as a memory failure.
                        _ => {
                            verbatim_fallbacks += 1;
                            vec![text.to_string()]
                        }
                    }
                } else {
                    let allowance = per_hit.min(remaining);
                    vec![text.chars().take(allowance).collect()]
                };
                for item in items {
                    let remaining = budget.saturating_sub(context_chars);
                    if remaining == 0 {
                        break;
                    }
                    let used = item.chars().count();
                    if used == 0 {
                        continue;
                    }
                    if verbatim && used > remaining {
                        // Skipped whole, never cut. A half-emitted turn is exactly the loss
                        // this mode removes, and it is what the abstentions were made of.
                        verbatim_skipped += 1;
                        continue;
                    }
                    let date_header =
                        if e2e_chronological() && !date.is_empty() && *date != current_date {
                            current_date = date.clone();
                            format!("\n--- {date} ---\n")
                        } else {
                            String::new()
                        };
                    shown += 1;
                    // LoCoMo's reference answerer shows memories with **no rank numbers or scores**,
                    // deliberately, to avoid anchoring on retrieval order. Earlier in this same
                    // prompt the reader is told to weight all memories equally; printing `[1]`
                    // beside the top hit contradicts that instruction in the same breath.
                    let header = if corpus.family() == "locomo" {
                        format!("{date_header}{name}\n")
                    } else {
                        format!("{date_header}[{shown}] source: {name}\n")
                    };
                    context_chars += used + header.chars().count();
                    context.push_str(&header);
                    context.push_str(&item);
                    push_window_session(&mut window_sessions, key);
                }
            }
            concentration_omitted += omitted_for_concentration;
            // ---- map-stage input: one chunk per session ------------------------------
            // Built from the *same* `hits` the context was assembled from, so the map stage
            // and the reduce stage cannot disagree about which evidence exists. Sessions are
            // taken in the order they appear here (already chronological), and each chunk is
            // charged the same char budget, which is what stops one long session from
            // crowding out the others' extracts the way it does in the flat context.
            let mut session_chunks: Vec<(String, String, String)> = Vec::new();
            // Resolved once per question, like every other mode in this file, so a mid-loop change
            // of the environment cannot split one question's sessions across two contracts.
            let map_full = e2e_map_full_session();
            if e2e_reduce_enabled() {
                let chunk_budget = e2e_reduce_chars();
                let mut seen_sessions: HashMap<String, usize> = HashMap::new();
                for (date, key, name, text) in hits.iter() {
                    if session_chunks.len() >= e2e_reduce_sessions() {
                        break;
                    }
                    // What this map call reads. With the mode on, the session's **own documents,
                    // whole**, resolved through the same `raw_by_session` index the verbatim
                    // context path uses; otherwise the retrieved slice, i.e. the old behaviour.
                    //
                    // A session that cannot be resolved falls back to the slice rather than
                    // emitting nothing: an empty chunk would score as a memory failure, and this
                    // path exists to *add* the session's original words.
                    let source: String = if map_full {
                        match raw_by_session.get(key.as_str()) {
                            Some(pieces) if !pieces.is_empty() => pieces.join("\n"),
                            _ => {
                                E2E_MAP_FULL_FALLBACKS.fetch_add(1, Ordering::Relaxed);
                                text.clone()
                            }
                        }
                    } else {
                        text.clone()
                    };
                    match seen_sessions.get(key.as_str()) {
                        Some(index) => {
                            let slot = &mut session_chunks[*index];
                            let used = slot.2.chars().count();
                            if used >= chunk_budget {
                                continue;
                            }
                            let room = chunk_budget - used;
                            slot.2.push('\n');
                            slot.2.extend(source.chars().take(room));
                        }
                        None => {
                            seen_sessions.insert(key.clone(), session_chunks.len());
                            session_chunks.push((
                                date.clone(),
                                name.clone(),
                                source.chars().take(chunk_budget).collect(),
                            ));
                        }
                    }
                }
                // Counted *after* the budget is applied, so this is the text the map calls really
                // received rather than the text that was available to them.
                E2E_MAP_INPUT_CHARS.fetch_add(
                    session_chunks.iter().map(|c| c.2.chars().count()).sum(),
                    Ordering::Relaxed,
                );
                if session_chunks.len() < e2e_reduce_min_sessions() {
                    session_chunks.clear();
                }
            }
            E2E_MAP_QUESTIONS.store(
                E2E_MAP_QUESTIONS.load(Ordering::Relaxed) + usize::from(!session_chunks.is_empty()),
                Ordering::Relaxed,
            );
            // FAMA's input, built here because only this scope holds the engine. Gated on the same
            // predicate the worker uses — the two are two thirds of a second apart in scope, so the
            // gate is evaluated from the same family value rather than from a guess about it.
            let asked_at = e2e_question_time(&q.question_date, now);
            let facts = if e2e_citations(corpus.family()) {
                fact_history_for_hits(&engine, &hits, asked_at, now)
            } else {
                Vec::new()
            };
            // Computed once, at assembly time, so the rescue decision cannot depend on a
            // second retrieval that might disagree with the one the reader saw.
            let overlap = question_overlap(&q.text, &context);
            words_seen_total += overlap;
            jobs.push(Job {
                context,
                context_tokens: context_chars / 4,
                window_sessions,
                question: q.text.clone(),
                gold: gold_answer.to_string(),
                question_id: q.question_id.clone(),
                question_date: q.question_date.clone(),
                overlap,
                retrieved_sessions,
                session_chunks,
                category: q.category,
                gold_nuggets: q.gold_nuggets.clone(),
                gold_order: q.gold_order.clone(),
                facts,
                asked_at,
            });
        }
    }
    let workers = std::env::var("MEMNOTH_E2E_WORKERS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|w| *w > 0)
        .unwrap_or(8)
        .min(jobs.len().max(1));
    let judge2_key = std::env::var("GEMINI_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
        .filter(|_| e2e_judge2_enabled() && reader_provider != "gemini");
    // Whether the judge is shown the retrieved evidence, and therefore allowed to accept an
    // answer that diverges from the gold one. The LoCoMo reference judge is built this way
    // on purpose, with the instruction spelled out in both directions: *"If the evidence
    // corroborates the generated answer, mark CORRECT — even when the generated answer
    // diverges from the gold answer ... Use evidence only to ACCEPT answers, never to
    // reject them more strictly."*
    //
    // That clause exists because gold answers in this dataset are sometimes oversimplified
    // or dated, and a judge that only ever compares against gold penalises the system for
    // being right. The LongMemEval reference judge is *not* evidence-aware, so the two
    // datasets get different judges — which is what the reference harnesses themselves do,
    // and worth stating plainly rather than averaging away.
    let judge_sees_evidence = match std::env::var("MEMNOTH_E2E_JUDGE_EVIDENCE").ok() {
        Some(v) => v != "0",
        None => corpus.family() == "locomo",
    };
    let judge_family = corpus.family();
    // Resolved once, **next to the family it depends on**, so a mid-run change of the environment
    // cannot make the prompt and the report disagree about what the run asked for. It must also be
    // resolved here rather than beside `judge_sees_evidence`: this reads `judge_family`, which is
    // bound on this line.
    let citations_asked = e2e_citations(judge_family);
    // W6.3 — how many times the primary judge re-scores each answer. Default 1
    // keeps the fast inner loop fast; a *published* number is run at 3 so the
    // figure ships with its own variance rather than as a point estimate.
    let judge_runs: usize = std::env::var("MEMNOTH_E2E_JUDGE_RUNS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(1);
    let total_jobs = jobs.len();
    E2E_START.get_or_init(Instant::now);
    // Printed BEFORE the workers start, so the log opens with what is running rather
    // than explaining itself 20 minutes later in the summary.
    eprintln!(
        "memnoth e2e: START family={judge_family} asked={total_jobs} workers={workers} reader={reader_label} judge={judge_model} votes={votes} judge_runs={judge_runs} reader_tokens={} judge_evidence={judge_sees_evidence} map_reduce={}",
        std::env::var("MEMNOTH_E2E_READER_TOKENS").unwrap_or_else(|_| "4096".to_string()),
        e2e_reduce_enabled()
    );
    // Work stealing, not static chunks.
    //
    // WHY: `chunk_size = len.div_ceil(workers)` hands each worker a contiguous block, so a worker
    // whose questions are slow holds the whole run open while every other worker sits idle —
    // observed twice on LongMemEval as runs frozen at 85/91 with six questions left and idle CPU.
    // A shared atomic cursor means a worker takes the next unclaimed question as soon as it is
    // free, so the tail is bounded by the slowest *single* question rather than by the slowest
    // block. The questions are independent, so the result set is identical; only the schedule
    // changes.
    let jobs = std::sync::Arc::new(jobs);
    let cursor = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let handles: Vec<_> = (0..workers)
        .map(|_| {
            let api_key = api_key.clone();
            let judge2_key = judge2_key.clone();
            let reader_model = reader_model.clone();
            let judge_model = judge_model.clone();
            let jobs = std::sync::Arc::clone(&jobs);
            let cursor = std::sync::Arc::clone(&cursor);
            std::thread::spawn(move || {
                let mut out = Vec::new();
                loop {
                    let index = cursor.fetch_add(1, Ordering::SeqCst);
                    if index >= jobs.len() {
                        break;
                    }
                    let job = &jobs[index];
                    let _progress = ProgressTicket::new(total_jobs);
                    let started = Instant::now();
                    // The reader prompt, assembled in the reference prompt's shape:
                    //
                    // - **today's date first**, because 133 of 500 questions are
                    //   temporal-reasoning and a relative-time question with no anchor
                    //   cannot be answered at all;
                    // - then the memories, already ordered chronologically and grouped
                    //   by the date they were recorded;
                    // - then the question;
                    // - then the inferred-intent clause, which is a reading of *this*
                    //   question and so belongs next to it, not in the constant system
                    //   prompt.
                    // ---- map stage: read each session on its own ----------------------
                    // Sessions are independent, so up to `e2e_map_concurrency()` of them are
                    // in flight at once; the batches are waited on in order so the extracts
                    // keep the chronology the context has. A failed map call is dropped
                    // rather than fatal: the raw evidence for that session is still in the
                    // reduce prompt, so the failure degrades one extract, not the question.
                    // Set below only when the deterministic counting pass is on and the question is a
                    // counting question; declared here so it outlives the map block.
                    let mut tally_block: Option<String> = None;
                    let map_notes = if job.session_chunks.is_empty() {
                        String::new()
                    } else {
                        let map_model = e2e_reader_pool()
                            .into_iter()
                            .next()
                            .unwrap_or_else(e2e_model);
                        // Selected once per question, outside the per-session spawns: the map
                        // contract is a property of the *question*, not of the session, so every
                        // session of one question is read under the same contract. Selecting it
                        // inside the loop would let two sessions of one question be extracted under
                        // different instructions, which no analysis of the reduce could undo.
                        let map_system = e2e_map_system(&job.question);
                        // Selected once per question for the same reason the contract is: the
                        // persona variant withholds the question, so a per-session read of this flag
                        // could hand two sessions of one question two different prompts.
                        let map_persona = e2e_map_persona_enabled();
                        let mut extracts: Vec<String> = Vec::new();
                        // Kept alongside the formatted extracts because the tally needs the reply
                        // text and the label separately, and `extracts` has already glued them into a
                        // `[session …]` header line by the time it is joined.
                        let mut per_session: Vec<(String, String)> = Vec::new();
                        for batch in job.session_chunks.chunks(e2e_map_concurrency().max(1)) {
                            let replies: Vec<Option<String>> = std::thread::scope(|scope| {
                                let handles: Vec<_> = batch
                                    .iter()
                                    .map(|(date, label, text)| {
                                        let prompt = if map_persona {
                                            e2e_persona_map_prompt(text, date, label)
                                        } else {
                                            e2e_map_prompt(text, &job.question, date, label)
                                        };
                                        let model = map_model.clone();
                                        let key = api_key.clone();
                                        scope.spawn(move || {
                                            // Retried like the answer path. A map reply that
                                            // errored used to become `None`, be skipped by the
                                            // `continue` below, and leave **no trace at all** —
                                            // no error count, no skipped-session note. A
                                            // degraded extract set then read as a reader with
                                            // less to say, which is the silent-degradation
                                            // mistake this lane keeps repeating.
                                            if fact_passthrough_active() {
                                                E2E_MAP_PASSTHROUGH.fetch_add(1, Ordering::Relaxed);
                                                return Ok(fact_passthrough_extract(text));
                                            }
                                            E2E_MAP_CALLS.fetch_add(1, Ordering::Relaxed);
                                            with_reader_retries(|| {
                                                e2e_reader_call(
                                                    &key,
                                                    &model,
                                                    map_system,
                                                    &prompt,
                                                )
                                            })
                                        })
                                    })
                                    .collect();
                                // `E2E_MAP_CALLS` is added inside the closure, one per call, rather
                                // than here as `handles.len()`: a passed-through chunk spawns but
                                // makes no call, and counting it would inflate `map_calls` in exactly
                                // the arm that exists to remove those calls.
                                handles
                                    .into_iter()
                                    .map(|h| {
                                        let got = h.join().ok().and_then(Result::ok);
                                        if got.is_none() {
                                            MAP_FAILURES.fetch_add(1, Ordering::SeqCst);
                                        }
                                        got
                                    })
                                    .collect()
                            });
                            for (slot, reply) in batch.iter().zip(replies) {
                                let Some(reply) = reply else { continue };
                                let reply = reply.trim();
                                if map_reply_is_empty(reply) {
                                    E2E_MAP_EMPTY_REPLIES.fetch_add(1, Ordering::Relaxed);
                                    continue;
                                }
                                // Counted before the join and before the cap below, so the two
                                // numbers either side of that boundary can be compared.
                                E2E_MAP_REPLY_CHARS
                                    .fetch_add(reply.chars().count() + 1, Ordering::Relaxed);
                                per_session.push((slot.1.to_string(), reply.to_string()));
                                extracts.push(format!("[session {} @ {}]\n{}", slot.1, slot.0, reply));
                            }
                        }
                        // Capped while joining, not after: the ceiling exists to protect the
                        // reduce prompt's budget.
                        //
                        // Measured, and it is why this no longer `break`s. The first version stopped
                        // at the first extract that would breach the ceiling, so one long session
                        // retroactively deleted every session after it. `iter11`'s `full` arm made the
                        // cost visible: it replied **1 006 characters per question** and delivered
                        // **309**, with `map_reply_chars` up 5.4x against `map_chars` up 1.15x — and the
                        // 4 000-character ceiling was never reached. The `break` was the binder, not the
                        // cap. Now an oversized extract contributes the room that is left and the ones
                        // after it still contribute, which is the behaviour a count needs: an item at the
                        // front of a list counts the same as one at the back, so taking part of the list
                        // beats taking none of it *and* discarding every later session's.
                        let (joined, truncated) = join_map_notes(&extracts, e2e_map_notes_chars());
                        E2E_MAP_NOTES_TRUNCATED.fetch_add(truncated, Ordering::Relaxed);
                        E2E_MAP_CHARS.fetch_add(joined.chars().count(), Ordering::Relaxed);
                        // The deterministic counting pass. Appended *after* the capped note block and
                        // *after* `E2E_MAP_CHARS` is counted, so the existing instrument keeps its
                        // meaning (extract characters delivered) and the tally is never truncated.
                        if e2e_tally_enabled() && is_counting_question(&job.question) {
                            match e2e_tally_block(&per_session) {
                                Some((block, raw, distinct)) => {
                                    E2E_TALLY_QUESTIONS.fetch_add(1, Ordering::Relaxed);
                                    E2E_TALLY_LINES.fetch_add(raw, Ordering::Relaxed);
                                    E2E_TALLY_DISTINCT.fetch_add(distinct, Ordering::Relaxed);
                                    E2E_TALLY_CHARS.fetch_add(block.chars().count(), Ordering::Relaxed);
                                    tally_block = Some(block);
                                }
                                // A counting question the map stage had nothing for. Counted so a
                                // pass that fires but rarely counts is visible as such.
                                None => {
                                    E2E_TALLY_SKIPPED.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        // S6: merge the persona map's related notes into one profile block placed
                        // **ahead of** the extracts. Additive by construction — the extracts stay
                        // below and the block says they are authoritative — so a wrong merge can
                        // cost an answer but can never erase evidence the pipeline already had.
                        let joined = if map_persona && e2e_persona_merge_enabled() {
                            match persona_merge_block(&per_session, &map_model, &api_key) {
                                Some(profile) => format!("{profile}\n{joined}"),
                                None => joined,
                            }
                        } else {
                            joined
                        };
                        merged_notes(joined, tally_block)
                    };
                    let prompt = e2e_reader_prompt(
                        &job.context,
                        &job.question,
                        &job.question_date,
                        e2e_intent_hint_enabled()
                            .then(|| reader_intent_hint(&job.question))
                            .flatten(),
                        Some(&map_notes),
                    );
                    // Self-consistency: ask `votes` times and keep the majority answer
                    // by exact text. A single sample from a borderline question is a
                    // coin flip dressed as a measurement; disagreement between votes is
                    // recorded so an unstable answer is visible rather than averaged in.
                    let mut answers: Vec<String> = Vec::new();
                    // Faults attributable to the **transport** for this question, as opposed to
                    // answers the reader declined to give. Tracked per question because the
                    // headline cannot otherwise tell the two apart and they imply opposite
                    // fixes — see `E2eRow::reader_errors`.
                    let mut call_errors = 0usize;
                    // Reader fleet x votes: every model answers `votes` times and the whole
                    // pool is voted on together, so a question two readers disagree on is
                    // decided by the majority of their combined samples rather than by one
                    // model's coin flip.
                    for reader_vote_model in e2e_reader_pool() {
                    for _ in 0..votes.max(1) {
                        // `MEMNOTH_E2E_READER=gemini` swaps in the second provider. The
                        // reference results show the reader alone is worth ~2.4 pp at
                        // identical retrieval (gpt-5 91.0 vs gemma-4-31b 88.6 on the
                        // same top_200 haystack), so the reader has to be a *selectable
                        // variable* rather than a hard-wired provider — otherwise a
                        // retrieval improvement and a model swap are indistinguishable
                        // in the result.
                        let spoken = with_reader_retries(|| {
                            e2e_reader_call(
                                &api_key,
                                &reader_vote_model,
                                &e2e_answer_system_over(
                                    judge_family,
                                    job.gold_nuggets.len(),
                                    &job.question,
                                    &job.context,
                                ),
                                &prompt,
                            )
                        });
                        match spoken {
                            Ok(text) => {
                                // Stripping the reasoning and *then* reading the answer
                                // tolerantly. The old path required a JSON object and
                                // counted everything else as an abstention, which scored a
                                // correct plain-text answer as no answer — the same
                                // one-directional under-count the judge contract had.
                                if let Some(said) = extract_answer(&text) {
                                    answers.push(said);
                                }
                            }
                            // Counted, not swallowed. The smoke run that motivated this
                            // arm scored 0/6 with `model p50 24 ms` — a reader that errored
                            // on every call and left a number that looked like a total
                            // memory failure. First error prints (with the reason), the
                            // total is on the summary line, so a broken-provider run can
                            // never be mistaken for a retrieval result.
                            Err(_) => {
                                // The transport diagnostic is printed once by
                                // `with_reader_retries`; here we only count. `call_errors` is
                                // what lets the report separate "the gateway lost this question"
                                // from "the reader declined it".
                                READER_ERRORS.fetch_add(1, Ordering::SeqCst);
                                call_errors += 1;
                            }
                        }
                    }
                    }
                    // **Attempt before abstaining.** Every vote declined, which is the single
                    // most expensive outcome in this lane: LongMemEval's unanswerable class is
                    // about 6% of the set, while an observed run abstained on 12% — so up to half
                    // of those refusals were questions the memory *could* answer, scored as
                    // failures without ever being attempted. This asks the reader once more, with
                    // the refusal path closed, and keeps the first answer it will commit to. The
                    // rule that made the old behaviour deliberate still holds: a refusal is never
                    // invented into an answer, and if the second pass also declines the row stays
                    // an abstention, judged like any other answer.
                    let rescue_floor: f64 = e2e_rescue_floor();
                    if answers.is_empty() && job.overlap >= rescue_floor {
                        // **The second pass may still refuse, and must be told so.** This pass
                        // exists because a reader that answers nothing hands back zero credit on a
                        // question whose evidence is right there — but the earlier wording
                        // ("declining an answerable question is not [judged]") forced an answer
                        // unconditionally, which is exactly wrong for the entity-mismatch questions
                        // in the set: their gold answer *is* a refusal, and forcing an attempt
                        // converts a correct refusal into a confident wrong answer. So the pass
                        // keeps its pressure and carves out the one case where refusing is the
                        // answer, in the same terms the answer contract uses.
                        let insist = format!(
                            "{}\n\nYou have not answered yet. If the memories above bear on this \
                             question at all, give your best-supported answer now — compute it from \
                             what is there if a detail is missing. A reasoned attempt is judged; \
                             declining an answerable question is not. \
                             THE ONE EXCEPTION: if this question names a specific person, pet, thing, \
                             variant, role or place and the memories describe a DIFFERENT one, do \
                             not answer about the other one — reply that the information is not \
                             present, and name what the memories do describe instead.",
                            e2e_answer_system_over(
                                judge_family,
                                job.gold_nuggets.len(),
                                &job.question,
                                &job.context
                            )
                        );
                        // Retried through the same ladder, and through the same closure shape, so
                        // this pass cannot quietly become the one place a throttle still costs a
                        // question. Its token budget and timeout stay exactly as they were —
                        // which is why the ladder takes a closure rather than a provider triple.
                        let second = with_reader_retries(|| {
                            match e2e_reader_provider().as_str() {
                                "gemini" => match e2e_gemini_key() {
                                    Some(key) => gemini_chat_with(
                                        &key,
                                        &e2e_reader_model_gemini(),
                                        &insist,
                                        &prompt,
                                        2048,
                                        120,
                                    ),
                                    None => Err(anyhow::anyhow!("no gemini key")),
                                },
                                _ => kilo_chat_with(
                                    &rotate_api_key(&api_key),
                                    &reader_model,
                                    &insist,
                                    &prompt,
                                ),
                            }
                        });
                        match second {
                            Ok(text) => {
                                if let Some(said) = extract_answer(&text) {
                                    ABSTAIN_RESCUES.fetch_add(1, Ordering::SeqCst);
                                    answers.push(said);
                                }
                            }
                            Err(_) => {
                                // The transport diagnostic is printed once by
                                // `with_reader_retries`; here we only count. `call_errors` is
                                // what lets the report separate "the gateway lost this question"
                                // from "the reader declined it".
                                READER_ERRORS.fetch_add(1, Ordering::SeqCst);
                                call_errors += 1;
                            }
                        }
                    }
                    let vote_count = answers.len();
                    // Majority first, then — only where the votes disagreed — a verification
                    // call. Voting picks what three samples agreed on; it cannot see that all
                    // three agreed on something wrong, which is the shape of the residual
                    // failures (a count, a polarity, an entity).
                    let mut winner = majority(&answers);
                    let distinct: std::collections::HashSet<&str> =
                        answers.iter().map(String::as_str).collect();
                    if e2e_verify_enabled() && answers.len() > 1 && distinct.len() > 1 {
                        E2E_VERIFICATIONS.fetch_add(1, Ordering::SeqCst);
                        let mut verify_prompt = prompt.clone();
                        verify_prompt.push_str(&verification_suffix(&answers.join("\n- ")));
                        let system = e2e_answer_system_over(
                            judge_family,
                            job.gold_nuggets.len(),
                            &job.question,
                            &job.context,
                        );
                        // The worker's model handle, not the per-vote one: the vote loop's
                        // `reader_vote_model` is scoped to that loop, and the check is meant to
                        // be one call by the same reader rather than another sample from the pool.
                        let checked =
                            e2e_reader_call(&api_key, &reader_model, &system, &verify_prompt);
                        match checked {
                            Ok(text) => {
                                if let Some(said) = extract_answer(&text) {
                                    if winner.as_deref() != Some(said.as_str()) {
                                        E2E_VERIFY_CHANGED.fetch_add(1, Ordering::SeqCst);
                                    }
                                    winner = Some(said);
                                }
                            }
                            // A failed verification leaves the vote standing: the check is an
                            // improvement attempt, never a way for a gateway hiccup to erase
                            // an answer that three samples produced.
                            Err(_) => {
                                READER_ERRORS.fetch_add(1, Ordering::SeqCst);
                                call_errors += 1;
                            }
                        }
                    }
                    // Every reader vote abstained or errored: an abstention, not a guess.
                    // There is no third outcome — a vote that produced no answer is never
                    // promoted into a fake one.
                    let answer = match winner {
                        Some(winner) => json!({"answer": winner, "found": true}).to_string(),
                        None => json!({"answer": "", "found": false}).to_string(),
                    };
                    let parsed: Value = parse_model_json(&answer).unwrap_or(Value::Null);
                    let mut found = parsed["found"].as_bool().unwrap_or(false);
                    let said = parsed["answer"].as_str().unwrap_or_default().to_string();
                    // **A selection is not a decline, however the envelope flags it.** The base
                    // contract's `found` answers *"do the memories state this outright"*, and a
                    // multiple-choice question cannot satisfy that even when the reader picked the
                    // right reply - the options are candidates to choose between, not a fact to
                    // locate. Every other family keeps the flag's meaning, so the rescue is gated on
                    // the question printing its own options **and** the answer naming one of them.
                    // That second half is what keeps it honest: a prose reply that names no option
                    // is still an abstention, because the grader would have nothing to read.
                    if !found
                        && !said.trim().is_empty()
                        && looks_like_a_multiple_choice_question(&job.question)
                        && mcq_answer_letter(&said, &mcq_option_letters(&job.question)).is_some()
                    {
                        E2E_MCQ_FOUND_RESCUED.fetch_add(1, Ordering::SeqCst);
                        found = true;
                    }
                    let mut row = E2eRow {
                        question_id: job.question_id.clone(),
                        hypothesis: String::new(),
                        gold: job.gold.clone(),
                        category: job.category,
                        had_question_date: !job.question_date.trim().is_empty(),
                        hit: false,
                        // Filled in by whichever scorer ran; see the field's doc.
                        score: 0.0,
                        judge2_hit: None,
                        judge1_votes: Vec::new(),
                        judge_unmeasured: 0,
                        vote_count,
                        votes,
                        abstained: !found || said.trim().is_empty(),
                        reader_errors: call_errors as u32,
                        context_tokens: job.context_tokens,
                        // Read per row rather than hoisted: 30 rows per shard makes the lookup
                        // free, and it keeps the knob's capture next to the text it captures.
                        evidence: if std::env::var("MEMNOTH_E2E_EVIDENCE_ARTIFACT")
                            .map(|p| !p.trim().is_empty())
                            .unwrap_or(false)
                        {
                            take_chars(&job.context, e2e_evidence_max())
                        } else {
                            String::new()
                        },
                        // **Not** gated on the artifact env var, and deliberately not capped with
                        // the text: the text is what needs a cap, this list is what survives it.
                        // It is a few hundred bytes per miss, so every run carries it — the
                        // attribution question is asked of whatever run is in hand, not only of
                        // one launched with an artifact path.
                        window_sessions: job.window_sessions.clone(),
                        retrieved_sessions: job.retrieved_sessions.clone(),
                        overlap: job.overlap,
                        latency_ms: started.elapsed().as_secs_f64() * 1000.0,
                    };
                    // **Abstentions are judged too, and this was a real scoring bug.**
                    //
                    // The lane used to skip the judge whenever the reader declined, and
                    // count the row as a miss. That is correct for a question whose
                    // answer exists, and *wrong* for a question whose correct answer IS
                    // an abstention — LongMemEval contains an abstention category on
                    // purpose, and those questions are unanswerable by construction. The
                    // old code therefore scored every correct refusal as a failure, which
                    // puts a hard ceiling under the headline number that no retrieval or
                    // reader improvement can lift.
                    //
                    // The fix keeps the rule that matters — **no oracle question-type
                    // labels** — by not classifying anything. The refusal is rendered as
                    // text and handed to the same judge as any other answer, so the judge
                    // decides whether a refusal matches the gold. For an answerable
                    // question a refusal cannot match; for an unanswerable one it can.
                    // One judge, one protocol, no per-category special case.
                    // **The last line of defence, at the funnel rather than in a parser.**
                    //
                    // Measured: BEAM `1M_4_q1_event_ordering` (arm `beam-order-reports`) reached the
                    // judge with `1M_4@p778.md#0: user: I'm trying to implement a caching mechanism …`
                    // as its answer — the evidence's **own citation line**, copied back. Every filter
                    // that should have refused it lives in `extract_answer` (`looks_like_answer_fragment`
                    // refuses any text containing `@p`), and the row still carries the citation, so
                    // *some* route into `answers` is not going through that function. Rather than guess
                    // which, the check is repeated where the judged string is decided: this is the one
                    // place both the in-process judge and the official evaluator read from, so a guard
                    // here cannot be bypassed by a future path either. `E2E_ENVELOPE_GUARD` counts it,
                    // so the next run says out loud how often it fired — 0 would mean the bypass was a
                    // one-off, and a non-zero count is the measurement of a route worth finding.
                    if !row.abstained && looks_like_reasoning_not_answer(&said) {
                        E2E_ENVELOPE_GUARD.fetch_add(1, Ordering::SeqCst);
                        row.abstained = true;
                    }
                    // A decline that never reached the rescue pass, counted rather than inferred. The
                    // gate is a lexical-overlap floor and the questions that fail it are exactly the
                    // ones whose wording shares least with their evidence — which is the *definition*
                    // of a temporal or multi-session question, the two largest reservoirs on the board.
                    if row.abstained && job.overlap < e2e_rescue_floor() {
                        E2E_ABSTAIN_GATED.fetch_add(1, Ordering::SeqCst);
                    }
                    let candidate = if row.abstained {
                        "(the system declined to answer, stating the information was not present in memory)"
                            .to_string()
                    } else {
                        said.clone()
                    };
                    // The same string is handed to the official evaluator later, so the
                    // two judges see identical input and a difference between them is a
                    // difference of judge, never of answer.
                    row.hypothesis = candidate.clone();
                    // Citation coverage. Counted here, before scoring, because it is a property of
                    // the *answer* rather than of any metric — and an uncited answer is recorded as
                    // **uncited**, never as invalid reliance, so a reader that ignores the clause
                    // cannot manufacture a forgetting rate out of its own silence.
                    let mut invalid_reliance = false;
                    if citations_asked {
                        let cited = crate::gauntlet::cited_memory_ids(&candidate);
                        if cited.is_empty() {
                            E2E_UNCITED_ROWS.fetch_add(1, Ordering::SeqCst);
                        } else {
                            E2E_CITED_ROWS.fetch_add(1, Ordering::SeqCst);
                            E2E_CITED_TOTAL.fetch_add(cited.len(), Ordering::SeqCst);
                            // FAMA's cell, checked only for *citing* answers: an answer that cited
                            // nothing has no reliance to check, and counting it as clean would
                            // report the reader's silence as the memory's freshness.
                            E2E_RELIANCE_CHECKED.fetch_add(1, Ordering::SeqCst);
                            invalid_reliance =
                                crate::gauntlet::relies_on_invalid(&job.facts, &cited, job.asked_at);
                            if invalid_reliance {
                                E2E_INVALID_RELIANCE.fetch_add(1, Ordering::SeqCst);
                                // The reason each cited-but-dropped memory was dropped, one subject
                                // at a time — which is the granularity `belief_at`'s contract defines.
                                // Calling it once over the whole fact list would reconcile memories
                                // about *different* subjects and report a belief about one of them.
                                for c in &cited {
                                    let Some(record) = job.facts.iter().find(|f| &f.id == c) else {
                                        continue;
                                    };
                                    if record.believed_at(job.asked_at) {
                                        continue;
                                    }
                                    if let Some(belief) = crate::gauntlet::belief_at(
                                        std::slice::from_ref(record),
                                        job.asked_at,
                                    ) && let Ok(mut tally) = E2E_RECONCILE_REASONS.lock()
                                    {
                                        tally.push(format!("{:?}", belief.reason));
                                    }
                                }
                            }
                        }
                    }
                    // W6.3 — repeat the primary judge and take the majority. A judge that
                    // cannot agree with itself on the same answer has not measured the
                    // answer, and the repeat count is what makes that visible instead of
                    // averaging it away silently.
                    // Built once per question rather than per judge run: the evidence
                    // block is large, and re-formatting it for every repeat would put the
                    // harness's own cost into the latency the run reports.
                    // ---- the benchmark's own metric, tried BEFORE the judge -----------------
                    // The order matters and it is not a micro-optimisation: the two paths
                    // measure different things, and the benchmark's own metric is the one its
                    // published column is defined by. Where it applies it is also
                    // deterministic, so it removes judge variance from the number instead of
                    // averaging it away — and it costs nothing, where a judge call costs a
                    // round-trip per question per repeat.
                    let (intrinsic, scored_by) =
                        e2e_intrinsic_score(job, &candidate, &api_key, &judge_model);
                    match intrinsic {
                        Some(score) => {
                            match scored_by {
                                crate::gauntlet::ScoredBy::Intrinsic => {
                                    E2E_INTRINSIC.fetch_add(1, Ordering::SeqCst);
                                }
                                crate::gauntlet::ScoredBy::Rubric => {
                                    E2E_RUBRIC.fetch_add(1, Ordering::SeqCst);
                                }
                                crate::gauntlet::ScoredBy::Judge => {}
                            }
                            // Every scale involved is a credit in [0, 1] and every one of them
                            // treats a half-covered answer as not a pass — BEAM's own clamp
                            // puts partial credit at exactly 0.5 — so the pass bar is the
                            // midpoint rather than a threshold invented per family.
                            //
                            // No second cross-family judge here on purpose: judge2 exists to
                            // second-guess a *model* verdict, and a deterministic score has no
                            // verdict to second-guess. Running it would add cost and report a
                            // disagreement rate between a metric and a model.
                            row.score = score;
                            row.hit = score >= 0.5;
                            if row.hit {
                                E2E_OK.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        None => {
                            let judge_user = e2e_judge_prompt(
                                &job.question,
                                &job.gold,
                                &candidate,
                                if judge_sees_evidence { Some(&job.context) } else { None },
                            );
                            for _ in 0..judge_runs {
                                // A verdict we cannot read is re-asked, not recorded: the usual
                                // cause is an empty completion, and the next call answers.
                                for attempt in 0..JUDGE_VERDICT_ATTEMPTS {
                                    // Attempt 2+ states the output contract. Re-asking the identical
                                    // prompt is what this loop used to do; see `JUDGE_FORMAT_NUDGE`.
                                    let asked = if attempt == 0 {
                                        judge_user.clone()
                                    } else {
                                        format!("{judge_user}{JUDGE_FORMAT_NUDGE}")
                                    };
                                    match kilo_chat_judge(
                                        &rotate_api_key(&api_key),
                                        &judge_model,
                                        e2e_judge_system(judge_family),
                                        &asked,
                                    ) {
                                        Ok(v) => match judge_match(&v) {
                                            Some(m) => {
                                                if attempt > 0 {
                                                    JUDGE_RETRY_RECOVERED
                                                        .fetch_add(1, Ordering::SeqCst);
                                                }
                                                row.judge1_votes.push(m);
                                                break;
                                            }
                                            None => {
                                                JUDGE_UNREADABLE.fetch_add(1, Ordering::SeqCst);
                                            }
                                        },
                                        Err(_) => {
                                            JUDGE_UNREADABLE.fetch_add(1, Ordering::SeqCst);
                                        }
                                    }
                                }
                            }
                            // Short of the requested repeats. The missing ones are counted as
                            // unmeasured, so a run that lost verdicts to the gateway can be read
                            // as that rather than as a run whose answers were wrong.
                            row.judge_unmeasured = judge_runs.saturating_sub(row.judge1_votes.len());
                            row.hit = row.judge1_votes.iter().filter(|v| **v).count() * 2
                                > row.judge1_votes.len();
                            // A model verdict is binary, so the credit is the verdict; only the
                            // rubric path can be fractional.
                            row.score = if row.hit { 1.0 } else { 0.0 };
                            if row.hit {
                                E2E_OK.fetch_add(1, Ordering::SeqCst);
                            }
                            if let Some(k2) = &judge2_key
                                && let Ok(v2) =
                                    gemini_chat(k2, e2e_judge_system(judge_family), &judge_user)
                            {
                                // `None` leaves `judge2_hit` unset rather than asserting a
                                // disagreement the second judge never actually expressed.
                                row.judge2_hit = judge_match(&v2);
                                if row.judge2_hit.is_none() {
                                    JUDGE_UNREADABLE.fetch_add(1, Ordering::SeqCst);
                                }
                            }
                        }
                    }
                    // The "lucky but invalid" cell, counted **after** scoring because it needs both
                    // facts at once: an answer that is right while resting on a belief we had
                    // already dropped. It is the most diagnostic number in FAMA's table — a system
                    // that scores well here is scoring well by accident — and it cannot be derived
                    // from either component alone.
                    if invalid_reliance && row.hit {
                        E2E_LUCKY_INVALID.fetch_add(1, Ordering::SeqCst);
                    }
                    out.push(row);
                }
                out
            })
        })
        .collect();
    let mut rows: Vec<E2eRow> = Vec::new();
    for h in handles {
        match h.join() {
            Ok(part) => rows.extend(part),
            Err(_) => anyhow::bail!("e2e worker panicked"),
        }
    }
    let model_errors = rows
        .iter()
        .filter(|r| r.abstained && r.context_tokens == 0)
        .count();
    let _ = std::fs::remove_dir_all(&root);

    // ---- the official-judge seam ---------------------------------------------
    //
    // Tier 3 asks for the benchmark's **own** judge. The honest way to get there is not
    // to reimplement it — it is to write the answers in the format the published
    // evaluator consumes, so the pinned upstream script can score this run unmodified.
    // `MEMNOTH_E2E_HYPOTHESES=<path>` emits one JSON object per line with exactly the
    // two keys LongMemEval's `evaluate_qa.py` reads (`question_id`, `hypothesis`).
    //
    // The in-process judge stays what it is — the fast inner loop — and the published
    // number comes from upstream's script over this file. Keeping the two separate is
    // what makes "same official judge" a mechanism instead of a claim.
    if let Some(path) = std::env::var("MEMNOTH_E2E_HYPOTHESES")
        .ok()
        .filter(|p| !p.trim().is_empty())
    {
        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
        let mut duplicates = 0usize;
        let body: Vec<String> = rows
            .iter()
            .map(|r| {
                if !seen.insert(r.question_id.as_str()) {
                    duplicates += 1;
                }
                json!({"question_id": r.question_id, "hypothesis": r.hypothesis}).to_string()
            })
            .collect(); // Same reason as `record_report`: these artifacts are written once, at the very end, after
        // every question has been paid for, so a missing parent directory must not be able to
        // discard the run's only copy of its evidence.
        if let Some(parent) = std::path::Path::new(&path).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, format!("{}\n", body.join("\n")))?;
        println!("hypotheses: {} row(s) written to {path}", body.len());
        if duplicates > 0 {
            // Loud, because the upstream evaluator joins on `question_id`: a duplicate
            // silently double-scores a row and inflates the published figure.
            println!(
                "hypotheses: WARNING — {duplicates} duplicate question_id value(s); the upstream \
                 evaluator joins on this key and would double-score them"
            );
        }
    }

    // ---- the retrieval-vs-reader split ---------------------------------------
    //
    // `MEMNOTH_E2E_EVIDENCE_ARTIFACT=<path>` writes the evidence window beside each
    // question's verdict, which is what turns "we missed 26 questions" into "the gold was
    // in the window for 14 of them". Without it the only available response to a miss set
    // is to guess between retrieval work and reader work, and this lane has already paid
    // for that guess once: a whole stage of evidence-volume tuning that moved nothing.
    //
    // Per-question rows are sorted worst-first, matching the report's failure listing, so
    // the file opens on the questions that cost the most.
    if let Some(path) = std::env::var("MEMNOTH_E2E_EVIDENCE_ARTIFACT")
        .ok()
        .filter(|p| !p.trim().is_empty())
    {
        let mut by_cost: Vec<&E2eRow> = rows.iter().filter(|r| !r.hit).collect();
        by_cost.sort_by_key(|r| (!r.abstained, r.context_tokens));
        let body: Vec<String> = by_cost
            .iter()
            .map(|r| {
                json!({
                    "question_id": r.question_id,
                    "abstained": r.abstained,
                    "context_tokens": r.context_tokens,
                    "gold": r.gold,
                    "hypothesis": r.hypothesis,
                    "evidence": r.evidence,
                    // Uncapped, and the reason this record can be attributed at all when the
                    // text above stops at 8 000 chars.
                    "window_sessions": r.window_sessions,
                    // The pre-pack ranked result: separates "never retrieved" from "retrieved
                    // and then packed out" without a second run.
                    "retrieved_sessions": r.retrieved_sessions,
                    // The rescue gate's own input, so the distribution of the blocked declines is
                    // readable from the artifact instead of guessed from a count.
                    "overlap": r.overlap,
                })
                .to_string()
            })
            .collect(); // Same reason as `record_report`: these artifacts are written once, at the very end, after
        // every question has been paid for, so a missing parent directory must not be able to
        // discard the run's only copy of its evidence.
        if let Some(parent) = std::path::Path::new(&path).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, format!("{}\n", body.join("\n")))?;
        println!(
            "evidence: {} missed question(s) with their evidence windows → {path}",
            body.len()
        );
    }

    let n = rows.len();
    let hits = rows.iter().filter(|r| r.hit).count();
    let abstains = rows.iter().filter(|r| r.abstained && !r.hit).count();
    let wrong = n - hits - abstains;
    let tok: Vec<f64> = rows.iter().map(|r| r.context_tokens as f64).collect();
    let lat: Vec<f64> = rows.iter().map(|r| r.latency_ms).collect();
    println!("\n=== memnoth E2E QA ===");
    // W6.4 — the `assisted` label. mempalace publishes its headline *twice* ("96.6%
    // R@5 raw, zero API calls" and an LLM-assisted figure beside it), and that pair
    // is strictly more honest than one number: it tells a reader which half of the
    // result is reproducible offline. This lane uses a model at both ends, so it
    // says so on the header rather than in a footnote.
    println!(
        "lane: E2E QA — mode=assisted (model answers AND model judges; not comparable to the raw retrieval lanes above)"
    );
    println!(
        "reader={reader_label} judge={judge_model} judge_runs={judge_runs} votes={votes} temp=0",
    );
    // A knob set for the *other* half of the harness is silent otherwise, and this is not
    // hypothetical: an arm was launched with `MEMNOTH_MCP_FUSION=union` — the name the MCP search
    // path and the arena read — while this judged path reads `MEMNOTH_E2E_FUSION`. The run came
    // back a plausible number and was, in fact, a repeat of its parent. One header word was the
    // only evidence, so the note is printed before the run instead of being left to be noticed.
    for note in unrelated_knob_notes() {
        println!("NOTE: {note}");
    }
    println!(
        "harness=mem_search top_n={top_n} per_hit={per_hit} budget={budget} chars (~{} tok) \
         per_session={} cap_on={per_session_key_label} recent={} pack={} \
         pin={} fusion={} rerank={} persona={} intent={} chrono={} order={} verbatim={} qdate={}",
        budget / 4,
        e2e_per_session(),
        e2e_recent_docs(),
        std::env::var("MEMNOTH_PACK_TOKEN_BUDGET")
            .unwrap_or_else(|_| "7000 (server default)".into()),
        if e2e_pin_enabled() {
            format!("on(radius={})", e2e_pin_radius())
        } else {
            "off".to_string()
        },
        e2e_fusion().unwrap_or_else(|| "shipping default".into()),
        e2e_rerank().unwrap_or_else(|| "off".into()),
        // The persona-stage flags, on the header rather than only in the JSON: an arm launched
        // with a mis-set flag must be visible in the first lines of the log, not discovered from
        // the artifact after the run. A header that names the wrong stages makes the whole row
        // unreproducible.
        {
            let mut stages: Vec<&str> = Vec::new();
            if e2e_map_persona_enabled() {
                stages.push("map");
            }
            if e2e_persona_merge_enabled() {
                stages.push("merge");
            }
            if e2e_profile_enabled() {
                stages.push("profile");
            }
            if stages.is_empty() {
                "off".to_string()
            } else {
                stages.join("+")
            }
        },
        if e2e_intent_hint_enabled() {
            "inferred"
        } else {
            "off"
        },
        if e2e_chronological() { "on" } else { "off" },
        if e2e_newest_first() {
            "newest-first"
        } else {
            "oldest-first"
        },
        if e2e_verbatim() { "on" } else { "off" },
        // Whether any question in this run carried an anchor at all. A run with `none`
        // cannot be compared to a temporal score, and this line is what makes that
        // visible instead of inferred.
        if rows.iter().any(|r| r.had_question_date) {
            "present"
        } else {
            "none"
        },
    );
    // The evidence label is family-conditional because LoCoMo's reference answerer shows memories
    // with no rank numbers (anchoring bias) while LongMemEval's numbered items are referenced by
    // the intent clause. Printing "numbered" for a run that omitted them is the kind of small
    // falsehood that makes a header untrustworthy.
    let evidence_label = if judge_family == "locomo" {
        "dated-deanchored"
    } else {
        "numbered+dated"
    };
    println!(
        "reader_provider={} evidence={evidence_label} grouped_by_date={} per_session_cap={}",
        e2e_reader_provider(),
        if e2e_chronological() { "yes" } else { "no" },
        e2e_per_session()
    );
    println!(
        "ingest: chunk_turns={} · passages dropped by the per-session cap: {concentration_omitted}\
         · verbatim spans skipped as oversize: {verbatim_skipped}\
         · verbatim hits that could not resolve a source document: {verbatim_fallbacks}",
        chunk_turns()
    );
    // The map stage's own cost, printed so the arm can be judged rather than assumed. A
    // qualifying question paid `calls / questions` extra reader round-trips, and the extracts
    // occupy `chars / questions` of the reduce prompt. Both are printed because a stage that
    // buys recall at an unmeasured context cost is a trade made blind — and this lane's
    // published context tax is one of the numbers the board is scored on.
    if e2e_reduce_enabled() {
        let map_questions = E2E_MAP_QUESTIONS.load(Ordering::Relaxed);
        let map_calls = E2E_MAP_CALLS.load(Ordering::Relaxed);
        let map_chars = E2E_MAP_CHARS.load(Ordering::Relaxed);
        let per_question = if map_questions == 0 {
            0.0
        } else {
            map_calls as f64 / map_questions as f64
        };
        println!(
            "map stage: {map_questions} question(s) qualified (>= {} sessions) · {map_calls} map \
             call(s) ({per_question:.1} per question) · {map_chars} extract chars placed in the \
             reduce prompt ({} per question)",
            e2e_reduce_min_sessions(),
            map_chars.checked_div(map_questions).unwrap_or(0),
        );
    }
    // Which instrument produced the numbers above. Printed unconditionally for BEAM, because
    // the failure it catches is silent: if the intrinsic and rubric counters are zero on a BEAM
    // run, the whole family was scored by the generic judge — i.e. the column carries the
    // benchmark's name while measuring a match verdict, which is exactly what this seam was
    // added to remove. A check nobody prints is a check nobody performs.
    if judge_family == "beam" || e2e_intrinsic_temporal() {
        let intrinsic = E2E_INTRINSIC.load(Ordering::Relaxed);
        let rubric = E2E_RUBRIC.load(Ordering::Relaxed);
        let judged = rows.len().saturating_sub(intrinsic + rubric);
        println!(
            "scoring instrument: {intrinsic} intrinsic · {rubric} rubric · {judged} judge \
             (per question, so a family scored wholly by the judge is visible here)"
        );
        let total = E2E_ORDER_TOTAL.load(Ordering::Relaxed);
        if total > 0 {
            let mentioned = E2E_ORDER_MENTIONED.load(Ordering::Relaxed);
            println!(
                "event_ordering coverage: {mentioned}/{total} gold events were named by the \
                 answer ({:.0}%). An unnamed event is placed last and kept in the comparison, \
                 so an incomplete order scores below a complete one instead of being excluded \
                 from the correlation",
                mentioned as f64 / total as f64 * 100.0
            );
        }
    }
    // Attribution coverage. Printed whenever the clause was sent, because the FAMA reliance check
    // reads these citations: a reliance figure computed over answers that cited nothing would be
    // reporting the reader's silence as the memory's staleness.
    if citations_asked {
        let cited_rows = E2E_CITED_ROWS.load(Ordering::Relaxed);
        let uncited = E2E_UNCITED_ROWS.load(Ordering::Relaxed);
        let cited_total = E2E_CITED_TOTAL.load(Ordering::Relaxed);
        println!(
            "citations: {cited_rows} answer(s) cited ({cited_total} citation(s), {:.1} per citing \
             answer) · {uncited} cited nothing · empty citations are recorded as *uncited*, never as \
             invalid reliance",
            if cited_rows == 0 {
                0.0
            } else {
                cited_total as f64 / cited_rows as f64
            }
        );
        // FAMA's two cells, printed only when something was actually checkable. A rate over zero
        // checked answers is not a rate, and `None`-shaped reporting is this lane's rule: an
        // unmeasured cell prints as unmeasured rather than as a clean zero.
        let checked = E2E_RELIANCE_CHECKED.load(Ordering::Relaxed);
        let invalid = E2E_INVALID_RELIANCE.load(Ordering::Relaxed);
        let lucky = E2E_LUCKY_INVALID.load(Ordering::Relaxed);
        if checked > 0 {
            println!(
                "FAMA reliance: {invalid}/{checked} citing answer(s) rested on a belief we had \
                 already dropped ({:.1}%) · {lucky} of those were nevertheless correct (the \
                 'lucky but invalid' cell, which a retrieval or match score cannot express)",
                invalid as f64 / checked as f64 * 100.0
            );
        } else {
            println!(
                "FAMA reliance: unmeasured — no answer cited a memory, so there was nothing to \
                 check. This is reported rather than scored as 0 so an uncited run cannot read as a \
                 clean forgetting rate"
            );
        }
        // The reconciliation reasons, which turn "we stopped believing it" into "we stopped because
        // it was superseded" — the difference FAMA scores and a silent overwrite cannot express.
        let reasons = E2E_RECONCILE_REASONS
            .lock()
            .map(|r| r.clone())
            .unwrap_or_default();
        if !reasons.is_empty() {
            let mut counts: std::collections::BTreeMap<&str, usize> =
                std::collections::BTreeMap::new();
            for r in &reasons {
                *counts.entry(r.as_str()).or_default() += 1;
            }
            let rendered: Vec<String> = counts.iter().map(|(k, v)| format!("{k} x{v}")).collect();
            println!("  why they were dropped: {}", rendered.join(" · "));
        }
    }
    // ---- benchmarks scored by an environment, not by us --------------------------
    // MemoryArena and MemoryAgentBench are graded by running a task and observing the outcome, so
    // their verdicts arrive from their own harness. See `arena_outcomes_from_file` for why that
    // split is load-bearing rather than a convenience.
    if let Some(path) = std::env::var("MEMNOTH_ARENA_OUTCOMES")
        .ok()
        .filter(|p| !p.trim().is_empty())
    {
        let outcomes = arena_outcomes_from_file(&path)?;
        let (by_domain, suite) = crate::gauntlet::arena_suite_score(&outcomes);
        println!("\nMemoryArena — external outcomes from {path}");
        // The **pooled** rate as well as the suite mean, because they are different numbers and the
        // difference is the diagnostic. The suite weights each domain equally (MemoryArena's own
        // convention), while the pooled rate weights each *task*, so one large low-scoring domain
        // pulls them apart — and reporting only one of the two hides which of those happened.
        let wins: Vec<bool> = outcomes.iter().map(|o| o.success).collect();
        if let Some(pooled) = crate::gauntlet::success_rate(&wins) {
            println!(
                "  pooled across {} task(s): {:.1}%",
                wins.len(),
                pooled * 100.0
            );
        }
        for (domain, rate) in &by_domain {
            println!("  {domain:<24} {rate:>6.1}%");
        }
        match suite {
            // The published bar to beat is a 20.5 mean success rate. Compared directly: both sides
            // are percentages, and scaling one of them is how a comparison silently reverses.
            Some(score) => println!(
                "  {:<24} {:>6.1}%  vs 20.5 published bar -> {}",
                "suite (equal-weight mean)",
                score,
                if score > 20.5 { "PASS" } else { "FAIL" }
            ),
            None => println!(
                "  suite: unmeasured — the outcome log scored no tasks, so there is no mean to\n  \
                 report (an unrun benchmark is not a zero)"
            ),
        }
    }
    if let Some(path) = std::env::var("MEMNOTH_MABENCH_FORGETTING")
        .ok()
        .filter(|p| !p.trim().is_empty())
    {
        let raw = std::fs::read_to_string(&path)?;
        let v: Value = serde_json::from_str(&raw)?;
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0) as usize;
        let should = n("should_forget");
        let forgotten = n("forgotten_correctly");
        let kept = n("kept_wrongly");
        match crate::gauntlet::selective_forgetting_score(should, forgotten, kept) {
            Some(score) => println!(
                "\nMemoryAgentBench selective forgetting: {:.1}% ({forgotten}/{should} forgotten, \
                 {kept} wrongly kept — both halves are reported because a system that forgets \
                 everything would score full marks on the first alone)",
                score * 100.0
            ),
            None => println!(
                "\nMemoryAgentBench selective forgetting: unmeasured — no memory was labelled \
                 should-forget, so the metric has no denominator"
            ),
        }
    }
    // ---- per-class E2E, and the single-session-assistant gate -------------------
    //
    // An aggregate cannot say which class is losing, and the classes here imply opposite
    // fixes: `single-session-assistant` failing as *abstentions* is missing evidence text,
    // while `multi-session` failing as wrong answers is a missing retrieval arm. Neither is
    // visible in a headline number, and the first honest full-500 run (70.0%) concealed
    // both a 35.7% class and a 92.9% one.
    let mut by_class: std::collections::BTreeMap<u32, crate::gauntlet::ClassTally> =
        std::collections::BTreeMap::new();
    for r in &rows {
        if let Some(cat) = r.category {
            // `r.score`, not the boolean: on a rubric-scored run the mean credit is the published
            // metric and the pass rate is a strictly coarser view of the same rows. Feeding the
            // boolean here made `avg_score()` an alias of `accuracy()` on every run ever taken.
            by_class.entry(cat).or_default().add(r.hit, r.score);
        }
    }
    // **Whether any question earned fractional credit.** BEAM and AMA publish a mean over
    // per-question credit (`{0, 0.5, 1.0}`), while every other family here is binary. The extra
    // column therefore appears only on a run that actually produced fractions, so LoCoMo's and
    // LongMemEval's class tables stay byte-identical to the ones already in the ledger.
    let fractional = rows
        .iter()
        .any(|r| r.score != if r.hit { 1.0 } else { 0.0 });
    if !by_class.is_empty() {
        println!("\nE2E by class (worst first):");
        if fractional {
            println!("  class                      n   correct   acc    credit");
        } else {
            println!("  class                      n   correct   acc");
        }
        let mut ordered: Vec<(&u32, &crate::gauntlet::ClassTally)> = by_class.iter().collect();
        ordered.sort_by(|a, b| {
            a.1.accuracy()
                .unwrap_or(-1.0)
                .total_cmp(&b.1.accuracy().unwrap_or(-1.0))
        });
        for (cat, t) in ordered {
            if fractional {
                // The published metric first on a rubric family: BEAM's leaderboard number is the
                // mean credit, and the pass rate is a coarser view of the same rows.
                println!(
                    "  {:<24} {:>4} {:>8} {:>6.1}%  {:>6.3}",
                    class_label(*cat),
                    t.total,
                    t.correct,
                    t.accuracy().unwrap_or(0.0),
                    t.avg_score().unwrap_or(0.0)
                );
            } else {
                println!(
                    "  {:<24} {:>4} {:>8} {:>6.1}%",
                    class_label(*cat),
                    t.total,
                    t.correct,
                    t.accuracy().unwrap_or(0.0)
                );
            }
        }
    }
    // The gate. Printed for LongMemEval runs, and only when the class is actually present:
    // a PASS/FAIL against zero observations would be a verdict about nothing.
    if judge_family == "longmemeval" {
        let target = e2e_ss_assistant_gate();
        if let Some(cat) = lme_category("single-session-assistant")
            && let Some(t) = by_class.get(&cat)
        {
            let acc = t.accuracy().unwrap_or(0.0);
            println!(
                "GATE single-session-assistant: {acc:.1}% (n={}, {} correct) vs target \
                 {target:.0}% → {}",
                t.total,
                t.correct,
                if acc >= target { "PASS" } else { "FAIL" }
            );
        }
        // `multi-session` — 133 of 500, our weakest class, and the one the map stage targets.
        // Gated alongside the class above so a headline improvement that leaves this flat is
        // visible as the non-progress it is.
        let target = e2e_multi_session_gate();
        if let Some(cat) = lme_category("multi-session")
            && let Some(t) = by_class.get(&cat)
        {
            let acc = t.accuracy().unwrap_or(0.0);
            println!(
                "GATE multi-session: {acc:.1}% (n={}, {} correct) vs target {target:.0}% → \
                 {}",
                t.total,
                t.correct,
                if acc >= target { "PASS" } else { "FAIL" }
            );
        }
    }
    println!(
        "evidence coverage: mean {:.0}% of each question's content words appear in its evidence \
         (abstentions at high coverage are a reader problem, at low coverage a retrieval problem)",
        if jobs.is_empty() {
            0.0
        } else {
            100.0 * words_seen_total / jobs.len() as f64
        }
    );
    // Named because the two datasets are judged under *different* protocols by design, and
    // a reader comparing a LoCoMo figure with a LongMemEval one needs to know that.
    println!(
        "judge_protocol={} family={judge_family} evidence_aware={}",
        if judge_sees_evidence {
            "evidence-aware"
        } else {
            "gold-only"
        },
        if judge_sees_evidence { "yes" } else { "no" }
    );
    println!("dataset={dataset} groups={} asked={n}", corpus.groups.len());
    if n > 0 {
        println!(
            "\n  answered-correct  {}/{}  ({:.1}%)  [majority of {judge_runs} judge run(s)]",
            hits,
            n,
            100.0 * hits as f64 / n as f64
        );
        // **The published metric on the families that score item-by-item.** BEAM and AMA report a
        // mean credit per question, not a pass rate, and until this line existed the fraction was
        // computed and discarded before it could reach a report — so a comparable BEAM figure could
        // not be produced at any cost. Printed only when a fraction actually appeared, which keeps
        // LoCoMo's and LongMemEval's summaries unchanged.
        let fractional_credit = rows
            .iter()
            .any(|r| r.score != if r.hit { 1.0 } else { 0.0 });
        if fractional_credit {
            let credit: f64 = rows.iter().map(|r| r.score).sum::<f64>() / n as f64;
            println!(
                "  mean credit       {credit:.4}  ({:.1}%)  ← the metric BEAM/AMA publish; \
                 answered-correct is the same rows seen coarsely",
                100.0 * credit
            );
        }
        // Answer-side stability, which is a *different* uncertainty from judge
        // disagreement and appears earlier: `vote_count < votes` means the reader
        // itself was unsure. Reporting only the judge's σ would hide this half.
        if votes > 1 {
            let unstable = rows
                .iter()
                .filter(|r| r.vote_count > 0 && r.vote_count < r.votes)
                .count();
            let abstained_all = rows
                .iter()
                .filter(|r| r.vote_count == 0 && r.votes > 1)
                .count();
            println!(
                "  reader votes: {votes} per question | split votes {unstable} | \
                 all-votes-abstained {abstained_all}"
            );
        }
        // W6.3 — the judge's own variance across repeats. Reported even at one run,
        // where it is explicitly NOT measured rather than silently zero.
        let judged_once: Vec<&E2eRow> =
            rows.iter().filter(|r| !r.judge1_votes.is_empty()).collect();
        // Carried out of the variance block so the tier verdict can report the spread
        // beside the figure rather than in a different section of the output.
        let mut sigma: Option<f64> = None;
        if judge_runs > 1 {
            let mut per_run: Vec<f64> = Vec::new();
            for run in 0..judge_runs {
                let at_run: Vec<f64> = judged_once
                    .iter()
                    .filter(|r| r.judge1_votes.len() > run)
                    .map(|r| if r.judge1_votes[run] { 1.0 } else { 0.0 })
                    .collect();
                if at_run.len() < 2 {
                    continue;
                }
                per_run.push(100.0 * at_run.iter().sum::<f64>() / at_run.len() as f64);
            }
            if let Some((mean, sd)) = mean_and_sd(&per_run) {
                let runs: Vec<String> = per_run.iter().map(|v| format!("{v:.1}")).collect();
                println!(
                    "  judge variance: per-run accuracy mean {mean:.1}% sigma {sd:.2} pp over runs [{}]",
                    runs.join(", ")
                );
                sigma = Some(sd);
            }
        } else {
            println!(
                "  judge variance: NOT MEASURED (1 run; set MEMNOTH_E2E_JUDGE_RUNS=3 — a published figure needs its sigma)"
            );
        }
        if !judged_once.is_empty() {
            let unanimous = judged_once
                .iter()
                .filter(|r| r.judge1_votes.iter().all(|v| *v) || r.judge1_votes.iter().all(|v| !*v))
                .count();
            println!(
                "  judge self-agreement: {unanimous}/{} judged answers unanimous across runs",
                judged_once.len()
            );
        }
        let reader_errors = READER_ERRORS.load(Ordering::SeqCst);
        let reader_retries = READER_RETRIES.load(Ordering::SeqCst);
        let backoff_ms = READER_BACKOFF_MS.load(Ordering::SeqCst);
        if reader_retries > 0 || backoff_ms > 0 {
            println!(
                "  reader retries: {reader_retries} transient failure(s) recovered · {backoff_ms} \
                 ms spent backing off"
            );
        }
        if reader_errors > 0 {
            println!(
                "  READER ERRORS: {reader_errors} call(s) failed after retry — NOT a memory \
                 result. Fix the reader before quoting this run."
            );
        }
        let judge_unreadable = JUDGE_UNREADABLE.load(Ordering::SeqCst);
        let rows_unmeasured = rows.iter().filter(|r| r.judge_unmeasured > 0).count();
        if judge_unreadable > 0 {
            println!(
                "  JUDGE UNREADABLE: {judge_unreadable} response(s) carried no verdict after \
                 {JUDGE_VERDICT_ATTEMPTS} attempt(s), affecting {rows_unmeasured} question(s) — \
                 missing from the majority, counted here and never assumed to be a 'no'."
            );
        }
        let map_failures = MAP_FAILURES.load(Ordering::SeqCst);
        if map_failures > 0 {
            println!(
                "  map extracts lost: {map_failures} session(s) produced no extract after retry — \
                 the reduce prompt carried a smaller digest than the run intended"
            );
        }
        let pm_calls = E2E_PERSONA_MERGE_CALLS.load(Ordering::Relaxed);
        let prof_calls = E2E_PROFILE_CALLS.load(Ordering::Relaxed);
        if e2e_profile_enabled() || prof_calls > 0 {
            println!(
                "  persona profile (ingest): {} group(s) · {prof_calls} map call(s) · {} line(s) \
                 extracted · {} document(s) ingested · {} merge call(s) · {} cluster(s) split at \
                 the size cap · {} skipped at the call cap · {} failed",
                E2E_PROFILE_GROUPS.load(Ordering::Relaxed),
                E2E_PROFILE_LINES.load(Ordering::Relaxed),
                E2E_PROFILE_DOCS.load(Ordering::Relaxed),
                E2E_PROFILE_MERGE_CALLS.load(Ordering::Relaxed),
                E2E_PROFILE_SPLIT.load(Ordering::Relaxed),
                E2E_PROFILE_SKIPPED.load(Ordering::Relaxed),
                E2E_PROFILE_FAILURES.load(Ordering::Relaxed),
            );
        }
        if e2e_persona_merge_enabled() || pm_calls > 0 {
            println!(
                "  persona merge (S6): {} question(s) · {pm_calls} merge call(s) · {} extract \
                 line(s) in · {} merged line(s) out · {} cluster(s) split at the size cap · {} \
                 cluster(s) skipped at the call cap · {} failed",
                E2E_PERSONA_MERGE_QUESTIONS.load(Ordering::Relaxed),
                E2E_PERSONA_MERGE_LINES_IN.load(Ordering::Relaxed),
                E2E_PERSONA_MERGE_LINES_OUT.load(Ordering::Relaxed),
                E2E_PERSONA_MERGE_SPLIT.load(Ordering::Relaxed),
                E2E_PERSONA_MERGE_SKIPPED.load(Ordering::Relaxed),
                E2E_PERSONA_MERGE_FAILURES.load(Ordering::Relaxed),
            );
        }
        // ---- the honest denominator -------------------------------------------------
        // A question whose every reader call failed is not a memory failure; it is a question
        // that was never asked. Reporting only `hits/n` lets a queue set a ceiling under the
        // headline — 54 such questions were 10.8 points on the full-500 LongMemEval run, and
        // every one of them was counted as a miss. So both figures are printed: the benchmark
        // figure as the benchmark defines it (all questions, infrastructure included), and the
        // same figure over the questions that actually reached the reader. The first is what a
        // published column means; the second is what the memory achieved; the gap is the
        // infrastructure cost, stated instead of absorbed.
        let lost_n = rows
            .iter()
            .filter(|r| r.reader_errors > 0 && r.vote_count == 0)
            .count();
        let degraded = rows.iter().filter(|r| r.reader_errors > 0).count();
        if lost_n > 0 {
            let kept: Vec<&E2eRow> = rows
                .iter()
                .filter(|r| !(r.reader_errors > 0 && r.vote_count == 0))
                .collect();
            let kept_hits = kept.iter().filter(|r| r.hit).count();
            println!(
                "  infrastructure-lost: {lost_n} question(s) had every reader call fail and are \
                 counted as misses above"
            );
            if !kept.is_empty() {
                println!(
                    "  accuracy excluding infrastructure-lost  {kept_hits}/{}  ({:.1}%)  ← the \
                     memory result with the queue removed",
                    kept.len(),
                    100.0 * kept_hits as f64 / kept.len() as f64
                );
            }
        }
        if degraded > lost_n {
            println!(
                "  reader-degraded: {degraded} question(s) lost at least one reader call to the \
                 transport but still produced an answer"
            );
        }
        // ---- the same honesty one stage later: the judge -----------------------------
        //
        // A row with **no readable verdict at all** after every attempt is not an answer the memory
        // got wrong; it is a question the instrument never scored. The warning above says exactly
        // that, and the score counted the row as a miss anyway and left it in the denominator —
        // measured on an AMA arm at 25 of 144 questions (17.4%), so up to seventeen points of a
        // headline were the judge's silence rather than the memory's failure. BEAM's rubric path
        // never produces this (0 of 80 on every BEAM arm), which is why it went unnoticed.
        //
        // Printed **beside** the benchmark figure, never instead of it: the first is what a published
        // column means, the second is what the memory achieved.
        let unjudged = rows
            .iter()
            .filter(|r| r.judge_unmeasured > 0 && r.judge1_votes.is_empty())
            .count();
        if unjudged > 0 {
            println!(
                "  judge-unmeasurable: {unjudged} question(s) had no readable verdict and are \
                 counted as misses above"
            );
            if n > unjudged {
                println!(
                    "  accuracy excluding judge-unmeasurable  {hits}/{}  ({:.1}%)  ← the memory \
                     result with the judge's silence removed",
                    n - unjudged,
                    100.0 * hits as f64 / (n - unjudged) as f64
                );
            }
        }
        println!(
            "  abstained (no hallucinated guess) {abstains} ({:.1}%)",
            100.0 * abstains as f64 / n as f64
        );
        let rescued = ABSTAIN_RESCUES.load(Ordering::SeqCst);
        if rescued > 0 {
            println!(
                "  abstention-rescue pass: {rescued} question(s) had no answer from any vote and were \
             answered on the second, refusal-closed attempt"
            );
        }

        // ---- E2E tier verdict ---------------------------------------------------
        // Printed, and computed from this run's own numbers. `eligible` is the count of
        // questions the loader produced *with a gold answer*, so the full-run gate
        // tracks the dataset rather than a hard-coded 500.
        let lines = e2e_tier_verdict(
            corpus.family(),
            n,
            eligible,
            100.0 * hits as f64 / n as f64,
            sigma,
        );
        if !lines.is_empty() {
            println!("\ntier verdict — E2E half (assisted):");
            for line in &lines {
                println!("{line}");
            }
            // Built outside the `json!` below: that macro is already at the compiler's
            // recursion limit, and nesting this comprehension inside it exceeds it.
            let class_rows: Vec<Value> = by_class
                .iter()
                .map(|(cat, t)| {
                    json!({
                        "class": cat,
                        "label": class_label(*cat),
                        "n": t.total,
                        "correct": t.correct,
                        "accuracy": t.accuracy(),
                        // The mean credit beside the pass rate. On a binary family the two are
                        // equal by construction, which is itself the statement that the family has
                        // no partial credit to report.
                        "avg_score": t.avg_score(),
                    })
                })
                .collect();
            record_report_rows(
                "e2e_qa",
                &dataset,
                json!({
                    "reader_model": reader_model,
                    "judge_model": judge_model,
                    "judge_protocol": if judge_sees_evidence {
                        "memnoth-e2e-v2-evidence-aware (in-process)"
                    } else {
                        "memnoth-e2e-v2-gold-only (in-process)"
                    },
                    "judge_sees_evidence": judge_sees_evidence,
                    "family": judge_family,
                    "official_judge": "not run — use .lane/run-official-judge.sh over \
                                       hypotheses_artifact to get the citable figure",
                    "judge_runs": judge_runs,
                    // Judge responses with no readable verdict after re-asking. Persisted beside
                    // `reader_errors` for the same reason: a figure that counts them as misses
                    // has to say how many there were.
                    "judge_unreadable": JUDGE_UNREADABLE.load(Ordering::SeqCst),
                    // The infrastructure half of the score, persisted so no aggregate, merge or
                    // later table can hide it: without these, a run's misses are
                    // indistinguishable from a reader that simply had nothing to say.
                    "reader_errors": READER_ERRORS.load(Ordering::SeqCst),
                    // Reasoning that reached the judged string despite `extract_answer`'s filters.
                    // Persisted because it is evidence of a bypass: the guard itself is upstream-blind
                    // and cannot say which path produced the row, only that one exists.
                    "envelope_guard_fired": E2E_ENVELOPE_GUARD.load(Ordering::SeqCst),
                    // Multiple-choice answers kept despite a `found:false` envelope. Non-zero is the
                    // measurement that the flag was doing the refusing rather than the reader.
                    "mcq_found_rescued": E2E_MCQ_FOUND_RESCUED.load(Ordering::SeqCst),
                    // Passages the coverage sweep added. Zero on a run with the knob set means the
                    // strided documents were all already retrieved, which is a different result
                    // from "coverage did not help".
                    "sweep_added": E2E_SWEPT.load(Ordering::SeqCst),
                    "recent_docs": e2e_recent_docs(),
                    "recent_added": E2E_RECENT.load(Ordering::SeqCst),
                    "pack_budget_tokens": std::env::var("MEMNOTH_PACK_TOKEN_BUDGET").ok(),
                    "pack_over_budget_questions": E2E_PACK_OVER.load(Ordering::SeqCst),
                    "pack_tokens_total": E2E_PACK_TOKENS.load(Ordering::SeqCst),
                    // The LME per-class contract, and the pre-pass. Every one of these is here because
                    // the knob it names can change an answer, and a report that cannot say which
                    // contract produced its figure is not a measurement.
                    // Reported per clause now, not as one bundle: the bundle figure was what made the
                    // first temporal pair un-attributable, and repeating that in the report would put the
                    // same ambiguity in the record as in the run.
                    "class_clauses": e2e_class_clauses_enabled(corpus.family()),
                    "preference_clause": e2e_preference_clause_enabled(corpus.family()),
                    "temporal_clause": e2e_temporal_clause_enabled(corpus.family()),
                    "answer_anyway": e2e_answer_anyway_enabled(corpus.family()),
                    "aggregation_clause": e2e_aggregation_clause_enabled(corpus.family()),
                    "instance_clause": e2e_instance_clause_enabled(corpus.family()),
                    "map_enum": std::env::var("MEMNOTH_E2E_MAP_ENUM").ok(),
                    "facts_scope": format!("{:?}", e2e_fact_scope()),
                    "fact_calls": E2E_FACT_CALLS.load(Ordering::SeqCst),
                    "facts_written": E2E_FACTS_WRITTEN.load(Ordering::SeqCst),
                    "facts_deduped": E2E_FACTS_DEDUPED.load(Ordering::SeqCst),
                    "facts_applied": E2E_FACTS_APPLIED.load(Ordering::SeqCst),
                    "map_passthrough": E2E_MAP_PASSTHROUGH.load(Ordering::SeqCst),
                    // The multiple-choice clauses are alternatives, not layers, so exactly one of
                    // these three is what governed the answer's form on a PersonaMem run. The
                    // clause text itself is not persisted (it is a constant of this binary); the
                    // flag is, because a score is only readable beside the contract that produced it.
                    "mcq_contract": e2e_mcq_contract_enabled(),
                    "mcq_discriminate": e2e_mcq_discriminate_enabled(),
                    "mcq_verify": e2e_mcq_verify_enabled(),
                    "fact_errors": E2E_FACT_ERRORS.load(Ordering::SeqCst),
                    // Distinct from `fact_errors` on purpose: retries mean the store is whole and the
                    // provider was degrading, errors mean the store is thin. Only the second licenses
                    // reading a small effect as "the mechanism does not work".
                    "fact_retries": E2E_FACT_RETRIES.load(Ordering::SeqCst),
                    "fact_model": e2e_fact_model(&reader_model),
                    "pin": e2e_pin_enabled(),
                    "pin_radius": e2e_pin_radius(),
                    "pin_added": E2E_PINNED.load(Ordering::SeqCst),
                    // The multi-session map/reduce stage, which is **on by default** and therefore runs
                    // on every `longmemeval` figure this lane records. It was reported only on stdout,
                    // which is the one place a persisted measurement cannot look: `map_questions` is the
                    // difference between "the stage ran and changed nothing" and "the stage never
                    // qualified a question", and those are opposite conclusions from the same number.
                    // `MEMNOTH_E2E_REDUCE=0` is how the single-pass path is reproduced, so the flag
                    // travels with the figure that would otherwise be unattributable.
                    "reduce": e2e_reduce_enabled(),
                    "reduce_sessions": e2e_reduce_sessions(),
                    "reduce_min_sessions": e2e_reduce_min_sessions(),
                    "map_questions": E2E_MAP_QUESTIONS.load(Ordering::Relaxed),
                    "map_calls": E2E_MAP_CALLS.load(Ordering::Relaxed),
                    "map_chars": E2E_MAP_CHARS.load(Ordering::Relaxed),
                    // What the map stage read, and how many of its chunks could not be resolved to
                    // their session's own documents. The first is the instrument check for
                    // `MEMNOTH_E2E_MAP_FULL` — a run where it does not rise above the control
                    // measured nothing — and the second is how much of the arm silently fell back
                    // to the slice the reader already had.
                    "map_input_chars": E2E_MAP_INPUT_CHARS.load(Ordering::Relaxed),
                    "map_full": e2e_map_full_session(),
                    "map_full_fallbacks": E2E_MAP_FULL_FALLBACKS.load(Ordering::Relaxed),
                    // The other side of the same boundary: what the map calls said, before any cap,
                    // and how many said nothing. Read together with `map_chars`, they separate a
                    // stage that is refusing from one that is being cut.
                    "map_reply_chars": E2E_MAP_REPLY_CHARS.load(Ordering::Relaxed),
                    "map_empty_replies": E2E_MAP_EMPTY_REPLIES.load(Ordering::Relaxed),
                    "map_notes_chars_cap": e2e_map_notes_chars(),
                    "tally_enabled": e2e_tally_enabled(),
                    "tally_questions": E2E_TALLY_QUESTIONS.load(Ordering::Relaxed),
                    "tally_lines": E2E_TALLY_LINES.load(Ordering::Relaxed),
                    "tally_distinct": E2E_TALLY_DISTINCT.load(Ordering::Relaxed),
                    "tally_chars": E2E_TALLY_CHARS.load(Ordering::Relaxed),
                    "tally_skipped": E2E_TALLY_SKIPPED.load(Ordering::Relaxed),
                    // Extracts the note allowance cut short. `map_reply_chars` high and `map_chars` low
                    // is either this counter or the map refusing; the two are now distinguishable.
                    "map_notes_truncated": E2E_MAP_NOTES_TRUNCATED.load(Ordering::Relaxed),
                    // S6: the cluster→merge persona stage. `lines_in -> lines_out` is the
                    // compression it actually bought, and the two cap counters separate "nothing
                    // merged" from "nothing merged because the caps fired".
                    "persona_merge_enabled": e2e_persona_merge_enabled(),
                    "persona_merge_questions": E2E_PERSONA_MERGE_QUESTIONS.load(Ordering::Relaxed),
                    "persona_merge_calls": E2E_PERSONA_MERGE_CALLS.load(Ordering::Relaxed),
                    "persona_merge_lines_in": E2E_PERSONA_MERGE_LINES_IN.load(Ordering::Relaxed),
                    "persona_merge_lines_out": E2E_PERSONA_MERGE_LINES_OUT.load(Ordering::Relaxed),
                    "persona_merge_split": E2E_PERSONA_MERGE_SPLIT.load(Ordering::Relaxed),
                    "persona_merge_skipped": E2E_PERSONA_MERGE_SKIPPED.load(Ordering::Relaxed),
                    "persona_merge_failures": E2E_PERSONA_MERGE_FAILURES.load(Ordering::Relaxed),
                    // The ingest-time profile: the pass that adds documents to the haystack, so
                    // its yield is read off `docs` and its cost off `map_calls` + `merge_calls`.
                    "profile_enabled": e2e_profile_enabled(),
                    "profile_groups": E2E_PROFILE_GROUPS.load(Ordering::Relaxed),
                    "profile_map_calls": E2E_PROFILE_CALLS.load(Ordering::Relaxed),
                    "profile_lines": E2E_PROFILE_LINES.load(Ordering::Relaxed),
                    "profile_docs": E2E_PROFILE_DOCS.load(Ordering::Relaxed),
                    "profile_merge_calls": E2E_PROFILE_MERGE_CALLS.load(Ordering::Relaxed),
                    "profile_split": E2E_PROFILE_SPLIT.load(Ordering::Relaxed),
                    "profile_skipped": E2E_PROFILE_SKIPPED.load(Ordering::Relaxed),
                    "profile_failures": E2E_PROFILE_FAILURES.load(Ordering::Relaxed),
                    // Questions the class filter withheld the sweep from, and the spec itself — so
                    // an arm with a filter can never be read as an arm without one.
                    "sweep_skipped": E2E_SWEEP_SKIPPED.load(Ordering::SeqCst),
                    "sweep_classes": e2e_sweep_classes_spec(),
                    // Whether the completions came from the disk cache, and how many did. A cached
                    // run's score is the model's but its latency is not, so both are disclosed.
                    "llm_cache": if cache_file().is_some() { "on" } else { "off" },
                    "llm_cache_hits": E2E_CACHE_HITS.load(Ordering::SeqCst),
                    "llm_cache_misses": E2E_CACHE_MISSES.load(Ordering::SeqCst),
                    // Questions the judge never scored, and the same figure over the questions it
                    // did score. Both are persisted so no later table can quote the benchmark
                    // number while hiding how much of it was the instrument's silence.
                    "judge_unmeasured_rows": unjudged,
                    // The judge's own allowance, and how many verdicts a format nudge recovered.
                    // A cached run's *latency* is not the provider's; these say whether a verdict
                    // came from a retry, which is the same kind of disclosure.
                    "judge_tokens": e2e_judge_tokens(),
                    "judge_retry_recovered": JUDGE_RETRY_RECOVERED.load(Ordering::SeqCst),
                    "accuracy_excluding_unjudged": if n > unjudged {
                        100.0 * hits as f64 / (n - unjudged) as f64
                    } else {
                        0.0
                    },
                    "empty_windows": E2E_EMPTY_WINDOWS.load(Ordering::SeqCst),
                    "empty_windows_rescued": E2E_EMPTY_RESCUED.load(Ordering::SeqCst),
                    "verifications": E2E_VERIFICATIONS.load(Ordering::SeqCst),
                    "verifications_changed": E2E_VERIFY_CHANGED.load(Ordering::SeqCst),
                    "reader_retries": READER_RETRIES.load(Ordering::SeqCst),
                    "reader_backoff_ms": READER_BACKOFF_MS.load(Ordering::SeqCst),
                    "map_extracts_lost": MAP_FAILURES.load(Ordering::SeqCst),
                    "infrastructure_lost": lost_n,
                    "reader_degraded": degraded,
                    "reader_votes": votes,
                    "asked": n,
                    "eligible": eligible,
                    "accuracy": 100.0 * hits as f64 / n as f64,
                    // BEAM's and AMA's own headline: the mean credit per question, `{0, 0.5, 1.0}`
                    // on a rubric family. Equal to `accuracy` whenever every scorer was binary.
                    "mean_score": if n == 0 {
                        0.0
                    } else {
                        rows.iter().map(|r| r.score).sum::<f64>() / n as f64
                    },
                    "sigma_pp": sigma,
                    "abstained": abstains,
                    // The anti-abstention machinery, both halves. `abstain_rescues` was computed and
                    // printed but never persisted; `abstain_gated` did not exist. Together they say
                    // whether a decline was offered a second pass at all — the distinction the
                    // 14/133 temporal declines turned on and the report could not previously make.
                    "abstain_rescues": ABSTAIN_RESCUES.load(Ordering::SeqCst),
                    "abstain_gated": E2E_ABSTAIN_GATED.load(Ordering::SeqCst),
                    "rescue_overlap_floor": e2e_rescue_floor(),
                    "wrong": wrong,
                    "top_n": top_n,
                    "per_hit": per_hit,
                    "budget_chars": budget,
                    "per_session_key": per_session_key_label,
                    "fusion": e2e_fusion(),
                    "rerank": e2e_rerank(),
                    "intent_hint": e2e_intent_hint_enabled(),
                    "mean_context_tokens": if tok.is_empty() { 0.0 } else { tok.iter().sum::<f64>() / tok.len() as f64 },
                    "p50_latency_ms": percentile(&lat, 50.0),
                    "p95_latency_ms": percentile(&lat, 95.0),
                    "hypotheses_artifact": std::env::var("MEMNOTH_E2E_HYPOTHESES").ok(),
                    "tier_verdict": lines,
                    // The per-class tally, persisted. It was already computed and printed, but
                    // only to *this shard's* stdout — and both benchmarks shard across
                    // processes, so the one view that says which class is losing could not be
                    // pooled and died with the log. The lesson is already written above this
                    // block: a 70.0% aggregate concealed a 35.7% class and a 92.9% class, and
                    // those imply opposite fixes. A number that identifies the fix has to
                    // reach the summary that reports the number.
                    "by_class": class_rows,
                }),
                // Per-question rows. Aggregates say *that* a run scored 92%; only the rows
                // say which questions failed and whether the reader abstained or answered
                // wrong — the difference between tuning retrieval and tuning the contract.
                // Sorted worst-first (misses, then abstentions) so the answer to "what is
                // costing us the most" is the top of the file.
                {
                    let mut detail: Vec<&E2eRow> = rows.iter().filter(|r| !r.hit).collect();
                    detail.sort_by_key(|r| (!r.abstained, r.context_tokens));
                    json!(
                        detail
                            .iter()
                            .map(|r| json!({
                                "question_id": r.question_id,
                                "hit": r.hit,
                                "abstained": r.abstained,
                                "judge_unmeasured": r.judge_unmeasured,
                                "judge1_votes": r.judge1_votes,
                                "had_question_date": r.had_question_date,
                                "context_tokens": r.context_tokens,
                                "latency_ms": r.latency_ms,
                                "gold": r.gold,
                                "hypothesis": r.hypothesis,
                                // On the row as well as in the evidence artifact: the artifact is
                                // opt-in (and its `evidence` text is capped), while the recall
                                // question — "did every session this question needs reach the
                                // reader?" — is asked of whatever run is in hand. A few hundred
                                // bytes per miss.
                                "window_sessions": r.window_sessions,
                                "retrieved_sessions": r.retrieved_sessions,
                            }))
                            .collect::<Vec<_>>()
                    )
                },
            )?;
        }
        println!(
            "  wrong   {wrong} ({:.1}%)",
            100.0 * wrong as f64 / n as f64
        );
        if model_errors > 0 {
            println!("  model errors (counted as abstain, reported) {model_errors}");
        }
        // **The failure listing.** `MEMNOTH_E2E_FAILURES=0` silences it; it is on by default
        // because a score on its own is not actionable — the difference between "the reader
        // refused a question whose answer is plainly in the evidence" and "the reader answered
        // a different entity" is invisible in the aggregate and is the only thing that says
        // which of the three levers (retrieval, contract, reader) to move. Abstentions are
        // listed first: they are the class the contract can fix without any retrieval change.
        if e2e_failures_enabled() && !rows.is_empty() {
            let mut fails: Vec<&E2eRow> = rows.iter().filter(|r| !r.hit).collect();
            fails.sort_by_key(|r| (!r.abstained, r.question_id.clone()));
            let cap: usize = std::env::var("MEMNOTH_E2E_FAILURES")
                .ok()
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(30);
            println!(
                "  --- misses ({} total, showing {}) ---",
                fails.len(),
                cap.min(fails.len())
            );
            for r in fails.iter().take(cap) {
                let kind = if r.abstained { "ABSTAIN" } else { "WRONG  " };
                println!(
                    "  {kind} {} gold={:?} got={:?}",
                    r.question_id,
                    clip_chars(&r.gold, 90),
                    clip_chars(r.hypothesis.trim(), 140)
                );
            }
        }
        println!(
            "  context tokens p50 {:.0} | model p50 {:.0} ms | workers {workers}",
            percentile(&tok, 0.50),
            percentile(&lat, 0.50)
        );
        let judged2: Vec<&E2eRow> = rows.iter().filter(|r| r.judge2_hit.is_some()).collect();
        if !judged2.is_empty() {
            let agree = judged2
                .iter()
                .filter(|r| r.judge2_hit == Some(r.hit))
                .count();
            println!(
                "  judge2 ({}) agreement {}/{} judged ({:.1}%)",
                e2e_judge2_model(),
                agree,
                judged2.len(),
                100.0 * agree as f64 / judged2.len() as f64
            );
            let j2_hits = judged2
                .iter()
                .filter(|r| r.judge2_hit == Some(true))
                .count();
            println!(
                "  answered-correct (judge2) {j2_hits}/{} ({:.1}%)",
                n,
                100.0 * j2_hits as f64 / n as f64
            );
        }
    } else {
        println!("  no questions with gold answers were asked");
    }
    println!("=== end E2E QA ===\n");
    Ok(())
}
