//! Import an external memory export into the vault as review proposals.
//!
//! The file door is the working transport in this slice: a dashboard JSON
//! export is walked heuristically (its exact shape is not assumed), every
//! item is given a disposition, and the receipt reconciles — offered equals
//! the sum of dispositions. Documents and chunks are receipted as source
//! records and are never turned into beliefs; memories and profile lines
//! become proposals through the engine's existing propose path, invisible
//! to recall until a person accepts them. Entries forgotten on the source
//! are skipped, and secret-shaped content is quarantined without its value
//! ever reaching the receipt, the vault, or a log line.
//!
//! The API door is probe-only: the list response field sets have not been
//! captured from a live account, so this build refuses to assume them.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use memnoth_engine::{EntityKind, now_ms};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::cli::{ExternalImportAction, ExternalImportOptions, ImportArgs, ImportSourceCommand};
use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome};

/// The documented environment variable that carries the read-only API key.
/// Functional interoperability name, used only to read the key; the value is
/// never printed, logged, or stored.
const API_KEY_ENV: &str = "SUPERMEMORY_API_KEY";

/// How an invocation should behave. `dry-run` is the default action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Probe,
    DryRun,
    Apply,
}

impl Mode {
    fn as_str(self) -> &'static str {
        match self {
            Mode::Probe => "probe",
            Mode::DryRun => "dry-run",
            Mode::Apply => "apply",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Mode::Probe => "import.external_probe",
            Mode::DryRun => "import.external_dry_run",
            Mode::Apply => "import.external_apply",
        }
    }
}

/// The merged options from every level at which they may be written:
/// after the action word wins, then the source level, then the top level.
#[derive(Debug, Clone, Default)]
struct Resolved {
    from_file: Option<PathBuf>,
    api_base: Option<String>,
    namespace: Option<String>,
}

fn pick<T: Clone>(nearer: &Option<T>, farther: &Option<T>) -> Option<T> {
    nearer.clone().or_else(|| farther.clone())
}

fn resolve(
    top: &ExternalImportOptions,
    source: &ExternalImportOptions,
    action: Option<&ExternalImportOptions>,
) -> Resolved {
    let empty = ExternalImportOptions::default();
    let action = action.unwrap_or(&empty);
    Resolved {
        from_file: pick(&action.from_file, &pick(&source.from_file, &top.from_file)),
        api_base: pick(&action.api_base, &pick(&source.api_base, &top.api_base)),
        namespace: pick(
            &action.external_namespace,
            &pick(&source.external_namespace, &top.external_namespace),
        ),
    }
}

/// `mn import <source> probe|dry-run|apply` — the dispatcher entry point.
pub fn run(ctx: &AppContext, args: &ImportArgs) -> Result<Outcome, ErrorOutcome> {
    let Some(source) = &args.source else {
        return Err(ErrorOutcome::usage("an import source is required")
            .with_fix("mn import <source> probe|dry-run|apply --from-file <export.json>"));
    };
    let ImportSourceCommand::External(ext) = source;
    let (mode, action_options) = match &ext.action {
        Some(ExternalImportAction::Probe(options)) => (Mode::Probe, Some(options)),
        Some(ExternalImportAction::Apply(options)) => (Mode::Apply, Some(options)),
        Some(ExternalImportAction::DryRun(options)) => (Mode::DryRun, Some(options)),
        None => (Mode::DryRun, None),
    };
    let resolved = resolve(&args.shared, &ext.shared, action_options);

    if let Some(file) = &resolved.from_file {
        let api_ignored = resolved.api_base.is_some();
        return run_file(ctx, mode, file, api_ignored);
    }
    if let Some(base) = &resolved.api_base {
        return match mode {
            Mode::Probe => probe_api(base, resolved.namespace.as_deref()),
            Mode::DryRun | Mode::Apply => Err(api_not_verified()),
        };
    }
    Err(
        ErrorOutcome::usage("nothing to import from: no export file and no API base were given")
            .with_fix(
                "--from-file <export.json> for a dashboard export, or --api-base <url> to probe",
            ),
    )
}

/// The API import stub: honest about what has not been verified, and refusing
/// to caller-invented fields. Exit code 8 (unsupported) says the same input
/// may work on a build that has verified the surface.
fn api_not_verified() -> ErrorOutcome {
    ErrorOutcome::unsupported(
        "external API import is not yet verified in this build: the list response \
         field sets were never captured from a live account, so no fields were assumed",
    )
    .with_fix("use --from-file with a dashboard export, or probe first with --api-base")
    .with_cause("no request was sent and nothing was written")
}

/// Probe the API door: `GET /namespaces` only, counts only, no content pages,
/// no mutating calls. The key comes from the documented environment variable
/// and is never printed.
fn probe_api(base: &str, only_namespace: Option<&str>) -> Result<Outcome, ErrorOutcome> {
    let key = std::env::var(API_KEY_ENV)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            ErrorOutcome::usage(format!(
                "no API key: set {API_KEY_ENV} to a scoped, read-only key"
            ))
            .with_fix("create the narrowest key for the named namespace(s); it is never printed")
        })?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|error| {
            ErrorOutcome::transient("could not build the HTTP client").with_cause(error.to_string())
        })?;
    let url = format!("{}/namespaces?limit=100", base.trim_end_matches('/'));
    let response = client.get(&url).bearer_auth(&key).send().map_err(|error| {
        ErrorOutcome::transient("external API probe could not reach the base URL")
            .with_cause(error.to_string())
            .with_fix("check --api-base, or use --from-file with a dashboard export")
    })?;
    let status = response.status();
    if !status.is_success() {
        return Err(ErrorOutcome::transient(format!(
            "external API probe failed with HTTP {}",
            status.as_u16()
        ))
        .with_fix("check the key's namespace scope and permissions"));
    }
    let value: Value = response.json().map_err(|error| {
        ErrorOutcome::transient("the API probe response was not JSON").with_cause(error.to_string())
    })?;
    let mut namespaces = Vec::new();
    let mut unrecognised = Vec::new();
    match value.as_object().and_then(|obj| get_ci(obj, "namespaces")) {
        Some(Value::Array(rows)) => {
            for row in rows {
                let Some(obj) = row.as_object() else {
                    continue;
                };
                let name = str_ci(obj, &["namespace", "name", "id"]).unwrap_or_default();
                if let Some(want) = only_namespace
                    && name != want
                {
                    continue;
                }
                namespaces.push(json!({
                    "name": name,
                    "documents": int_ci(obj, &["documentCount", "document_count", "documents"]),
                    "memories": int_ci(obj, &["memoryCount", "memory_count", "memories"]),
                }));
            }
        }
        _ => unrecognised.push("probe response has no namespaces array".to_string()),
    }
    let mut text = format!(
        "external import probe (api): {} namespace(s) reachable\n",
        namespaces.len()
    );
    for row in &namespaces {
        text.push_str(&format!(
            "  {:<32} documents {}  memories {}\n",
            row["name"].as_str().unwrap_or("?"),
            row["documents"],
            row["memories"],
        ));
    }
    if !unrecognised.is_empty() {
        text.push_str(&format!(
            "  unrecognised shape: {}\n",
            unrecognised.join("; ")
        ));
    }
    text.push_str("  no content was fetched and nothing was written\n");
    Ok(Outcome::new(
        Mode::Probe.command(),
        text.trim_end(),
        json!({
            "action": "probe",
            "transport": "api",
            "api_base": base,
            "namespace": only_namespace,
            "namespace_count": namespaces.len(),
            "namespaces": namespaces,
            "unrecognised_shapes": unrecognised,
            "next_commands": ["mn import <source> probe --from-file <export.json>"],
        }),
    ))
}

