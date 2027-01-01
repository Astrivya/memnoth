/// Handle one JSON-RPC message at the default (full) profile.
#[cfg(test)]
pub(crate) fn handle_message(engine: &MemoryEngine, coord: &Coord, msg: Value) -> Option<Value> {
    handle_message_for_profile(engine, coord, Profile::Full, msg, None, None)
}
/// Handle one JSON-RPC message under a tool-profile restriction: `tools/list`
/// only advertises in-profile tools and `tools/call` rejects out-of-profile
/// calls with a pointer to `MEMNOTH_MCP_PROFILE`.
/// `principal` is the authenticated identity when the transport has one (an
/// HTTP bearer's `sub`), and `None` on stdio. It is threaded in rather than read
/// from a global so the multi-round-trip state can be bound to whoever actually
/// made the request (SEP-2322).
///
/// `vault` is where this server's vault lives, and it exists for one caller:
/// a task worker that needs its **own** connection to that vault (see
/// [`spawn_task`]). `None` means "this server has no vault file" — an in-memory
/// engine, an embedder — and only narrows what can run in the background; no
/// tool changes its answer because of it.
pub(crate) fn handle_message_for_profile(
    engine: &MemoryEngine,
    coord: &Coord,
    profile: Profile,
    msg: Value,
    principal: Option<&str>,
    vault: Option<&Path>,
) -> Option<Value> {
    handle_message_for_profile_with_legacy(engine, coord, profile, msg, principal, vault, None)
}

