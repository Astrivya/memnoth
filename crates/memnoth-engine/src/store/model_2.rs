impl MemoryEngine {
    /// Open (creating if needed) a vault at `path` with [`VaultOptions::default`].
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_with_options(path, VaultOptions::default())
    }

    /// Open (creating if needed) a vault at `path` under explicit options.
    ///
    /// [`VaultOptions::busy_timeout_ms`] is the one that matters in practice:
    /// several memnoth surfaces (TUI, agent loop, CLI) can hold the same vault
    /// file at once, and without a busy timeout the second writer fails with
    /// `database is locked` instead of waiting its turn. The default is 5s.
    pub fn open_with_options(path: &Path, options: VaultOptions) -> Result<Self> {
        let conn =
            Connection::open(path).with_context(|| format!("open vault at {}", path.display()))?;
        let budget = std::time::Duration::from_millis(
            options.busy_timeout_ms.unwrap_or(DEFAULT_BUSY_TIMEOUT_MS),
        );
        conn.busy_timeout(budget)?;
        prepare_schema(&conn, budget)?;
        Ok(Self::from_conn(conn))
    }

    /// Open an ephemeral in-memory vault (tests / benches).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        prepare_schema(
            &conn,
            std::time::Duration::from_millis(DEFAULT_BUSY_TIMEOUT_MS),
        )?;
        Ok(Self::from_conn(conn))
    }

    fn from_conn(conn: Connection) -> Self {
        Self {
            conn,
            audit: Mutex::new(None),
            audit_failures: AtomicU64::new(0),
        }
    }

    /// The busy timeout this connection was opened with, in milliseconds.
    pub fn busy_timeout_ms(&self) -> Result<i64> {
        let ms: i64 = self
            .conn
            .query_row("PRAGMA busy_timeout", [], |row| row.get(0))?;
        Ok(ms)
    }

    /// Read-only escape hatch for downstream query layers.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    // ----------------------------------------------------------- audit trail

    /// Attach an audit ledger. Replaces any previously attached ledger.
    pub fn attach_audit(&self, ledger: AuditLedger) {
        if let Ok(mut slot) = self.audit.lock() {
            *slot = Some(ledger);
        }
    }

    /// Deliverable audit events dropped because a destination failed.
    ///
    /// Zero on a healthy vault. A non-zero count with no attached ledger is
    /// expected (there is nowhere to deliver to) and is not counted.
    pub fn audit_failures(&self) -> u64 {
        self.audit_failures.load(Ordering::Relaxed)
    }

    /// The actor stamped on audited decisions, for the in-database belief
    /// ledger as well as the external sink. With no ledger attached this is the
    /// default `memnoth`; it is a claim about who wrote the row, never a
    /// cryptographic identity (see `belief_events::NOT_MODELLED`).
    pub fn audit_actor(&self) -> String {
        self.audit
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|ledger| ledger.actor().to_string()))
            .unwrap_or_else(|| "memnoth".to_string())
    }

    /// Emit an event to the attached ledger, if any. Never fails the caller:
    /// see the type-level note on [`MemoryEngine`] for why.
    pub fn emit_audit(&self, action: &str, target: &str, outcome: &str, detail: Value, at: i64) {
        let Ok(mut slot) = self.audit.lock() else {
            return;
        };
        let Some(ledger) = slot.as_mut() else {
            return;
        };
        if ledger.emit(action, target, outcome, detail, at).is_err() {
            self.audit_failures.fetch_add(1, Ordering::Relaxed);
        }
    }

    // ------------------------------------------------------------- entities

    /// Create a new entity whose validity starts at `valid_from`.
    /// W1: stores composite content-hash for idempotent re-ingest.
    /// W2: generation starts at 0 with a fresh base checksum.
    pub fn add_entity(
        &self,
        kind: EntityKind,
        name: &str,
        confidence: f64,
        valid_from: i64,
    ) -> Result<i64> {
        let valid_from = normalize_instant(valid_from);
        let hash = content_hash_entity(&kind, name, None);
        self.conn.execute(
            "INSERT INTO entities (kind, name, canonical_name, confidence, valid_from, created_at, content_hash, generation)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)",
            params![
                kind.as_str(),
                name,
                crate::consolidation::canonical_name(name),
                confidence,
                valid_from,
                created_at_for(valid_from),
                hash
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.refresh_checksum(id)?;
        Ok(id)
    }

    /// Import path: create an entity with its **whole** temporal record —
    /// validity window and metadata lineage — instead of only a `valid_from`.
    ///
    /// Export/import must round-trip a correction: the closed generation keeps
    /// its `valid_to` and the `supersedes`/`superseded_by` stamps that make the
    /// lineage resolve. Re-creating both as open rows with `add_entity` would
    /// either collide with the unique open-belief index or silently fuse two
    /// generations into one. `created_at` is still the import instant: when the
    /// file arrived is not when the belief was first held.
    #[allow(clippy::too_many_arguments)]
    pub fn add_entity_full(
        &self,
        kind: EntityKind,
        name: &str,
        summary: Option<&str>,
        confidence: f64,
        valid_from: i64,
        valid_to: Option<i64>,
        metadata: &str,
    ) -> Result<i64> {
        let valid_from = normalize_instant(valid_from);
        let valid_to = valid_to.map(normalize_instant);
        let hash = content_hash_entity(&kind, name, summary);
        self.conn.execute(
            "INSERT INTO entities
                (kind, name, canonical_name, summary, confidence, valid_from, valid_to,
                 metadata, created_at, content_hash, generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0)",
            params![
                kind.as_str(),
                name,
                crate::consolidation::canonical_name(name),
                summary,
                confidence,
                valid_from,
                valid_to,
                metadata,
                created_at_for(valid_from),
                hash,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.refresh_checksum(id)?;
        Ok(id)
    }

    /// Import path: write a journaled snapshot with its original close instant
    /// and change reason. The export's `change_reason` lives on this row; an
    /// import that drops it makes every correction look like an unexplained
    /// bare rename.
    pub fn record_entity_version(
        &self,
        entity_id: i64,
        snapshot: &str,
        valid_from: i64,
        valid_to: Option<i64>,
        change_reason: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO entity_versions
                (entity_id, snapshot, valid_from, valid_to, change_reason)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                entity_id,
                snapshot,
                normalize_instant(valid_from),
                valid_to.map(normalize_instant),
                change_reason,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Recompute and store the base checksum for `entity_id`.
    pub fn refresh_checksum(&self, entity_id: i64) -> Result<String> {
        let sum = self.entity_checksum(entity_id)?;
        self.conn.execute(
            "UPDATE entities SET base_checksum = ?1 WHERE id = ?2",
            params![sum, entity_id],
        )?;
        Ok(sum)
    }

    /// W1 idempotent ingest: same content-hash returns the live row, no duplicate.
    /// Zero-LLM path: normalized (kind, canonical name, summary) decides identity.
    /// W2 day rule: same content on a different UTC day is a NEW event
    /// (triage golden: different-day=neither), so dedupe only hits the same day.
    pub fn ingest_entity_idempotent(
        &self,
        kind: EntityKind,
        name: &str,
        summary: Option<&str>,
        confidence: f64,
        valid_from: i64,
    ) -> Result<i64> {
        let valid_from = normalize_instant(valid_from);
        let hash = content_hash_entity(&kind, name, summary);
        let day = utc_day(valid_from);
        let day_start = day * 86_400_000;
        let day_end = day_start + 86_400_000;
        if let Some(id) = self
            .conn
            .query_row(
                "SELECT id FROM entities WHERE content_hash = ?1 AND valid_to IS NULL
                   AND (invalid_at IS NULL OR invalid_at > ?2)
                   AND valid_from >= ?3 AND valid_from < ?4 LIMIT 1",
                params![hash, valid_from, day_start, day_end],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        {
            return Ok(id);
        }
        self.conn.execute(
            "INSERT INTO entities (kind, name, canonical_name, summary, confidence, valid_from, created_at, content_hash, generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
            params![
                kind.as_str(),
                name,
                crate::consolidation::canonical_name(name),
                summary,
                confidence,
                valid_from,
                created_at_for(valid_from),
                hash
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.refresh_checksum(id)?;
        Ok(id)
    }

    /// W1 ADD-only link writer: INSERT only, never UPDATE/DELETE.
    /// Contradicted facts get link rows; recency + retrieval arbitrate.
    pub fn add_memory_link(
        &self,
        source_id: i64,
        target_id: i64,
        kind: &str,
        reason: &str,
        at: i64,
    ) -> Result<i64> {
        let at = normalize_instant(at);
        self.conn.execute(
            "INSERT INTO memory_links (source_id, target_id, kind, reason, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![source_id, target_id, kind, reason, at],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Read ADD-only links touching `entity_id` (both directions), newest first.
    pub fn memory_links_for(&self, entity_id: i64) -> Result<Vec<MemoryLinkRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, source_id, target_id, kind, reason, created_at FROM memory_links
             WHERE source_id = ?1 OR target_id = ?1 ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt
            .query_map(params![entity_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// W1 expiry staging: set `invalid_at`, never delete.
    /// Future-dated candidates expire the newcomer (still readable as-of past).
    /// The expiry instant must fall strictly inside the entity's live validity
    /// window: non-overlapping windows reject before any expiry is staged.
    pub fn stage_expiry_entity(
        &self,
        entity_id: i64,
        invalid_at: i64,
        reason: &str,
        at: i64,
    ) -> Result<()> {
        let at = normalize_instant(at);
        let invalid_at = normalize_instant(invalid_at);
        let old: (i64, Option<i64>) = self
            .conn
            .query_row(
                "SELECT valid_from, valid_to FROM entities WHERE id = ?1",
                params![entity_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .with_context(|| format!("entity {entity_id} not found"))?;
        if invalid_at <= old.0 {
            anyhow::bail!(
                "inverted expiry: invalid_at {invalid_at} precedes valid_from {}",
                old.0
            );
        }
        // Overlap guard: `invalid_at > old.0` is already checked above; the
        // remaining half is that a closed live window [valid_from, valid_to)
        // actually contains the expiry instant.
        if old.1.is_some_and(|valid_to| invalid_at >= valid_to) {
            anyhow::bail!(
                "expiry {invalid_at} does not overlap live validity window [{}, {:?})",
                old.0,
                old.1
            );
        }
        self.conn.execute(
            "UPDATE entities SET invalid_at = ?1 WHERE id = ?2",
            params![invalid_at, entity_id],
        )?;
        // Journal the staging so history explains it; live row keeps invalid_at.
        if let Some(e) = self.entity_at(entity_id, at)? {
            self.journal_entity(&e, e.valid_to, &format!("expiry staged: {reason}"))?;
        }
        self.emit_audit(
            "entity.expiry_stage",
            &format!("entity:{entity_id}"),
            "applied",
            serde_json::json!({"entity_id": entity_id, "invalid_at": invalid_at, "reason": reason}),
            at,
        );
        Ok(())
    }

    /// W1 stale-hash sweep: live rows whose content-hash is absent from `keep_hashes`
    /// get expiry staged (never deleted). Returns staged ids.
    pub fn sweep_stale_hashes(
        &self,
        keep_hashes: &[String],
        invalid_at: i64,
        reason: &str,
        at: i64,
    ) -> Result<Vec<i64>> {
        let invalid_at = normalize_instant(invalid_at);
        let at = normalize_instant(at);
        let mut stmt = self.conn.prepare(
            "SELECT id, content_hash FROM entities WHERE valid_to IS NULL AND (invalid_at IS NULL OR invalid_at > ?1)",
        )?;
        let live: Vec<(i64, Option<String>)> = stmt
            .query_map(params![at], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut staged = Vec::new();
        for (id, hash) in live {
            let stale = match &hash {
                Some(h) => !keep_hashes.iter().any(|k| k == h),
                None => false,
            };
            if stale {
                self.stage_expiry_entity(id, invalid_at, reason, at)?;
                staged.push(id);
            }
        }
        Ok(staged)
    }

    // ------------------------------------------------- W2 runner primitives

    /// Optimistic-concurrency base checksum: hash of the row's compared fields
    /// plus generation. Readers capture it; writers pass it back via
    /// `expected_checksum`. Mismatch → `409`-style stale error (the HTTP layer
    /// maps the message prefix to status 409).
    pub fn entity_checksum(&self, entity_id: i64) -> Result<String> {
        let (kind, name, summary, confidence, valid_from, valid_to, generation): (String, String, Option<String>, f64, i64, Option<i64>, i64) = self
            .conn
            .query_row(
                "SELECT kind, name, summary, confidence, valid_from, valid_to, generation FROM entities WHERE id = ?1",
                params![entity_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )?;
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(kind.as_bytes());
        h.update(b"|");
        h.update(name.as_bytes());
        h.update(b"|");
        h.update(summary.unwrap_or_default().as_bytes());
        h.update(b"|");
        h.update(confidence.to_bits().to_le_bytes());
        h.update(b"|");
        h.update(valid_from.to_le_bytes());
        h.update(b"|");
        h.update(valid_to.unwrap_or(-1).to_le_bytes());
        h.update(b"|");
        h.update(generation.to_le_bytes());
        Ok(hex::encode(h.finalize()))
    }

    /// Check optimistic-concurrency preconditions. `409`-prefixed errors signal
    /// the HTTP layer to answer 409 (stale base) instead of 500.
    pub fn check_write_fence(
        &self,
        entity_id: i64,
        expected_checksum: Option<&str>,
        expected_generation: Option<i64>,
    ) -> Result<()> {
        if let Some(exp) = expected_checksum {
            let cur = self.entity_checksum(entity_id)?;
            if cur != exp {
                anyhow::bail!(
                    "409 base-checksum stale for entity {entity_id}: expected {exp}, have {cur}"
                );
            }
        }
        if let Some(exp_gen) = expected_generation {
            let cur_gen: i64 = self.conn.query_row(
                "SELECT generation FROM entities WHERE id = ?1",
                params![entity_id],
                |r| r.get(0),
            )?;
            if cur_gen != exp_gen {
                anyhow::bail!(
                    "409 generation fence diverged for entity {entity_id}: expected {exp_gen}, have {cur_gen}"
                );
            }
        }
        Ok(())
    }

    /// Current generation counter (increments on every supersede/merge/reopen).
    pub fn entity_generation(&self, entity_id: i64) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT generation FROM entities WHERE id = ?1",
            params![entity_id],
            |r| r.get(0),
        )?)
    }

    /// Add `by` to `proof_count` (evidence fold target). Never negative.
    pub fn bump_proof_count(&self, entity_id: i64, by: i64) -> Result<i64> {
        self.conn.execute(
            "UPDATE entities SET proof_count = MAX(0, COALESCE(proof_count,0) + ?1) WHERE id = ?2",
            params![by, entity_id],
        )?;
        Ok(self.conn.query_row(
            "SELECT COALESCE(proof_count,0) FROM entities WHERE id = ?1",
            params![entity_id],
            |r| r.get(0),
        )?)
    }

    /// Mark consolidated (runner watermark per row). Returns rows touched.
    pub fn mark_consolidated(&self, entity_id: i64, at: i64) -> Result<()> {
        let at = normalize_instant(at);
        self.conn.execute(
            "UPDATE entities SET consolidated_at = ?1 WHERE id = ?2",
            params![at, entity_id],
        )?;
        Ok(())
    }

    /// Runner high-water mark (stale-verify reference).
    pub fn consolidation_watermark(&self) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT last_run_at FROM consolidation_watermark WHERE id = 1",
            [],
            |r| r.get(0),
        )?)
    }

    /// Advance the runner high-water mark.
    pub fn set_consolidation_watermark(&self, at: i64) -> Result<()> {
        let at = normalize_instant(at);
        self.conn.execute(
            "INSERT INTO consolidation_watermark (id, last_run_at) VALUES (1, ?1)
             ON CONFLICT(id) DO UPDATE SET last_run_at = excluded.last_run_at",
            params![at],
        )?;
        Ok(())
    }

    /// Stale-verify: true when the row still needs consolidation against
    /// `watermark` (never consolidated, or consolidated before the mark).
    pub fn needs_consolidation(&self, entity_id: i64, watermark: i64) -> Result<bool> {
        let cur: Option<i64> = self.conn.query_row(
            "SELECT consolidated_at FROM entities WHERE id = ?1",
            params![entity_id],
            |r| r.get(0),
        )?;
        Ok(cur.is_none_or(|t| t < watermark))
    }

    /// Begin a witness row (crash safety): `running` until `finish_job`.
    /// A crash leaves `running` rows behind — see `abandoned_jobs`.
    pub fn begin_job(&self, at: i64) -> Result<i64> {
        let at = normalize_instant(at);
        self.conn.execute(
            "INSERT INTO consolidation_jobs(status, started_at, stats) VALUES('running', ?1, '{}')",
            params![at],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Complete a witness row.
    pub fn finish_job(&self, job_id: i64, stats: &serde_json::Value, at: i64) -> Result<()> {
        let at = normalize_instant(at);
        self.conn.execute(
            "UPDATE consolidation_jobs SET status='done', finished_at=?1, stats=?2 WHERE id=?3",
            params![at, stats.to_string(), job_id],
        )?;
        Ok(())
    }

    /// Witness rows left `running` (crashed or abandoned runner batches).
    pub fn abandoned_jobs(&self) -> Result<Vec<(i64, i64)>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, started_at FROM consolidation_jobs WHERE status = 'running' ORDER BY id",
        )?;
        Ok(stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Record one runner action under a witness job (crash-safe audit).
    pub fn record_job_action(
        &self,
        job_id: i64,
        action_type: &str,
        target: &str,
        payload: &serde_json::Value,
        at: i64,
    ) -> Result<()> {
        let at = normalize_instant(at);
        self.conn.execute(
            "INSERT INTO consolidation_actions(job_id, action_type, target, payload, applied_at)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![job_id, action_type, target, payload.to_string(), at],
        )?;
        Ok(())
    }

    /// Append an episode (contradiction journey synthesis target).
    /// History is preserved: episodes reference, never rewrite.
    pub fn append_episode(
        &self,
        kind: &str,
        agent: Option<&str>,
        summary: Option<&str>,
        started_at: i64,
    ) -> Result<i64> {
        let started_at = normalize_instant(started_at);
        self.conn.execute(
            "INSERT INTO episodes (kind, agent, started_at, summary) VALUES (?1, ?2, ?3, ?4)",
            params![kind, agent, started_at, summary],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Close an episode.
    pub fn close_episode(&self, episode_id: i64, ended_at: i64) -> Result<()> {
        let ended_at = normalize_instant(ended_at);
        self.conn.execute(
            "UPDATE episodes SET ended_at = ?1 WHERE id = ?2",
            params![ended_at, episode_id],
        )?;
        Ok(())
    }

    /// Bounded observation-history trim: close (valid_to) the oldest live facts
    /// beyond `keep` newest, newest-first by valid_from. Never deletes —
    /// trimmed rows stay readable as-of the past (omission count stays 0).
    /// Returns closed observation ids.
    pub fn trim_observations(&self, entity_id: i64, keep: usize, at: i64) -> Result<Vec<i64>> {
        let at = normalize_instant(at);
        let mut stmt = self.conn.prepare(
            "SELECT id FROM observations WHERE entity_id = ?1 AND valid_to IS NULL
             ORDER BY valid_from DESC, id DESC",
        )?;
        let ids: Vec<i64> = stmt
            .query_map(params![entity_id], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(stmt);
        let mut closed = Vec::new();
        for id in ids.into_iter().skip(keep) {
            self.conn.execute(
                "UPDATE observations SET valid_to = ?1 WHERE id = ?2 AND valid_to IS NULL",
                params![at, id],
            )?;
            closed.push(id);
        }
        Ok(closed)
    }

    // ------------------------------------------------------------ write half

    /// Revise an entity through time: close the current revision and open its
    /// successor with the new name/summary/confidence, moving its facts and
    /// graph edges across and journaling why.
    ///
    /// Returns the new entity id along with counts of copied facts and rewired
    /// relations. The previous revision is closed, not deleted: `as_of` at any
    /// instant before `now` still returns the old belief with its facts,
    /// `entity_history` lists both revisions with the reason (reachable by
    /// either name), and searches from now on see only the successor.
    pub fn mem_supersede(
        &self,
        name: &str,
        new_name: Option<&str>,
        summary: Option<&str>,
        confidence: Option<f64>,
        reason: &str,
        now: i64,
    ) -> Result<(i64, usize, usize)> {
        let target = self
            .find_entities_by_name(name, now)?
            .into_iter()
            .next()
            .with_context(|| format!("no current entity named `{name}` to revise"))?;
        let successor_id =
            self.supersede_entity(target.id, None, new_name, summary, confidence, reason, now)?;

        // Facts are copied. The predecessor keeps its own for `as_of`; the
        // successor gets its own so the current belief is answerable. No dedup
        // pass is needed — the successor is brand new and cannot already hold
        // any of them.
        let mut copied = 0usize;
        {
            // Copy the whole temporal record, not just content/kind/confidence.
            // The old path used `add_observation`, which drops `recorded_at`
            // and `provenance`; a corrected fact then looked anonymous in the
            // successor's history even though the original named its author.
            // Believed now *or later*: a fact dated in the future (an imported
            // plan, or a row written by a machine whose clock runs ahead) still
            // belongs to this belief. Filtering on `valid_from <= now` dropped
            // it, and with the predecessor closed nothing could ever show it.
            // Expiry-staged facts stay behind, as `observations_for` reads them.
            let mut stmt = self.conn.prepare(
                "SELECT content, kind, confidence, valid_from, valid_to, recorded_at, provenance \
                 FROM observations \
                 WHERE entity_id = ?1 AND (valid_to IS NULL OR valid_to > ?2) \
                   AND (invalid_at IS NULL OR invalid_at > ?2)",
            )?;
            struct CopiedFact {
                content: String,
                kind: String,
                confidence: f64,
                valid_from: i64,
                valid_to: Option<i64>,
                recorded_at: Option<i64>,
                provenance: String,
            }
            let facts: Vec<CopiedFact> = stmt
                .query_map(params![target.id, now], |r| {
                    Ok(CopiedFact {
                        content: r.get(0)?,
                        kind: r.get(1)?,
                        confidence: r.get(2)?,
                        valid_from: r.get(3)?,
                        valid_to: r.get(4)?,
                        recorded_at: r.get(5)?,
                        provenance: r.get(6)?,
                    })
                })?
                .filter_map(|x| x.ok())
                .collect();
            for fact in facts {
                self.add_observation_full(
                    successor_id,
                    &fact.content,
                    &fact.kind,
                    fact.confidence,
                    fact.valid_from,
                    fact.valid_to,
                    fact.recorded_at,
                    &fact.provenance,
                )?;
                copied += 1;
            }
        }

        // A revision continues the same belief, so it keeps the belief's
        // creation instant. The copied facts carry their original `recorded_at`
        // (their provenance), and a successor stamped "created now" made each of
        // them read as recorded before its belief existed: MI-8 failed after
        // every revision. Nothing else reads `entities.created_at`.
        self.conn.execute(
            "UPDATE entities SET created_at = MIN( \
                 created_at, \
                 COALESCE((SELECT created_at FROM entities WHERE id = ?2), created_at), \
                 COALESCE((SELECT MIN(recorded_at) FROM observations WHERE entity_id = ?1), created_at)) \
             WHERE id = ?1",
            params![successor_id, target.id],
        )?;

        // The chain edge. Without it, `entity_chain` can only find revisions by a
        // name both rows happen to share, so `entity_history(new_name)` listed one
        // version and the rename was unreachable from the name the host actually
        // has.
        self.add_relation(successor_id, target.id, "supersedes", 1.0, now)?;

        let mut rewired = 0usize;
        {
            // `kind <> 'supersedes'` is load-bearing: the chain edge was just
            // written by this very function, and rewiring it turns
            // `successor -> predecessor` into a self-loop — which is exactly what
            // happened first, silently, leaving `entity_history` reporting one
            // revision and no way to see the rename. A history edge must survive
            // the operation that creates it.
            let mut stmt = self.conn.prepare(
                "SELECT id, source_id, target_id, kind, confidence, valid_from, valid_to, \
                        revoked_at, metadata, provenance \
                 FROM relations \
                 WHERE valid_to IS NULL AND revoked_at IS NULL AND kind <> 'supersedes' \
                 AND (source_id = ?1 OR target_id = ?1)",
            )?;
            struct RewiredEdge {
                id: i64,
                source_id: i64,
                target_id: i64,
                kind: String,
                confidence: f64,
                metadata: String,
                provenance: String,
            }
            let edges: Vec<RewiredEdge> = stmt
                .query_map(params![target.id], |r| {
                    Ok(RewiredEdge {
                        id: r.get(0)?,
                        source_id: r.get(1)?,
                        target_id: r.get(2)?,
                        kind: r.get(3)?,
                        confidence: r.get(4)?,
                        metadata: r.get(8)?,
                        provenance: r.get(9)?,
                    })
                })?
                .filter_map(|x| x.ok())
                .collect();
            let tx = self.conn.unchecked_transaction()?;
            for edge in edges {
                let old = self.conn.query_row(
                    "SELECT id, source_id, target_id, kind, confidence, valid_from, valid_to, \
                                revoked_at, metadata \
                         FROM relations WHERE id = ?1",
                    params![edge.id],
                    Self::row_to_relation,
                )?;
                let new_source = if edge.source_id == target.id {
                    successor_id
                } else {
                    edge.source_id
                };
                let new_target = if edge.target_id == target.id {
                    successor_id
                } else {
                    edge.target_id
                };
                // The old edge is closed, never rewritten: as-of before `now`
                // must still see the graph as it was. Only the NEW edge carries
                // the successor endpoint. An edge that starts in the future is
                // closed at its own start (an empty window, never an inverted
                // one) and reopened on the successor from that same start, so
                // it applies exactly when it was going to.
                let handover = now.max(old.valid_from);
                self.close_relation_at(&old, handover, &format!("superseded by {successor_id}"))?;
                self.add_relation_at(
                    new_source,
                    new_target,
                    &edge.kind,
                    edge.confidence,
                    handover,
                    None,
                    &edge.metadata,
                    &edge.provenance,
                )?;
                rewired += 1;
            }
            tx.commit()?;
        }

        Ok((successor_id, copied, rewired))
    }

    /// Retract a belief with a reason and no replacement.
    ///
    /// Distinct from `mem_supersede` on purpose: a revision says "this replaced
    /// that", a retraction says "this was wrong". `vault_contradictions` reports
    /// both, but only this one leaves the successor slot empty, which is what
    /// makes a wrong memory *gone* from search while still *explainable*
    /// afterwards.
    ///
    /// Returns the revoked entity id. Retracted, not deleted: the entity and its
    /// facts stay readable through `as_of` at any instant before `now`, and
    /// `vault_contradictions` reports it with this reason. Searches at the
    /// current instant no longer return it.
    pub fn mem_forget(&self, name: &str, reason: &str, now: i64) -> Result<i64> {
        let target = self
            .find_entities_by_name(name, now)?
            .into_iter()
            .next()
            .with_context(|| format!("no current entity named `{name}` to retract"))?;
        self.revoke_entity(target.id, reason, now)?;
        Ok(target.id)
    }
}