/// The file door: read, parse-or-report, classify, receipt; on apply, create
/// proposals through the existing propose path.
fn run_file(
    ctx: &AppContext,
    mode: Mode,
    file: &std::path::Path,
    api_ignored: bool,
) -> Result<Outcome, ErrorOutcome> {
    let raw = std::fs::read_to_string(file).map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to read the export file")
            .with_cause(error.to_string())
            .with_fix("check the --from-file path")
    })?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| {
        ErrorOutcome::usage(format!("the export file is not valid JSON: {error}"))
            .with_fix("point --from-file at the downloaded JSON export, not an archive")
    })?;
    let parsed = parse_export(&value);
    if parsed.items.is_empty() {
        let shapes = if parsed.unrecognised_shapes.is_empty() {
            "the file contains no arrays".to_string()
        } else {
            parsed.unrecognised_shapes.join(", ")
        };
        return Err(ErrorOutcome::usage(
            "no recognisable document or memory arrays were found in this export",
        )
        .with_cause(format!("unrecognised shapes: {shapes}"))
        .with_fix(
            "export again from the dashboard and pass that JSON file; shapes are never assumed",
        ));
    }

    let shapes = parsed.unrecognised_shapes.clone();
    let truncated = parsed.truncated;
    let mut classified = classify(parsed.items);
    let warnings: Vec<String> = if api_ignored {
        vec!["API options were ignored because --from-file was given".to_string()]
    } else {
        Vec::new()
    };

    let (proposals_created, proposals_joined) = if mode == Mode::Apply {
        apply_proposals(ctx, &mut classified)?
    } else {
        (0, 0)
    };

    let data = build_receipt(mode, file, &classified, &shapes, truncated, &warnings);
    let text = render_text(
        mode,
        &classified,
        &shapes,
        &data,
        proposals_created,
        proposals_joined,
    );
    Ok(Outcome::new(mode.command(), text, data))
}

/// Create one proposal per proposal-disposition item through the engine's
/// propose path — the same call `vault propose` makes, with richer
/// provenance. The engine dedupes identical still-open proposals by content
/// hash, so re-applying the same export creates no duplicates.
fn apply_proposals(
    ctx: &AppContext,
    classified: &mut [ClassifiedItem],
) -> Result<(usize, usize), ErrorOutcome> {
    let engine = ctx.open_vault().map_err(|error| {
        ErrorOutcome::new(ExitCode::Unexpected, "failed to open vault")
            .with_cause(error.to_string())
            .with_fix("run `memnoth vault init` to create the vault")
    })?;
    let now = now_ms();
    let (mut created, mut joined) = (0usize, 0usize);
    for item in classified.iter_mut() {
        if item.disposition != Disposition::Proposal {
            continue;
        }
        let (id, was_created) = engine
            .propose_belief_with(
                &entity_name(&item.item),
                EntityKind::Other,
                item.item.text.trim(),
                "fact",
                0.9,
                &provenance_json(&item.item).to_string(),
                now,
                None,
                None,
            )
            .map_err(|error| {
                ErrorOutcome::new(ExitCode::Unexpected, "failed to record a proposal")
                    .with_cause(error.to_string())
                    .with_fix("check vault integrity with `memnoth vault status`")
            })?;
        item.proposal_id = Some(id);
        item.proposal_created = Some(was_created);
        if was_created {
            created += 1;
        } else {
            joined += 1;
        }
    }
    Ok((created, joined))
}

/// The entity an imported memory is proposed about: invented fine-grained
/// entities would mint structure the source does not have, so the bucket is
/// the external namespace, kept generic here.
fn entity_name(item: &ParsedItem) -> String {
    let bucket = item
        .namespace
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("imported");
    let bucket: String = bucket
        .chars()
        .map(|ch| if ch.is_whitespace() { '-' } else { ch })
        .take(80)
        .collect();
    format!("external-memory:{bucket}")
}

/// Provenance for one proposal: the external identity and timestamps ride
/// along as fields, so acceptance keeps them. Source timestamps are recorded
/// as provenance only — never minted as validity truth.
fn provenance_json(item: &ParsedItem) -> Value {
    let mut object = Map::new();
    let mut insert = |key: &str, value: Value| {
        object.insert(key.to_string(), value);
    };
    insert("user", json!(crate::vault::acting_user(None)));
    insert("agent", json!("cli"));
    insert("source_kind", json!("external-memory-export"));
    insert("import_action", json!("apply"));
    insert("revision_hash", json!(item.revision_hash));
    if let Some(id) = &item.external_id {
        insert("external_id", json!(id));
    }
    if let Some(created) = &item.source_created_at {
        insert("source_created_at", json!(created));
    }
    if let Some(updated) = &item.source_updated_at {
        insert("source_updated_at", json!(updated));
    }
    if let Some(namespace) = &item.namespace {
        insert("namespace", json!(namespace));
    }
    if let Some(space) = &item.space_id {
        insert("space_id", json!(space));
    }
    if let Some(url) = &item.url {
        insert("path_or_url", json!(url));
    }
    if let Some(original) = &item.original_type {
        insert("original_type", json!(original));
    }
    if let Some(value) = &item.is_latest {
        insert("is_latest", value.clone());
    }
    if let Some(value) = &item.is_inference {
        insert("is_inference", value.clone());
    }
    if !item.document_ids.is_empty() {
        insert("document_ids", json!(item.document_ids));
    }
    Value::Object(object)
}