/// Same dispatch as [`handle_message_for_profile`], with the stdio lifecycle
/// transport's legacy elicitation bridge for a 2025-11-25 client that declared
/// `capabilities.elicitation` during `initialize`.
pub(crate) fn handle_message_for_profile_with_legacy(
    engine: &MemoryEngine,
    coord: &Coord,
    profile: Profile,
    msg: Value,
    principal: Option<&str>,
    vault: Option<&Path>,
    legacy: Option<&dyn mrtr::LegacyElicit>,
) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method")?.as_str()?.to_string();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    // Modern (2026-07-28 and later) requests declare their protocol version on
    // every request instead of handshaking. An unknown revision is a hard
    // error carrying the list we do speak: the spec's whole point is that the
    // client retries with a mutually supported version rather than silently
    // living with a downgrade. Absent `_meta` on stdio is the current revision
    // (the in-process dispatcher and stdio probes declare it explicitly via
    // `server/discover` first); the HTTP binding additionally requires the
    // named version header on every request except `server/discover`.
    if let Some(requested) = params
        .get("_meta")
        .and_then(|meta| meta.get(META_PROTOCOL_VERSION))
        .and_then(Value::as_str)
        && !MODERN_PROTOCOL_VERSIONS.contains(&requested)
    {
        let id = id?;
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": ERR_UNSUPPORTED_PROTOCOL_VERSION,
                "message": "Unsupported protocol version",
                "data": {
                    "supported": MODERN_PROTOCOL_VERSIONS,
                    "requested": requested,
                },
            },
        }));
    }

    let response = match method.as_str() {
        // The spec's liveness utility. Without this arm a host that pings us — which is exactly
        // what a host does before deciding whether to keep a server in a session — received
        // `-32601 method not found`, i.e. "this is not an MCP server". It is a request/response
        // no-op, and the only correct answer is an empty result.
        "ping" => Ok(json!({})),
        // REQUIRED by the 2026-07-28 revision: the one RPC every server must
        // implement, advertising the revisions it speaks, its capabilities and
        // its identity. Modern clients learn the named version
        // (`2026-07-28`) here and then declare it in `_meta` (stdio) or
        // `MCP-Protocol-Version` (HTTP) on every later request. Callable
        // without a version declaration because it is how a client learns
        // which version to declare. Legacy lifecycle negotiation is supported
        // separately by the stdio adapter for older MCP hosts.
        "server/discover" => {
            // The stateless revision has no `initialize`, so `clientInfo` on
            // the discover probe is the only identity a modern host supplies.
            // Record it before any tool is callable; the ledger's "which
            // coding agent called memnoth?" question must include these hosts.
            if let Some((name, version)) = discover_client_info(&params) {
                activity::set_client(&name, &version);
            }
            // The stateless first connect (this revision has no `initialize`):
            // same background first index as the legacy handshake, guarded to
            // once per workspace per process inside `maybe_autoindex`.
            crate::kg_index::maybe_autoindex(vault);
            // `supportedVersions` is the spec field name; `protocolVersions`
            // is kept as an alias with the same list for older parsers.
            // `cacheable` adds the required `ttlMs`/`cacheScope` hints.
            Ok(cacheable(
                json!({
                    "supportedVersions": supported_protocol_versions(),
                    "protocolVersions": supported_protocol_versions(),
                    "capabilities": server_capabilities(),
                    "serverInfo": server_info(),
                    // Agent playbook: MCP clients surface this in the system
                    // prompt, steering the agent to explore-first behavior
                    // before it sees individual tool descriptions.
                    "instructions": server_instructions(profile),
                }),
                cache_ttl(CacheKind::Definitions),
            ))
        }
        "tools/list" => {
            let tools = crate::web::advertised_tools(profile);
            match pin_gate::gate_advertised(&tools) {
                Err(error) => Err(error),
                Ok(Some(decision)) if !decision.is_allowed() => {
                    Err(pin_gate::refuse_error(&decision))
                }
                Ok(gate) => {
                    let mut result = json!({ "tools": tools });
                    if let Some(decision) = &gate {
                        pin_gate::stamp_gate(&mut result, decision);
                    }
                    Ok(cacheable(result, cache_ttl(CacheKind::Definitions)))
                }
            }
        }
        "tools/call" => {
            memnoth_mcp_auth::metrics::record_tool_call();
            // Whether this tool promised a typed result, read from the request
            // rather than from what came back: the promise and the payload are
            // then two independent facts, and only their agreement is checked.
            let typed = params
                .get("name")
                .and_then(Value::as_str)
                .map(declares_output_schema)
                .unwrap_or(false);
            // Progress for **every** tool, emitted from one place instead of per tool. The tools
            // that need it most are the bulk ones (`kg_index`, `mem_ingest`), whose failure mode is
            // a host that cannot tell a thirty-second ingest from a hang — and a per-tool hook is a
            // hook the next bulk tool will not have.
            //
            // A start/finish pair is deliberately the minimum that is *true* here: this server
            // knows when a call begins and when it ends, and does not invent a percentage it has no
            // way to know. A fabricated `progress: 0.5` would be a lie the client renders.
            let token = progress_token(&params);
            if let Some(token) = token.as_ref() {
                enqueue_notification(progress_notification(token, 0.0, "started"));
            }
            // Measured here, at the one place every tool call passes through, so a host can
            // show what the call cost without asking a second question.
            let started = std::time::Instant::now();
            let tool_name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let outcome =
                match tools_call(engine, coord, profile, &params, principal, vault, legacy) {
                    // `input_required` is an *interim* result, not a tool result: the
                    // client gathers the answers and retries the same call. Wrapping
                    // it in `content` would hide the prompt from every host that
                    // looks for `resultType`, which is every host that implemented
                    // MRTR (SEP-2322). A `resultType: "task"` handle is likewise an
                    // *interim* result in place of the tool result, not a payload to
                    // serialize into `content` — the extension mandates the flat
                    // `CreateTaskResult`.
                    Ok(result)
                        if result["resultType"].as_str() == Some(mrtr::INPUT_REQUIRED)
                            || result["resultType"].as_str() == Some(tasks::TASK_RESULT_TYPE) =>
                    {
                        Ok(result)
                    }
                    Ok(result) => {
                        let receipt = memnoth_capability::Receipt::measured(
                            params
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown"),
                            profile.name(),
                            // A tool answer is not the definition list: no cache class is claimed
                            // here, because the server has none to claim on the tool's behalf.
                            memnoth_capability::CacheClass::NoStore,
                            result.to_string().len() as u64,
                            started,
                        );
                        Ok(with_receipt(call_tool_result(result, typed), receipt))
                    }
                    Err(e) => Ok(json!({
                        "content": [{"type": "text", "text": e.to_string()}],
                        "isError": true,
                    })),
                };
            // Not every response is a *completion*. An `input_required` result is waiting for the
            // client to answer a question and a `resultType: "task"` handle means the work is still
            // running elsewhere — announcing either as "finished" would tell the host the opposite
            // of what is true, and a progress message is the part of a protocol a UI renders
            // without checking. So the announcement is tied to the result type, not to the fact
            // that a response was produced.
            if let Some(token) = token.as_ref() {
                let interim = outcome
                    .as_ref()
                    .ok()
                    .and_then(|result| result["resultType"].as_str())
                    .map(|kind| kind == mrtr::INPUT_REQUIRED || kind == tasks::TASK_RESULT_TYPE)
                    .unwrap_or(false);
                if !interim {
                    enqueue_notification(progress_notification(token, 1.0, "finished"));
                }
            }
            // `/stats` reads this ledger from another process. A typed error inside a
            // successful JSON-RPC envelope is still a failed call for the person reading
            // the page, so `isError` decides the flag.
            let ok = outcome
                .as_ref()
                .map(|result| result["isError"].as_bool() != Some(true))
                .unwrap_or(false);
            activity::record(&tool_name, started, ok);
            // Captured before the receipt append below, so the journal latency
            // measures the handler rather than receipt I/O.
            let latency_ms = started.elapsed().as_millis() as u64;
            let mut journal_receipt = None;
            let mut journal_error = None;
            if let Ok(result) = &outcome {
                journal_receipt = call_receipt::emit_best_effort(
                    vault,
                    principal,
                    &tool_name,
                    params.get("arguments"),
                    result,
                    ok,
                    started,
                );
                if !ok {
                    journal_error = activity::journal_error_text(Some(result), None);
                }
            } else if !ok {
                journal_error = activity::journal_error_text(outcome.as_ref().err(), None);
            }
            activity::record_journal(
                &tool_name,
                params.get("arguments"),
                ok,
                latency_ms,
                journal_receipt,
                journal_error.as_deref(),
            );
            outcome
        }
        "prompts/list" => Ok(cacheable(
            json!({ "prompts": prompt_definitions(profile) }),
            cache_ttl(CacheKind::Definitions),
        )),
        "prompts/get" => prompts_get(&params, profile),
        // Autocompletion for prompt arguments and resource templates (spec
        // `server/utilities/completion`), declared in the capabilities above.
        "completion/complete" => completions_complete(engine, coord, profile, &params),
        "resources/list" => {
            // Whether this server serves an indexed workspace decides both the
            // list's contents and its lifetime, so the ledger is read once. A
            // single index-derived entry makes the whole list a derived answer:
            // it may only be reused at the pace of its shortest-lived member.
            let ledger = workspace_root_for_vault(vault)
                .and_then(|root| workspace_freshness(&root, LEDGER_MAX_CHECKS));
            match page_cursor(&params) {
                Err(error) => Err(error),
                Ok(cursor) => {
                    let (resources, next) = resource_list(engine, coord, ledger.is_some(), cursor);
                    let mut result = json!({ "resources": resources });
                    if let Some(next) = next {
                        result["nextCursor"] = json!(next);
                    }
                    Ok(cacheable(
                        result,
                        match ledger {
                            Some(freshness) => {
                                cache_ttl(freshness.kind).min(cache_ttl(CacheKind::Vault))
                            }
                            None => cache_ttl(CacheKind::Vault),
                        },
                    ))
                }
            }
        }
        "resources/templates/list" => Ok(cacheable(
            json!({ "resourceTemplates": resource_templates::all() }),
            cache_ttl(CacheKind::Definitions),
        )),
        "resources/read" => resources_read(engine, coord, profile, &params, vault)
            .map(|(read, ttl)| cacheable(read, ttl)),
        // Tasks extension (`io.modelcontextprotocol/tasks`). Clients poll with
        // `tasks/get`; we never push `notifications/tasks`, which the extension
        // makes optional and gates behind `subscriptions/listen`.
        "tasks/get" => tasks_get(&params),
        "tasks/update" => tasks_update(&params),
        "tasks/cancel" => tasks_cancel(&params),
        m if m.starts_with("notifications/") => return None,
        other => Err(json!({"code": -32601, "message": format!("method not found: {other}")})),
    };

    let id = id?;
    Some(match response {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": complete_result(result)}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
    })
}
/// The human half of a `kg_index` progress update: what is running and how far.
fn kg_index_progress_message(progress: &IndexProgress, fraction: f64) -> String {
    let phase = match progress.phase {
        IndexPhase::Discovering => "scanning",
        IndexPhase::Parsing => "parsing",
        IndexPhase::Extracting => "parsing",
        IndexPhase::Relations => "resolving calls",
        IndexPhase::Resolving => "resolving calls",
        IndexPhase::Publishing => "writing the graph",
        IndexPhase::Embedding => "embedding symbols",
        IndexPhase::Complete => "finishing",
    };
    let seconds = progress.elapsed_ms as f64 / 1000.0;
    if matches!(progress.phase, IndexPhase::Discovering) {
        return format!(
            "{phase} · {} files to check · {seconds:.0}s",
            progress.files_total
        );
    }
    if matches!(progress.phase, IndexPhase::Embedding) {
        return format!(
            "{phase} · {}% · {}/{} symbols · {seconds:.0}s",
            (fraction * 100.0).round(),
            progress.symbols_embedded,
            progress.symbols_to_embed,
        );
    }
    format!(
        "{phase} · {}% · {}/{} files · {} symbols · {seconds:.0}s",
        (fraction * 100.0).round(),
        progress.files_processed,
        progress.files_total,
        progress.symbols_extracted,
    )
}
/// Forward one file-walk tick into the armed `mem_ingest` sink, if any.
fn report_mem_ingest_progress(seen: u64, rel: &str) {
    MEM_INGEST_SINK.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut()
            && let Some(sink) = slot.as_mut()
        {
            sink.report(seen, rel, false);
        }
    });
}
/// Forward one engine snapshot into the armed sink, if any.
pub(crate) fn report_kg_index_progress(progress: &IndexProgress) {
    KG_INDEX_SINK.with(|slot| {
        // A panicking or re-entrant callback must not poison the index run: the
        // worst case here is a missed progress update.
        if let Ok(mut slot) = slot.try_borrow_mut()
            && let Some(sink) = slot.as_mut()
        {
            sink.report(progress);
        }
    });
}
/// Off switch, matching the shape of the other opt-outs (`mrtr::enabled`,
/// `tasks::enabled`). Default is **on**: a memory server that does not remember
/// the text it was handed is the defect this exists to fix.
fn ingest_text_enabled() -> bool {
    !matches!(
        std::env::var("MEMNOTH_MCP_INGEST_TEXT").as_deref(),
        Ok("0") | Ok("off") | Ok("false") | Ok("no")
    )
}
fn is_text_document(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| TEXT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}
/// Split on character boundaries so a multi-byte character is never cut in half
/// (which would corrupt the stored text, not merely shorten it).
fn chunk_text(text: &str, size: usize, overlap: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= size {
        let only = text.trim();
        return if only.is_empty() {
            Vec::new()
        } else {
            vec![only.to_string()]
        };
    }
    let step = size.saturating_sub(overlap).max(1);
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < chars.len() {
        let end = (start + size).min(chars.len());
        let chunk: String = chars[start..end].iter().collect();
        let chunk = chunk.trim();
        if !chunk.is_empty() {
            out.push(chunk.to_string());
        }
        if end == chars.len() {
            break;
        }
        start += step;
    }
    out
}
/// Store document bodies as observations. Returns `(files, observations)`.
/// `provenance` is the filled attribution every stored chunk carries (see
/// `provenance_fill`): ingested text is attributed the same way a fact is.
fn store_document_text(
    root: &Path,
    engine: &MemoryEngine,
    provenance: &str,
) -> Result<(usize, usize)> {
    let now = memnoth_engine::now_ms();
    let mut files = 0usize;
    let mut stored = 0usize;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if root.is_file() {
        candidates.push(root.to_path_buf());
    } else {
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let entries = match std::fs::read_dir(&dir) {
                Ok(e) => e,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if path.is_dir() {
                    if !TEXT_SKIP_DIRS.contains(&name.as_str()) {
                        stack.push(path);
                    }
                } else {
                    candidates.push(path);
                }
            }
        }
    }
    for path in candidates {
        if !is_text_document(&path) {
            continue;
        }
        let meta = match path.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.len() > MAX_TEXT_FILE_BYTES {
            continue;
        }
        let body = match std::fs::read(&path) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let text = String::from_utf8_lossy(&body);
        let chunks = chunk_text(&text, TEXT_CHUNK_CHARS, TEXT_CHUNK_OVERLAP);
        // The file node `ingest_dir` already created, so prose lands on the
        // entity a host already sees for this document rather than beside it.
        // It is named by the canonical file entity name, not by a path relative
        // to the ingest root, so single files and folders share one entry.
        let rel = if root.is_file() {
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_else(|| path.to_string_lossy().to_string())
        } else {
            path.strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/")
        };
        let canonical = memnoth_ingest::file_entity_name(&path);
        let entity_id = match engine.find_entities_by_name(&canonical, now)?.first() {
            Some(e) => e.id,
            None => engine.add_entity(EntityKind::File, &canonical, 1.0, now)?,
        };
        let desired: Vec<String> = chunks
            .into_iter()
            .take(MAX_CHUNKS_PER_FILE)
            .enumerate()
            .map(|(idx, chunk)| format!("{rel}#{idx}: {chunk}"))
            .collect();
        let current: Vec<String> = engine
            .observations_for(entity_id, now)?
            .into_iter()
            .filter(|observation| observation.kind == "text" && observation.valid_to.is_none())
            .map(|observation| observation.content)
            .collect();
        if current != desired {
            engine.connection().execute(
                "UPDATE observations SET valid_to = ?1
                 WHERE entity_id = ?2 AND kind = 'text' AND valid_to IS NULL",
                params![now, entity_id],
            )?;
            for content in &desired {
                engine.ingest_observation_attributed(
                    entity_id,
                    content,
                    "text",
                    0.9,
                    now,
                    provenance,
                    Some(now),
                )?;
                stored += 1;
            }
        }
        files += 1;
    }
    Ok((files, stored))
}
/// Every searchable term in a text, in order, deduplicated — **uncapped**.
///
/// Split out from [`content_tokens`] so that document text and query text are
/// tokenized by one function. They were about to diverge: a query is capped at
/// `RELAX_MAX_TOKENS` because each token costs two bounded index queries, but a
/// *document* being mined for expansion terms must not be capped, and two copies of
/// "split, lowercase, drop stopwords, drop unlexable" is two chances to disagree
/// about what a term is.
fn text_terms(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(|t| t.to_lowercase())
        .filter(|t| !STOPWORDS.contains(&t.as_str()))
        // W4.4 — a token the index cannot lexeme is not a token. FTS5 drops a term
        // it cannot tokenize, so searching one costs a query and can contribute
        // nothing; dropping it here keeps the fusion's arithmetic about the terms
        // that actually exist in the index. `sanitize_fts_query` is the same
        // function the engine uses to decide what a query term *is*, so this filter
        // cannot drift from the index's own answer.
        .filter(|t| !MemoryEngine::sanitize_fts_query(t).is_empty())
        .collect();
    out.dedup();
    out
}
/// The served workspace in display form (see [`normalize_path_str`]), or an
/// empty string when no root can be derived — callers omit the field then.
pub(crate) fn served_workspace_display(vault: Option<&Path>) -> String {
    served_workspace_root(vault)
        .map(|root| crate::kg_tools::display_path(&root))
        .unwrap_or_default()
}
/// The provenance JSON the vault stores on an observation, in the shape
/// `provenance_of` reads (`user` → author, `source`, plus `agent`/`commit`
/// carried alongside). A missing author is omitted, never stored as the
/// placeholder `"unknown"` tenancy would mistake for a name.
fn provenance_json(author: Option<&str>, source: &str, commit: Option<&str>) -> String {
    let mut provenance = json!({
        "agent": handshake_client_name().unwrap_or_else(|| "mcp".to_string()),
        "source": source,
    });
    if let Some(author) = author {
        provenance["user"] = json!(author);
    }
    if let Some(commit) = commit {
        provenance["commit"] = json!(commit);
    }
    provenance.to_string()
}
/// One indexed codebase's status row for `memnoth_status`: counts from the CLI
/// graph's own status core (`CliGraph::status_with_checks`), stale total and
/// up to ten stale names combined from its changed/deleted/added examples.
fn codebase_status_entry(root: &Path) -> Option<Value> {
    let graph = crate::cli_graph::CliGraph::open(root)?;
    let status = graph.status_with_checks(64);
    let stale = &status["stale"];
    let stale_files: u64 = ["changed", "deleted", "added"]
        .iter()
        .map(|key| stale[key].as_u64().unwrap_or(0))
        .sum();
    let mut stale_names: Vec<Value> = Vec::new();
    for key in ["changed_examples", "deleted_examples", "added_examples"] {
        if let Some(names) = stale[key].as_array() {
            stale_names.extend(names.iter().cloned());
        }
    }
    stale_names.truncate(10);
    Some(json!({
        "name": root.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
        "path": crate::kg_tools::display_path(root),
        "workspace": crate::kg_tools::display_path(root),
        "files": status["files"].clone(),
        "files_indexed": status["files"].clone(),
        "symbols": status["symbols"].clone(),
        "references": status["references"].clone(),
        "indexed_at_ms": status["indexed_at_ms"].clone(),
        "stale_files": stale_files,
        "stale_names": stale_names,
        "stale_truncated": stale["truncated"].clone(),
    }))
}
/// The `memnoth_status` composite. Every section degrades on its own: a
/// missing graph, vault or census becomes explicit zeros/absent markers in
/// `section_errors`, never an error for the whole call.
fn memnoth_status(engine: &MemoryEngine, vault: Option<&Path>, profile: Profile) -> Value {
    let mut section_errors: serde_json::Map<String, Value> = serde_json::Map::new();
    let root = served_workspace_root(vault);
    let codebases = served_codebases(root.as_deref());
    let stale_total: u64 = codebases
        .iter()
        .map(|entry| entry["stale_files"].as_u64().unwrap_or(0))
        .sum();
    let mut stale_names: Vec<Value> = Vec::new();
    for entry in &codebases {
        if let Some(names) = entry["stale_names"].as_array() {
            stale_names.extend(names.iter().cloned());
        }
    }
    stale_names.truncate(10);

    let vault_counts = match engine.stats() {
        Ok(stats) => serde_json::to_value(stats).unwrap_or_else(|_| json!({})),
        Err(error) => {
            section_errors.insert("vault_counts".to_string(), json!(error.to_string()));
            json!({
                "entities_current": 0, "entities_total": 0,
                "relations_current": 0, "relations_total": 0,
                "observations_total": 0,
            })
        }
    };

    let (total_facts, unattributed_facts) = match unattributed_census(engine) {
        Ok(pair) => pair,
        Err(error) => {
            section_errors.insert("unattributed".to_string(), json!(error.to_string()));
            (0, 0)
        }
    };
    let unattributed_percent = if total_facts > 0 {
        (unattributed_facts as f64 * 1000.0 / total_facts as f64).round() / 10.0
    } else {
        0.0
    };

    let duplicates_count = match mem_duplicates(engine, 200, 2, false) {
        Ok(groups) => {
            groups["counts"]["entity_groups"].as_u64().unwrap_or(0)
                + groups["counts"]["fact_groups"].as_u64().unwrap_or(0)
        }
        Err(error) => {
            section_errors.insert("duplicates".to_string(), json!(error.to_string()));
            0
        }
    };

    let contradictions_count = match memnoth_engine::vault_contradictions_all(engine) {
        Ok(report) => report["count"].as_u64().unwrap_or(0),
        Err(error) => {
            section_errors.insert("contradictions".to_string(), json!(error.to_string()));
            0
        }
    };

    let mut out = json!({
        "workspace": root
            .as_ref()
            .map(|path| crate::kg_tools::display_path(path)),
        "vault_path": vault.map(|path| normalize_path_str(&path.display().to_string())),
        "vault_present": vault.is_some(),
        "profile": profile_name(profile),
        "advertised_tool_count": visible_tools(profile).len(),
        "codebases": codebases,
        "codebase_count": codebases.len(),
        "stale_files": stale_total,
        "stale_names": stale_names,
        "vault_counts": vault_counts,
        "total_facts": total_facts,
        "unattributed_facts": unattributed_facts,
        "unattributed_percent": unattributed_percent,
        "unattributed": {
            "facts": unattributed_facts,
            "total_facts": total_facts,
            "percent": unattributed_percent,
        },
        "duplicates_count": duplicates_count,
        "contradictions_count": contradictions_count,
    });
    if !section_errors.is_empty() {
        out["section_errors"] = Value::Object(section_errors);
    }
    out
}
fn db_parent_display(_args: &Value) -> String {
    std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}
