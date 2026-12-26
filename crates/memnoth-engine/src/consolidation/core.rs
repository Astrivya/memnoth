/// The comparison form: lowercase alphanumerics, single-spaced.
///
/// `"Postgres DB"`, `"postgres_db"` and `"POSTGRES-DB"` all become
/// `"postgres db"`. Punctuation and case are presentation; identity is not.
pub fn canonical_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    out.trim_end().to_string()
}
/// Live entities that look like the same thing, grouped by kind.
///
/// Kind is part of the comparison, not a filter applied afterwards: a `Person`
/// named `Ada` and a `Concept` named `ada` are not duplicates, and reporting
/// them as such would be noise that trains people to ignore the report.
///
/// W1: expiry-staged rows are excluded (same half-open + invalid_at guard as
/// the store's as-of queries).
pub fn duplicate_candidates(engine: &MemoryEngine, as_of: i64) -> Result<Vec<DuplicateCandidate>> {
    let as_of = crate::store::normalize_instant(as_of);
    let mut stmt = engine.connection().prepare(
        "SELECT id, kind, name, canonical_name, summary, confidence, valid_from, valid_to, metadata
         FROM entities
         WHERE valid_from <= ?1 AND (valid_to IS NULL OR valid_to > ?1)
           AND (invalid_at IS NULL OR invalid_at > ?1)
         ORDER BY kind, canonical_name, id",
    )?;
    let entities: Vec<Entity> = stmt
        .query_map(params![as_of], MemoryEngine::row_to_entity)?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut by_kind: std::collections::BTreeMap<String, Vec<&Entity>> = Default::default();
    for e in &entities {
        by_kind
            .entry(e.kind.as_str().to_string())
            .or_default()
            .push(e);
    }

    let mut out = Vec::new();
    for group in by_kind.values() {
        // Same canonical form: pairs within a bucket.
        let mut buckets: std::collections::BTreeMap<String, Vec<&Entity>> = Default::default();
        for e in group {
            let key = match &e.canonical_name {
                Some(c) if !c.is_empty() => c.clone(),
                _ => canonical_name(&e.name),
            };
            buckets.entry(key).or_default().push(e);
        }
        for members in buckets.values() {
            for pair in members.windows(2) {
                out.push(DuplicateCandidate {
                    reason: DuplicateReason::SameCanonical,
                    left: pair[0].clone(),
                    right: pair[1].clone(),
                });
            }
        }
        // Bounded prefix variants across buckets. Sorted, so a near-duplicate
        // is adjacent and the comparison is linear in practice.
        let keys: Vec<&String> = buckets.keys().collect();
        for i in 0..keys.len() {
            for j in (i + 1)..keys.len() {
                let (short, long) = (keys[i].as_str(), keys[j].as_str());
                if !long.starts_with(short) {
                    break; // sorted: no later key can start with `short` either
                }
                let extra = long.len() - short.len();
                if short.len() >= 3 && extra > 0 && extra <= 2 {
                    let a = buckets[keys[i]][0];
                    let b = buckets[keys[j]][0];
                    out.push(DuplicateCandidate {
                        reason: DuplicateReason::PrefixVariant,
                        left: a.clone(),
                        right: b.clone(),
                    });
                }
            }
        }
    }
    Ok(out)
}
/// Range-validate a triage response: every index < `n`, no index claimed twice
/// (dup ∩ contradicted = ∅, no repeats within a list).
pub fn validate_triage_response(resp: &TriageResponse, n: usize) -> Result<()> {
    use std::collections::HashSet;
    let mut seen = HashSet::new();
    for i in resp.dup_idx.iter().chain(resp.contradicted_idx.iter()) {
        if *i >= n {
            anyhow::bail!("triage index {i} out of range for {n} candidates");
        }
        if !seen.insert(*i) {
            anyhow::bail!("triage index {i} claimed twice");
        }
    }
    Ok(())
}
/// Character-trigram cosine between two texts (zero-LLM near-dup proxy).
/// The embedding cosine lives with the caller; this pre-filter runs inside the
/// engine so the LLM batch only sees plausible pairs.
pub fn trigram_cosine(a: &str, b: &str) -> f64 {
    fn trigrams(s: &str) -> std::collections::HashMap<String, f64> {
        let norm = canonical_name(s);
        let chars: Vec<char> = norm.chars().collect();
        let mut m = std::collections::HashMap::new();
        if chars.len() < 3 {
            *m.entry(norm).or_default() += 1.0;
            return m;
        }
        for w in chars.windows(3) {
            *m.entry(w.iter().collect::<String>()).or_default() += 1.0;
        }
        m
    }
    let (x, y) = (trigrams(a), trigrams(b));
    let mut dot = 0.0;
    let (mut nx, mut ny) = (0.0, 0.0);
    for (k, xv) in &x {
        nx += xv * xv;
        if let Some(yv) = y.get(k) {
            dot += xv * yv;
        }
    }
    for yv in y.values() {
        ny += yv * yv;
    }
    if nx == 0.0 || ny == 0.0 {
        return 0.0;
    }
    (dot / (nx.sqrt() * ny.sqrt())).clamp(0.0, 1.0)
}
/// Merge-or-keep with evidence fold: cosine ≥ [`NEAR_DUP_COSINE`] merges `from`
/// into `into` (proof counts summed, aliases kept, fully journalled);
/// below threshold both rows are kept, linked, and marked consolidated.
/// Returns true when merged.
pub fn merge_or_keep(
    engine: &MemoryEngine,
    job_id: i64,
    from: i64,
    into: i64,
    reason: &str,
    at: i64,
) -> Result<bool> {
    let (f_name, f_sum): (String, Option<String>) = engine.connection().query_row(
        "SELECT name, summary FROM entities WHERE id = ?1",
        params![from],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let (t_name, t_sum): (String, Option<String>) = engine.connection().query_row(
        "SELECT name, summary FROM entities WHERE id = ?1",
        params![into],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let cos = trigram_cosine(
        &format!("{f_name} {}", f_sum.unwrap_or_default()),
        &format!("{t_name} {}", t_sum.unwrap_or_default()),
    );
    if cos >= NEAR_DUP_COSINE {
        let out = merge_entities(engine, from, into, reason, at)?;
        // Evidence fold happens inside merge_entities (proof_count summed,
        // winner generation+1); the job action records the decision.
        engine.record_job_action(
            job_id,
            "merge_or_keep",
            &f_name,
            &serde_json::json!({"merged": true, "cosine": cos, "into": into, "job": out.job_id}),
            at,
        )?;
        // Bound observation history for the merged-into entity.
        engine.trim_observations(into, OBSERVATION_HISTORY_KEEP, at)?;
        Ok(true)
    } else {
        engine.add_memory_link(into, from, "near_dup_keep", reason, at)?;
        engine.mark_consolidated(from, at)?;
        engine.mark_consolidated(into, at)?;
        engine.record_job_action(
            job_id,
            "merge_or_keep",
            &f_name,
            &serde_json::json!({"merged": false, "cosine": cos, "into": into}),
            at,
        )?;
        Ok(false)
    }
}
/// Contradiction journey synthesis: episode + ADD-only links, history
/// preserved. Both rows stay (recency + retrieval arbitrate); the episode is
/// the journey record W2 promises.
pub fn synthesize_journey(
    engine: &MemoryEngine,
    job_id: i64,
    old_id: i64,
    new_id: i64,
    reason: &str,
    at: i64,
) -> Result<i64> {
    let ep = engine.append_episode(
        "contradiction",
        None,
        Some(&format!(
            "contradiction journey: {old_id} vs {new_id}: {reason}"
        )),
        at,
    )?;
    engine.add_memory_link(new_id, old_id, "contradicts", reason, at)?;
    engine.record_job_action(
        job_id,
        "synthesize_journey",
        &format!("{old_id}->{new_id}"),
        &serde_json::json!({"episode": ep, "old": old_id, "new": new_id}),
        at,
    )?;
    engine.close_episode(ep, at)?;
    Ok(ep)
}
/// Entity ids named by any duplicate pair at `at`.
fn duplicate_entity_ids(engine: &MemoryEngine, at: i64) -> Result<std::collections::HashSet<i64>> {
    let mut ids = std::collections::HashSet::new();
    for cand in duplicate_candidates(engine, at)? {
        ids.insert(cand.left.id);
        ids.insert(cand.right.id);
    }
    Ok(ids)
}
/// Merge `from` into `into`, journalled, and return what changed.
///
/// The whole operation is one transaction: a merge that is half-applied is
/// worse than one that did not happen, because the journal would then describe
/// a state the graph never had.
///
/// Refuses when either entity is missing or already closed — merging into a
/// closed entity would silently revive a revoked belief, and merging a closed
/// one would double-close it and corrupt the as-of view.
pub fn merge_entities(
    engine: &MemoryEngine,
    from: i64,
    into: i64,
    reason: &str,
    at: i64,
) -> Result<MergeOutcome> {
    let at = crate::store::normalize_instant(at);
    if from == into {
        anyhow::bail!("cannot merge entity {from} into itself");
    }
    let loser = load_live(engine, from)?.with_context(|| format!("entity {from} is not live"))?;
    let winner = load_live(engine, into)?.with_context(|| format!("entity {into} is not live"))?;
    if loser.kind != winner.kind {
        anyhow::bail!(
            "refusing to merge across kinds: {} is {}, {} is {}",
            loser.name,
            loser.kind.as_str(),
            winner.name,
            winner.kind.as_str()
        );
    }

    let tx = engine.connection().unchecked_transaction()?;
    let conn = &tx;
    conn.execute(
        "INSERT INTO consolidation_jobs(status, started_at, stats) VALUES('running', ?1, '{}')",
        params![at],
    )?;
    let job_id = conn.last_insert_rowid();

    // 1. Every name the loser was known by still resolves — its own name and
    //    any alias it had already absorbed.
    let mut aliases: Vec<String> = vec![loser.name.clone()];
    {
        let mut stmt =
            conn.prepare("SELECT alias FROM entity_aliases WHERE entity_id = ?1 ORDER BY alias")?;
        let existing: Vec<String> = stmt
            .query_map(params![from], |r| r.get::<_, String>(0))?
            .filter_map(|x| x.ok())
            .collect();
        drop(stmt);
        aliases.extend(existing);
        aliases.sort();
        aliases.dedup();
    }
    let mut aliases_added = Vec::new();
    for alias in &aliases {
        let changed = conn.execute(
            "INSERT OR IGNORE INTO entity_aliases(alias, entity_id, source_name, reason, recorded_at)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![alias, into, loser.name, reason, at],
        )?;
        if changed > 0 {
            aliases_added.push(alias.clone());
        }
    }

    // 2. Relations move with the entity. A self-loop is impossible afterwards
    //    (it would be an entity related to itself, which the merge created), so
    //    it is dropped rather than left as a lie.
    let repointed = conn.execute(
        "UPDATE relations SET source_id = ?2 WHERE source_id = ?1",
        params![from, into],
    )? + conn.execute(
        "UPDATE relations SET target_id = ?2 WHERE target_id = ?1",
        params![from, into],
    )?;
    let self_loops = conn.execute(
        "UPDATE relations SET valid_to = ?1 WHERE source_id = target_id AND valid_to IS NULL",
        params![at],
    )?;
    // Identical open edges that became duplicates through the merge collapse to
    // one: close the extras instead of deleting history that `as-of` needs.
    let dupes = conn.execute(
        "UPDATE relations SET valid_to = ?1
         WHERE valid_to IS NULL AND id NOT IN (
             SELECT MIN(id) FROM relations WHERE valid_to IS NULL
             GROUP BY source_id, target_id, kind
         )",
        params![at],
    )?;
    let _ = (self_loops, dupes);

    // 3. Observations and access history follow the entity.
    let moved = conn.execute(
        "UPDATE observations SET entity_id = ?2 WHERE entity_id = ?1",
        params![from, into],
    )?;
    let merged_accesses: i64 = conn
        .query_row(
            "SELECT COALESCE(access_count, 0) FROM access_stats WHERE entity_id = ?1",
            params![from],
            |r| r.get(0),
        )
        .unwrap_or(0);
    conn.execute(
        "INSERT INTO access_stats(entity_id, access_count, last_access)
         SELECT ?2, 0, NULL
         WHERE NOT EXISTS (SELECT 1 FROM access_stats WHERE entity_id = ?2)",
        params![from, into],
    )?;
    conn.execute(
        "UPDATE access_stats SET access_count = access_count + ?1 WHERE entity_id = ?2",
        params![merged_accesses, into],
    )?;
    conn.execute(
        "DELETE FROM access_stats WHERE entity_id = ?1",
        params![from],
    )?;

    // 4. Close the loser through the ordinary journal, with the merge as its
    //    recorded reason — so `vault_contradictions` and `entity_history`
    //    explain the disappearance without a special case.
    let mut meta: serde_json::Value =
        serde_json::from_str(&loser.metadata).unwrap_or(serde_json::Value::Null);
    if !meta.is_object() {
        meta = serde_json::json!({});
    }
    let meta_json = {
        let obj = meta.as_object_mut().expect("just normalized to object");
        obj.insert("merged_into".into(), serde_json::json!(into));
        meta.to_string()
    };
    conn.execute(
        "UPDATE entities SET valid_to = ?1, metadata = ?2 WHERE id = ?3 AND valid_to IS NULL",
        params![at, meta_json, from],
    )?;
    engine.journal_entity(&loser, Some(at), reason)?;

    // 5. One action row per effect, so the journal is readable without
    //    replaying the counts.
    let actions: [(&str, String, serde_json::Value); 5] = [
        (
            "merge_entity",
            loser.name.clone(),
            serde_json::json!({ "into": into, "into_name": winner.name, "reason": reason }),
        ),
        (
            "repoint_relations",
            loser.name.clone(),
            serde_json::json!({ "repointed": repointed, "collapsed": self_loops + dupes }),
        ),
        (
            "move_observations",
            loser.name.clone(),
            serde_json::json!({ "moved": moved }),
        ),
        (
            "record_aliases",
            loser.name.clone(),
            serde_json::json!({ "aliases": aliases_added }),
        ),
        (
            "close_entity",
            loser.name.clone(),
            serde_json::json!({ "valid_to": at, "journal": "entity_versions" }),
        ),
    ];
    for (action_type, target, payload) in actions {
        conn.execute(
            "INSERT INTO consolidation_actions(job_id, action_type, target, payload, applied_at)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![job_id, action_type, target, payload.to_string(), at],
        )?;
    }
    let stats = serde_json::json!({
        "from": from,
        "into": into,
        "relations_repointed": repointed,
        "relations_collapsed": self_loops + dupes,
        "observations_moved": moved,
        "accesses_merged": merged_accesses,
        "aliases_added": aliases_added,
    });
    conn.execute(
        "UPDATE consolidation_jobs SET status='done', finished_at=?1, stats=?2 WHERE id=?3",
        params![at, stats.to_string(), job_id],
    )?;
    // W1 ADD-only link row: merged_from lineage, append-only.
    conn.execute(
        "INSERT INTO memory_links (source_id, target_id, kind, reason, created_at)
         VALUES (?1, ?2, 'merged_from', ?3, ?4)",
        params![into, from, reason, at],
    )?;
    // W2 lineage counters: winner generation+1, proof fold (loser proofs move).
    conn.execute(
        "UPDATE entities SET generation = COALESCE(generation,0) + 1,
             proof_count = COALESCE(proof_count,0) + (SELECT COALESCE(proof_count,0) FROM entities WHERE id = ?2)
         WHERE id = ?1",
        params![into, from],
    )?;
    tx.commit()?;
    // W2: fresh checksums on both rows after the merge.
    let _ = engine.refresh_checksum(into);
    let _ = engine.refresh_checksum(from);

    // Delivered only after the merge is durable: an audit trail that reports an
    // action the database rolled back would be worse than no trail at all.
    engine.emit_audit(
        "entity.merge",
        &loser.name,
        "applied",
        serde_json::json!({
            "from": from,
            "into": into,
            "into_name": winner.name.clone(),
            "relations_repointed": repointed,
            "observations_moved": moved,
            "reason": reason,
        }),
        at,
    );

    Ok(MergeOutcome {
        job_id,
        into,
        from,
        relations_repointed: repointed,
        relations_collapsed: self_loops + dupes,
        observations_moved: moved,
        accesses_merged: merged_accesses,
        aliases_added,
    })
}
/// Every recorded consolidation action, newest first — the audit trail a merge
/// leaves behind, readable without knowing it happened.
pub fn merge_history(engine: &MemoryEngine) -> Result<Vec<MergeRecord>> {
    let mut stmt = engine.connection().prepare(
        "SELECT job_id, action_type, target, applied_at FROM consolidation_actions
         ORDER BY applied_at DESC, id DESC",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(MergeRecord {
                job_id: r.get(0)?,
                action_type: r.get(1)?,
                target: r.get(2)?,
                applied_at: r.get(3)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}
/// Names the entity answers to, other than its current one.
pub fn aliases_of(engine: &MemoryEngine, entity_id: i64) -> Result<Vec<String>> {
    let mut stmt = engine
        .connection()
        .prepare("SELECT alias FROM entity_aliases WHERE entity_id = ?1 ORDER BY alias")?;
    let rows = stmt
        .query_map(params![entity_id], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}
/// A candidate's default timestamp: "now", so a merge is recorded when it
/// happened rather than when the data was written.
pub fn merge_now() -> i64 {
    now_ms()
}