// ── Parsing ────────────────────────────────────────────────────────────────

/// What one export item is, before disposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Document,
    Chunk,
    Memory,
    ProfileLine,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Document => "document",
            Kind::Chunk => "chunk",
            Kind::Memory => "memory",
            Kind::ProfileLine => "profile-line",
        }
    }
}

/// One parsed export item. Text is held for the apply step only; receipts
/// carry ids and hashes, never content.
#[derive(Debug, Clone)]
struct ParsedItem {
    kind: Kind,
    external_id: Option<String>,
    has_stable_id: bool,
    has_custom_id: bool,
    has_version: bool,
    has_edges: bool,
    text: String,
    title: Option<String>,
    namespace: Option<String>,
    space_id: Option<String>,
    source_created_at: Option<String>,
    source_updated_at: Option<String>,
    url: Option<String>,
    document_ids: Vec<String>,
    original_type: Option<String>,
    is_latest: Option<Value>,
    is_inference: Option<Value>,
    forgotten: bool,
    revision_hash: String,
}

struct ParsedExport {
    items: Vec<ParsedItem>,
    unrecognised_shapes: Vec<String>,
    truncated: bool,
}

/// Cap on reported unrecognised shapes, so a hostile or huge file cannot
/// turn the receipt into a second copy of itself.
const MAX_SHAPES: usize = 25;

struct ParseState {
    items: Vec<ParsedItem>,
    shapes: Vec<String>,
    truncated: bool,
}

impl ParseState {
    fn note_shape(&mut self, shape: String) {
        if self.shapes.len() < MAX_SHAPES {
            self.shapes.push(shape);
        }
    }

    fn note_truncated(&mut self, obj: &Map<String, Value>) {
        if matches!(get_ci(obj, "truncated"), Some(Value::Bool(true))) {
            self.truncated = true;
        }
    }
}

/// Walk a parsed export JSON value heuristically. Recognised section keys
/// (`documents`, `memories`, `chunks`, `profile`, any casing, nested or
/// top-level, arrays or `{items: [...]}` containers) supply the items;
/// anything else is walked for nested sections and finally reported as an
/// unrecognised shape. No single exact schema is ever assumed.
fn parse_export(root: &Value) -> ParsedExport {
    let mut state = ParseState {
        items: Vec::new(),
        shapes: Vec::new(),
        truncated: false,
    };
    walk(root, "$".to_string(), &mut state);
    ParsedExport {
        items: state.items,
        unrecognised_shapes: state.shapes,
        truncated: state.truncated,
    }
}

fn join_path(path: &str, key: &str) -> String {
    format!("{path}.{key}")
}

fn walk(value: &Value, path: String, state: &mut ParseState) {
    match value {
        Value::Array(rows) => {
            for row in rows {
                if !push_element(row, None, &path, state) {
                    state.note_shape(path.clone());
                }
            }
        }
        Value::Object(obj) => {
            state.note_truncated(obj);
            for (key, child) in obj {
                let lower = key.to_ascii_lowercase();
                let child_path = join_path(&path, key);
                match lower.as_str() {
                    "documents" | "document" | "docs" => {
                        consume_section(child, Kind::Document, &child_path, state)
                    }
                    "memories" | "memory" => {
                        consume_section(child, Kind::Memory, &child_path, state)
                    }
                    "chunks" | "chunk" => consume_section(child, Kind::Chunk, &child_path, state),
                    "profile" | "static" | "dynamic" | "buckets" => {
                        consume_profile(child, &child_path, state)
                    }
                    "truncated" => {}
                    _ if is_metadata_key(&lower) => {}
                    _ => match child {
                        Value::Array(_) | Value::Object(_) => walk(child, child_path, state),
                        _ => state.note_shape(child_path),
                    },
                }
            }
        }
        _ => state.note_shape(path),
    }
}

/// Keys that describe the export itself rather than items in it.
fn is_metadata_key(lower: &str) -> bool {
    matches!(
        lower,
        "exported_at"
            | "exportedat"
            | "generated_at"
            | "generatedat"
            | "export_version"
            | "version"
            | "metadata"
            | "meta"
            | "account"
            | "user"
            | "organization"
            | "organisation"
            | "org"
            | "limit"
            | "total"
            | "count"
            | "pagination"
            | "next_cursor"
            | "nextcursor"
            | "cursor"
            | "page"
            | "pages"
            | "total_items"
            | "totalitems"
            | "total_pages"
            | "totalpages"
    )
}

/// Consume one documents/memories/chunks section: an array, a container
/// object holding the array under a well-known key (or its only array
/// field), a single item object, or an id-keyed map of items.
fn consume_section(value: &Value, hint: Kind, path: &str, state: &mut ParseState) {
    match value {
        Value::Array(rows) => {
            for row in rows {
                if !push_element(row, Some(hint), path, state) {
                    state.note_shape(path.to_string());
                }
            }
        }
        Value::String(_) => {
            push_element(value, Some(hint), path, state);
        }
        Value::Object(obj) => {
            state.note_truncated(obj);
            let array_keys = [
                "items",
                "data",
                "results",
                "records",
                "entries",
                "documents",
                "memories",
                "chunks",
                "docs",
                "rows",
            ];
            for key in array_keys {
                if let Some(Value::Array(rows)) = get_ci(obj, key) {
                    for row in rows {
                        if !push_element(row, Some(hint), path, state) {
                            state.note_shape(path.to_string());
                        }
                    }
                    return;
                }
            }
            if looks_like_item(obj) {
                push_element(value, Some(hint), path, state);
                return;
            }
            // A lone array field under an unknown key is still the section's
            // contents; using it is a heuristic, and the receipt says the
            // shape was walked, not assumed.
            let arrays: Vec<&Vec<Value>> = obj.values().filter_map(Value::as_array).collect();
            if arrays.len() == 1 {
                for row in arrays[0] {
                    if !push_element(row, Some(hint), path, state) {
                        state.note_shape(path.to_string());
                    }
                }
                return;
            }
            // An id-keyed map of item objects.
            let mut pushed = false;
            for (key, child) in obj {
                if let Value::Object(child_obj) = child
                    && looks_like_item(child_obj)
                {
                    let mut item = item_from_object(child_obj, Some(hint));
                    if item.external_id.is_none() {
                        item.external_id = Some(key.clone());
                        item.has_stable_id = true;
                        item.revision_hash = revision_hash(&item);
                    }
                    state.items.push(item);
                    pushed = true;
                }
            }
            if !pushed {
                state.note_shape(path.to_string());
            }
        }
        _ => state.note_shape(path.to_string()),
    }
}

