/// W1 triage: dup = same-endpoint (same kind + same canonical name);
/// contradiction = global canonical collision across endpoints OR same endpoint
/// with overlapping validity but different summary; otherwise neither.
///
/// `same_endpoint` scopes the dup check (Graphiti same-endpoint); contradiction
/// scans globally. Interval overlap is guarded via half-open
/// [`crate::store::intervals_overlap`] before any expiry decision.
pub fn triage_update(
    engine: &MemoryEngine,
    kind: &crate::model::EntityKind,
    name: &str,
    summary: Option<&str>,
    valid_from: i64,
    valid_to: Option<i64>,
    as_of: i64,
) -> Result<TriageVerdict> {
    let as_of = crate::store::normalize_instant(as_of);
    let valid_from = crate::store::normalize_instant(valid_from);
    let canon = canonical_name(name);
    // Same-endpoint candidates: live rows of the same kind.
    let mut stmt = engine.connection().prepare(
        "SELECT canonical_name, summary, valid_from, valid_to FROM entities
         WHERE kind = ?1 AND valid_to IS NULL AND (invalid_at IS NULL OR invalid_at > ?2)",
    )?;
    let live_same_kind: Vec<LiveSameKind> = stmt
        .query_map(params![kind.as_str(), as_of], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);

    // Exact dup pre-pass: same canonical + same summary (or both empty).
    // W2 day rule: identical content on a different UTC day is a NEW event
    // (golden: different-day=neither); same-day re-ingest is a dup.
    for (c, s, f, _t) in &live_same_kind {
        let c_eq = c.as_deref().unwrap_or("") == canon;
        let s_eq = s.as_deref().unwrap_or("") == summary.unwrap_or("");
        if c_eq && s_eq {
            if crate::store::utc_day(*f) == crate::store::utc_day(valid_from) {
                return Ok(TriageVerdict::Duplicate);
            }
            return Ok(TriageVerdict::Neither);
        }
    }
    // Same-endpoint same-name different-content: contradiction (update), not dup.
    // A title-change is a contradiction; an identical re-ingest is a dup (above).
    for (c, _s, f, t) in &live_same_kind {
        if c.as_deref().unwrap_or("") == canon
            && crate::store::intervals_overlap(*f, *t, valid_from, valid_to)
        {
            return Ok(TriageVerdict::Contradiction);
        }
    }
    // Global contradiction scan: canonical collision in another kind, or same
    // kind with overlapping window but different content.
    let mut g = engine.connection().prepare(
        "SELECT kind, canonical_name, summary, valid_from, valid_to FROM entities
         WHERE valid_to IS NULL AND (invalid_at IS NULL OR invalid_at > ?1)",
    )?;
    let global: Vec<GlobalCandidate> = g
        .query_map(params![as_of], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(g);
    for (_k, c, s, f, t) in &global {
        if c.as_deref().unwrap_or("") != canon {
            continue;
        }
        let same_content = s.as_deref().unwrap_or("") == summary.unwrap_or("");
        if same_content {
            continue; // handled above as dup
        }
        if crate::store::intervals_overlap(*f, *t, valid_from, valid_to) {
            return Ok(TriageVerdict::Contradiction);
        }
        // Non-overlapping same-name different-content across time: still a
        // contradiction candidate (rename/supersede lineage), not neither.
        return Ok(TriageVerdict::Contradiction);
    }
    Ok(TriageVerdict::Neither)
}
/// Build one triage request: exact pre-pass map (normalized triple
/// kind|canonical|summary → entity) is consulted first by the caller via
/// [`triage_update`]; candidates here are same-endpoint live rows plus hybrid
/// RRF text hits, deduped by entity id, capped for one LLM call.
pub fn build_triage_request(
    engine: &MemoryEngine,
    kind: &crate::model::EntityKind,
    name: &str,
    summary: Option<&str>,
    as_of: i64,
) -> Result<TriageRequest> {
    let as_of = crate::store::normalize_instant(as_of);
    let new_canonical = canonical_name(name);
    let new_summary = summary.unwrap_or("").to_string();
    let mut seen = std::collections::HashSet::new();
    let mut candidates = Vec::new();
    // Same-endpoint: live rows of the newcomer's kind.
    {
        let mut stmt = engine.connection().prepare(
            "SELECT id, canonical_name, summary, kind FROM entities
             WHERE kind = ?1 AND valid_to IS NULL AND (invalid_at IS NULL OR invalid_at > ?2)
             ORDER BY id LIMIT 30",
        )?;
        let rows: Vec<(i64, Option<String>, Option<String>, String)> = stmt
            .query_map(params![kind.as_str(), as_of], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        for (id, c, s, ep) in rows {
            if seen.insert(id) {
                candidates.push(TriageCandidate {
                    idx: candidates.len(),
                    entity_id: id,
                    canonical: c.unwrap_or_default(),
                    summary: s.unwrap_or_default(),
                    endpoint: ep,
                });
            }
        }
    }
    // Hybrid RRF text hits (global): catches contradictions on other endpoints.
    for (ent, _) in engine.search_entities(name, 20, as_of)?.into_iter() {
        if seen.insert(ent.id) {
            candidates.push(TriageCandidate {
                idx: candidates.len(),
                entity_id: ent.id,
                canonical: ent.canonical_name.unwrap_or_default(),
                summary: ent.summary.unwrap_or_default(),
                endpoint: ent.kind.as_str().to_string(),
            });
        }
        if candidates.len() >= 40 {
            break;
        }
    }
    Ok(TriageRequest {
        new_kind: kind.as_str().to_string(),
        new_canonical,
        new_summary,
        candidates,
    })
}
/// One batch of the consolidation runner: the oldest unconsolidated live rows
/// (stale-verify against `watermark`), ordered by id, capped at `limit`.
pub fn load_consolidation_batch(
    engine: &MemoryEngine,
    watermark: i64,
    limit: usize,
) -> Result<Vec<Entity>> {
    let limit = limit.clamp(1, CONSOLIDATION_BATCH_LIMIT);
    let mut stmt = engine.connection().prepare(
        "SELECT id, kind, name, canonical_name, summary, confidence, valid_from, valid_to, metadata
         FROM entities
         WHERE valid_to IS NULL AND (invalid_at IS NULL)
           AND (consolidated_at IS NULL OR consolidated_at < ?1)
         ORDER BY id LIMIT ?2",
    )?;
    Ok(stmt
        .query_map(
            params![watermark, limit as i64],
            MemoryEngine::row_to_entity,
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?)
}
/// When one entity was last consolidated (`consolidated_at`), if ever.
fn load_consolidated_at(engine: &MemoryEngine, entity_id: i64) -> Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    let cur: Option<Option<i64>> = engine
        .connection()
        .query_row(
            "SELECT consolidated_at FROM entities WHERE id = ?1",
            params![entity_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(cur.flatten())
}
/// Run one consolidation batch over existing tables.
///
/// This is [`run_consolidation_batch_with_policy`] with no policy: the
/// store watermark selects the batch and every verdict is applied, exactly
/// as before policy gating existed.
pub fn run_consolidation_batch(
    engine: &MemoryEngine,
    llm: impl Fn(&TriageRequest) -> Result<TriageResponse>,
    limit: usize,
    llm_chunk: usize,
    at: i64,
    reason: &str,
) -> Result<ConsolidationOutcome> {
    run_consolidation_batch_with_policy(engine, llm, limit, llm_chunk, at, reason, None)
}
/// Run one consolidation batch over existing tables, optionally gated by a
/// scheduler policy.
///
/// `llm` is the injected small-model triage call: request → dup/contradicted
/// offset indices. Items are grouped `llm_chunk`-per-call (≤8); each item is
/// stale-verified, triaged, and applied (create-vs-refine: dup → merge-or-keep
/// with evidence fold; contradicted → journey synthesis; neither → refine mark
/// followed by a bounded observation trim). One witness job covers the batch;
/// the watermark advances only after the whole batch commits.
///
/// When `policy` is `None`, behaviour is identical to the pre-policy runner.
/// When present, the loaded batch is mapped to planner candidates and
/// selection goes through [`plan_consolidation`]: the policy watermark
/// (for loading and stale-verify), the eligible-kinds filter, the caps,
/// and the resolved (scope-clamped) autonomy. An entity named by a
/// duplicate pair is planned as [`ConsolidationKind::DedupeMerge`]; any
/// other loaded entity is planned as [`ConsolidationKind::ContradictionScan`],
/// the runner's remaining verdict path. Kinds this runner does not produce
/// select nothing. The endpoint is the entity kind, so the plan's
/// per-endpoint cap bounds one entity kind per run. Plan-deferred ids are
/// reported in [`ConsolidationOutcome::deferred_ids`]; `scanned` counts
/// selected candidates only.
///
/// When the resolved autonomy is propose-only, triage still runs but
/// nothing is applied: each suggested merge or contradiction journey is
/// recorded as a `propose_merge` / `propose_contradiction` job action and
/// counted in [`ConsolidationOutcome::proposed`]. Rows are left unmarked,
/// so they stay behind the watermark for a later human or auto-apply run.
pub fn run_consolidation_batch_with_policy(
    engine: &MemoryEngine,
    llm: impl Fn(&TriageRequest) -> Result<TriageResponse>,
    limit: usize,
    llm_chunk: usize,
    at: i64,
    reason: &str,
    policy: Option<&ConsolidationPolicy>,
) -> Result<ConsolidationOutcome> {
    let at = crate::store::normalize_instant(at);
    let llm_chunk = llm_chunk.clamp(1, LLM_BATCH_SIZE);
    let watermark = match policy {
        Some(policy) => policy.watermark_ms,
        None => engine.consolidation_watermark()?,
    };
    let loaded = load_consolidation_batch(engine, watermark, limit)?;
    let (batch, plan) = match policy {
        Some(policy) => {
            let dup_ids = duplicate_entity_ids(engine, at)?;
            let mut metadata = Vec::with_capacity(loaded.len());
            for ent in &loaded {
                let kind = if dup_ids.contains(&ent.id) {
                    ConsolidationKind::DedupeMerge
                } else {
                    ConsolidationKind::ContradictionScan
                };
                metadata.push(ConsolidationCandidate::new(
                    ent.id,
                    kind,
                    ent.kind.as_str(),
                    load_consolidated_at(engine, ent.id)?,
                ));
            }
            let plan = plan_consolidation(policy, &metadata)?;
            let selected: std::collections::HashSet<i64> =
                plan.eligible_ids.iter().copied().collect();
            let batch: Vec<Entity> = loaded
                .into_iter()
                .filter(|ent| selected.contains(&ent.id))
                .collect();
            (batch, Some(plan))
        }
        None => (loaded, None),
    };
    let auto_apply = plan
        .as_ref()
        .is_none_or(|plan| plan.autonomy.allows_auto_apply());
    let job_id = engine.begin_job(at)?;
    let mut out = ConsolidationOutcome {
        scanned: batch.len(),
        refined: 0,
        created: 0,
        merged: 0,
        contradicted: 0,
        skipped_stale: 0,
        deferred_ids: plan
            .as_ref()
            .map(|plan| plan.deferred_ids.clone())
            .unwrap_or_default(),
        proposed: 0,
    };
    for chunk in batch.chunks(llm_chunk.max(1)) {
        for ent in chunk {
            // Stale-verify per item: a concurrent runner may have consolidated it.
            if !engine.needs_consolidation(ent.id, watermark)? {
                out.skipped_stale += 1;
                continue;
            }
            let req =
                build_triage_request(engine, &ent.kind, &ent.name, ent.summary.as_deref(), at)?;
            // Restrict the LLM view to this item's neighborhood: candidate that
            // IS the item itself is exact-dup noise, so drop self-matches.
            let filtered: Vec<TriageCandidate> = req
                .candidates
                .into_iter()
                .filter(|c| c.entity_id != ent.id)
                .enumerate()
                .map(|(i, mut c)| {
                    c.idx = i;
                    c
                })
                .collect();
            let req = TriageRequest {
                candidates: filtered,
                ..req
            };
            let resp = llm(&req)?;
            validate_triage_response(&resp, req.candidates.len())?;
            if auto_apply {
                let mut handled = false;
                for i in &resp.dup_idx {
                    let cand = &req.candidates[*i];
                    // Create-vs-refine: dup → merge-or-keep against the keeper
                    // (lower id keeps the lineage stable).
                    let (from, into) = if ent.id < cand.entity_id {
                        (cand.entity_id, ent.id)
                    } else {
                        (ent.id, cand.entity_id)
                    };
                    if from == into {
                        continue;
                    }
                    if merge_or_keep(engine, job_id, from, into, reason, at)? {
                        out.merged += 1;
                    }
                    handled = true;
                }
                for i in &resp.contradicted_idx {
                    let cand = &req.candidates[*i];
                    synthesize_journey(engine, job_id, cand.entity_id, ent.id, reason, at)?;
                    engine.bump_proof_count(ent.id, 1)?;
                    out.contradicted += 1;
                    handled = true;
                }
                if !handled {
                    // Neither (refine): mark + proof bump + bounded trim + episode.
                    engine.bump_proof_count(ent.id, 1)?;
                    engine.trim_observations(ent.id, OBSERVATION_HISTORY_KEEP, at)?;
                    let ep = engine.append_episode(
                        "refine",
                        None,
                        Some(&format!("refined {}", ent.name)),
                        at,
                    )?;
                    engine.close_episode(ep, at)?;
                    out.refined += 1;
                }
                engine.mark_consolidated(ent.id, at)?;
            } else {
                // Propose-only resolved autonomy: record each suggested
                // action as a job action and apply nothing. Rows stay
                // unmarked, so they remain behind the watermark.
                for i in &resp.dup_idx {
                    let cand = &req.candidates[*i];
                    let (from, into) = if ent.id < cand.entity_id {
                        (cand.entity_id, ent.id)
                    } else {
                        (ent.id, cand.entity_id)
                    };
                    if from == into {
                        continue;
                    }
                    engine.record_job_action(
                        job_id,
                        "propose_merge",
                        &ent.name,
                        &serde_json::json!({"from": from, "into": into, "reason": reason}),
                        at,
                    )?;
                    out.proposed += 1;
                }
                for i in &resp.contradicted_idx {
                    let cand = &req.candidates[*i];
                    engine.record_job_action(
                        job_id,
                        "propose_contradiction",
                        &ent.name,
                        &serde_json::json!({"from": cand.entity_id, "into": ent.id, "reason": reason}),
                        at,
                    )?;
                    out.proposed += 1;
                }
            }
        }
    }
    let mut stats = serde_json::json!({"scanned": out.scanned, "merged": out.merged, "contradicted": out.contradicted, "refined": out.refined});
    if let Some(plan) = &plan {
        stats["deferred_ids"] = serde_json::json!(plan.deferred_ids);
        stats["proposed"] = serde_json::json!(out.proposed);
        stats["autonomy"] = serde_json::json!(plan.autonomy.as_str());
        stats["scope"] = serde_json::json!(plan.scope.as_str());
    }
    engine.finish_job(job_id, &stats, at)?;
    engine.set_consolidation_watermark(at)?;
    Ok(out)
}
fn load_live(engine: &MemoryEngine, id: i64) -> Result<Option<Entity>> {
    let now = i64::MAX / 2;
    let mut stmt = engine.connection().prepare(
        "SELECT id, kind, name, canonical_name, summary, confidence, valid_from, valid_to, metadata
         FROM entities WHERE id = ?1 AND valid_to IS NULL AND valid_from <= ?2
           AND (invalid_at IS NULL OR invalid_at > ?2)",
    )?;
    let mut rows = stmt.query_map(params![id, now], MemoryEngine::row_to_entity)?;
    match rows.next() {
        Some(row) => Ok(Some(row?)),
        None => Ok(None),
    }
}
/// Convenience for callers that only have a name: the live entity that name
/// resolves to, whether it is the current name, a canonical form, or an alias.
pub fn resolve_name(engine: &MemoryEngine, name: &str, as_of: i64) -> Result<Option<Entity>> {
    Ok(engine
        .find_entities_by_name(name, as_of)?
        .into_iter()
        .next())
}
