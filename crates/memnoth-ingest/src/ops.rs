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
        let name = format!("file:{}", rel);
        match engine.add_entity(EntityKind::File, &name, 1.0, crate::now_ms()) {
            Ok(entity_id) => {
                report.entities_created += 1;
                match engine.add_observation(
                    entity_id,
                    &content,
                    "file_content",
                    1.0,
                    crate::now_ms(),
                ) {
                    Ok(_) => {
                        report.files_ingested += 1;
                        report.observations_created += 1;
                    }
                    Err(_) => {
                        report.files_unchanged += 1;
                    }
                }
            }
            Err(_) => {
                report.files_unchanged += 1;
            }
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

    let name = format!("file:{}", file);
    let entity_id = engine.add_entity(EntityKind::File, &name, 1.0, now_ms())?;
    report.entities_created += 1;

    engine.add_observation(entity_id, &content, "file_content", 1.0, now_ms())?;
    report.files_seen = 1;
    report.files_ingested = 1;
    report.observations_created = 1;

    Ok(report)
}
