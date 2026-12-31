/// Search each content token separately and fuse the results — the pass that turns
/// a prose question into a rankable set of memories.
///
/// The fusion is pluggable ([`Fusion`]) because the ranking *is* the product: a
/// ranking claimed to be best has to beat its own alternatives on real data. Every
/// variant shares the plumbing — same tokens, same per-token depth, same
/// one-contribution-per-entity rule — so the arena compares fusion strategies
/// rather than six different retrievers wearing one name.
fn relaxed_search(
    engine: &MemoryEngine,
    query: &str,
    limit: usize,
    now: i64,
    fusion: Fusion,
) -> Result<Vec<(Entity, f64)>> {
    const K: f64 = 60.0;
    // PRF is a *second pass over the same machinery*, not a fourth retriever: it
    // ranks with the shipping arm, mines expansion terms from those hits, and ranks
    // again. Returning here keeps that recursion in one place and out of the hot
    // path every other arm walks.
    if fusion == Fusion::Prf {
        return prf_search(engine, query, limit, now);
    }
    // The union is a *pool builder*, not a ranker: it runs several arms and merges
    // their membership. Returning here keeps that fan-out out of the path every
    // other arm walks, and keeps the recursion one level deep by construction
    // (`UNION_SOURCES` never contains `Union`).
    if fusion == Fusion::Union {
        return union_search(engine, query, limit, now);
    }
    let tokens = content_tokens(query);
    if tokens.is_empty() {
        return Ok(Vec::new());
    }
    // Corpus totals are fetched for every fusion now, not only the IDF ones: the
    // common-token skip needs the same denominator, and a query that costs a second
    // of I/O to save two COUNT queries is not a trade anyone would take.
    let totals = corpus_totals(engine);
    let total_docs = (totals.0 + totals.1) as f64;
    // Probe every token's df up front, then search rarest-first. The df probes
    // are bounded ([`token_df`]), so this costs O(tokens) flat — and it buys two
    // things the old digit/length ordering could not: the always-searched *first*
    // token is now the most selective one the query has (an "about {topic}
    // record" query seeds on {topic}, not on the ubiquitous "record"), and the
    // skip rule applies to a fully informed list instead of whatever the length
    // sort happened to put first.
    let mut probed: Vec<(String, f64, bool)> = tokens
        .into_iter()
        .map(|t| {
            let (df, capped) = token_df(engine, &t);
            (t, df, capped)
        })
        .collect();
    probed.sort_by(|a, b| {
        a.1.partial_cmp(&b.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    let mut scores: HashMap<i64, f64> = HashMap::new();
    // The per-token *maximum* raw hit count, deliberately not a sum: a sum would
    // punish exactly the multi-token matches the accumulation is rewarding.
    let mut chunks: HashMap<i64, usize> = HashMap::new();
    // How many *distinct* query facets a candidate answered (W3.1). Counted here,
    // where one increment is exactly one token, rather than derived later from a
    // score that has already been weighted.
    let mut facets: HashMap<i64, usize> = HashMap::new();
    let mut order: Vec<i64> = Vec::new();
    // Read once per search, not per token: the arena's depth sweep sets this, and
    // a per-token environment read would make the knob cost more than it measures.
    let depth = per_token_depth();

    for index in select_searchable_tokens(&probed, total_docs) {
        let (token, df, _) = &probed[index];
        let weight = if fusion.uses_idf() {
            idf_from_df(*df, totals)
        } else {
            1.0
        };
        let mut best: HashMap<i64, (f64, usize)> = HashMap::new();
        let mut raw: HashMap<i64, usize> = HashMap::new();
        let mut token_order: Vec<i64> = Vec::new();

        // The primary list, and the arm's single most consequential choice: ask
        // `hybrid_search` (BM25 text matches with the 1-hop graph fused in) or ask
        // the entity index directly (text matches only, raw scores).
        let by_score = fusion.uses_scores();
        if fusion.fuses_graph_inline() {
            for (rank, (e, score)) in engine.hybrid_search(token, depth, now)?.iter().enumerate() {
                note(
                    &mut token_order,
                    &mut best,
                    &mut raw,
                    e.id,
                    rank,
                    *score,
                    false,
                );
            }
        } else {
            for (rank, (e, score)) in engine
                .search_entities(token, depth, now)?
                .iter()
                .enumerate()
            {
                note(
                    &mut token_order,
                    &mut best,
                    &mut raw,
                    e.id,
                    rank,
                    *score,
                    by_score,
                );
            }
        }
        // Fact hits carry the prose, so a query word that only appears in a fact
        // still lands on the entity that owns it — and on the external datasets
        // this is the list that matched anything at all when the entity index had
        // nothing to say about a prose question.
        for (rank, (o, score)) in engine
            .search_observations(token, depth, now)?
            .iter()
            .enumerate()
        {
            note(
                &mut token_order,
                &mut best,
                &mut raw,
                o.entity_id,
                rank,
                *score,
                by_score,
            );
        }

        for id in token_order {
            let (score, rank) = best.get(&id).copied().unwrap_or((0.0, 0));
            let contribution = if by_score {
                weight * score
            } else {
                weight / (K + rank as f64)
            };
            if !scores.contains_key(&id) {
                order.push(id);
            }
            // W1.2 — the combiner, and the *only* difference between `Bm25` and
            // `best_chunk`. Both arms see this identical candidate set, these
            // identical per-token scores and these identical caps; one sums the
            // contributions and one keeps the strongest.
            let slot = scores.entry(id).or_default();
            *slot = if fusion == Fusion::BestChunk {
                (*slot).max(contribution)
            } else {
                *slot + contribution
            };
            *facets.entry(id).or_insert(0) += 1;
            let raw_for_token = raw.get(&id).copied().unwrap_or(0);
            let slot = chunks.entry(id).or_insert(0);
            *slot = (*slot).max(raw_for_token);
        }
    }

    let mut out: Vec<(Entity, f64)> = Vec::new();
    for id in order {
        let Some(e) = engine.entity_at(id, now)? else {
            continue;
        };
        let mut score = scores.get(&id).copied().unwrap_or(0.0);
        if matches!(
            fusion,
            Fusion::RrfIdfNorm | Fusion::RrfIdfTemporal | Fusion::RrfIdfNormBounded
        ) {
            // Length normalization. Contribution is already *per token*, but a
            // document that matched one token in forty chunks still enjoyed forty
            // chances to be inside the window, so its worst single-token hit count
            // is the length proxy this divide wants. `sqrt` because length
            // discounting in BM25-class scoring is sub-linear, not proportional.
            //
            // W2.2: the *bounded* arm clamps the divisor inside the range rank
            // fusion can express (see [`NORM_MAX_DIVISOR`]), which is the one thing
            // separating it from the arm we refused without diagnosis.
            let matched = chunks.get(&id).copied().unwrap_or(1).max(1) as f64;
            score /= if fusion == Fusion::RrfIdfNormBounded {
                matched.sqrt().clamp(1.0, NORM_MAX_DIVISOR)
            } else {
                matched.sqrt()
            };
        }
        if fusion == Fusion::RrfIdfTemporal {
            score *= recency_multiplier(e.valid_from, now);
        }
        if fusion == Fusion::FacetCoverage {
            // W3.1 — set assembly, priced as a multiply rather than a second pass
            // over the corpus. `+1` so a single-facet candidate keeps its score
            // instead of being zeroed, and the count is of *distinct* facets, which
            // is what a multi-hop question actually requires.
            let covered = facets.get(&id).copied().unwrap_or(0) as f64;
            score *= 1.0 + covered;
        }
        out.push((e, score));
    }
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // W4.1 — query-side temporal intent, applied **after** ranking and inside a
    // bounded window, because it reads fact text per candidate and an unbounded
    // pass would turn one date word into a scan of every candidate's evidence.
    if fusion == Fusion::TemporalIntent {
        apply_temporal_intent(engine, query, &mut out, now)?;
    }

    // Graph capability, kept but *demoted* to the tail.
    //
    // `hybrid_search` fuses 1-hop neighbours into the ranked list, and both real
    // datasets say that costs precision (the arena's `rrf` vs `rrf_no_graph`).
    // Appending neighbours below every scored hit keeps the capability — a query
    // with few lexical matches still reaches related entities — without letting a
    // traversal outrank a text match. Score 0.0 is honest: these entities earned no
    // lexical score, they were reached by following an edge from one that did.
    if matches!(fusion, Fusion::Bm25Graph | Fusion::GraphReserve) || fusion.has_dense_arm() {
        let seeds: Vec<i64> = out
            .iter()
            .take(GRAPH_SEED_COUNT)
            .map(|(e, _)| e.id)
            .collect();
        let mut seen: HashSet<i64> = out.iter().map(|(e, _)| e.id).collect();
        let mut tail: Vec<(Entity, f64)> = Vec::new();
        for edge in engine.expand_frontier(&seeds, now)? {
            for id in [edge.target_id, edge.source_id] {
                if id != 0
                    && seen.insert(id)
                    && let Some(e) = engine.entity_at(id, now)?
                {
                    tail.push((e, 0.0));
                }
            }
        }
        out.extend(tail);
    }

    // Causal expansion (the AMA-Bench arm): `Fusion::CausalGraph`.
    //
    // Deliberately **separate** from the generic tail above rather than layered on top of it. This
    // arm's question is whether the *kind* of an edge carries information, and it can only answer
    // that if it reads causal edges and nothing else — a causal neighbour appended after an
    // undifferentiated tail could not be attributed to either mechanism. `bm25_graph` is therefore
    // this arm's **control**, and this arm is not a variant of it.
    //
    // Neighbours **score** here instead of tailing. The convention above parks neighbours at 0.0,
    // which is honest for a traversal that makes no claim about relevance, but fatal for this one:
    // a 0.0 neighbour sorts below every lexical hit and cannot enter the cut, which is exactly the
    // invisibility that made `bm25_graph` score identical to `bm25` to the digit on all 500 groups.
    // A causal neighbour inherits a fraction of its seed's score instead, so it surfaces where its
    // seed was strong — and the fraction is per-kind, so a run can say which kind carried it.
    if fusion.follows_causal_edges() {
        let seeds: Vec<(i64, f64)> = out
            .iter()
            .take(GRAPH_SEED_COUNT)
            .map(|(e, s)| (e.id, *s))
            .collect();
        let mut seen: HashSet<i64> = out.iter().map(|(e, _)| e.id).collect();
        let mut causal: Vec<(Entity, f64)> = Vec::new();
        let soft = fusion.caps_causal_inheritance();
        for (id, score, _kind) in causal_frontier(engine, &seeds, now, soft)? {
            if !seen.insert(id) {
                continue;
            }
            if let Some(e) = engine.entity_at(id, now)? {
                causal.push((e, score));
            }
        }
        out.extend(causal);
    }

    // The dense arm (W0.1). It runs *here*, after the lexical ranking and its graph
    // tail are complete, because it does not replace lexical retrieval — it fuses
    // with it. `out` is a rank list by this point, which is exactly what RRF wants,
    // and the two lists are chosen to fail differently: lexical misses a question
    // phrased in words the document never used, dense misses exact identifiers, and
    // rank fusion keeps whichever list actually found the document. Neither list
    // outranks the other by construction — contribution depends only on rank.
    if fusion.has_dense_arm()
        && let Ok(Some((dense, truncated))) = dense::dense_ranking(engine, query, now)
    {
        if truncated {
            warn_dense_truncated_once();
        }
        match fusion {
            // Placement rule 1 — interleaved by rank. This is the arm that
            // measured 35 pp of `any@1` loss on the synthetic corpus, and it is
            // kept under its own name so that regression stays attributable rather
            // than becoming folklore. `DenseWeighted` is the same rule with the
            // dense arm's share scaled, because equal weight was an assumption.
            Fusion::DenseHybrid | Fusion::DenseWeighted => {
                let weight = dense_weight(fusion);
                let mut fused: HashMap<i64, (Entity, f64)> = HashMap::with_capacity(out.len());
                for (rank, (e, _)) in out.iter().enumerate() {
                    let slot = fused.entry(e.id).or_insert_with(|| (e.clone(), 0.0));
                    slot.1 += 1.0 / (K + rank as f64);
                }
                for (rank, (id, _)) in dense.iter().enumerate() {
                    let contribution = weight / (K + rank as f64);
                    match fused.get_mut(id) {
                        Some(slot) => slot.1 += contribution,
                        None => {
                            // A document only the dense arm found is the whole point
                            // of these arms, so it is admitted rather than filtered —
                            // that is what raises the ceiling instead of reordering.
                            if let Some(e) = engine.entity_at(*id, now)? {
                                fused.insert(*id, (e, contribution));
                            }
                        }
                    }
                }
                out = fused.into_values().collect();
                out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            }
            // Placement rule 2 — appended below every lexical hit, exactly as
            // `Bm25Graph` appends the graph. **A lexical hit cannot be displaced by
            // construction, so `any@1` cannot fall, while a dense-only document
            // still enters the cut, so the ceiling can rise.** That is the whole
            // point: it separates the two effects the interleaved arm conflates,
            // and it makes the next run decisive instead of another hopeful one.
            Fusion::DenseTail => {
                let lexical = out.len();
                let mut seen: HashSet<i64> = out.iter().map(|(e, _)| e.id).collect();
                for (id, _) in dense.iter() {
                    if out.len() >= lexical + limit {
                        break;
                    }
                    if seen.insert(*id)
                        && let Some(e) = engine.entity_at(*id, now)?
                    {
                        // 0.0 is honest: no lexical score earned the placement.
                        out.push((e, 0.0));
                    }
                }
            }
            _ => {}
        }
    }

    // `GraphReserve` — the traversal's slots **inside** the cut.
    //
    // The graph tail above is appended after a candidate pool that already holds `pool` lexical
    // hits, so on its own it is truncated away and the arm measures whatever `bm25` measures
    // (verified: identical to the digit on all 500 groups). Truncating the lexical half first and
    // then re-appending the reserved number of traversal hits is what makes the graph visible, at
    // a cost of at most `graph_reserve()` lexical positions — which is exactly the trade this arm
    // exists to price.
    if matches!(fusion, Fusion::GraphReserve) {
        let reserve = graph_reserve();
        let lexical_keep = limit.saturating_sub(reserve);
        let lexical: Vec<(Entity, f64)> = out.iter().take(lexical_keep).cloned().collect();
        let mut present: HashSet<i64> = lexical.iter().map(|(e, _)| e.id).collect();
        let mut reserved: Vec<(Entity, f64)> = Vec::new();
        for (entity, score) in out.iter().skip(lexical_keep) {
            if reserved.len() >= reserve {
                break;
            }
            // Only genuinely traversal-reached entities qualify. A lexical hit that merely fell
            // below the cut is not the capability under test, and admitting it would make the arm
            // a no-op that still reported a graph effect.
            if *score == 0.0 && present.insert(entity.id) {
                reserved.push((entity.clone(), 0.0));
            }
        }
        out = lexical;
        out.extend(reserved);
    }

    out.truncate(limit);
    Ok(out)
}
/// Warn once per process — not per query — when the dense index was cut short by
/// `MEMNOTH_DENSE_MAX_ENTITIES`.
///
/// A truncated index lowers the ceiling **silently**, which is precisely the failure
/// mode this arm exists to remove, so it cannot be allowed to pass unmentioned. It is
/// a deployment condition rather than a per-search event, so once is enough.
fn warn_dense_truncated_once() {
    static WARNED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if WARNED.set(()).is_ok() {
        eprintln!(
            "memnoth: dense index truncated at MEMNOTH_DENSE_MAX_ENTITIES — recall above that \
             bound is not measured. Raise the limit or expect a lower ceiling."
        );
    }
}
fn pack_search_results(results: Vec<Value>) -> (Vec<Value>, Value) {
    let items: Vec<(Value, u64)> = results
        .into_iter()
        .map(|row| {
            let tokens = recall_budget::exact_tokens(&row.to_string());
            (row, tokens)
        })
        .collect();
    let budget = pack_token_budget();
    let report = recall_budget::pack_top_down(items, budget);
    let packing = json!({
        "kept": report.kept.len(),
        "skipped_oversize": report.skipped_oversize,
        "tokens": report.tokens(),
        "budget": report.token_budget,
        "over_budget": report.over_budget,
        // Which ceiling produced this answer, in the answer itself. A caller reading `tokens` beside
        // `budget` can now tell "the ranking had nothing more" from "the server cut me off", which is
        // the distinction every figure in this lane's ledger depends on and could not previously make.
        "budget_source": if std::env::var("MEMNOTH_PACK_TOKEN_BUDGET").is_ok() {
            "MEMNOTH_PACK_TOKEN_BUDGET"
        } else {
            "TOP200_PACK_TOKEN_BUDGET"
        },
    });
    (report.kept.into_iter().map(|p| p.item).collect(), packing)
}
/// Truncate on a *character* boundary, not a byte one, and mark the cut — so a
/// multi-byte character can never be split into invalid UTF-8, and a reader can
/// never mistake a clipped fact for a complete one.
fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", head.trim_end())
}
/// Parse an epoch-ms argument that also accepts ISO forms: a number, a
/// numeric string, `YYYY-MM-DD` (day-start UTC), or a full RFC3339 timestamp.
/// Anything else is an error naming every accepted format — a host that
/// typo'd a date must hear which shapes exist, not a silent epoch 0.
pub(crate) fn parse_epoch_ms_value(value: &Value, arg: &str) -> Result<i64> {
    let accepted =
        format!("{arg} must be epoch milliseconds, a YYYY-MM-DD date, or an RFC3339 timestamp");
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|raw| i64::try_from(raw).ok()))
            .ok_or_else(|| anyhow::anyhow!("{accepted}; got {value}")),
        Value::String(text) => {
            let text = text.trim();
            if let Ok(ms) = text.parse::<i64>() {
                return Ok(ms);
            }
            if let Ok(date) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
                && let Some(start) = date.and_hms_opt(0, 0, 0)
            {
                return Ok(start.and_utc().timestamp_millis());
            }
            if let Ok(stamp) = chrono::DateTime::parse_from_rfc3339(text) {
                return Ok(stamp.timestamp_millis());
            }
            anyhow::bail!("{accepted}; got {value:?}")
        }
        _ => anyhow::bail!("{accepted}; got {value}"),
    }
}
/// One `search_all` section envelope. `next_step` is a ready-to-run call
/// suggestion, never prose advice.
fn search_section(kind: &str, hits: Vec<Value>, has_more: bool, next_step: String) -> Value {
    json!({
        "kind": kind,
        "hits": hits,
        "truncated": has_more,
        "has_more": has_more,
        "next_step": next_step,
    })
}
/// Cross-source search: memory (`hybrid_search`, the `mem_search` core),
/// facts (`search_observations`, the `mem_find_facts` core), code
/// (`kg_tools::call("kg_search")`, the FTS core) and file names (bounded
/// shallow walk of the served workspace). Each section degrades on its own;
/// `warnings[]` names disagreement between the sources.
fn search_all(engine: &MemoryEngine, vault: Option<&Path>, args: &Value) -> Result<Value> {
    let query = arg_str(args, "query")?;
    let limit = arg_usize(args, "limit", 5).clamp(1, 20);
    let wanted: Vec<String> = match args.get("kinds") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|kind| kind.trim().to_ascii_lowercase())
            .filter(|kind| ["memory", "facts", "code", "files"].contains(&kind.as_str()))
            .collect(),
        _ => Vec::new(),
    };
    let wanted = |kind: &str| wanted.is_empty() || wanted.iter().any(|w| w == kind);
    let now = memnoth_engine::now_ms();
    let root = served_workspace_root(vault);
    let mut sections: Vec<Value> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut memory_top: Option<String> = None;
    let mut facts_top_entity: Option<String> = None;
    let mut code_top: Option<String> = None;

    if wanted("memory") {
        match engine.hybrid_search(&query, limit + 1, now) {
            Ok(found) => {
                let has_more = found.len() > limit;
                let hits: Vec<Value> = found
                    .into_iter()
                    .take(limit)
                    .map(|(entity, score)| {
                        note_access(engine, entity.id, now);
                        json!({"id": entity.id, "name": entity.name, "kind": entity.kind.as_str(), "score": score})
                    })
                    .collect();
                memory_top = hits
                    .first()
                    .and_then(|hit| hit["name"].as_str().map(str::to_owned));
                let next_step = match &memory_top {
                    Some(name) => format!("vault_history {{\"name\": {}}}", json_quoted(name)),
                    None => format!(
                        "mem_search {{\"query\": {}}} with different terms",
                        json_quoted(&query)
                    ),
                };
                sections.push(search_section("memory", hits, has_more, next_step));
            }
            Err(error) => {
                let mut section = search_section(
                    "memory",
                    Vec::new(),
                    false,
                    format!("mem_search {{\"query\": {}}}", json_quoted(&query)),
                );
                section["error"] = json!(error.to_string());
                sections.push(section);
            }
        }
    }

    if wanted("facts") {
        match engine.search_observations(&query, limit + 1, now) {
            Ok(found) => {
                let has_more = found.len() > limit;
                let mut hits: Vec<Value> = Vec::new();
                for (observation, score) in found.into_iter().take(limit) {
                    note_access(engine, observation.entity_id, now);
                    if facts_top_entity.is_none()
                        && let Ok(Some(entity)) = engine.entity_at(observation.entity_id, now)
                    {
                        facts_top_entity = Some(entity.name);
                    }
                    hits.push(json!({
                        "entity_id": observation.entity_id,
                        "content": observation.content,
                        "score": score,
                    }));
                }
                let next_step = match &facts_top_entity {
                    Some(name) => format!("vault_history {{\"name\": {}}}", json_quoted(name)),
                    None => {
                        format!(
                            "mem_find_facts {{\"query\": {}, \"limit\": {}}}",
                            json_quoted(&query),
                            limit + 5
                        )
                    }
                };
                sections.push(search_section("facts", hits, has_more, next_step));
            }
            Err(error) => {
                let mut section = search_section(
                    "facts",
                    Vec::new(),
                    false,
                    format!("mem_find_facts {{\"query\": {}}}", json_quoted(&query)),
                );
                section["error"] = json!(error.to_string());
                sections.push(section);
            }
        }
    }

    if wanted("code") {
        let root_arg = root
            .as_ref()
            .map(|path| crate::kg_tools::display_path(path))
            .unwrap_or_default();
        match crate::kg_tools::call(
            "kg_search",
            &json!({"workspace": root_arg, "query": query, "limit": limit + 1}),
        ) {
            Ok(found) => {
                let mut all = found["hits"].as_array().cloned().unwrap_or_default();
                let has_more = all.len() > limit;
                all.truncate(limit);
                code_top = all
                    .first()
                    .and_then(|hit| hit["name"].as_str().map(str::to_owned));
                let next_step = if found["supported"] == json!(false) {
                    "kg_index for this workspace, then retry kg_search".to_string()
                } else {
                    match &code_top {
                        Some(name) => format!("kg_explore {{\"query\": {}}}", json_quoted(name)),
                        None => {
                            format!(
                                "kg_search {{\"query\": {}}} with different terms",
                                json_quoted(&query)
                            )
                        }
                    }
                };
                sections.push(search_section("code", all, has_more, next_step));
            }
            Err(error) => {
                let mut section = search_section(
                    "code",
                    Vec::new(),
                    false,
                    "kg_index for this workspace, then retry".to_string(),
                );
                section["error"] = json!(error.to_string());
                sections.push(section);
            }
        }
    }

    if wanted("files") {
        match &root {
            None => {
                let mut section = search_section(
                    "files",
                    Vec::new(),
                    false,
                    "no served workspace is bound to this server".to_string(),
                );
                section["error"] = json!("no served workspace");
                sections.push(section);
            }
            Some(root) => {
                let needle = query.to_ascii_lowercase();
                let tokens = content_tokens(&query);
                let mut hits: Vec<Value> = Vec::new();
                let mut scanned = 0usize;
                let mut scan_capped = false;
                let mut stack: Vec<(PathBuf, usize)> = vec![(root.clone(), 0)];
                'walk: while let Some((dir, depth)) = stack.pop() {
                    let Ok(entries) = std::fs::read_dir(&dir) else {
                        continue;
                    };
                    let mut names: Vec<_> = entries.flatten().collect();
                    names.sort_by_key(|entry| entry.file_name());
                    for entry in names {
                        scanned += 1;
                        if scanned > SEARCH_ALL_MAX_SCANNED {
                            scan_capped = true;
                            break 'walk;
                        }
                        let path = entry.path();
                        let name = entry.file_name().to_string_lossy().to_string();
                        let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
                        if is_dir && SEARCH_ALL_SKIP_DIRS.contains(&name.as_str()) {
                            continue;
                        }
                        let lowered = name.to_ascii_lowercase();
                        let matched = lowered.contains(&needle)
                            || tokens
                                .iter()
                                .any(|token| token.len() >= 3 && lowered.contains(token.as_str()));
                        if matched {
                            let rel = path
                                .strip_prefix(root)
                                .unwrap_or(&path)
                                .to_string_lossy()
                                .replace('\\', "/");
                            hits.push(json!({
                                "path": normalize_path_str(&rel),
                                "name": name,
                                "kind": if is_dir { "dir" } else { "file" },
                            }));
                            if hits.len() > limit {
                                break 'walk;
                            }
                        }
                        if is_dir && depth < SEARCH_ALL_MAX_DEPTH {
                            stack.push((path, depth + 1));
                        }
                    }
                }
                let has_more = hits.len() > limit || scan_capped;
                hits.truncate(limit);
                let next_step = match hits.first() {
                    Some(hit) => {
                        let path = hit["path"].as_str().unwrap_or_default();
                        if hit["kind"] == json!("dir") {
                            format!("fs_list {{\"path\": {}}}", json_quoted(path))
                        } else {
                            format!("fs_read {{\"path\": {}}}", json_quoted(path))
                        }
                    }
                    None => "fs_list {\"path\": \".\"} at the served workspace root".to_string(),
                };
                let mut section = search_section("files", hits, has_more, next_step);
                if scan_capped {
                    section["scan_capped"] = json!(true);
                }
                sections.push(section);
            }
        }
    }

    let section_hits = |kind: &str| {
        sections
            .iter()
            .find(|section| section["kind"] == json!(kind))
            .and_then(|section| section["hits"].as_array())
            .map(Vec::len)
            .unwrap_or(0)
    };
    let memory_describes = memory_top.clone().or_else(|| facts_top_entity.clone());
    if wanted("code")
        && wanted("files")
        && section_hits("code") == 0
        && section_hits("files") == 0
        && let Some(top) = &memory_describes
    {
        warnings.push(format!(
            "memory describes '{top}' but no matching code or files in the served workspace"
        ));
    }
    if wanted("memory")
        && wanted("facts")
        && section_hits("memory") == 0
        && section_hits("facts") == 0
        && let Some(top) = &code_top
    {
        warnings.push(format!(
            "info: code matches '{top}' but no memory describes it"
        ));
    }

    Ok(json!({
        "workspace": root
            .as_ref()
            .map(|path| crate::kg_tools::display_path(path)),
        "query": query,
        "sections": sections,
        "warnings": warnings,
    }))
}
/// An optional list-of-strings argument.
const fn opt_list(name: &'static str, desc: &'static str) -> Arg {
    Arg {
        name,
        ty: "array",
        desc,
        required: false,
        values: &[],
        items: Some("string"),
    }
}
/// The five agent-mode tools (strategy §4 P1.2). Semantics are shaped exactly
/// against Session C's scenario contract: prompts submit like typing plus
/// Enter, waits are deadline-bounded conditions (never blind sleeps), and
/// events carry the harness lifecycle vocabulary.
fn agent_tool_definitions() -> Vec<Value> {
    vec![
        tool(
            "agent_session_new",
            "Start a new memnoth agent session in the given working directory; returns the session id used by every other agent_* tool",
            &[
                req(
                    "cwd",
                    "string",
                    "Absolute working directory for the session",
                ),
                opt(
                    "cols",
                    "integer",
                    "Terminal grid width for event formatting (default 120)",
                ),
                opt(
                    "rows",
                    "integer",
                    "Terminal grid height for event formatting (default 40)",
                ),
            ],
            WRITE,
        ),
        tool(
            "agent_session_close",
            "Close a finished session's connection early; its final events stay readable via agent_events, and idle sessions are reaped automatically after the TTL",
            &[req(
                "session",
                "string",
                "Session id returned by agent_session_new",
            )],
            DESTRUCTIVE,
        ),
        tool(
            "agent_prompt",
            "Submit a user message to the session, like typing it and pressing Enter",
            &[
                req(
                    "session",
                    "string",
                    "Session id returned by agent_session_new",
                ),
                req("text", "string", "Message text to submit to the agent"),
            ],
            WRITE,
        ),
        tool(
            "agent_wait",
            "Wait for a condition with a hard deadline — never a blind sleep: wait until text appears in the transcript or until output has been stable for N ms",
            &[
                req(
                    "session",
                    "string",
                    "Session id returned by agent_session_new",
                ),
                opt(
                    "text",
                    "string",
                    "Transcript substring to wait for (use this OR stable_ms)",
                ),
                opt(
                    "stable_ms",
                    "integer",
                    "Milliseconds of no new output to consider the turn settled (use this OR text)",
                ),
                opt(
                    "timeout_ms",
                    "integer",
                    "Hard deadline in milliseconds (default 5000); timeouts return found/stable=false instead of erroring",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "agent_events",
            "Read the tail of the session's event stream plus current state",
            &[
                req(
                    "session",
                    "string",
                    "Session id returned by agent_session_new",
                ),
                opt(
                    "tail_n",
                    "integer",
                    "Number of recent events to return (default 20)",
                ),
            ],
            READ_ONLY,
        ),
        tool(
            "agent_set_model",
            "Switch the session's model (and optionally provider)",
            &[
                req(
                    "session",
                    "string",
                    "Session id returned by agent_session_new",
                ),
                opt(
                    "provider",
                    "string",
                    "Provider name; combined as provider/model when the model id is not already prefixed",
                ),
                req(
                    "model",
                    "string",
                    "Model id from the provider catalog, e.g. claude-opus-5",
                ),
            ],
            WRITE,
        ),
    ]
}
/// The prompts follow the same switch as the tools: `1`, `true`, `yes` and `on`
/// all start a read-only server, so none of them may still offer `ingest`.
fn prompt_read_only() -> bool {
    read_only()
}