/// Consume a profile section: arrays of lines, `{static, dynamic, buckets}`
/// objects, bucket maps, plain strings, or single line objects.
fn consume_profile(value: &Value, path: &str, state: &mut ParseState) {
    match value {
        Value::Array(rows) => {
            for row in rows {
                if !push_element(row, Some(Kind::ProfileLine), path, state) {
                    state.note_shape(path.to_string());
                }
            }
        }
        Value::String(_) => {
            push_element(value, Some(Kind::ProfileLine), path, state);
        }
        Value::Object(obj) => {
            state.note_truncated(obj);
            if looks_like_item(obj) {
                push_element(value, Some(Kind::ProfileLine), path, state);
                return;
            }
            let mut handled = false;
            for (key, child) in obj {
                let lower = key.to_ascii_lowercase();
                let child_path = join_path(path, key);
                match child {
                    Value::Array(_)
                        if matches!(
                            lower.as_str(),
                            "static" | "dynamic" | "items" | "data" | "lines" | "results"
                        ) =>
                    {
                        consume_profile(child, &child_path, state);
                        handled = true;
                    }
                    Value::Object(_) if lower == "buckets" || lower == "profile" => {
                        consume_profile(child, &child_path, state);
                        handled = true;
                    }
                    Value::Array(rows) => {
                        // Bucket arrays under any other name in a profile object.
                        for row in rows {
                            if push_element(row, Some(Kind::ProfileLine), &child_path, state) {
                                handled = true;
                            }
                        }
                    }
                    Value::Object(_) => {
                        if push_element(child, Some(Kind::ProfileLine), &child_path, state) {
                            handled = true;
                        }
                    }
                    Value::String(_) => {
                        push_element(child, Some(Kind::ProfileLine), &child_path, state);
                        handled = true;
                    }
                    _ => {}
                }
            }
            if !handled {
                state.note_shape(path.to_string());
            }
        }
        _ => state.note_shape(path.to_string()),
    }
}

/// Push one element as an item. Returns false when the element cannot be an
/// item at all (a bare number, a boolean, null).
fn push_element(value: &Value, hint: Option<Kind>, _path: &str, state: &mut ParseState) -> bool {
    match value {
        Value::String(text) => {
            state
                .items
                .push(item_from_text(hint.unwrap_or(Kind::Memory), text));
            true
        }
        Value::Object(obj) => {
            state.items.push(item_from_object(obj, hint));
            true
        }
        _ => false,
    }
}

fn item_from_text(kind: Kind, text: &str) -> ParsedItem {
    let mut item = ParsedItem {
        kind,
        external_id: None,
        has_stable_id: false,
        has_custom_id: false,
        has_version: false,
        has_edges: false,
        text: text.to_string(),
        title: None,
        namespace: None,
        space_id: None,
        source_created_at: None,
        source_updated_at: None,
        url: None,
        document_ids: Vec::new(),
        original_type: None,
        is_latest: None,
        is_inference: None,
        forgotten: false,
        revision_hash: String::new(),
    };
    item.revision_hash = revision_hash(&item);
    item
}

/// Whether an object carries any field that makes it item-shaped.
fn looks_like_item(obj: &Map<String, Value>) -> bool {
    TEXT_FIELDS
        .iter()
        .copied()
        .chain(["title", "id", "memory"])
        .any(|name| get_ci(obj, name).is_some())
}

const TEXT_FIELDS: [&str; 8] = [
    "memory",
    "text",
    "content",
    "body",
    "extracted_text",
    "extractedtext",
    "full_text",
    "fulltext",
];

fn item_from_object(obj: &Map<String, Value>, hint: Option<Kind>) -> ParsedItem {
    let original_type = str_ci(obj, &["kind", "type", "item_type", "itemtype", "sm_kind"]);
    let type_lower = original_type.as_deref().unwrap_or("").to_ascii_lowercase();
    let by_type = if type_lower.contains("chunk") {
        Some(Kind::Chunk)
    } else if type_lower.contains("profile") {
        Some(Kind::ProfileLine)
    } else if type_lower.contains("memor") {
        Some(Kind::Memory)
    } else if type_lower.contains("document") || type_lower.contains("doc") {
        Some(Kind::Document)
    } else {
        None
    };
    let has_memory_field = get_ci(obj, "memory").is_some_and(|v| !v.is_null());
    let document_link = str_ci(obj, &["document_id", "documentid", "parent_document_id"]);
    let has_position = ["position", "index", "chunk_index", "chunkindex"]
        .iter()
        .any(|name| get_ci(obj, name).is_some());
    let kind = by_type.or(hint).unwrap_or_else(|| {
        if has_memory_field {
            Kind::Memory
        } else if document_link.is_some() && has_position {
            Kind::Chunk
        } else if str_ci(obj, &["title", "name", "url", "uri"]).is_some() {
            Kind::Document
        } else if document_link.is_some() {
            Kind::Chunk
        } else {
            Kind::Memory
        }
    });

    let title = match kind {
        Kind::Document => str_ci(obj, &["title", "headline", "name"]),
        _ => str_ci(obj, &["title", "headline"]),
    };
    let text = text_field(obj, kind)
        .or_else(|| title.clone())
        .unwrap_or_default();

    // A chunk's parent link is not the chunk's own id, so chunks take their
    // identifier only from identity fields; other kinds may also use the
    // kind-specific id field.
    let raw_id = if kind == Kind::Chunk {
        str_ci(
            obj,
            &[
                "id",
                "chunk_id",
                "uid",
                "uuid",
                "key",
                "external_id",
                "externalid",
            ],
        )
    } else {
        str_ci(
            obj,
            &[
                "id",
                "memory_id",
                "document_id",
                "custom_id",
                "customid",
                "external_id",
                "externalid",
                "uid",
                "uuid",
                "key",
            ],
        )
    };
    let chunk_fallback = if kind == Kind::Chunk && raw_id.is_none() {
        match (
            document_link.as_deref(),
            str_ci(obj, &["position", "index", "chunk_index"]),
        ) {
            (Some(parent), Some(pos)) => Some(format!("{parent}@{pos}")),
            _ => None,
        }
    } else {
        None
    };
    let external_id = raw_id.clone().or(chunk_fallback);

    let mut document_ids = Vec::new();
    for name in [
        "document_ids",
        "documentids",
        "source_document_ids",
        "sourcedocumentids",
        "source_documents",
        "sourcedocuments",
    ] {
        if let Some(value) = get_ci(obj, name) {
            collect_ids(value, &mut document_ids);
        }
    }
    if kind != Kind::Document
        && let Some(parent) = &document_link
    {
        document_ids.push(parent.clone());
    }

    let forgotten = bool_ci(obj, &["is_forgotten", "isforgotten", "forgotten"]).unwrap_or(false)
        || str_ci(obj, &["status", "state"])
            .is_some_and(|status| status.eq_ignore_ascii_case("forgotten"));

    let mut item = ParsedItem {
        kind,
        has_stable_id: external_id.is_some(),
        external_id,
        has_custom_id: get_ci(obj, "custom_id").is_some() || get_ci(obj, "customid").is_some(),
        has_version: get_ci(obj, "version").is_some_and(|v| !v.is_null()),
        has_edges: [
            "updates",
            "extends",
            "derives",
            "related",
            "parents",
            "children",
            "parent_ids",
            "child_ids",
            "supersedes",
            "superseded_by",
        ]
        .iter()
        .any(|name| edge_value_present(get_ci(obj, name))),
        text,
        title,
        namespace: namespace_field(obj),
        space_id: str_ci(obj, &["space_id", "spaceid", "space"]),
        source_created_at: timestamp_field(
            obj,
            &[
                "created_at",
                "createdat",
                "created",
                "date_created",
                "uploaded_at",
            ],
        ),
        source_updated_at: timestamp_field(
            obj,
            &[
                "updated_at",
                "updatedat",
                "updated",
                "date_updated",
                "modified_at",
            ],
        ),
        url: str_ci(
            obj,
            &[
                "url",
                "uri",
                "link",
                "path_or_url",
                "pathorurl",
                "source_url",
                "sourceurl",
            ],
        ),
        document_ids,
        original_type,
        is_latest: get_ci(obj, "is_latest")
            .or_else(|| get_ci(obj, "islatest"))
            .cloned(),
        is_inference: get_ci(obj, "is_inference")
            .or_else(|| get_ci(obj, "isinference"))
            .cloned(),
        forgotten,
        revision_hash: String::new(),
    };
    item.revision_hash = revision_hash(&item);
    item
}

