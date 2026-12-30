/// Run the MCP server over stdio for the active profile. Agent profile is
/// rejected here: it requires the HTTP transport.
pub async fn run_stdio_server(db_path: PathBuf) -> Result<()> {
    use tokio::io::BufReader;

    let profile = Profile::from_env()?;
    if profile == Profile::Agent {
        anyhow::bail!(
            "MEMNOTH_MCP_PROFILE=agent requires the HTTP transport: set MEMNOTH_MCP_PROFILE=agent \
             plus MEMNOTH_MCP_HTTP_TOKEN (and optionally MEMNOTH_MCP_HTTP_BIND)"
        );
    }
    crate::kg_tools::configure_trusted_workspace(Some(&db_path))?;
    eprintln!(
        "memnoth-mcp: serving tool profile '{}' (set MEMNOTH_MCP_PROFILE=micro|memory|coord|code|full)",
        profile_name(profile)
    );

    ensure_vault_parent(&db_path)?;
    let engine = memnoth_engine::open_vault(&db_path)?;
    let coord = Coord::open(&db_path)?;

    serve(
        engine,
        coord,
        profile,
        Some(&db_path),
        BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        None,
    )
    .await
}
/// Answer the legacy initialize handshake on stdio only. HTTP remains modern
/// only and continues to reject `initialize` in its transport validator.
fn legacy_initialize(msg: &Value, profile: Profile) -> Option<Value> {
    let id = msg.get("id")?.clone();
    if !id.is_string() && !id.is_number() {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32600, "message": "initialize requires a string or numeric request id" }
        }));
    }
    let invalid = |message: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32602, "message": message }
        })
    };
    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(invalid("initialize requires JSON-RPC 2.0"));
    }
    let Some(params) = msg.get("params").and_then(Value::as_object) else {
        return Some(invalid("initialize params must be an object"));
    };
    if !params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .is_some_and(|version| !version.trim().is_empty())
    {
        return Some(invalid("initialize requires a string protocolVersion"));
    }
    if !params.get("capabilities").is_some_and(Value::is_object) {
        return Some(invalid("initialize requires an object capabilities"));
    }
    let Some(client_info) = params.get("clientInfo").and_then(Value::as_object) else {
        return Some(invalid("initialize requires an object clientInfo"));
    };
    if !client_info
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| !name.trim().is_empty())
        || !client_info
            .get("version")
            .and_then(Value::as_str)
            .is_some_and(|version| !version.trim().is_empty())
    {
        return Some(invalid("clientInfo requires string name and version"));
    }
    // Remember who opened the connection. The ledger needs an agent name to
    // answer "which coding agent used memnoth?", and clientInfo is the only
    // identity a stdio host supplies. Validation above guarantees both strings.
    activity::set_client(
        client_info
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("unknown"),
        client_info
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("unknown"),
    );
    let result = json!({
        "protocolVersion": LEGACY_PROTOCOL_VERSION,
        "capabilities": base_capabilities(),
        "serverInfo": server_info(),
        "instructions": server_instructions(profile),
    });
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}
/// Arm the `mem_ingest` sink for this thread; `None` when the client did not
/// opt in, in which case the ingest runs exactly as before.
fn arm_mem_ingest_progress(name: &str, token: Option<&Value>) -> Option<MemIngestSinkGuard> {
    if name != "mem_ingest" {
        return None;
    }
    let token = token?.clone();
    MEM_INGEST_SINK.with(|slot| *slot.borrow_mut() = Some(MemIngestSink::new(token)));
    Some(MemIngestSinkGuard)
}
/// Accept input responses for a task waiting on them. Nothing here reaches
/// `input_required` yet (no task declares `inputRequests`), but the RPC is
/// acknowledged per the extension so a client that sends one is not left with a
/// method-not-found — the failure mode that makes a host switch off an
/// extension it cannot fully exercise.
fn tasks_update(params: &Value) -> std::result::Result<Value, Value> {
    let task_id = task_id_param(params)?;
    if tasks::get(task_id).is_none() {
        return Err(
            json!({"code": -32602, "message": format!("unknown or expired task: {task_id}")}),
        );
    }
    Ok(json!({}))
}
/// `mem_ingest` body, shared by the synchronous path and the task worker.
///
/// It does need the vault, unlike `run_kg_index` — which is why the worker hands
/// it a freshly opened engine of its own rather than a borrow of the server's.
/// `cancel` is `Some` on the task worker and `None` on the synchronous path.
/// The walk checks it before each file, and the text stage checks it again
/// before it starts, so a cancelled ingest does not re-read the tree to store
/// prose. Files ingested before the stop stay ingested.
fn run_mem_ingest(
    args: &Value,
    engine: &MemoryEngine,
    cancel: Option<&tasks::CancelToken>,
) -> Result<Value> {
    let path = arg_str(args, "path")?;
    let root = Path::new(&path);
    // Counted progress: the sink, when armed, reports files *seen* as the walk
    // finds them. With no `progressToken` the sink is absent and the ingest runs
    // exactly as it did before.
    let report = memnoth_ingest::ingest_dir_with_stop(
        root,
        engine,
        report_mem_ingest_progress,
        || cancel.is_some_and(tasks::CancelToken::is_cancelled),
    )?;
    // Between the two stages: nothing has been written by the text stage yet,
    // so this is a safe place to stop.
    if let Some(cancel) = cancel {
        cancel.checkpoint()?;
    }
    MEM_INGEST_SINK.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut()
            && let Some(sink) = slot.as_mut()
        {
            sink.finish(&report);
        }
    });
    // Provenance by default, same fill as `mem_add_fact`: the text chunks
    // this tool stores carry the client identity, an explicit source wins
    // over the default, and the ingested root's commit is read from disk.
    let (author, source, commit) = provenance_fill(args, Some(root));
    let provenance = provenance_json(author.as_deref(), &source, commit.as_deref());
    let (text_files, text_observations) = if ingest_text_enabled() {
        store_document_text(root, engine, &provenance)?
    } else {
        (0, 0)
    };
    let mut out = json!({
        "files_seen": report.files_seen,
        "files_ingested": report.files_ingested,
        "files_unchanged": report.files_unchanged,
        "files_skipped": report.files_skipped,
        "entities_created": report.entities_created,
        "relations_created": report.relations_created,
        "observations_created": report.observations_created,
        "calls_created": report.calls_created,
        "calls_unresolved": report.calls_unresolved,
        // Structure-only was the old contract; these two say that the prose was
        // captured too, so an operator can see what the vault now holds.
        "text_files": text_files,
        "text_observations": text_observations,
        "provenance_used": provenance_used(&author, &source, &commit),
    });
    if author.is_none() && source.is_empty() {
        out["unattributed"] = json!(true);
    }
    Ok(out)
}
/// Whether this server was launched as a read-only memory surface.
pub fn read_only() -> bool {
    matches!(
        std::env::var(READ_ONLY_ENV).as_deref(),
        Ok("1") | Ok("true") | Ok("yes") | Ok("on")
    )
}
/// The refusal for a mutating tool on a read-only server, if it needs one.
///
/// Split out from the dispatcher so the rule can be tested without mutating a
/// process-wide environment variable.
fn read_only_refusal(tool: &str, read_only: bool) -> Option<String> {
    if read_only && !READ_ONLY_EXEMPT_TOOLS.contains(&tool) && required_scope(tool).is_some() {
        Some(format!(
            "tool `{tool}` changes the vault or workspace, and this MCP server was started \
             read-only. Re-register with `memnoth mcp add --local --allow-writes`, or unset \
             {READ_ONLY_ENV}, to permit writes."
        ))
    } else {
        None
    }
}
/// The read-only projection of an advertised tool list.
///
/// A read-only server refuses every mutating tool at dispatch, so advertising
/// one only invites a call that is certain to fail: those are removed. What
/// remains writes nothing to the vault here — even the lookups that record an
/// access counter on a writable server skip it (`note_access`) — so each is
/// labelled `readOnlyHint: true`. The exempt cache writers (`kg_index`) keep
/// their own annotations, since they do write a derived file. Pure, so the
/// rule is tested without touching the process environment.
pub(crate) fn read_only_surface(tools: &mut Vec<Value>, read_only: bool) {
    if !read_only {
        return;
    }
    tools.retain(|tool| {
        tool["name"]
            .as_str()
            .is_none_or(|name| read_only_refusal(name, true).is_none())
    });
    for tool in tools.iter_mut() {
        let exempt = tool["name"]
            .as_str()
            .is_some_and(|name| READ_ONLY_EXEMPT_TOOLS.contains(&name));
        if exempt {
            continue;
        }
        if let Some(hints) = tool.get_mut("annotations").and_then(Value::as_object_mut) {
            hints.insert("readOnlyHint".to_string(), Value::Bool(true));
        }
    }
}
/// Run one tool body through [`Registry::execute`] and convert the [`Call`]
/// into the MCP `tools/call` result envelope.
///
/// The receipt from [`Registry::execute`] is attached to `_meta` by the
/// caller (`with_receipt`); this returns the bare payload plus, on an
/// `input_required`/`task` interim result, the payload as-is so MRTR and
/// Tasks keep their own envelopes.
fn run_via_registry(
    registry: &Registry,
    name: &str,
    args: &Value,
    engine: &MemoryEngine,
    coord: &Coord,
    vault: Option<&Path>,
    profile: Profile,
) -> Result<Value> {
    let surface = McpSurface::new(engine, coord, vault, profile);
    let workspace = vault.unwrap_or(Path::new(""));
    let context = ToolContext::new(workspace).with_extra(surface);
    let cap_profile = mcp_profile_to_capability(profile);
    match registry.execute(name, args, &context, cap_profile) {
        Call::Ok { value, .. } => Ok(value),
        Call::Refused { reason, .. } => {
            anyhow::bail!("{reason}")
        }
        Call::Failed { error, .. } => anyhow::bail!("{error}"),
    }
}
/// Attach the in-band notice to a `kg_*` read, from the ledger that tool already
/// opened. One call per tool, one sentence for all of them.
/// Communities at a requested width.
///
/// Deliberately bypasses `memnoth_codegraph::load_or_compute`, which serves a
/// generation-stamped cache, because that cache cannot answer this tool
/// honestly. `load_clusters` rebuilds the report with `truncated: false` and
/// never persists the flag, so a map clipped to a narrower width is
/// indistinguishable from a genuinely small graph — a host would be told it had
/// seen every community when it had not. The cache is also *shared*: it is the
/// same `clusters` table the `kg map` CLI reads, so persisting a narrow map
/// here would silently shrink another consumer's answer. Label propagation is
/// deterministic and cheap ("same index, same clusters"), so the tool computes
/// it directly and writes nothing. Filed for the KG lane (LANE-BUS `L-MCP-27`):
/// persist `truncated`, after which this can go back to the cached path.
pub(crate) fn load_communities(
    store: &Store,
    limit: usize,
) -> Result<memnoth_codegraph::MapReport> {
    memnoth_codegraph::compute_clusters(store, limit.clamp(1, 200))
}
/// Which tokens the per-token pass will actually search, in `probed` order.
///
/// Extracted so the contract is a function rather than an accident of loop
/// ordering, and so it can be tested. The contract is **selection can never block
/// recall**: however many tokens are skipped as ubiquitous or unlexable, the
/// rarest one is always searched, so a query can be made slow by its own filters
/// but never empty. A prior term-selection bug once hung production for 60
/// seconds; here the rule is stated where a test can force it.
fn select_searchable_tokens(probed: &[(String, f64, bool)], total_docs: f64) -> Vec<usize> {
    let mut chosen: Vec<usize> = Vec::new();
    for (index, (_, df, df_capped)) in probed.iter().enumerate() {
        // A capped probe means ≥DF_PROBE_LIMIT documents carry this token: it cannot
        // discriminate inside a depth window, and searching it costs a posting-list
        // walk the probe was bounded to avoid. Skip it whenever a cheaper token
        // exists — which is exactly `chosen` being non-empty.
        if !chosen.is_empty()
            && total_docs > 0.0
            && (*df_capped || df / total_docs > COMMON_TOKEN_DF_RATIO)
        {
            continue;
        }
        chosen.push(index);
    }
    // Unreachable while the guard above is written as it is, and kept anyway: this
    // is the fallback that makes the contract hold even after the rule is edited,
    // which is the difference between a property and a coincidence.
    if chosen.is_empty() && !probed.is_empty() {
        chosen.push(0);
    }
    chosen
}
/// Dates the *question* names, as lowercase tokens (W4.1).
///
/// A four-digit year in range, or a full month name. Two rules keep this from
/// becoming a filter that deletes answers, and both were earned by a test failure:
///
/// * **Short month names are excluded entirely.** `mar`, `dec` and `jun` are
///   ordinary word fragments far more often than they are dates, and this list
///   gates a filter that must match *every* candidate's facts — so a false positive
///   removes the answer rather than merely re-ranking it.
/// * **`may` is accepted only where the question capitalised it.** It is a real
///   month name and an extremely common modal verb, so it cannot be decided
///   case-insensitively. A host that sends `march 2024` and one that sends
///   `May 2024` both keep their date; one that sends `you may delete that` keeps
///   its answer. When the month is lost, the year — the token that actually pins a
///   LongMemEval question — is still there.
fn query_date_tokens(query: &str) -> Vec<String> {
    const MONTHS: &[&str] = &[
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
        "sept",
    ];
    let mut out: Vec<String> = Vec::new();
    for raw in query.split(|c: char| !c.is_alphanumeric()) {
        let token = raw.to_lowercase();
        if token.is_empty() {
            continue;
        }
        let is_year = token.len() == 4
            && token.chars().all(|c| c.is_ascii_digit())
            && token
                .parse::<u32>()
                .map(|year| (1900..2100).contains(&year))
                .unwrap_or(false);
        // `may` is the one month name that is also a common verb, so it is decided
        // by the question's own capitalisation rather than by the word alone.
        let is_month = MONTHS.contains(&token.as_str())
            && (token != "may" || raw.chars().next().is_some_and(char::is_uppercase));
        if is_year || is_month {
            out.push(token);
        }
    }
    out.dedup();
    out
}
/// Promote candidates whose facts carry the date the question named (W4.1).
fn apply_temporal_intent(
    engine: &MemoryEngine,
    query: &str,
    ranked: &mut [(Entity, f64)],
    now: i64,
) -> Result<()> {
    let dates = query_date_tokens(query);
    if dates.is_empty() || ranked.len() < 2 {
        return Ok(());
    }
    let window = ranked.len().min(TEMPORAL_INTENT_WINDOW);
    for (entity, score) in ranked.iter_mut().take(window) {
        let mut text = String::new();
        for observation in engine.observations_for(entity.id, now)? {
            text.push_str(&observation.content);
            text.push(' ');
        }
        let haystack = text.to_lowercase();
        // Every named date must be present. Requiring all of them is what keeps
        // this a filter on the *question's* time anchor rather than a popularity
        // contest between documents that mention any year at all.
        if dates.iter().all(|date| haystack.contains(date.as_str())) {
            *score *= TEMPORAL_DATE_BOOST;
        }
    }
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    Ok(())
}
/// A PRF pass: rank, mine, rank again, fuse. See [`PRF_SEED_DOCS`].
fn prf_search(
    engine: &MemoryEngine,
    query: &str,
    limit: usize,
    now: i64,
) -> Result<Vec<(Entity, f64)>> {
    const K: f64 = 60.0;
    // A deeper pool than the caller asked for, so a candidate the first pass ranked
    // just outside the cut is still available to be promoted by the second.
    let pool = (limit * PRF_POOL_FACTOR).max(limit);
    let base = relaxed_search(engine, query, pool, now, Fusion::Bm25Graph)?;
    let terms = expansion_terms(engine, query, &base, now)?;
    if terms.is_empty() {
        return Ok(base.into_iter().take(limit).collect());
    }
    // The same arm, one query later. Using `Bm25Graph` for both passes is what keeps
    // this an experiment about *feedback* rather than about the retriever.
    let expanded_query = format!("{query} {}", terms.join(" "));
    let second = relaxed_search(engine, &expanded_query, pool, now, Fusion::Bm25Graph)?;

    let mut fused: HashMap<i64, (Entity, f64)> = HashMap::with_capacity(base.len());
    for (rank, (e, _)) in base.iter().enumerate() {
        let slot = fused.entry(e.id).or_insert_with(|| (e.clone(), 0.0));
        slot.1 += 1.0 / (K + rank as f64);
    }
    for (rank, (e, _)) in second.iter().enumerate() {
        let contribution = PRF_EXPANSION_WEIGHT / (K + rank as f64);
        match fused.get_mut(&e.id) {
            Some(slot) => slot.1 += contribution,
            // A document only the expanded query found is the entire point of this
            // arm — it is admitted, and it is admitted with the *lower* weight.
            None => {
                fused.insert(e.id, (e.clone(), contribution));
            }
        }
    }
    let mut out: Vec<(Entity, f64)> = fused.into_values().collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(limit);
    Ok(out)
}
/// Resolve an ingested **document id** to the entity `mem_ingest` created for it.
///
/// Two forms are tried in order, and the second is the one that exists today:
///
/// 1. the bare id (`task#s3`) — what a caller naturally holds, and what an ingest that named
///    entities by document would produce;
/// 2. the relative path (`task#s3.md`) — what `store_document_text` actually creates, because
///    `ingest_dir` names file nodes by their path relative to the ingest root.
///
/// **Why the lookup is fixed here instead of by renaming the file entity to the document id.**
/// The rename would be the obvious implementation and it has two costs that are not visible from
/// the causal arm at all:
///
/// - `EntityKind::File` nodes are named by **path on purpose**. The code graph needs the directory
///   to tell `src/api/client.rs` from `src/db/client.rs`; naming them by stem collapses two
///   distinct files into one entity, and that is the KG lane's contract, not a detail here.
/// - It would **silently change every retrieval score**. This harness normalises a ranked name
///   with `doc_id_of` (`Path::file_stem`), which strips an extension but truncates at the first
///   dot — so any document id containing a `.` would stop matching its own gold, on every
///   question, with no error anywhere. Today's ids (`<task>#s<index>`) happen to be dot-free, and
///   a fix that is correct only because of a property of today's data is a trap for tomorrow's.
///
/// So the resolver absorbs the difference and neither the graph nor the metric is touched.
///
/// `#[cfg(test)]` with its caller below: this is the eval harness's ingest path, and the
/// harness compiles only under `cfg(test)`.
#[cfg(test)]
pub(crate) fn resolve_document_entity(
    engine: &MemoryEngine,
    doc_id: &str,
    now: i64,
) -> Result<Option<i64>> {
    for candidate in [doc_id.to_string(), format!("{doc_id}.md")] {
        if let Some(e) = engine
            .find_entities_by_name(&candidate, now)?
            .into_iter()
            .next()
        {
            return Ok(Some(e.id));
        }
    }
    Ok(None)
}
/// Write causal edges into the vault, resolving both endpoints **by name**.
///
/// Returns `(written, unresolved)`, and the split is the point. A run that resolves nothing must
/// say so rather than report a successful ingest of zero edges — this lane has already paid for
/// that lesson once, when `bm25_graph` executed, scored identically to `bm25` on all 500 groups,
/// and nobody noticed because nothing counted it.
///
/// Resolution is by name through `find_entities_by_name` because that is the only identity the
/// vault exposes after `mem_ingest` has run: the ingest creates entities from what it read, and the
/// caller's own handles (a document id, a step index) do not survive it. An endpoint that resolves
/// to nothing is counted, not guessed.
///
/// `#[cfg(test)]` for the same reason as [`resolve_document_entity`]: the only caller is
/// `eval::write_group_causal_edges`, which exists only in the test build.
#[cfg(test)]
pub(crate) fn write_causal_relations_by_name(
    engine: &MemoryEngine,
    edges: &[(String, String, &'static str)],
    now: i64,
) -> Result<(usize, usize)> {
    let mut written = 0usize;
    let mut unresolved = 0usize;
    for (from, to, kind) in edges {
        // The same predicate the traversal filters on, asked at the write end too, so an edge this
        // function accepts is one retrieval can actually follow. A kind the reader cannot parse
        // would produce a relation that exists, is counted, and is invisible.
        if !crate::gauntlet::is_causal_relation_kind(kind) {
            unresolved += 1;
            continue;
        }
        let a = resolve_document_entity(engine, from, now)?;
        let b = resolve_document_entity(engine, to, now)?;
        match (a, b) {
            // A self-loop is not a causal claim, and `add_relation` would happily store one.
            (Some(a), Some(b)) if a != b => {
                engine.add_relation(a, b, kind, 1.0, now)?;
                written += 1;
            }
            _ => unresolved += 1,
        }
    }
    Ok((written, unresolved))
}
/// Union the candidate sets of [`UNION_SOURCES`] into one rerankable pool.
///
/// The contract, in order:
///
/// 1. the primary's own top `limit * share` hits, in the primary's own order;
/// 2. the other generators, **round-robin**, each contributing one unseen candidate
///    per round, so the novelty half is genuinely shared;
/// 3. the primary's remainder, if the others ran dry — a short pool wastes the
///    reranker's budget and cannot be justified by "diversity" when there is no
///    diversity left to add.
///
/// Bounded by `limit` and de-duplicated, because a pool that admits the same entity
/// twice spends a rerank slot on nothing. A member that errors contributes an empty
/// list: a union is defined by what its members *do* return, and one unavailable
/// optional model (the dense arm needs one) must not fail a search.
fn union_search(
    engine: &MemoryEngine,
    query: &str,
    limit: usize,
    now: i64,
) -> Result<Vec<(Entity, f64)>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let lists: Vec<Vec<(Entity, f64)>> = UNION_SOURCES
        .iter()
        .map(|source| relaxed_search(engine, query, limit, now, *source).unwrap_or_default())
        .collect();
    let primary_quota = ((limit as f64) * union_primary_share()).round() as usize;
    let primary_quota = primary_quota.clamp(1, limit);
    let mut out: Vec<(Entity, f64)> = Vec::with_capacity(limit);
    let mut seen: HashSet<i64> = HashSet::with_capacity(limit * 2);
    for (e, s) in lists[0].iter().take(primary_quota) {
        if seen.insert(e.id) {
            out.push((e.clone(), *s));
        }
    }
    let mut cursors = vec![0usize; lists.len()];
    let mut progressed = true;
    while out.len() < limit && progressed {
        progressed = false;
        for (i, list) in lists.iter().enumerate().skip(1) {
            if out.len() >= limit {
                break;
            }
            while cursors[i] < list.len() {
                let (e, s) = &list[cursors[i]];
                cursors[i] += 1;
                if seen.insert(e.id) {
                    out.push((e.clone(), *s));
                    progressed = true;
                    break;
                }
            }
        }
    }
    for (e, s) in lists[0].iter().skip(primary_quota) {
        if out.len() >= limit {
            break;
        }
        if seen.insert(e.id) {
            out.push((e.clone(), *s));
        }
    }
    Ok(out)
}
