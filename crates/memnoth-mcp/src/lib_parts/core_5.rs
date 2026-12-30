/// Near-duplicate detection over the vault's **current** belief state.
///
/// Deterministic and model-free, in two passes:
///
/// 1. **Entity groups.** Members share a normalization key — case, separators
///    and (as a second key) word order are ignored, so `AuthService`,
///    `auth_service` and `service auth` land together. A second key is only
///    consulted for entities the first did not already group, so a collision is
///    reported once.
/// 2. **Fact groups.** Current observations that are the same text once
///    punctuation and case are normalized — the same claim recorded against two
///    entities, or twice against one.
///
/// Each member carries its fact count and access count, so a keeper is chosen
/// from evidence (`suggested_keeper`) instead of by guessing.
///
/// Deliberately **not** fuzzy: there is no edit-distance or embedding pass, so
/// `AuthService` and `AuthSvc` are not grouped. That is a stated limit, not an
/// oversight — a fuzzy pass needs a threshold, a threshold needs tuning against
/// real vaults, and a wrong merge is worse than a missed one.
fn mem_duplicates(
    engine: &MemoryEngine,
    limit: usize,
    min_group: usize,
    fuzzy: bool,
) -> Result<Value> {
    let limit = limit.clamp(1, 200);
    let min_group = min_group.max(2);

    let entities = engine.entities_current()?;
    let conn = engine.connection();

    // Fact and access counts per entity, one aggregate query each — a dedup
    // decision needs "which of these two is the real one", and that is what a
    // fact count and an access count answer.
    let mut facts_of: HashMap<i64, i64> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT entity_id, COUNT(*) FROM observations WHERE valid_to IS NULL GROUP BY entity_id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        for (id, count) in rows.filter_map(|x| x.ok()) {
            facts_of.insert(id, count);
        }
    }
    let mut access_of: HashMap<i64, i64> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT entity_id, access_count FROM access_stats")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        for (id, count) in rows.filter_map(|x| x.ok()) {
            access_of.insert(id, count);
        }
    }

    let member = |e: &Entity| {
        json!({
            "entity_id": e.id,
            "name": e.name,
            "kind": e.kind.as_str(),
            "facts": facts_of.get(&e.id).copied().unwrap_or(0),
            "access_count": access_of.get(&e.id).copied().unwrap_or(0),
            "confidence": e.confidence,
        })
    };
    // Keepers are ordered by evidence: most facts, then most accessed, then the
    // lowest id (the oldest row) — fully deterministic, no tie left to chance.
    let rank = |e: &Entity| {
        (
            facts_of.get(&e.id).copied().unwrap_or(0),
            access_of.get(&e.id).copied().unwrap_or(0),
            -e.id,
        )
    };

    let mut strict: BTreeMap<String, Vec<&Entity>> = BTreeMap::new();
    let mut reordered: BTreeMap<String, Vec<&Entity>> = BTreeMap::new();
    for e in &entities {
        strict.entry(duplicate_key(&e.name)).or_default().push(e);
        let key = duplicate_token_key(&e.name);
        if !key.is_empty() {
            reordered.entry(key).or_default().push(e);
        }
    }

    let mut entity_groups: Vec<Value> = Vec::new();
    let mut grouped: HashSet<i64> = HashSet::new();
    let build = |reason: &str, key: &str, members: &[&Entity]| {
        let mut sorted: Vec<&Entity> = members.to_vec();
        sorted.sort_by_key(|e| std::cmp::Reverse(rank(e)));
        let keeper = sorted[0];
        json!({
            "reason": reason,
            "key": key,
            "size": sorted.len(),
            "suggested_keeper": { "entity_id": keeper.id, "name": keeper.name },
            "members": sorted.iter().map(|e| member(e)).collect::<Vec<_>>(),
        })
    };
    for (key, members) in &strict {
        if members.len() < min_group {
            continue;
        }
        for m in members {
            grouped.insert(m.id);
        }
        entity_groups.push(build(
            "same name once case and separators are normalized",
            key,
            members,
        ));
    }
    for (key, members) in &reordered {
        if members.len() < min_group {
            continue;
        }
        // Only entities the strict pass did not already report: otherwise a
        // three-way collision on case alone would also appear as a word-order
        // group of the same rows.
        let fresh: Vec<&Entity> = members
            .iter()
            .copied()
            .filter(|e| !grouped.contains(&e.id))
            .collect();
        if fresh.len() < min_group {
            continue;
        }
        entity_groups.push(build("same words, different order", key, &fresh));
    }

    // Revisions are the same identity at two instants, so a fact present on both
    // sides of a `supersedes` edge is history, not duplication. Without this, every
    // revision would appear in the hygiene report as "the same fact is recorded
    // against more than one entity" — and a host acting on that report would merge
    // a revision into its own successor, deleting exactly the past the revision
    // exists to keep. The edge `mem_supersede` writes is what tells them apart.
    let revised_pairs: HashSet<(i64, i64)> = {
        let mut stmt =
            conn.prepare("SELECT source_id, target_id FROM relations WHERE kind = 'supersedes'")?;
        let pairs: Vec<(i64, i64)> = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
            .filter_map(|x| x.ok())
            .collect();
        pairs
            .into_iter()
            .flat_map(|(a, b)| [(a, b), (b, a)])
            .collect()
    };

    // Facts: same text once punctuation and case are normalized.
    let mut occurrences: BTreeMap<String, Vec<(i64, i64, String)>> = BTreeMap::new();
    let mut facts_scanned = 0usize;
    let mut facts_capped = false;
    {
        let mut stmt = conn.prepare(
            "SELECT id, entity_id, content FROM observations WHERE valid_to IS NULL ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for (obs_id, entity_id, content) in rows.filter_map(|x| x.ok()) {
            if facts_scanned >= DUPLICATE_FACT_SCAN_CAP {
                facts_capped = true;
                break;
            }
            facts_scanned += 1;
            let key = duplicate_key(&content);
            // Two- or three-character contents collide constantly and carry no
            // signal; the point is repeated *claims*, not repeated short tokens.
            if key.len() < 8 {
                continue;
            }
            occurrences
                .entry(key)
                .or_default()
                .push((obs_id, entity_id, content));
        }
    }
    let mut fact_groups: Vec<Value> = Vec::new();
    for (key, mut rows) in occurrences {
        if rows.len() < min_group {
            continue;
        }
        rows.sort_by_key(|(obs_id, _, _)| *obs_id);
        let mut entity_ids: Vec<i64> = rows.iter().map(|(_, e, _)| *e).collect();
        entity_ids.sort_unstable();
        entity_ids.dedup();
        // Skip groups that are entirely one identity across revisions.
        let revision_only = entity_ids.len() > 1
            && entity_ids.iter().all(|a| {
                entity_ids
                    .iter()
                    .all(|b| a == b || revised_pairs.contains(&(*a, *b)))
            });
        if revision_only {
            continue;
        }
        let cross_entity = entity_ids.len() > 1;
        fact_groups.push(json!({
            "reason": if cross_entity {
                "the same fact is recorded against more than one entity"
            } else {
                "the same fact is recorded twice on one entity"
            },
            "key": key,
            "occurrences": rows.len(),
            "entities": entity_ids,
            "sample": rows[0].2,
        }));
    }

    // Fuzzy pass, opt-in: token-stem similarity, reported separately so it can
    // never be mistaken for the deterministic groups above. Two names are
    // candidates when they share a 4+-character token stem ("authservice" and
    // "authservices" share "authservic"). Reported, never merged — the
    // threshold is a heuristic and the response says so.
    let mut fuzzy_groups: Vec<Value> = Vec::new();
    let mut fuzzy_scanned = 0usize;
    if fuzzy {
        // Bucket key is the first 4 characters of a normalized word token, so
        // `authservice` and `authsvc` share the `auth` stem. Deliberately crude
        // and opt-in: it over-reports by design (a 4-char prefix is not proof
        // of relatedness), which is why these are candidates and never merges.
        let stem = |t: &str| -> String {
            let norm: String = t
                .chars()
                .filter(|c| c.is_alphanumeric())
                .flat_map(|c| c.to_lowercase())
                .collect();
            norm.chars().take(4).collect()
        };
        let stems_of = |name: &str| -> Vec<String> {
            let mut out: Vec<String> = name
                .split(|c: char| !c.is_alphanumeric())
                .filter(|t| t.chars().count() >= 4)
                .map(stem)
                .filter(|s| s.chars().count() == 4)
                .collect();
            out.sort();
            out.dedup();
            out
        };
        let mut by_stem: BTreeMap<String, Vec<&Entity>> = BTreeMap::new();
        for e in &entities {
            for s in stems_of(&e.name) {
                by_stem.entry(s).or_default().push(e);
            }
        }
        for (stem_key, members) in by_stem {
            if members.len() < min_group {
                continue;
            }
            // One name may appear under several stems; de-duplicate the
            // reported group by (lowest_id, joined names).
            let mut ids: Vec<i64> = members.iter().map(|e| e.id).collect();
            ids.sort_unstable();
            ids.dedup();
            if ids.len() < min_group {
                continue;
            }
            let mut uniq: Vec<&Entity> = Vec::new();
            for id in &ids {
                if let Some(e) = members.iter().find(|e| e.id == *id)
                    && !uniq.iter().any(|u| u.id == *id)
                {
                    uniq.push(e);
                }
            }
            fuzzy_scanned += 1;
            let build2 = |members: &[&Entity]| {
                let mut sorted: Vec<&Entity> = members.to_vec();
                sorted.sort_by_key(|e| std::cmp::Reverse(rank(e)));
                let keeper = sorted[0];
                json!({
                    "stem": stem_key,
                    "size": sorted.len(),
                    "suggested_keeper": {"entity_id": keeper.id, "name": keeper.name},
                    "members": sorted.iter().map(|e| member(e)).collect::<Vec<_>>(),
                })
            };
            fuzzy_groups.push(build2(&uniq));
        }
    }

    // Biggest groups first: a 4-way entity collision deserves the attention a
    // 2-way one does not.
    entity_groups.sort_by_key(|g| std::cmp::Reverse(g["size"].as_u64().unwrap_or(0)));
    fact_groups.sort_by_key(|g| std::cmp::Reverse(g["occurrences"].as_u64().unwrap_or(0)));
    let entity_truncated = entity_groups.len() > limit;
    let fact_truncated = fact_groups.len() > limit;
    entity_groups.truncate(limit);
    fact_groups.truncate(limit);
    let entities_involved: usize = entity_groups
        .iter()
        .map(|g| g["size"].as_u64().unwrap_or(0) as usize)
        .sum();

    let fuzzy_truncated = fuzzy_groups.len() > limit;
    fuzzy_groups.truncate(limit);
    Ok(json!({
        "entity_groups": entity_groups,
        "fact_groups": fact_groups,
        "fuzzy_groups": fuzzy_groups,
        "counts": {
            "entity_groups": entity_groups.len(),
            "entities_involved": entities_involved,
            "fact_groups": fact_groups.len(),
            "fuzzy_groups": fuzzy_groups.len(),
            // The pre-truncation count, so a host can tell "there are none" from
            // "there are more than you were shown" without re-running with a
            // bigger limit.
            "fuzzy_candidates": fuzzy_scanned,
            "entities_current": entities.len(),
            "facts_scanned": facts_scanned,
        },
        "truncated": { "entity_groups": entity_truncated, "fact_groups": fact_truncated, "fuzzy_groups": fuzzy_truncated, "facts_scan": facts_capped },
        "guidance": "Merge only what you can justify: a group is candidate evidence, not a verdict. Use vault_history/vault_asof on the keeper before retiring a member — a duplicate name can be two genuinely different things that share spelling. mem_merge performs the merge when you have decided; fuzzy_groups are heuristics and must be human-justified before any merge.",
        "note": "Deterministic and model-free: case, separators and word order are normalized, and facts are compared after punctuation/case normalization. The opt-in fuzzy pass reports stem-similarity candidates (shared 4+ char token stem) — a heuristic, reported separately and never auto-merged.",
    }))
}
/// Serialise a tool payload with its staleness notice — the pairing every graph
/// tool needs, since counts without a freshness stamp are a bug, not a variant.
pub(crate) fn stamped<T: serde::Serialize>(value: T, store: &Store, root: &Path) -> Result<Value> {
    let mut value = serde_json::to_value(value)?;
    attach_staleness_notice(&mut value, store, root);
    Ok(value)
}
pub(crate) fn attach_staleness_notice(value: &mut Value, store: &Store, root: &Path) {
    if let Some(notice) = freshness_of(store, root, LEDGER_MAX_CHECKS).and_then(|f| f.notice()) {
        value["staleness_notice"] = json!(notice);
    }
}
/// The notice for a result that carries its **own** referenced-file count
/// (`kg_explore`, `kg_impact`): a narrower question than the ledger's — *these*
/// files, not the whole graph — so it keeps its own count and shares only the
/// sentence, which is the part that must not drift.
pub(crate) fn referenced_staleness_notice(stale_files: u64) -> String {
    format!(
        "⚠️ {stale_files} file(s) referenced below were edited since the last index \
         sync and are pending re-index. Read those specific files for \
         accurate content; every file NOT affected is fresh — still \
         trust this response for the rest."
    )
}
/// The workspace this server reports an index for: a vault at
/// `<root>/.memnoth/vault.db` means `<root>`.
///
/// The layout is the only thing that makes this knowable — the code graph is
/// keyed by an *argument* (`kg_*` take `workspace`), so a server has no ambient
/// workspace to speak for unless the vault's own path says where it lives.
/// `None` for a vault outside a `.memnoth` directory (a hand-picked path, an
/// embedder, most tests), which is precisely when there is no index to report.
pub(crate) fn workspace_root_for_vault(vault: Option<&Path>) -> Option<PathBuf> {
    let dir = vault?.parent()?;
    if dir.file_name()? != ".memnoth" {
        return None;
    }
    let root = dir.parent()?.to_path_buf();
    // A personal vault at `~/.memnoth/vault.db` derives no workspace: the
    // home directory is not a project, and pinning graph tools to it would
    // silently answer `kg_*` questions about the wrong tree. Only a
    // workspace-local vault (`<ws>/.memnoth/vault.db`, ws != home) counts.
    if let Some(home) = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
    {
        let normalize = |path: &Path| {
            path.display()
                .to_string()
                .replace('\\', "/")
                .trim_end_matches('/')
                .to_ascii_lowercase()
        };
        if normalize(&root) == normalize(&home) {
            return None;
        }
    }
    Some(root)
}
/// Strip Windows verbatim prefixes from a path string: `\\?\UNC\server` becomes
/// `\\server`, `\\?\C:\x` becomes `C:\x`. The one spelling every path field in a
/// tool answer is normalised through, so a host never has to.
pub(crate) fn normalize_path_str(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text.to_string()
    }
}
/// The workspace this server serves, as a path: a workspace-local vault's
/// parent wins, then the trusted graph root frozen at startup, then
/// `MEMNOTH_MCP_WORKSPACE`, then the process cwd. Canonicalized when the
/// directory exists so `\\?\` verbatim spellings never leak into an answer.
pub(crate) fn served_workspace_root(vault: Option<&Path>) -> Option<PathBuf> {
    let root = workspace_root_for_vault(vault)
        .or_else(crate::kg_tools::trusted_workspace_root)
        .or_else(|| {
            std::env::var("MEMNOTH_MCP_WORKSPACE")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| std::env::current_dir().ok())?;
    Some(root.canonicalize().unwrap_or(root))
}
/// The client name from the `initialize`/`server/discover` handshake, when one
/// named itself. Wired for the activity journal; provenance reuses it so a
/// fact records the same identity the ledger does.
pub(crate) fn handshake_client_name() -> Option<String> {
    activity::client()
        .map(|(name, _)| name.trim().to_string())
        .filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("unknown"))
}
/// Read the workspace's current commit straight from `.git/HEAD` — no
/// shell-out. A symbolic ref is resolved one hop to its loose ref file; a
/// packed-refs-only branch (or any unreadable shape) yields `None` and the
/// commit is simply omitted, never guessed.
fn git_head_commit(root: &Path) -> Option<String> {
    let head = std::fs::read_to_string(root.join(".git").join("HEAD")).ok()?;
    let head = head.trim();
    let resolved = if let Some(reference) = head.strip_prefix("ref:") {
        let reference = reference.trim();
        if reference.is_empty() || reference.contains("..") {
            return None;
        }
        std::fs::read_to_string(root.join(".git").join(reference)).ok()?
    } else {
        head.to_string()
    };
    let commit = resolved.trim();
    if (commit.len() == 40 || commit.len() == 64)
        && commit.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        Some(commit.to_ascii_lowercase())
    } else {
        None
    }
}
/// Provenance gaps filled by the server when the caller omitted them:
/// author from the handshake client (else the environment identity), source
/// from an explicit `source`/`path`/`file` argument else `mcp:<client>`
/// else plain `mcp`, commit from `.git/HEAD`. An explicit empty string is
/// treated as omitted. Returns `(author, source, commit)`.
fn provenance_fill(args: &Value, root: Option<&Path>) -> (Option<String>, String, Option<String>) {
    let explicit = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let client = handshake_client_name();
    let author = explicit("author").or_else(|| client.clone()).or_else(|| {
        ["MEMNOTH_USER", "USER", "USERNAME"]
            .iter()
            .find_map(|key| std::env::var(key).ok())
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("unknown"))
    });
    let source = explicit("source")
        .or_else(|| explicit("path"))
        .or_else(|| explicit("file"))
        .or_else(|| client.as_ref().map(|name| format!("mcp:{name}")))
        .unwrap_or_else(|| "mcp".to_string());
    let commit = root.and_then(git_head_commit);
    (author, source, commit)
}
/// The `provenance_used` response object: what was actually stored, with
/// `author`/`commit` present only when filled.
fn provenance_used(author: &Option<String>, source: &str, commit: &Option<String>) -> Value {
    let mut used = json!({"source": source});
    if let Some(author) = author {
        used["author"] = json!(author);
    }
    if let Some(commit) = commit {
        used["commit"] = json!(commit);
    }
    used
}
/// Every indexed codebase under the served root: the root's own CLI graph when
/// it has one, otherwise the immediate child repos that do — the same
/// depth-one, capped scan `kg_status` aggregates (its counts-only rows are
/// enriched here with each child's staleness). An unindexed root yields an
/// empty list, never an error.
fn served_codebases(root: Option<&Path>) -> Vec<Value> {
    let Some(root) = root else {
        return Vec::new();
    };
    if let Some(entry) = codebase_status_entry(root) {
        return vec![entry];
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            !name.starts_with('.') && !["target", "node_modules", "sandbox"].contains(&name)
        })
        .collect();
    dirs.sort();
    dirs.truncate(32);
    dirs.iter()
        .filter_map(|child| codebase_status_entry(child))
        .collect()
}
/// Unattributed-fact census over the vault's `observations.provenance` fields,
/// read through the engine's own `provenance_of` so "attributed" means the
/// same thing here as in `vault_history`: a fact is unattributed when neither
/// an author nor a source was recorded for it.
fn unattributed_census(engine: &MemoryEngine) -> Result<(usize, usize)> {
    let conn = engine.connection();
    let mut stmt = conn.prepare("SELECT provenance, recorded_at FROM observations")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, Option<String>>(0)?,
            row.get::<_, Option<i64>>(1)?,
        ))
    })?;
    let (mut total, mut unattributed) = (0usize, 0usize);
    for row in rows {
        let (provenance, recorded_at) = row?;
        let parsed =
            memnoth_engine::vault_history::provenance_of(provenance.as_deref(), recorded_at);
        total += 1;
        if parsed["author"].is_null() && parsed["source"].is_null() {
            unattributed += 1;
        }
    }
    Ok((total, unattributed))
}
/// Attach cross-source fallbacks to an unresolved `kg_explore` answer: the
/// `kg_search` FTS top 5 and the `mem_search` core top 3, each labelled
/// `source: "code" | "memory"`, plus a `next_step`. `resolved: false` stays
/// — the fallbacks are candidates to run next, not a resolution.
fn add_kg_explore_fallbacks(engine: &MemoryEngine, args: &Value, value: &mut Value) {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let now = memnoth_engine::now_ms();
    let mut fallbacks: Vec<Value> = Vec::new();

    let search_args = json!({
        "workspace": args.get("workspace").cloned().unwrap_or(Value::Null),
        "query": query,
        "limit": 5,
    });
    if let Ok(found) = crate::kg_tools::call("kg_search", &search_args)
        && let Some(hits) = found["hits"].as_array()
    {
        for hit in hits.iter().take(5) {
            let mut candidate = hit.clone();
            if let Some(object) = candidate.as_object_mut() {
                object.insert("source".to_string(), json!("code"));
            }
            fallbacks.push(candidate);
        }
    }

    let memory = engine.hybrid_search(query, 3, now).unwrap_or_default();
    let mut memory_top: Option<String> = None;
    for (entity, score) in &memory {
        if memory_top.is_none() {
            memory_top = Some(entity.name.clone());
        }
        fallbacks.push(json!({
            "source": "memory",
            "id": entity.id,
            "name": entity.name,
            "kind": entity.kind.as_str(),
            "score": score,
        }));
    }

    let query_json = json_quoted(&query);
    let next_step = match &memory_top {
        Some(name) => format!(
            "no declaration resolved for {query_json}; memory candidate {} — \
             vault_history {{\"name\": {}}} (or mem_search {{\"query\": {query_json}}}); \
             code candidates are labelled source:\"code\" above — kg_explore one by name",
            json_quoted(name),
            json_quoted(name)
        ),
        None => format!(
            "no declaration resolved for {query_json}; try kg_search {{\"query\": {query_json}}} \
             or mem_search {{\"query\": {query_json}}}"
        ),
    };
    value["fallbacks"] = json!(fallbacks);
    value["next_step"] = json!(next_step);
}
const fn req(name: &'static str, ty: &'static str, desc: &'static str) -> Arg {
    Arg {
        name,
        ty,
        desc,
        required: true,
        values: &[],
        items: None,
    }
}
const fn opt(name: &'static str, ty: &'static str, desc: &'static str) -> Arg {
    Arg {
        name,
        ty,
        desc,
        required: false,
        values: &[],
        items: None,
    }
}
/// An optional argument with a closed set of allowed values.
const fn one_of(
    name: &'static str,
    ty: &'static str,
    desc: &'static str,
    values: &'static [&'static str],
) -> Arg {
    Arg {
        name,
        ty,
        desc,
        required: false,
        values,
        items: None,
    }
}
fn schema(args: &[Arg]) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for arg in args {
        let mut prop = json!({ "type": arg.ty, "description": arg.desc });
        if !arg.values.is_empty() {
            prop["enum"] = json!(arg.values);
        }
        if let Some(items) = arg.items {
            prop["items"] = json!({ "type": items });
        }
        properties.insert(arg.name.to_string(), prop);
        if arg.required {
            required.push(Value::from(arg.name));
        }
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}
/// A prompt is a recipe over tools. Advertising one whose tools the server
/// refuses is a broken affordance: `handoff` needs the coord profile and
/// `ingest` needs a server that was started with writes enabled.
fn prompt_available(name: &str, profile: Profile, read_only: bool) -> bool {
    match name {
        "handoff" | "maintenance" | "decision_review" => {
            matches!(profile, Profile::Coord | Profile::Full)
        }
        "context_package" => matches!(profile, Profile::Code | Profile::Full),
        "ingest" => !read_only,
        _ => true,
    }
}
fn prompts_get(params: &Value, profile: Profile) -> std::result::Result<Value, Value> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| json!({"code": -32602, "message": "missing prompt name"}))?;
    let read_only = prompt_read_only();
    if !prompt_available(name, profile, read_only) {
        return Err(json!({
            "code": -32602,
            "message": format!(
                "prompt {name} needs tools this server does not expose (profile {}, read_only {read_only})",
                profile.name()
            )
        }));
    }
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let text = match name {
        "recall" => {
            let topic = prompt_arg(&args, "topic")?;
            format!(
                "Use the mem_search and mem_find_facts tools against the memory vault to recall \
                 everything relevant to: {topic}\n\nSummarize the key facts and cite the entity \
                 names they came from. If the vault returns nothing, say so explicitly and list \
                 what related queries you tried."
            )
        }
        "ingest" => {
            let path = prompt_arg(&args, "path")?;
            format!(
                "Run the mem_ingest tool on this directory: {path}\n\nThen report files seen vs \
                 ingested, entities/relations/observations created, and any unresolved call edges. \
                 Finish with the three most important things the vault just learned."
            )
        }
        "handoff" => "Prepare a handoff for the next agent working in this project:\n\n\
             1. Read coord_status and coord_task_list to see who is active, which path globs are \
             claimed, and which tasks are open or claimed.\n\
             2. Check coord_inbox for unread direct and broadcast messages.\n\
             3. Write a concise handoff: current claims (with owners), in-flight tasks, unread \
             messages that need action, and recommended next steps. Flag any stale sessions.\n\
             4. Record only observed verification results with their receipts. A planned or \
             intended change is not an accomplished one; say `unverified` when no receipt exists.\n\
             5. State the constraints and pending approvals the next agent must respect, and \
             never transfer hidden reasoning as if it were evidence."
            .to_string(),
        "skill" => {
            let name = prompt_arg(&args, "name")?;
            format!(
                "Load the registry skill named: {name}\n\n\
                 1. Read the skill definition from ~/.memnoth/skills/{name}/SKILL.md, then from \
                 any plugin skills directories (~/.claude/plugins) that provide a \
                 skills/{name}/SKILL.md entry.\n\
                 2. If no definition exists under that name, say so explicitly and list the \
                 closest names you can find — never invent skill content.\n\
                 3. Follow the loaded SKILL.md instructions exactly; this is the MCP equivalent \
                 of invoking /{name} in the TUI."
            )
        }
        "context_package" => {
            let task = prompt_arg(&args, "task")?;
            format!(
                "Build a bounded context package for this task: {task}\n\n\
                 1. Use mem_search, mem_find_facts and kg_explore/kg_search to gather candidates.\n\
                 2. For every kept item record provenance: source, scope, revision/freshness and why it was kept.\n\
                 3. State omitted candidates and the budget you stayed inside; never silently drop evidence.\n\
                 4. Return facts, symbols, open questions and omissions as separate sections.\n\
                 An empty section must say it is empty; do not fill it with guesses."
            )
        }
        "decision_review" => {
            let subject = prompt_arg(&args, "subject")?;
            format!(
                "Review living decisions about: {subject}\n\n\
                 1. Read vault_proposals and vault_contradictions for the subject.\n\
                 2. Use vault_asof to compare accepted facts with their superseding versions.\n\
                 3. Report proposed -> accepted -> needs-review -> superseded/retracted, with owners and timestamps.\n\
                 4. Propose the next review action; do not promote a proposal into policy without a human decision."
            )
        }
        "maintenance" => {
            let scope = prompt_arg(&args, "scope")?;
            format!(
                "Inspect {scope} for stale or contradictory context and PROPOSE maintenance.\n\n\
                 1. Read vault_contradictions, kg_status and coord_status.\n\
                 2. Write each low-risk suggestion as a coord_task_create with a dry-run description.\n\
                 3. Name the exact evidence that would justify the change and who should approve it.\n\
                 4. Never write a belief, delete evidence or claim the change was applied: proposals only."
            )
        }
        other => {
            return Err(json!({"code": -32602, "message": format!("unknown prompt: {other}")}));
        }
    };
    Ok(json!({
        "description": prompt_definitions(profile)
            .into_iter()
            .find(|p| p["name"] == name)
            .and_then(|p| p["description"].as_str().map(str::to_string))
            .unwrap_or_default(),
        "messages": [
            {"role": "user", "content": {"type": "text", "text": text}}
        ],
    }))
}
fn prompt_arg(args: &Value, key: &str) -> std::result::Result<String, Value> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(
            || json!({"code": -32602, "message": format!("missing required argument '{key}'")}),
        )
}
fn invalid_params(message: impl std::fmt::Display) -> Value {
    json!({"code": -32602, "message": message.to_string()})
}