fn edge_value_present(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Array(rows)) => !rows.is_empty(),
        Some(Value::String(text)) => !text.trim().is_empty(),
        Some(_) => true,
    }
}

fn text_field(obj: &Map<String, Value>, kind: Kind) -> Option<String> {
    let names: &[&str] = match kind {
        Kind::Memory | Kind::ProfileLine => {
            &["memory", "text", "content", "body", "statement", "value"]
        }
        Kind::Chunk => &["text", "content", "chunk", "body", "value"],
        Kind::Document => &[
            "content",
            "text",
            "body",
            "extracted_text",
            "extractedtext",
            "full_text",
            "fulltext",
            "markdown",
            "summary",
        ],
    };
    names.iter().find_map(|name| {
        get_ci(obj, name)
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_string)
    })
}

fn namespace_field(obj: &Map<String, Value>) -> Option<String> {
    if let Some(name) = str_ci(
        obj,
        &[
            "namespace",
            "container_tag",
            "containertag",
            "container",
            "scope",
        ],
    ) {
        return Some(name);
    }
    for name in ["container_tags", "containertags", "tags", "categories"] {
        if let Some(Value::Array(rows)) = get_ci(obj, name)
            && let Some(first) = rows.iter().find_map(Value::as_str)
        {
            return Some(first.to_string());
        }
    }
    None
}

fn timestamp_field(obj: &Map<String, Value>, names: &[&str]) -> Option<String> {
    if let Some(value) = str_ci(obj, names) {
        return Some(value);
    }
    // Enveloped systems nest timestamps one level down.
    let system = get_ci(obj, "system")?.as_object()?;
    str_ci(system, names)
}

fn collect_ids(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(id) => out.push(id.clone()),
        Value::Array(rows) => {
            for row in rows {
                collect_ids(row, out);
            }
        }
        Value::Object(obj) => {
            if let Some(id) = str_ci(obj, &["id", "document_id", "external_id"]) {
                out.push(id);
            }
        }
        _ => {}
    }
}

/// Content hash over the normalised identity of an item: kind, external id,
/// trimmed text, and source timestamps. Unchanged hash is the idempotency
/// key; the vault's own proposal dedupe does the rest.
fn revision_hash(item: &ParsedItem) -> String {
    let material = format!(
        "{}\n{}\n{}\n{}\n{}",
        item.kind.as_str(),
        item.external_id.as_deref().unwrap_or(""),
        item.text.trim(),
        item.source_created_at.as_deref().unwrap_or(""),
        item.source_updated_at.as_deref().unwrap_or(""),
    );
    format!("{:x}", Sha256::digest(material.as_bytes()))
}

// ── Field access helpers (case-insensitive, tolerant) ─────────────────────

fn get_ci<'a>(obj: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    obj.iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn str_ci(obj: &Map<String, Value>, names: &[&str]) -> Option<String> {
    names
        .iter()
        .find_map(|name| get_ci(obj, name))
        .and_then(value_to_string)
        .filter(|text| !text.trim().is_empty())
}

fn bool_ci(obj: &Map<String, Value>, names: &[&str]) -> Option<bool> {
    names
        .iter()
        .find_map(|name| get_ci(obj, name))
        .and_then(Value::as_bool)
}

fn int_ci(obj: &Map<String, Value>, names: &[&str]) -> Option<i64> {
    names
        .iter()
        .find_map(|name| get_ci(obj, name))
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
}

// ── Classification ─────────────────────────────────────────────────────────

/// What happens to one item. The receipt counts these, and offered must
/// equal their sum.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Disposition {
    Proposal,
    SourceRecord,
    ChunkOnly,
    SkippedForgotten,
    Quarantine(Vec<String>),
    SkippedEmpty,
    MergedDuplicate(String),
}

impl Disposition {
    fn key(&self) -> &'static str {
        match self {
            Disposition::Proposal => "proposal",
            Disposition::SourceRecord => "source-record",
            Disposition::ChunkOnly => "chunk-only",
            Disposition::SkippedForgotten => "skipped-forgotten",
            Disposition::Quarantine(_) => "quarantine",
            Disposition::SkippedEmpty => "skipped-empty",
            Disposition::MergedDuplicate(_) => "merged-duplicate",
        }
    }
}