fn json_resource(uri: String, name: &str, description: &str) -> Value {
    json!({
        "uri": uri,
        "name": name,
        "description": description,
        "mimeType": "application/json",
    })
}
fn to_json<T: serde::Serialize>(value: anyhow::Result<T>) -> std::result::Result<Value, Value> {
    let inner = value.map_err(|e| resource_not_found(e.to_string()))?;
    serde_json::to_value(inner).map_err(|e| resource_not_found(e.to_string()))
}
/// `mem://index/status` — the parse ledger, plus the cache hint the ledger
/// itself justifies.
///
/// A read that cannot be answered is an *error*, never a fabricated "fresh":
/// "no index for this workspace" and "the index is current" are different
/// facts, and a host cannot tell them apart if both look like 0 stale files.
fn read_index_status(vault: Option<&Path>) -> std::result::Result<(Value, i64), Value> {
    let root = workspace_root_for_vault(vault).ok_or_else(|| {
        resource_not_found(
            "this server is not serving a workspace vault, so it has no index to report".into(),
        )
    })?;
    let freshness = workspace_freshness(&root, LEDGER_MAX_CHECKS).ok_or_else(|| {
        resource_not_found(format!(
            "no code graph at {} — run kg_index for this workspace first",
            root.join(".memnoth/kg.db").display()
        ))
    })?;
    let report =
        serde_json::to_value(&freshness.report).map_err(|e| resource_not_found(e.to_string()))?;
    Ok((report, cache_ttl(freshness.kind)))
}
/// `kg_status` output schema: graph health and staleness.
fn kg_status_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "workspace": {"type": "string"},
            "files_indexed": {"type": "integer"},
            "symbols": {"type": "integer"},
            "references": {"type": "integer"},
            "stale_files": {"type": "integer"},
            "truncated": {"type": "boolean"},
            "wrong_root": {"type": "boolean"},
            "precision": {"type": "string", "enum": ["lexical", "tree-sitter", "lsp"]},
            "repos": {"type": "array"},
            "repo_count": {"type": "integer"},
            "scan_capped": {"type": "boolean"},
        }),
        &[
            "supported",
            "workspace",
            "files_indexed",
            "symbols",
            "references",
            "stale_files",
            "precision",
        ],
    )
}
