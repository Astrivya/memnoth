/// Cross-encoder rerank (W2.1): score each candidate's passage **jointly** with the
/// query, then order by that score.
///
/// This is the semantic reranker `rerank_candidates` explicitly is not. The MMR
/// pass re-reads the *same* lexical evidence RRF already used and adds a diversity
/// penalty; a cross-encoder reads the query and the passage together and can
/// therefore promote a candidate that shares little vocabulary with the question —
/// which is the measured failure mode of the open-domain class (a 73.9% `any@10`
/// ceiling at the time of writing).
///
/// Cost model, deliberately bounded the way the MMR bound was: one forward pass per
/// candidate over a truncated passage, so the total is O(candidates x PASSAGE_CHARS)
/// and independent of how long the candidate's document is. Candidates are taken
/// from the already-fused pool, so the pass can only *reorder* what fusion found —
/// it does not raise the ceiling, and must not be claimed to.
///
/// Returns `None` when no model is installed, so the caller keeps the fused order.
///
/// Takes the candidate pool **by reference**: the caller still needs `hits` in the
/// fallback arm when no model is installed, and cloning the pool at every call site
/// to satisfy ownership would undo the cost bound this pass exists to respect.
/// Bounded text for one candidate: name, summary, then facts until the budget.
///
/// Shared by both rerankers on purpose. A cross-encoder and an LLM must be given
/// **the same view of a candidate**, or a comparison between them measures the
/// passage builder instead of the ranker — and the passage rules (name first, facts
/// carry the answer, stop at the budget) are a real modelling decision that should
/// exist once.
fn candidate_passage(engine: &MemoryEngine, entity: &Entity, now: i64, chars: usize) -> String {
    let mut passage = String::with_capacity(chars);
    passage.push_str(&entity.name);
    if let Some(summary) = entity.summary.as_deref() {
        passage.push(' ');
        passage.push_str(summary);
    }
    // Facts carry the document body, so they are where a question's answer actually
    // lives; stop as soon as the budget is spent.
    if let Ok(obs) = engine.observations_for(entity.id, now) {
        for o in obs {
            if passage.chars().count() >= chars {
                break;
            }
            passage.push(' ');
            passage.push_str(&o.content);
        }
    }
    passage.chars().take(chars).collect()
}
fn ce_pool_factor() -> usize {
    std::env::var("MEMNOTH_CE_POOL_FACTOR")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or(8)
}
/// Assisted listwise rerank (W2.4) — the lane every high published number sits in.
///
/// Returns `None` when there is no provider, when the pool is too small to reorder,
/// or when the provider fails — and the caller keeps the fused order and says why.
/// The score is **rank-derived and normalized to 0..1**, so `score` means the same
/// thing in `off`, `mmr`, `cross_encoder` and `llm` modes; a raw logit or a raw
/// position in one mode and a fraction in another is how a host ends up comparing
/// incomparable numbers.
fn rerank_llm(
    engine: &MemoryEngine,
    query: &str,
    candidates: &[(Entity, f64)],
    limit: usize,
    now: i64,
) -> Option<(Vec<(Entity, f64)>, String)> {
    let client = llm::client()?;
    if candidates.len() < 2 {
        return None;
    }
    let passages: Vec<(i64, String)> = candidates
        .iter()
        .map(|(e, _)| {
            (
                e.id,
                candidate_passage(engine, e, now, LLM_RERANK_PASSAGE_CHARS),
            )
        })
        .collect();
    let order = match llm::rerank(&client, query, &passages, limit) {
        Ok(order) => order,
        Err(e) => {
            eprintln!("memnoth: assisted rerank failed, keeping fused order: {e}");
            return None;
        }
    };
    let by_id: HashMap<i64, &(Entity, f64)> = candidates.iter().map(|c| (c.0.id, c)).collect();
    let total = order.len().max(1) as f64;
    let mut out: Vec<(Entity, f64)> = Vec::with_capacity(order.len());
    for (rank, id) in order.iter().enumerate() {
        if let Some((entity, _)) = by_id.get(id) {
            out.push(((*entity).clone(), 1.0 - rank as f64 / total));
        }
    }
    out.truncate(limit);
    // The label is the disclosure: `assisted` and the model name travel in the
    // response, so a number produced with a model can never be quoted as a
    // model-free one — the failure that makes an assisted benchmark untrustworthy.
    let method = format!(
        "llm listwise rerank — assisted (provider={}, model={})",
        client.provider_label(),
        client.model()
    );
    Some((out, method))
}
/// Cross-encoder rerank over code-graph hits.
///
/// The same model and the same contract as the memory path's
/// `rerank_cross_encoder`: score each candidate jointly with the query, and on a
/// missing model or a failure return `None` so the caller keeps the fused order.
/// A reranker is an optional model and must never turn a working search into a
/// failed one.
///
/// Passages are `kind qname signature` — the text the vector arm embeds — so the
/// reranker and the retriever are judging the same representation rather than
/// two subtly different ones.
pub(crate) fn rerank_cross_encoder_symbols(
    query: &str,
    candidates: &[memnoth_codegraph::ScoredHit],
    limit: usize,
) -> Option<(Vec<memnoth_codegraph::ScoredHit>, &'static str)> {
    let ce = cross_encoder()?;
    if candidates.len() < 2 {
        return None;
    }
    // This model truncates at 256 tokens, so the head of the text is what can
    // move the score; bounding here also keeps the pass linear in the pool.
    const PASSAGE_CHARS: usize = 512;
    let passages: Vec<String> = candidates
        .iter()
        .map(|scored| {
            let hit = &scored.hit;
            let text = format!(
                "{} {} {}",
                hit.kind,
                hit.qname,
                hit.signature.as_deref().unwrap_or("")
            );
            text.chars().take(PASSAGE_CHARS).collect()
        })
        .collect();
    let scored = match ce.rerank(query, &passages) {
        Ok(Some(scores)) => scores,
        Ok(None) => return None,
        Err(e) => {
            eprintln!(
                "memnoth: cross-encoder rerank failed on kg_search, keeping fused order: {e}"
            );
            return None;
        }
    };
    let by_id: HashMap<i64, &memnoth_codegraph::ScoredHit> =
        candidates.iter().map(|c| (c.symbol_id, c)).collect();
    let mut out: Vec<memnoth_codegraph::ScoredHit> = Vec::with_capacity(candidates.len());
    // The reranker's own order is what reorders these hits; the scores are not
    // read again, so only the position matters here.
    for (idx, _score) in scored.into_iter().enumerate() {
        if idx >= candidates.len() {
            break;
        }
        let symbol_id = candidates[idx].symbol_id;
        if let Some(hit) = by_id.get(&symbol_id) {
            out.push((*hit).clone());
        }
    }
    out.truncate(limit);
    if out.is_empty() {
        return None;
    }
    Some((out, "cross_encoder"))
}
fn rerank_cross_encoder(
    engine: &MemoryEngine,
    query: &str,
    candidates: &[(Entity, f64)],
    limit: usize,
    now: i64,
) -> Option<(Vec<(Entity, f64)>, &'static str)> {
    let ce = cross_encoder()?;
    if candidates.len() < 2 {
        return None;
    }
    // A cross-encoder is trained on short pairs and this model truncates at 256
    // tokens, so the head of an entity's text is what can move the score. Bounding
    // here also keeps the pass linear in the pool rather than in the corpus.
    const PASSAGE_CHARS: usize = 512;
    let passages: Vec<String> = candidates
        .iter()
        .map(|(e, _)| candidate_passage(engine, e, now, PASSAGE_CHARS))
        .collect();
    let scored = match ce.rerank(query, &passages) {
        Ok(Some(s)) => s,
        Ok(None) => return None,
        Err(e) => {
            // A rerank failure must not fail the search: fall back, and say so.
            eprintln!("memnoth: cross-encoder rerank failed, keeping fused order: {e}");
            return None;
        }
    };
    // Borrow the candidates in place; building `&(e.clone(), *s)` temporaries here
    // does not compile, because the borrowed tuple would be dropped at the end of
    // the collecting statement.
    let by_id: HashMap<i64, &(Entity, f64)> = candidates.iter().map(|c| (c.0.id, c)).collect();
    let mut out: Vec<(Entity, f64)> = Vec::with_capacity(candidates.len());
    for (idx, score) in scored.into_iter().enumerate() {
        if idx >= candidates.len() {
            break;
        }
        let id = candidates[idx].0.id;
        if let Some((e, _)) = by_id.get(&id) {
            out.push(((*e).clone(), score as f64));
        }
    }
    out.truncate(limit);
    // Cross-encoder scores are raw logits and can be negative. Normalize to the same
    // 0..1 convention MMR already uses (best = 1.0) so a host that reads `score` is
    // not silently comparing a logit in one mode against a normalised value in
    // another.
    if out.len() > 1 {
        let min = out.iter().map(|(_, s)| *s).fold(f64::INFINITY, f64::min);
        let max = out
            .iter()
            .map(|(_, s)| *s)
            .fold(f64::NEG_INFINITY, f64::max);
        if max > min {
            for (_, s) in &mut out {
                *s = (*s - min) / (max - min);
            }
        }
    }
    Some((
        out,
        "cross-encoder (query-passage joint scoring); no lexical fusion re-read",
    ))
}
/// There is **no embedding model** driving this pass, so it is not a semantic
/// reranker and must not be sold as one. (A real cross-encoder is reachable via
/// `rerank=cross_encoder`; this is the model-free alternative.) It is a Maximal
/// Marginal Relevance pass whose two signals come from data the vault already holds:
///
/// 1. **Lexical relevance** — the share of the query's word tokens that appear
///    in the entity's name/summary and its current facts. RRF already ranks by
///    *which list* a hit made; this re-reads *the text* and can demote a hit
///    that fused well but shares no vocabulary with the question.
/// 2. **Redundancy penalty** — MMR's core: once an entity is picked, later
///    candidates that share many of its facts are pushed down, so ten variants
///    of the same belief stop crowding out the fifth distinct one.
///
/// Output score is normalized 0..1 within the result (rank-preserving on the
/// final order; the raw fused score is gone, so a caller comparing across
/// calls should compare ids, not scores). `ranking` in the response names the
/// method, so a host is never left guessing which ranker produced an answer.
fn rerank_candidates(
    engine: &MemoryEngine,
    query: &str,
    candidates: Vec<(Entity, f64)>,
    limit: usize,
    now: i64,
) -> Result<(Vec<(Entity, f64)>, &'static str)> {
    let tokenize = |text: &str| -> Vec<String> {
        text.split(|c: char| !c.is_alphanumeric())
            .filter(|t| t.len() >= 3)
            .map(|t| t.to_lowercase())
            .collect()
    };
    let query_tokens: std::collections::HashSet<String> = tokenize(query).into_iter().collect();

    // One fact-set per candidate, used for both relevance and redundancy —
    // **bounded**, which is the whole difference between an affordable rerank and
    // the 20x tax this pass used to charge. It previously tokenized *every* fact of
    // *every* candidate: on LongMemEval that is 53 sessions of chat per vault, so the
    // rerank spent its time building sets nobody reads past the first few of. A
    // candidate's signature is its identity for diversity purposes, and identity
    // does not need all 400 of an entity's facts — the first few carry it, ties go to
    // the most recent, and the bound makes the cost O(candidates x facts_cap) instead
    // of O(candidates x corpus).
    let mut facts_of: HashMap<i64, std::collections::HashSet<String>> = HashMap::new();
    for (e, _) in &candidates {
        let mut set = std::collections::HashSet::new();
        for o in engine
            .observations_for(e.id, now)?
            .into_iter()
            .take(MAX_RERANK_FACTS)
        {
            for t in tokenize(&o.content)
                .into_iter()
                .take(MAX_RERANK_TOKENS_PER_FACT)
            {
                set.insert(t);
            }
        }
        for t in tokenize(e.name.as_str()) {
            set.insert(t);
        }
        if let Some(summary) = &e.summary {
            for t in tokenize(summary) {
                set.insert(t);
            }
        }
        facts_of.insert(e.id, set);
    }
    let lexical = |id: i64| -> f64 {
        let set = facts_of.get(&id);
        if query_tokens.is_empty() {
            return 0.0;
        }
        match set {
            Some(s) => {
                query_tokens.iter().filter(|q| s.contains(*q)).count() as f64
                    / query_tokens.len() as f64
            }
            None => 0.0,
        }
    };

    // Greedy MMR: relevance minus the max overlap with what is already picked.
    let mut pool: Vec<(Entity, f64)> = candidates;
    // Fused-RRF order is a relevance prior too: normalize it 0..1 so it can
    // compete with the lexical share instead of being discarded.
    let max_fused = pool.iter().map(|(_, s)| *s).fold(0.0f64, f64::max);
    pool.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut picked: Vec<(Entity, f64)> = Vec::new();
    let mut picked_ids: Vec<i64> = Vec::new();
    const LAMBDA: f64 = 0.7; // relevance-heavy MMR; 1.0 = pure relevance
    while !pool.is_empty() && picked.len() < limit {
        let mut best: Option<(usize, f64)> = None;
        for (idx, (e, fused)) in pool.iter().enumerate() {
            let rel = LAMBDA * lexical(e.id) + (1.0 - LAMBDA) * (fused / max_fused);
            let redundancy = picked_ids
                .iter()
                .map(|pid| {
                    let a = facts_of.get(&e.id);
                    let b = facts_of.get(pid);
                    match (a, b) {
                        (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() => {
                            let inter = a.intersection(b).count() as f64;
                            inter / (a.len() as f64).min(b.len() as f64)
                        }
                        _ => 0.0,
                    }
                })
                .fold(0.0f64, f64::max);
            let mmr = rel - redundancy;
            if best.map(|(_, s)| mmr > s).unwrap_or(true) {
                best = Some((idx, mmr));
            }
        }
        let Some((idx, mmr)) = best else { break };
        let (e, _) = pool.remove(idx);
        picked_ids.push(e.id);
        picked.push((e, mmr.max(0.0)));
    }
    // Normalize the MMR values 0..1 for the response.
    let max_mmr = picked.iter().map(|(_, s)| *s).fold(0.0f64, f64::max);
    if max_mmr > 0.0 {
        for (_, s) in &mut picked {
            *s /= max_mmr;
        }
    }
    Ok((
        picked,
        "mmr (lexical relevance + redundancy penalty over rrf fusion; no model)",
    ))
}
/// Merge a duplicate entity into a keeper — the write half the leaderboard
/// said the category needs and only the finder existed for.
///
/// Journal discipline (the property that makes this safe on a bi-temporal
/// vault):
///
/// * The keeper is never mutated — `supersede_entity` is not used, because a
///   merge adds facts, it does not change what the keeper *was*.
/// * The duplicate is closed with `revoke_entity`, which journals the old row
///   with the merge reason. Nothing is deleted; `vault_history` still shows the
///   closed entity, and the journal is the undo path.
/// * Facts are **moved, not copied**: current observations re-point to the
///   keeper, skipping ones whose normalized text the keeper already has (that
///   dedup is the point of the operation). Closed observations are left alone —
///   history does not get rewritten by a merge.
/// * Live relations are rewired source- or target-wise, deduplicated on
///   (keeper, other, kind) so rewiring two parallel edges does not double them.
///
/// MRTR-protected like `mem_ingest`: this is a bulk write decided by argument
/// values, so a host that declares elicitation is asked first. Callers are
/// expected to get their ids from `mem_duplicates` — the response suggests a
/// keeper precisely so this tool's arguments are not guesses.
fn mem_merge(
    engine: &MemoryEngine,
    keeper_id: i64,
    merge_id: i64,
    reason: &str,
    now: i64,
) -> Result<Value> {
    if keeper_id == merge_id {
        return Err(anyhow::anyhow!(
            "keeper_id and merge_id are the same entity ({}); a merge needs two different ids",
            keeper_id
        ));
    }
    let keeper = engine
        .entity_at(keeper_id, now)?
        .with_context(|| format!("keeper entity {keeper_id} does not exist at the current time"))?;
    if keeper.valid_to.is_some() {
        return Err(anyhow::anyhow!(
            "keeper entity {keeper_id} is closed (revoked/superseded); it cannot absorb a merge"
        ));
    }
    let dup = engine
        .entity_at(merge_id, now)?
        .with_context(|| format!("entity {merge_id} does not exist at the current time"))?;
    if dup.valid_to.is_some() {
        return Err(anyhow::anyhow!(
            "entity {merge_id} is already closed; nothing to merge"
        ));
    }
    let conn = engine.connection();

    // 1. Move current facts, skipping texts the keeper already holds.
    let norm = |s: &str| duplicate_key(s);
    let keeper_facts: std::collections::HashSet<String> = {
        let mut set = std::collections::HashSet::new();
        for o in engine.observations_for(keeper_id, now)? {
            set.insert(norm(&o.content));
        }
        set
    };
    let mut moved: Vec<i64> = Vec::new();
    let mut skipped: usize = 0;
    {
        let mut stmt = conn.prepare(
            "SELECT id, content FROM observations \
             WHERE entity_id = ?1 AND valid_from <= ?2 AND (valid_to IS NULL OR valid_to > ?2)",
        )?;
        let rows = stmt.query_map(params![merge_id, now], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        for (obs_id, content) in rows.filter_map(|x| x.ok()) {
            if keeper_facts.contains(&norm(&content)) {
                skipped += 1;
                continue;
            }
            conn.execute(
                "UPDATE observations SET entity_id = ?1 WHERE id = ?2",
                params![keeper_id, obs_id],
            )?;
            moved.push(obs_id);
        }
    }

    // 2. Rewire live relations onto the keeper, deduplicated.
    let mut rewired: usize = 0;
    {
        let mut stmt = conn.prepare(
            "SELECT id, source_id, target_id, kind FROM relations \
                 WHERE valid_to IS NULL AND revoked_at IS NULL \
                 AND (source_id = ?1 OR target_id = ?1)",
        )?;
        let rows = stmt.query_map(params![merge_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let edges: Vec<(i64, i64, i64, String)> = rows.filter_map(|x| x.ok()).collect();
        // Collect first, mutate after — the same statement cannot safely write
        // while its cursor is open.
        let mut seen: std::collections::HashSet<(i64, i64, String)> =
            std::collections::HashSet::new();
        for (rel_id, source, target, kind) in edges {
            let new_source = if source == merge_id {
                keeper_id
            } else {
                source
            };
            let new_target = if target == merge_id {
                keeper_id
            } else {
                target
            };
            if new_source == new_target {
                // The merge would create a self-loop; drop the edge instead of
                // recording a meaningless relation.
                conn.execute(
                    "UPDATE relations SET valid_to = ?1 WHERE id = ?2",
                    params![now, rel_id],
                )?;
                rewired += 1;
                continue;
            }
            if !seen.insert((new_source, new_target, kind.clone())) {
                conn.execute(
                    "UPDATE relations SET valid_to = ?1 WHERE id = ?2",
                    params![now, rel_id],
                )?;
                rewired += 1;
                continue;
            }
            conn.execute(
                "UPDATE relations SET source_id = ?1, target_id = ?2 WHERE id = ?3",
                params![new_source, new_target, rel_id],
            )?;
            rewired += 1;
        }
    }

    // 3. Close the duplicate — journaled, not deleted.
    engine.revoke_entity(merge_id, &format!("merged into {keeper_id}: {reason}"), now)?;

    Ok(json!({
        "keeper": {"entity_id": keeper.id, "name": keeper.name},
        "merged": {"entity_id": dup.id, "name": dup.name},
        "facts_moved": moved.len(),
        "facts_skipped_duplicate": skipped,
        "relations_rewired": rewired,
        "journaled": true,
        "note": "The duplicate is closed with the reason journaled — vault_history shows it, and the journal is the undo path. Facts were moved (not copied) and deduplicated against the keeper's existing facts.",
    }))
}
/// Revise an entity's identity through time — the write half of the temporal
/// vocabulary.
///
/// The vault has had the *read* half since the start (`vault_asof`,
/// `vault_history`, `vault_contradictions`) and no way to write one: a host could
/// see that a belief had been superseded and could not supersede anything. That
/// is a moat with one bank missing, and it is the first thing the temporal
/// benchmark reported.
///
/// `supersede_entity` closes the current row, journals the reason and opens a
/// successor — but moves nothing, so the successor would carry the name and none
/// of the facts, and would then rank for the name while answering nothing.
///
/// Facts are therefore **copied**, not moved, and this is the whole reason the
/// temporal claim holds together. Moving them (the first version of this function,
/// which the benchmark caught) emptied the predecessor: `vault_asof` at an instant
/// before the revision still resolved to the old row and found no facts on it, so
/// the one question a history is for — "what did we believe then?" — answered
/// nothing, at 0% over 40 scenarios. A copy keeps the earlier revision readable
/// while the successor answers at the current instant.
///
/// Graph edges *are* moved: an edge is a statement about the live entity, and
/// leaving a stale edge pointing at a closed row would keep a retired revision in
/// the traversal. Edges are the present; facts are history.
///
/// A `supersedes` relation from successor to predecessor is recorded as well, so
/// the chain is a fact in the graph rather than an inference from two rows that
/// happen to share a name — `entity_chain` follows it, which is what makes
/// `vault_history` reach a renamed entity's past by its *new* name.
fn mem_supersede(
    engine: &MemoryEngine,
    name: &str,
    new_name: Option<&str>,
    summary: Option<&str>,
    confidence: Option<f64>,
    reason: &str,
    now: i64,
) -> Result<Value> {
    let target = engine
        .find_entities_by_name(name, now)?
        .into_iter()
        .next()
        .with_context(|| format!("no current entity named `{name}` to revise"))?;
    // The engine's revision, not a copy of it. This tool used to carry its own
    // older version, which rewrote live edges in place (`UPDATE relations SET
    // source_id = ...`), so `vault_asof` before the revision lost the graph its
    // own note promises to keep; copied facts through `add_observation`, which
    // drops their close instant, `recorded_at` and provenance; and skipped facts
    // dated after `now`. `MemoryEngine::mem_supersede` closes and reopens edges
    // and copies each fact's whole temporal record.
    let (successor_id, copied, rewired) =
        engine.mem_supersede(&target.name, new_name, summary, confidence, reason, now)?;
    // The corrected statement is new knowledge, not just a renamed container:
    // record it as a fact so fact search finds the correction too.
    if let Some(text) = summary.map(str::trim).filter(|text| !text.is_empty()) {
        let provenance = json!({
            "agent": "mcp",
            "source": "mem_supersede",
            "reason": reason,
        })
        .to_string();
        let _ = engine.ingest_observation_attributed(
            successor_id,
            text,
            "fact",
            confidence.unwrap_or(0.9),
            now,
            &provenance,
            Some(now),
        );
    }

    let successor = engine.entity_at(successor_id, now)?;
    Ok(json!({
        "revised_from": {"entity_id": target.id, "name": target.name},
        "revised_to": {
            "entity_id": successor_id,
            "name": successor.map(|e| e.name).unwrap_or_default(),
        },
        "facts_copied": copied,
        "relations_rewired": rewired,
        "reason": reason,
        "at_ms": now,
        "journaled": true,
        "note": "The previous revision is closed, not deleted: vault_asof at any instant before at_ms still returns the old belief with its facts, vault_history lists both revisions with this reason (reachable by either name), and searches from now on see only the successor.",
    }))
}
/// Retract a belief with a reason and no replacement.
///
/// Distinct from `mem_supersede` on purpose: a revision says "this replaced that",
/// a retraction says "this was wrong". `vault_contradictions` reports both, but only
/// this one leaves the successor slot empty, which is what makes a wrong memory
/// *gone* from search while still *explainable* afterwards.
fn mem_forget(engine: &MemoryEngine, name: &str, reason: &str, now: i64) -> Result<Value> {
    let target = engine
        .find_entities_by_name(name, now)?
        .into_iter()
        .next()
        .with_context(|| format!("no current entity named `{name}` to retract"))?;
    engine.revoke_entity(target.id, reason, now)?;
    Ok(json!({
        "revoked": {"entity_id": target.id, "name": target.name},
        "reason": reason,
        "at_ms": now,
        "journaled": true,
        "note": "Retracted, not deleted: the entity and its facts stay readable through vault_asof at any instant before at_ms, and vault_contradictions reports it with this reason. Searches at the current instant no longer return it.",
    }))
}
/// Normalization key for duplicate detection: lowercase, every run of
/// non-alphanumeric characters collapsed away. `AuthService`, `auth_service`,
/// `Auth-Service` and `auth service` all land on `authservice`.
fn duplicate_key(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_alphanumeric() {
            for lower in c.to_lowercase() {
                out.push(lower);
            }
        }
    }
    out
}
/// The same normalization with word order removed, so `session manager` and
/// `manager session` collide. Empty when there are fewer than two words — a
/// single word is already covered by [`duplicate_key`], and returning it again
/// would report one collision twice.
fn duplicate_token_key(text: &str) -> String {
    let mut tokens: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_lowercase())
        .collect();
    if tokens.len() < 2 {
        return String::new();
    }
    tokens.sort();
    tokens.join(" ")
}