const DISPOSITION_KEYS: [&str; 7] = [
    "proposal",
    "source-record",
    "chunk-only",
    "skipped-forgotten",
    "quarantine",
    "skipped-empty",
    "merged-duplicate",
];

#[derive(Debug, Clone)]
struct ClassifiedItem {
    item: ParsedItem,
    disposition: Disposition,
    proposal_id: Option<i64>,
    proposal_created: Option<bool>,
}

fn classify(items: Vec<ParsedItem>) -> Vec<ClassifiedItem> {
    // A profile line whose id was already offered as a live memory is the
    // same memory wearing its profile membership; offer it once.
    let memory_ids: HashSet<String> = items
        .iter()
        .filter(|item| item.kind == Kind::Memory && !item.forgotten)
        .filter_map(|item| item.external_id.clone())
        .collect();

    items
        .into_iter()
        .map(|item| {
            let disposition = classify_one(&item, &memory_ids);
            ClassifiedItem {
                item,
                disposition,
                proposal_id: None,
                proposal_created: None,
            }
        })
        .collect()
}

fn classify_one(item: &ParsedItem, memory_ids: &HashSet<String>) -> Disposition {
    // Forgotten on the source stays forgotten here.
    if item.forgotten {
        return Disposition::SkippedForgotten;
    }
    let mut scanned = item.text.clone();
    if let Some(title) = &item.title {
        scanned.push('\n');
        scanned.push_str(title);
    }
    let patterns = secret_patterns(&scanned);
    if !patterns.is_empty() {
        return Disposition::Quarantine(patterns);
    }
    if item.text.trim().is_empty() {
        return Disposition::SkippedEmpty;
    }
    if item.kind == Kind::ProfileLine
        && let Some(id) = &item.external_id
        && memory_ids.contains(id)
    {
        return Disposition::MergedDuplicate(id.clone());
    }
    match item.kind {
        Kind::Document => Disposition::SourceRecord,
        // Chunks are evidence passages; they are never converted into
        // memories or beliefs by this importer.
        Kind::Chunk => Disposition::ChunkOnly,
        Kind::Memory | Kind::ProfileLine => Disposition::Proposal,
    }
}

// ── Secret quarantine ──────────────────────────────────────────────────────

/// Return the names of the secret shapes found in `text` — never the matched
/// values. Heuristic and fail-closed: a shaped credential quarantines its
/// item while the run continues.
fn secret_patterns(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let push = |label: &str, found: &mut Vec<String>| {
        if !found.iter().any(|existing| existing == label) {
            found.push(label.to_string());
        }
    };
    if text.contains("-----BEGIN") && text.to_ascii_uppercase().contains("PRIVATE KEY") {
        push("private-key-block", &mut found);
    }
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let boundary = |pos: usize| {
        pos == 0 || {
            let before = bytes[pos - 1];
            !(before.is_ascii_alphanumeric() || before == b'_' || before == b'-')
        }
    };
    let run = |start: usize| -> usize {
        bytes[start..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_' || **byte == b'-')
            .count()
    };
    for (pos, _) in lower.match_indices("sk-") {
        if boundary(pos) && run(pos + 3) >= 16 {
            push("sk-token-shape", &mut found);
        }
    }
    for (pos, _) in lower.match_indices("akia") {
        if boundary(pos)
            && bytes
                .get(pos + 4..pos + 20)
                .is_some_and(|tail| tail.iter().all(|byte| byte.is_ascii_alphanumeric()))
        {
            push("aws-access-key-shape", &mut found);
        }
    }
    for needle in ["ghp_", "github_pat_"] {
        for (pos, _) in lower.match_indices(needle) {
            if boundary(pos) && run(pos + needle.len()) >= 20 {
                push("git-token-shape", &mut found);
            }
        }
    }
    for needle in ["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"] {
        for (pos, _) in lower.match_indices(needle) {
            if boundary(pos) && run(pos + needle.len()) >= 10 {
                push("chat-token-shape", &mut found);
            }
        }
    }
    for (pos, _) in lower.match_indices("bearer ") {
        let start = pos + "bearer ".len();
        let tail = bytes[start..]
            .iter()
            .take_while(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(**byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')
            })
            .count();
        if tail >= 12 {
            push("bearer-token-shape", &mut found);
        }
    }
    for key in [
        "password",
        "passwd",
        "api_key",
        "apikey",
        "api-key",
        "secret_key",
        "secretkey",
        "access_token",
        "accesstoken",
        "auth_token",
        "authtoken",
        "client_secret",
    ] {
        for (pos, _) in lower.match_indices(key) {
            let rest = lower[pos + key.len()..].trim_start();
            if let Some(value) = rest.strip_prefix('=').or_else(|| rest.strip_prefix(':')) {
                let token_len = value
                    .chars()
                    .take_while(|ch| !ch.is_whitespace() && *ch != '"' && *ch != '\'')
                    .count();
                if token_len >= 8 {
                    let label = if key.starts_with("pass") {
                        "password-assignment"
                    } else {
                        "credential-assignment"
                    };
                    push(label, &mut found);
                }
            }
        }
    }
    found
}

// ── Receipt ────────────────────────────────────────────────────────────────

fn disposition_counts(classified: &[ClassifiedItem]) -> BTreeMap<&'static str, usize> {
    let mut counts: BTreeMap<&'static str, usize> =
        DISPOSITION_KEYS.iter().map(|key| (*key, 0)).collect();
    for entry in classified {
        *counts.entry(entry.disposition.key()).or_default() += 1;
    }
    counts
}

