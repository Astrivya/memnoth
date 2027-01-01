/// `completion/complete` — autocompletion for prompt arguments and resource
/// templates.
///
/// Two things make this worth more than the spec text suggests. First, **no
/// server in this category answers it at all** (checked across every rival
/// checkout in `research/`), so a host that offers argument completion has no
/// other memory server to fall back on. Second, the spec's security section
/// applies with force: a completion list is a *read* of the vault, so every
/// source here is gated by the same profile that gates the equivalent tool. It
/// must not become a side channel that spells out data the caller cannot
/// otherwise read.
fn completions_complete(
    engine: &MemoryEngine,
    _coord: &Coord,
    profile: Profile,
    params: &Value,
) -> std::result::Result<Value, Value> {
    let argument = params
        .get("argument")
        .ok_or_else(|| invalid_params("missing argument"))?;
    let name = argument
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_params("missing argument.name"))?;
    let typed = argument.get("value").and_then(Value::as_str).unwrap_or("");
    let reference = params
        .get("ref")
        .ok_or_else(|| invalid_params("missing ref"))?;

    let candidates = match reference.get("type").and_then(Value::as_str) {
        // A URI template: the argument is one of its variables, and both of ours
        // place an entity, so the vocabulary is the vault's entity names.
        Some("ref/resource") => {
            let uri = reference
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default();
            match (uri, name) {
                ("mem://entity/{id}", "id") | ("mem://related/{id}?hops=n", "id") => {
                    entity_names(engine, profile)
                }
                ("mem://entity/{id}" | "mem://related/{id}?hops=n", other) => {
                    return Err(invalid_params(format!(
                        "template '{uri}' has no argument '{other}'"
                    )));
                }
                (other, _) => {
                    return Err(invalid_params(format!(
                        "unknown resource template: {other}"
                    )));
                }
            }
        }
        Some("ref/prompt") => {
            let prompt = reference
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            prompt_argument_values(engine, profile, prompt, name)?
        }
        other => {
            return Err(invalid_params(format!(
                "unknown completion reference type: {}",
                other.unwrap_or("<missing>")
            )));
        }
    };
    Ok(rank_completions(candidates, typed))
}
/// The result shape the spec defines: values, the **full** match count, and
/// whether more exist. `total` cannot be the number returned — a host has to be
/// able to tell "3 matches" from "3 of 900", which is what `hasMore` reports.
fn rank_completions(candidates: Vec<String>, typed: &str) -> Value {
    let needle = typed.trim().to_lowercase();
    let mut unique = candidates;
    unique.sort();
    unique.dedup();
    let mut prefix = Vec::new();
    let mut contains = Vec::new();
    for candidate in unique {
        let lower = candidate.to_lowercase();
        if lower.starts_with(&needle) {
            prefix.push(candidate);
        } else if !needle.is_empty() && lower.contains(&needle) {
            contains.push(candidate);
        }
    }
    let total = prefix.len() + contains.len();
    let mut values = prefix;
    values.extend(contains);
    let has_more = total > values.len().min(COMPLETION_MAX_VALUES);
    values.truncate(COMPLETION_MAX_VALUES);
    json!({"completion": {"values": values, "total": total, "hasMore": has_more}})
}
/// Entity names the caller may see, in a stable order.
fn entity_names(engine: &MemoryEngine, profile: Profile) -> Vec<String> {
    if !profile.allows("mem_search") {
        return Vec::new();
    }
    engine
        .entities_current()
        .map(|entities| entities.into_iter().map(|e| e.name).collect())
        .unwrap_or_default()
}
/// The values a prompt's argument can hold, from real state — never a static
/// list, which would teach a host a vocabulary this server does not have.
///
/// An argument we do not know is `-32602` (the spec's rule for an invalid prompt
/// name or missing argument), not an empty suggestion.
fn prompt_argument_values(
    engine: &MemoryEngine,
    profile: Profile,
    prompt: &str,
    argument: &str,
) -> std::result::Result<Vec<String>, Value> {
    match (prompt, argument) {
        // `recall.topic` is a thing in the vault, so the vault is the dictionary.
        ("recall", "topic") => Ok(entity_names(engine, profile)),
        // `skill.name` must name a skill that exists: the prompt itself instructs
        // the agent never to invent one, so the suggestions come from the same
        // directory that prompt tells it to read.
        ("skill", "name") => Ok(skill_names(profile)),
        // `ingest.path` is a directory on this machine.
        ("ingest", "path") => Ok(directory_names(profile)),
        (known, other) => Err(invalid_params(format!(
            "prompt '{known}' has no argument '{other}'"
        ))),
    }
}
/// Skill names from the registry the `skill` prompt points at.
fn skill_names(profile: Profile) -> Vec<String> {
    if !profile.allows("fs_list") {
        return Vec::new();
    }
    let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return Vec::new();
    };
    directory_names_in(std::path::Path::new(&home).join(".memnoth").join("skills"))
}
/// Directory names under the working directory: what `ingest` can be pointed at.
fn directory_names(profile: Profile) -> Vec<String> {
    if !profile.allows("fs_list") {
        return Vec::new();
    }
    let Ok(cwd) = std::env::current_dir() else {
        return Vec::new();
    };
    directory_names_in(cwd)
}
/// Directory names in one directory, sorted. Deliberately **not** recursive and
/// dot-directories are skipped: a completion is a menu, not a filesystem walk a
/// caller never asked for.
fn directory_names_in(dir: std::path::PathBuf) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}
/// The `cursor` a host sent, if any.
///
/// A malformed cursor is invalid params, not a silent restart from the
/// beginning: a host that paginates would otherwise loop over page one forever
/// and never notice that it is doing so.
fn page_cursor(params: &Value) -> std::result::Result<Option<i64>, Value> {
    match params.get("cursor").and_then(Value::as_str) {
        Some(raw) => raw
            .parse::<i64>()
            .map(Some)
            .map_err(|_| invalid_params(format!("invalid cursor: {raw}"))),
        None => Ok(None),
    }
}
/// Resource errors are `Invalid Params`. The 2026-07-28 revision changed this
/// from the removed `-32002` to `-32602` to align with JSON-RPC, and the rest of
/// this file's resource errors already used `-32602` — so this helper was the
/// last `-32002` in the process.
pub(crate) fn resource_not_found(what: String) -> Value {
    json!({"code": -32602, "message": what})
}
/// Does this tool promise a typed result? (see [`TYPED_OUTPUT_TOOLS`])
fn declares_output_schema(name: &str) -> bool {
    TYPED_OUTPUT_TOOLS.contains(&name)
}
/// A tool that declares its result shape.
///
/// A host reads `outputSchema` to decide whether our answers may be indexed as
/// data instead of prose — which is the whole reason the temporal quartet
/// returns objects rather than sentences.
fn typed_tool(
    name: &str,
    description: &str,
    args: &[Arg],
    annotations: Annotations,
    output_schema: Value,
) -> Value {
    let mut definition = tool(name, description, args, annotations);
    definition["outputSchema"] = output_schema;
    definition
}
/// The result envelope shape the typed tools share: a closed object.
///
/// Property internals are typed but deliberately not pinned field-by-field —
/// this promises the envelope a host depends on, not a frozen copy of every
/// engine column, which would make any engine change a protocol change.
fn output_object(properties: Value, required: &[&str]) -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}
/// `coord_join` → the one field every later `coord_*` call needs.
fn coord_join_schema() -> Value {
    output_object(
        json!({
            "session_id": {"type": "string", "description": "Pass to every other coord_* call"},
        }),
        &["session_id"],
    )
}
/// The acknowledgement envelope: heartbeat, leave. A typed `ok` is what lets a
/// host branch on the outcome instead of pattern-matching prose.
fn coord_ok_schema() -> Value {
    output_object(
        json!({
            "ok": {"type": "boolean", "description": "True when the call took effect"},
        }),
        &["ok"],
    )
}
/// `kg_impact` output schema: structured blast radius with precision label.
fn kg_impact_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "target": {"type": "string"},
            "precision": {"type": "string", "enum": ["lexical", "tree-sitter", "lsp"]},
            "counts": {
                "type": "object",
                "properties": {
                    "exact": {"type": "integer"},
                    "likely": {"type": "integer"},
                    "direct": {"type": "integer"},
                    "transitive": {"type": "integer"},
                },
                "required": ["exact", "likely", "direct", "transitive"],
            },
            "impacted": {"type": "array"},
            "risk": {"type": "object"},
            "instead": {"type": "string"},
            "reason": {"type": "string"},
            "tool": {"type": "string"},
        }),
        &["supported", "target", "precision", "counts"],
    )
}
/// `kg_def` output schema: symbol declaration with precision label.
fn kg_def_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "symbol": {"type": "string"},
            "resolved": {"type": "boolean"},
            "precision": {"type": "string", "enum": ["lexical", "tree-sitter", "lsp"]},
            "definitions": {"type": "array"},
            "instead": {"type": "string"},
            "reason": {"type": "string"},
            "tool": {"type": "string"},
        }),
        &["supported", "symbol", "resolved", "precision"],
    )
}
/// `kg_refs` output schema: symbol references with precision label.
fn kg_refs_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "symbol": {"type": "string"},
            "resolved": {"type": "boolean"},
            "precision": {"type": "string", "enum": ["lexical", "tree-sitter", "lsp"]},
            "references": {"type": "array"},
            "references_direct": {"type": "integer"},
            "instead": {"type": "string"},
            "reason": {"type": "string"},
            "tool": {"type": "string"},
        }),
        &["supported", "symbol", "resolved", "precision"],
    )
}
/// `kg_trace` output schema: one page of mentions plus the cursor for the next.
fn kg_trace_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "symbol": {"type": "string"},
            "resolved": {"type": "boolean"},
            "references": {"type": "array"},
            "next_cursor": {"type": "string"},
            "precision": {"type": "string"},
            "generation": {"type": "integer"},
            "direct": {"type": "array"},
            "transitive_symbols": {"type": "array"},
            "files_touched": {"type": "array"},
            "hubs": {"type": "array"},
        }),
        &["supported"],
    )
}
/// `kg_explore` output schema: definitions and the flow among them.
fn kg_explore_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "symbol": {"type": "string"},
            "resolved": {"type": "boolean"},
            "symbol_info": {"type": "object"},
            "callers": {"type": "array"},
            "callees": {"type": "array"},
            "precision": {"type": "string"},
            "stale_files": {"type": "integer"},
            "staleness_notice": {"type": "string"},
            "workspace": {"type": "string"},
            "fallbacks": {"type": "array"},
            "next_step": {"type": "string"},
        }),
        &["supported"],
    )
}
/// `kg_changes` output schema: the reachable surface of an uncommitted edit.
fn kg_changes_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "changed_files": {"type": "integer"},
            "affected_symbols": {"type": "integer"},
            "impact": {"type": "array"},
            "guidance": {"type": "string"},
        }),
        &["supported"],
    )
}
/// `kg_callees` output schema: what one declaration mentions in its own body,
/// or the reason this graph cannot say.
fn kg_callees_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "tool": {"type": "string"},
            "reason": {"type": "string"},
            "instead": {"type": "string"},
            "symbol": {"type": "string"},
            "resolved": {"type": "boolean"},
            "callees": {"type": "array"},
        }),
        &["supported"],
    )
}
/// `kg_dead` output schema: declarations no other file mentions.
fn kg_dead_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "dead_symbols": {"type": "array"},
        }),
        &["supported"],
    )
}
/// `kg_index` output schema: the counts a completed index reports.
///
/// Two producers answer this: the CLI (`memnoth kg index --json`) when one is
/// findable, and the bundled indexer otherwise. Their field sets overlap rather
/// than match, so this declares the union — every field either producer may
/// report, none of them required beyond the shared `supported`.
fn kg_index_schema() -> Value {
    open_object(
        json!({
            "supported": {"type": "boolean"},
            "indexed": {"type": "boolean"},
            "engine": {"type": "string"},
            "workspace": {"type": "string"},
            "codebases": {"type": "array"},
            "files_indexed": {"type": "integer"},
            "files": {"type": "integer"},
            "files_total": {"type": "integer"},
            "files_processed": {"type": "integer"},
            "symbols": {"type": "integer"},
            "symbols_extracted": {"type": "integer"},
            "references": {"type": "integer"},
            "relations_created": {"type": "integer"},
            "stale_files": {"type": "integer"},
            "skipped_oversized_files": {"type": "integer"},
            "skipped_oversized_bytes": {"type": "integer"},
            "skipped_oversized": {"type": "array"},
            "precision": {"type": "string"},
            "truncated": {"type": "boolean"},
            "elapsed_ms": {"type": "integer"},
        }),
        &["supported"],
    )
}
fn tool(name: &str, description: &str, args: &[Arg], annotations: Annotations) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema(args),
        "annotations": {
            "readOnlyHint": annotations.read_only,
            "destructiveHint": annotations.destructive,
            "idempotentHint": annotations.idempotent,
            "openWorldHint": annotations.open_world,
        },
    })
}
