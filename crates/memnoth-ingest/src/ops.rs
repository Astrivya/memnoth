// Directory and single-file ingestion into the vault. File entities use one
// canonical path spelling: project-relative for files inside the current
// project, absolute otherwise. Re-ingesting a path is looked up by that
// canonical form and by earlier spellings already stored, so edits replace the
// current content instead of creating duplicates.

use rusqlite::params;

/// Canonical entity name for one file: `file:<project-relative>` for files
/// under the current directory and `file:<absolute>` for files outside it.
/// Paths are canonicalized first, so `docs/a.md`, `./docs/a.md` and the full
/// path all produce one name.
pub fn file_entity_name(path: &std::path::Path) -> String {
    let canonical = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf());
    if let Ok(base) = std::env::current_dir().and_then(|dir| dir.canonicalize()) {
        if let Ok(rel) = canonical.strip_prefix(&base) {
            let rel = rel.to_string_lossy().replace('\\', "/");
            if !rel.is_empty() {
                return format!("file:{rel}");
            }
        }
    }
    format!(
        "file:{}",
        canonical.to_string_lossy().replace('\\', "/")
    )
}

fn find_file_entity(
    engine: &MemoryEngine,
    canonical_name: &str,
    raw_candidates: &[String],
    now: i64,
) -> Option<memnoth_engine::Entity> {
    let mut names: Vec<String> = Vec::new();
    names.push(canonical_name.to_string());
    for raw in raw_candidates {
        let candidate = format!("file:{raw}");
        names.push(candidate.clone());
        names.push(format!("file:{}", raw.replace('\\', "/")));
    }
    for name in &names {
        if let Ok(found) = engine.find_entities_by_name(name, now) {
            if let Some(entity) = found.into_iter().next() {
                return Some(entity);
            }
        }
    }
    // Legacy rows may have been stored under another spelling of the same
    // file (`./docs/a.md`, a full path, or another separator). Compare their
    // canonical form so those entries keep being reused instead of duplicated.
    if let Ok(all) = engine.entities_as_of(now) {
        for entity in all {
            let Some(rest) = entity.name.strip_prefix("file:") else {
                continue;
            };
            if file_entity_name(std::path::Path::new(rest)) == canonical_name {
                return Some(entity);
            }
        }
    }
    None
}

fn close_open_observations(
    engine: &MemoryEngine,
    entity_id: i64,
    kind: &str,
    now: i64,
) -> anyhow::Result<()> {
    engine.connection().execute(
        "UPDATE observations SET valid_to = ?1
         WHERE entity_id = ?2 AND kind = ?3 AND valid_to IS NULL",
        params![now, entity_id, kind],
    )?;
    Ok(())
}

fn store_file_content(
    engine: &MemoryEngine,
    entity_id: i64,
    content: &str,
    now: i64,
    report: &mut IngestReport,
) -> anyhow::Result<()> {
    let current: Vec<_> = engine
        .observations_for(entity_id, now)?
        .into_iter()
        .filter(|observation| observation.kind == "file_content" && observation.valid_to.is_none())
        .collect();
    if current
        .iter()
        .any(|observation| observation.content == content)
    {
        report.files_unchanged += 1;
        return Ok(());
    }
    close_open_observations(engine, entity_id, "file_content", now)?;
    engine.add_observation(entity_id, content, "file_content", 1.0, now)?;
    report.files_ingested += 1;
    report.observations_created += 1;
    Ok(())
}

/// Ingest a directory tree into the vault with progress reporting.
///
/// Walks `root`, reads each supported source file, and stores its content
/// as observations in the vault via `engine`. The `progress` callback is
/// invoked for each file seen with `(files_seen, relative_path)`.
pub fn ingest_dir_with_progress<F>(
    root: &Path,
    engine: &MemoryEngine,
    progress: F,
) -> Result<IngestReport>
where
    F: FnMut(u64, &str),
{
    ingest_dir_with_stop(root, engine, progress, || false)
}

/// Ingest a directory tree, stopping between files when the caller asks.
///
/// `should_stop` is checked before each file is read, so a stop never lands in
/// the middle of one file's writes: everything counted in the returned
/// `IngestReport` is already committed to the vault. Files ingested before the
/// stop stay ingested — this is a stop, not a rollback.
pub fn ingest_dir_with_stop<F, S>(
    root: &Path,
    engine: &MemoryEngine,
    mut progress: F,
    mut should_stop: S,
) -> Result<IngestReport>
where
    F: FnMut(u64, &str),
    S: FnMut() -> bool,
{
    let mut report = IngestReport::default();

    let files = collect_source_files(root)?;
    let single_file = root.is_file();

    for file_path in &files {
        if should_stop() {
            break;
        }
        let rel = if single_file {
            file_path.to_string_lossy().to_string()
        } else {
            file_path
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|_| file_path.to_string_lossy().to_string())
        };

        let seen = report.files_seen + 1;
        report.files_seen = seen;
        progress(seen, &rel);

        // Read file content
        let content = match std::fs::read_to_string(file_path) {
            Ok(content) => content,
            Err(_) => {
                report.files_skipped += 1;
                continue;
            }
        };

        // Store as an entity + observation in the vault
        let name = file_entity_name(file_path);
        let now = crate::now_ms();
        let raw_candidates = vec![rel, file_path.to_string_lossy().to_string()];
        let entity_id = match find_file_entity(engine, &name, &raw_candidates, now) {
            Some(entity) => entity.id,
            None => match engine.add_entity(EntityKind::File, &name, 1.0, now) {
                Ok(entity_id) => {
                    report.entities_created += 1;
                    entity_id
                }
                Err(_) => {
                    report.files_failed += 1;
                    continue;
                }
            },
        };
        if store_file_content(engine, entity_id, &content, now, &mut report).is_err() {
            report.files_failed += 1;
        }
    }

    Ok(report)
}

/// Ingest a single file into the vault.
pub fn ingest_file(root: &Path, file: &str, engine: &MemoryEngine) -> Result<IngestReport> {
    let mut report = IngestReport::default();
    let file_path = root.join(file);
    let content = std::fs::read_to_string(&file_path)
        .with_context(|| format!("reading file {}", file_path.display()))?;

    let now = now_ms();
    let name = file_entity_name(&file_path);
    let raw_candidates = vec![file.to_string(), file_path.to_string_lossy().to_string()];
    let entity_id = match find_file_entity(engine, &name, &raw_candidates, now) {
        Some(entity) => entity.id,
        None => {
            let entity_id = engine.add_entity(EntityKind::File, &name, 1.0, now)?;
            report.entities_created += 1;
            entity_id
        }
    };
    report.files_seen = 1;
    store_file_content(engine, entity_id, &content, now, &mut report)?;

    Ok(report)
}