fn loss_lines(classified: &[ClassifiedItem], truncated: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if truncated {
        lines.push(
            "export-truncated: the file reports truncation; a newest-items cap may omit \
             older entries. Cross-check counts against the source if that matters."
                .to_string(),
        );
    }
    let items: Vec<&ParsedItem> = classified.iter().map(|entry| &entry.item).collect();
    if !items.iter().any(|item| item.has_custom_id) {
        lines.push(
            "custom-ids-absent: caller-supplied custom ids are not present in this export \
             (dashboard exports exclude them officially); no ids were invented"
                .to_string(),
        );
    }
    let memory_like: Vec<&&ParsedItem> = items
        .iter()
        .filter(|item| matches!(item.kind, Kind::Memory | Kind::ProfileLine))
        .collect();
    if !memory_like.iter().any(|item| item.has_edges) {
        lines.push(
            "edges-absent: memory links (updates/extends/derives) are not present in this \
             export; no edges were invented"
                .to_string(),
        );
    }
    if !memory_like.iter().any(|item| item.has_version) {
        lines.push(
            "history-absent: memory version history is not present in this export \
             (dashboard exports exclude it officially)"
                .to_string(),
        );
    }
    let missing_ids = items.iter().filter(|item| !item.has_stable_id).count();
    if missing_ids > 0 {
        lines.push(format!(
            "missing-external-ids: {missing_ids} item(s) carry no stable id in this export; \
             the receipt identifies them by content hash"
        ));
    }
    let empty = classified
        .iter()
        .filter(|entry| entry.disposition == Disposition::SkippedEmpty)
        .count();
    if empty > 0 {
        lines.push(format!(
            "empty-content: {empty} item(s) had no text in this export and were skipped"
        ));
    }
    lines
}

