fn prompt_definitions(profile: Profile) -> Vec<Value> {
    let read_only = prompt_read_only();
    vec![
        json!({
            "name": "recall",
            "description": "Walk through recalling a topic from the memory vault with mem_search and mem_find_facts",
            "arguments": [
                {"name": "topic", "description": "Subject to recall from the vault", "required": true}
            ],
        }),
        json!({
            "name": "ingest",
            "description": "Ingest a directory into the vault and summarize what was learned",
            "arguments": [
                {"name": "path", "description": "Directory to ingest", "required": true}
            ],
        }),
        json!({
            "name": "handoff",
            "description": "Compose a session handoff for the next agent from coordination-room state",
            "arguments": [],
        }),
        json!({
            "name": "skill",
            "description": "Load a registry skill by name (skills-as-commands over MCP: the /<skill> equivalent for hosts without slash commands)",
            "arguments": [
                {"name": "name", "description": "Skill name as shown in the skills registry", "required": true}
            ],
        }),
        json!({
            "name": "context_package",
            "description": "Assemble a bounded, provenance-stamped context package for a task",
            "arguments": [
                {"name": "task", "description": "The task the package must support", "required": true}
            ],
        }),
        json!({
            "name": "decision_review",
            "description": "Review living decisions and contradictions before accepting or superseding one",
            "arguments": [
                {"name": "subject", "description": "Subject or entity to review", "required": true}
            ],
        }),
        json!({
            "name": "maintenance",
            "description": "Propose low-risk context maintenance as tasks, never apply it silently",
            "arguments": [
                {"name": "scope", "description": "Area to inspect for stale or contradictory context", "required": true}
            ],
        }),
    ]
    .into_iter()
    .filter(|prompt| {
        prompt
            .get("name")
            .and_then(Value::as_str)
            .is_none_or(|name| prompt_available(name, profile, read_only))
    })
    .collect()
}
/// One page of the resource list, plus the cursor for the next page.
///
/// Entities are the only unbounded part of this list, so they are the only part
/// paginated — and the cursor is the **last id emitted**, which is stable
/// because `entities_current` orders by id. The header entries (the three static
/// resources, and the index resource when this server has one) appear on the
/// first page only: repeating them on every page would inflate the inventory a
/// host is trying to enumerate.
fn resource_list(
    engine: &MemoryEngine,
    _coord: &Coord,
    has_index: bool,
    cursor: Option<i64>,
) -> (Vec<Value>, Option<String>) {
    let mut out = Vec::new();
    if cursor.is_none() {
        out.push(json_resource(
            "mem://stats".into(),
            "Vault statistics",
            "Entity/relation/observation counters for this vault",
        ));
        out.push(json_resource(
            "mem://tasks".into(),
            "Task board",
            "All shared tasks with status and claimant",
        ));
        out.push(json_resource(
            "mem://room".into(),
            "Coordination room",
            "Active sessions and their held path claims",
        ));
        out.push(json_resource(
            "memnoth://guide".into(),
            "Agent guide",
            "Task recipes: concept→mem_search→vault_history, code→kg_search→kg_explore, trust→memnoth_status, write→mem_add_fact with source/author, freshness→memnoth_status stale names",
        ));
    }
    let mut next = None;
    if let Ok(entities) = engine.entities_current() {
        // One extra row is read purely to learn whether another page exists,
        // so `nextCursor` is never a guess.
        let page: Vec<_> = entities
            .into_iter()
            .filter(|entity| cursor.is_none_or(|last| entity.id > last))
            .take(ENTITY_LIST_CAP + 1)
            .collect();
        let has_more = page.len() > ENTITY_LIST_CAP;
        let mut last_id = None;
        for entity in page.iter().take(ENTITY_LIST_CAP) {
            last_id = Some(entity.id);
            out.push(json_resource(
                format!("mem://entity/{}", entity.id),
                &entity.name,
                "Entity page: facts and outgoing relations",
            ));
        }
        if has_more {
            next = last_id.map(|id| id.to_string());
        }
    }
    // Listed only when a code graph actually exists behind this vault: a
    // freshness resource for an index that was never built would be a lie with
    // a URI, and worse than the `kg_status` tool it mirrors — a host can read a
    // resource without deciding to call anything.
    if has_index && cursor.is_none() {
        out.push(json_resource(
            "mem://index/status".into(),
            "Index freshness",
            "The parse ledger for this workspace: generation, stale file count and coverage — how much of the code graph is out of date right now",
        ));
    }
    (out, next)
}
/// Read a resource, returning the payload **and its cache hint** — a pair rather
/// than a value because this is the one read whose hint is derived: the vault
/// documents are always 0 ms, while the index ledger answers with its own
/// freshness and says so in the same breath as the data.
fn resources_read(
    engine: &MemoryEngine,
    coord: &Coord,
    params: &Value,
    vault: Option<&Path>,
) -> std::result::Result<(Value, i64), Value> {
    let uri = params
        .get("uri")
        .and_then(Value::as_str)
        .ok_or_else(|| json!({"code": -32602, "message": "missing resource uri"}))?;
    // The guide is markdown, not a JSON document: it is the one resource
    // whose text is authored prose, so it bypasses the pretty-printed JSON
    // body every vault-derived resource goes through.
    if uri == "memnoth://guide" {
        return Ok((
            json!({
                "contents": [{"uri": uri, "mimeType": "text/markdown", "text": GUIDE_MARKDOWN}],
            }),
            READ_CACHE_TTL_MS,
        ));
    }
    let (body, ttl) = match uri {
        "mem://stats" => (to_json(engine.stats())?, READ_CACHE_TTL_MS),
        "mem://tasks" => (to_json(coord.task_list())?, READ_CACHE_TTL_MS),
        "mem://room" => (to_json(coord.status())?, READ_CACHE_TTL_MS),
        rest if rest.starts_with("mem://entity/") => {
            (read_entity_resource(engine, rest)?, READ_CACHE_TTL_MS)
        }
        rest if rest.starts_with("mem://related/") => {
            (read_related_resource(engine, rest)?, READ_CACHE_TTL_MS)
        }
        "mem://index/status" => read_index_status(vault)?,
        rest if rest.starts_with("kg://symbol/") => symbol_resource::read(rest, vault)?,
        other => {
            return Err(
                json!({"code": -32602, "message": format!("unknown resource uri: {other}")}),
            );
        }
    };
    let text =
        serde_json::to_string_pretty(&body).map_err(|e| resource_not_found(e.to_string()))?;
    Ok((
        json!({
            "contents": [{"uri": uri, "mimeType": "application/json", "text": text}],
        }),
        ttl,
    ))
}
fn read_entity_resource(engine: &MemoryEngine, uri: &str) -> std::result::Result<Value, Value> {
    let id: i64 = uri["mem://entity/".len()..].trim().parse().map_err(
        |_| json!({"code": -32602, "message": format!("invalid entity id in uri: {uri}")}),
    )?;
    let now = memnoth_engine::now_ms();
    let entity = engine
        .entity_at(id, now)
        .map_err(|e| resource_not_found(e.to_string()))?
        .ok_or_else(|| resource_not_found(format!("entity not found: {id}")))?;
    let observations = engine
        .observations_for(id, now)
        .map_err(|e| resource_not_found(e.to_string()))?;
    let outgoing = engine
        .outgoing_relations(id, now)
        .map_err(|e| resource_not_found(e.to_string()))?;
    Ok(json!({
        "entity": entity,
        "observations": observations,
        "outgoing_relations": outgoing,
    }))
}
fn read_related_resource(engine: &MemoryEngine, uri: &str) -> std::result::Result<Value, Value> {
    let suffix = &uri["mem://related/".len()..];
    let (id_part, query) = match suffix.split_once('?') {
        Some((id, query)) => (id, Some(query)),
        None => (suffix, None),
    };
    let id: i64 = id_part.parse().map_err(
        |_| json!({"code": -32602, "message": format!("invalid entity id in uri: {uri}")}),
    )?;
    let hops = match query {
        None => 1usize,
        Some(query) => {
            let raw = query
                .split('&')
                .filter_map(|kv| kv.strip_prefix("hops="))
                .next()
                .ok_or_else(|| json!({"code": -32602, "message": format!("unsupported query in uri: {query}")}))?;
            raw.parse::<usize>().map(|h| h.clamp(1, 3)).map_err(
                |_| json!({"code": -32602, "message": format!("invalid hops value: {raw}")}),
            )?
        }
    };
    let now = memnoth_engine::now_ms();
    engine
        .entity_at(id, now)
        .map_err(|e| resource_not_found(e.to_string()))?
        .ok_or_else(|| resource_not_found(format!("entity not found: {id}")))?;
    let mut edges = engine
        .expand_frontier(&[id], now)
        .map_err(|e| resource_not_found(e.to_string()))?;
    for _ in 1..hops {
        let frontier: Vec<i64> = edges.iter().map(|r| r.target_id).collect();
        if frontier.is_empty() {
            break;
        }
        edges.extend(
            engine
                .expand_frontier(&frontier, now)
                .map_err(|e| resource_not_found(e.to_string()))?,
        );
    }
    Ok(json!({"edges": edges}))
}
fn coord_task_create_schema() -> Value {
    output_object(
        json!({
            "task_id": {"type": "string", "description": "Board task id, usable as depends_on or coord_task_claim"},
        }),
        &["task_id"],
    )
}
/// `kg_search` output schema: symbol search hits.
fn kg_search_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "query": {"type": "string"},
            "hits": {"type": "array"},
            "precision": {"type": "string", "enum": ["lexical", "tree-sitter", "lsp"]},
            "instead": {"type": "string"},
            "reason": {"type": "string"},
            "tool": {"type": "string"},
            "workspace": {"type": "string"},
        }),
        &["supported", "query", "hits", "precision"],
    )
}
/// Like [`output_object`], but the payload may carry fields this server does
/// not pin. A tool whose answer grows a field per feature (staleness stamps,
/// provenance) still gets a typed core, and an engine change stays out of the
/// protocol.
fn open_object(properties: Value, required: &[&str]) -> Value {
    let mut schema = output_object(properties, required);
    schema["additionalProperties"] = json!(true);
    schema
}