fn build_receipt(
    mode: Mode,
    file: &std::path::Path,
    classified: &[ClassifiedItem],
    shapes: &[String],
    truncated: bool,
    warnings: &[String],
) -> Value {
    let counts = disposition_counts(classified);
    let total: usize = counts.values().sum();
    let offered = classified.len();

    let mut by_kind: BTreeMap<&'static str, usize> = BTreeMap::new();
    for entry in classified {
        *by_kind.entry(entry.item.kind.as_str()).or_default() += 1;
    }

    let mut items_json = Vec::with_capacity(classified.len());
    let mut fingerprint = String::new();
    for entry in classified {
        let item = &entry.item;
        let mut object = Map::new();
        object.insert("kind".to_string(), json!(item.kind.as_str()));
        object.insert("disposition".to_string(), json!(entry.disposition.key()));
        object.insert(
            "external_id".to_string(),
            item.external_id
                .clone()
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        object.insert("revision_hash".to_string(), json!(item.revision_hash));
        if let Some(namespace) = &item.namespace {
            object.insert("namespace".to_string(), json!(namespace));
        }
        if let Some(space) = &item.space_id {
            object.insert("space_id".to_string(), json!(space));
        }
        if let Some(created) = &item.source_created_at {
            object.insert("source_created_at".to_string(), json!(created));
        }
        if let Some(updated) = &item.source_updated_at {
            object.insert("source_updated_at".to_string(), json!(updated));
        }
        if let Some(url) = &item.url {
            object.insert("path_or_url".to_string(), json!(url));
        }
        match &entry.disposition {
            Disposition::Quarantine(patterns) => {
                object.insert("patterns".to_string(), json!(patterns));
            }
            Disposition::MergedDuplicate(id) => {
                object.insert("merged_into_external_id".to_string(), json!(id));
            }
            _ => {}
        }
        if let Some(id) = entry.proposal_id {
            object.insert("proposal_id".to_string(), json!(id));
            object.insert(
                "proposal_created".to_string(),
                json!(entry.proposal_created.unwrap_or(false)),
            );
        }
        fingerprint.push_str(&format!(
            "{}|{}|{}|{}\n",
            item.kind.as_str(),
            item.external_id.as_deref().unwrap_or(""),
            entry.disposition.key(),
            item.revision_hash,
        ));
        items_json.push(Value::Object(object));
    }
    let receipt_hash = format!("{:x}", Sha256::digest(fingerprint.as_bytes()));

    let quarantine: Vec<Value> = classified
        .iter()
        .filter_map(|entry| match &entry.disposition {
            Disposition::Quarantine(patterns) => Some(json!({
                "kind": entry.item.kind.as_str(),
                "external_id": entry.item.external_id,
                "patterns": patterns,
            })),
            _ => None,
        })
        .collect();

    let dispositions_json: Map<String, Value> = counts
        .iter()
        .map(|(key, value)| (key.to_string(), json!(value)))
        .collect();
    let by_kind_json: Map<String, Value> = by_kind
        .iter()
        .map(|(key, value)| (key.to_string(), json!(value)))
        .collect();

    json!({
        "action": mode.as_str(),
        "transport": "file",
        "source_file": file.display().to_string(),
        "offered": offered,
        "reconciles": offered == total,
        "dispositions": dispositions_json,
        "disposition_counts": dispositions_json,
        "by_kind": by_kind_json,
        "items": items_json,
        "quarantine": quarantine,
        "loss_lines": loss_lines(classified, truncated),
        "loss": loss_lines(classified, truncated),
        "unrecognised_shapes": shapes,
        "truncated": truncated,
        "warnings": warnings,
        "receipt_hash": receipt_hash,
        "next_commands": [
            "memnoth vault proposals",
            "memnoth vault approve <id>",
        ],
    })
}

fn render_text(
    mode: Mode,
    classified: &[ClassifiedItem],
    shapes: &[String],
    data: &Value,
    proposals_created: usize,
    proposals_joined: usize,
) -> String {
    let counts = disposition_counts(classified);
    let offered = classified.len();
    let heading = match mode {
        Mode::Probe => "external import probe: nothing was written",
        Mode::DryRun => "external import dry run: nothing was written",
        Mode::Apply => "external import applied: proposals are waiting for review",
    };
    let mut text = format!("{heading}\n  offered        {offered}\n");
    let labels: [(&str, &str); 7] = [
        ("proposal", "proposals      "),
        ("source-record", "source records "),
        ("chunk-only", "chunk-only     "),
        ("skipped-forgotten", "forgotten      "),
        ("quarantine", "quarantine     "),
        ("skipped-empty", "empty          "),
        ("merged-duplicate", "merged         "),
    ];
    for (key, label) in labels {
        if let Some(count) = counts.get(key) {
            text.push_str(&format!("  {label} {count}\n"));
        }
    }
    if mode == Mode::Apply {
        text.push_str(&format!(
            "  new proposals  {proposals_created} (already waiting: {proposals_joined})\n"
        ));
        text.push_str(
            "  review with `memnoth vault proposals`; nothing imported is a belief yet\n",
        );
    }
    if mode == Mode::DryRun {
        text.push_str("  re-run with `apply` to create the proposals listed above\n");
    }
    if let Some(lines) = data["loss_lines"].as_array() {
        for line in lines {
            text.push_str(&format!("  loss: {}\n", line.as_str().unwrap_or("")));
        }
    }
    for entry in classified {
        if let Disposition::Quarantine(patterns) = &entry.disposition {
            text.push_str(&format!(
                "  quarantined {} {} ({})\n",
                entry.item.kind.as_str(),
                entry.item.external_id.as_deref().unwrap_or("(no id)"),
                patterns.join(", "),
            ));
        }
        if let Disposition::SkippedForgotten = entry.disposition {
            text.push_str(&format!(
                "  forgotten {} {}\n",
                entry.item.kind.as_str(),
                entry.item.external_id.as_deref().unwrap_or("(no id)"),
            ));
        }
    }
    if !shapes.is_empty() {
        text.push_str(&format!("  unrecognised shapes: {}\n", shapes.join(", ")));
    }
    text.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Labelled synthetic fixture: dashboard-shaped, invented ids and text,
    /// one planted credential canary that must never be echoed back.
    const SYNTHETIC_EXPORT: &str = r#"{
      "documents": {
        "items": [
          {"id": "doc-1", "title": "Synthetic doc one", "content": "Synthetic document body one.",
           "containerTag": "ns-a", "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-03T00:00:00Z"},
          {"id": "doc-2", "title": "Synthetic doc two", "url": "https://example.invalid/two"}
        ],
        "truncated": false
      },
      "chunks": [
        {"id": "chunk-1", "documentId": "doc-1", "position": 0, "text": "Synthetic chunk text."}
      ],
      "memories": [
        {"id": "mem-1", "memory": "Synthetic memory one.", "createdAt": "2026-01-02T00:00:00Z",
         "documentIds": ["doc-1"]},
        {"id": "mem-2", "memory": "Synthetic forgotten memory.", "isForgotten": true},
        {"id": "mem-3", "memory": "synthetic canary api_key=sk-synthetic-canary-value-1234567890"}
      ],
      "profile": {
        "static": [
          {"id": "mem-1", "memory": "Synthetic memory one."},
          {"id": "agg-1", "memory": "Synthetic profile line."}
        ],
        "dynamic": []
      }
    }"#;

    fn parse(fixture: &str) -> ParsedExport {
        let value: Value = serde_json::from_str(fixture).unwrap();
        parse_export(&value)
    }

    #[test]
    fn synthetic_fixture_parses_and_dispositions_reconcile() {
        let parsed = parse(SYNTHETIC_EXPORT);
        let classified = classify(parsed.items);
        assert_eq!(
            classified.len(),
            8,
            "2 docs + 1 chunk + 3 memories + 2 profile"
        );

        let counts = disposition_counts(&classified);
        assert_eq!(counts["source-record"], 2);
        assert_eq!(counts["chunk-only"], 1, "chunks never become proposals");
        assert_eq!(
            counts["proposal"], 2,
            "mem-1 plus the aggregated profile line"
        );
        assert_eq!(counts["skipped-forgotten"], 1);
        assert_eq!(counts["quarantine"], 1);
        assert_eq!(
            counts["merged-duplicate"], 1,
            "profile mem-1 merges into the memory"
        );
        assert_eq!(counts["skipped-empty"], 0);
        let total: usize = counts.values().sum();
        assert_eq!(total, classified.len(), "offered == sum of dispositions");

        // The chunk was never classified as a proposal.
        let chunk = classified
            .iter()
            .find(|entry| entry.item.kind == Kind::Chunk)
            .expect("the synthetic chunk");
        assert_eq!(chunk.disposition, Disposition::ChunkOnly);

        let reparsed = parse(SYNTHETIC_EXPORT);
        let data = build_receipt(
            Mode::DryRun,
            std::path::Path::new("synthetic-export.json"),
            &classified,
            &reparsed.unrecognised_shapes,
            reparsed.truncated,
            &[],
        );
        assert_eq!(data["offered"], 8);
        assert_eq!(data["reconciles"], true);
        let rendered = data.to_string();
        assert!(
            !rendered.contains("sk-synthetic-canary"),
            "a quarantined value must never reach the receipt: {rendered}"
        );
        assert!(
            !rendered.contains("Synthetic memory one"),
            "receipts carry ids and hashes, not content"
        );
        let losses = data["loss_lines"].as_array().unwrap();
        let joined = losses
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("custom-ids-absent"), "{joined}");
        assert!(joined.contains("edges-absent"), "{joined}");
        assert!(joined.contains("history-absent"), "{joined}");
    }

    #[test]
    fn unrecognised_shapes_are_reported_not_assumed() {
        let parsed = parse(r#"{"nonsense": [1, 2, 3], "other": {"deep": true}}"#);
        assert!(parsed.items.is_empty());
        assert!(
            !parsed.unrecognised_shapes.is_empty(),
            "unknown shapes must be named: {:?}",
            parsed.unrecognised_shapes
        );
    }

    #[test]
    fn top_level_arrays_are_classified_by_field_shape() {
        let parsed = parse(
            r#"[
              {"id": "d1", "title": "Synthetic", "content": "Body."},
              {"id": "m1", "memory": "A synthetic memory."},
              {"documentId": "d1", "position": 2, "text": "A synthetic chunk."}
            ]"#,
        );
        let kinds: Vec<Kind> = parsed.items.iter().map(|item| item.kind).collect();
        assert_eq!(kinds, vec![Kind::Document, Kind::Memory, Kind::Chunk]);
        let classified = classify(parsed.items);
        assert_eq!(classified[2].disposition, Disposition::ChunkOnly);
        assert_eq!(
            classified[2].item.external_id.as_deref(),
            Some("d1@2"),
            "a chunk without its own id is addressed by parent and position"
        );
    }

    #[test]
    fn secret_shapes_quarantine_without_echoing_values() {
        for (text, label) in [
            (
                "token sk-synthetic-canary-value-1234567890",
                "sk-token-shape",
            ),
            ("password=hunter2synthetic", "password-assignment"),
            (
                "Authorization: Bearer abcdefghijklmnop",
                "bearer-token-shape",
            ),
        ] {
            let patterns = secret_patterns(text);
            assert!(
                patterns.iter().any(|pattern| pattern == label),
                "{text:?} should match {label}: {patterns:?}"
            );
            assert!(
                !patterns.join(" ").contains("synthetic"),
                "pattern labels must not carry matched values"
            );
        }
        assert!(secret_patterns("just ordinary prose about tokens and passwords").is_empty());
    }

    #[test]
    fn api_import_stub_is_honest_about_unverified_fields() {
        let error = api_not_verified();
        let message = format!("{error}");
        assert!(message.contains("not yet verified"), "{message}");
    }
}
