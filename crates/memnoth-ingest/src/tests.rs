use super::*;

/// A stop takes effect between files, never inside one: the report counts only
/// the files that were fully ingested, and those stay ingested.
#[test]
fn ingest_stops_between_files_when_asked() {
    let dir = std::env::temp_dir().join(format!(
        "memnoth-ingest-stop-{}-{}",
        std::process::id(),
        memnoth_engine::now_ms()
    ));
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(dir.join("src/b.rs"), "fn b() {}\n").unwrap();
    let engine = memnoth_engine::open_in_memory().unwrap();

    let mut checks = 0;
    let report = ingest_dir_with_stop(
        &dir,
        &engine,
        |_, _| {},
        || {
            checks += 1;
            checks > 1
        },
    )
    .unwrap();

    assert_eq!(report.files_seen, 1, "the second file must never be read");
    assert_eq!(report.files_ingested, 1);
    assert_eq!(engine.stats().unwrap().observations_total, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn single_files_keep_their_own_names_and_missing_paths_error() {
    let dir = std::env::temp_dir().join(format!(
        "memnoth-ingest-single-{}-{}",
        std::process::id(),
        memnoth_engine::now_ms()
    ));
    std::fs::create_dir_all(dir.join("n")).unwrap();
    let one = dir.join("n").join("one.md");
    let two = dir.join("n").join("two.md");
    std::fs::write(&one, "Alpha note about cache.").unwrap();
    std::fs::write(&two, "Beta note about queues.").unwrap();
    let engine = memnoth_engine::open_in_memory().unwrap();

    let first = ingest_dir_with_progress(&one, &engine, |_, _| {}).unwrap();
    let second = ingest_dir_with_progress(&two, &engine, |_, _| {}).unwrap();
    assert_eq!(first.files_ingested, 1);
    assert_eq!(second.files_ingested, 1);
    let names: Vec<String> = engine
        .entities_as_of(memnoth_engine::now_ms())
        .unwrap()
        .into_iter()
        .map(|entity| entity.name)
        .collect();
    assert_eq!(
        names.len(),
        2,
        "both single files must be stored: {names:?}"
    );
    assert!(
        names.iter().any(|name| name.ends_with("one.md")),
        "{names:?}"
    );
    assert!(
        names.iter().any(|name| name.ends_with("two.md")),
        "{names:?}"
    );

    let missing = ingest_dir_with_progress(&dir.join("n/missing.md"), &engine, |_, _| {});
    assert!(missing.is_err(), "a missing path must be an error");

    let damaged = dir.join("n/damaged.md");
    std::fs::write(&damaged, [0xff, 0xfe, 0xfd]).unwrap();
    let skipped = ingest_dir_with_progress(&damaged, &engine, |_, _| {}).unwrap();
    assert_eq!(skipped.files_skipped, 1);
    assert_eq!(skipped.files_unchanged, 0);
    assert_eq!(skipped.files_ingested, 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ingest_report_default() {
    let report = IngestReport::default();
    assert_eq!(report.files_seen, 0);
    assert_eq!(report.files_ingested, 0);
    assert_eq!(report.files_unchanged, 0);
    assert_eq!(report.files_skipped, 0);
    assert_eq!(report.entities_created, 0);
    assert_eq!(report.relations_created, 0);
    assert_eq!(report.observations_created, 0);
    assert_eq!(report.calls_created, 0);
    assert_eq!(report.calls_unresolved, 0);
}

#[test]
fn edited_file_replaces_current_content_and_keeps_history() {
    let dir = std::env::temp_dir().join(format!(
        "memnoth-ingest-edit-{}-{}",
        std::process::id(),
        memnoth_engine::now_ms()
    ));
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    let file = dir.join("docs").join("guide.md");
    std::fs::write(&file, "The service listens on port 8080.").unwrap();
    let engine = memnoth_engine::open_in_memory().unwrap();
    let first = ingest_dir_with_progress(&file, &engine, |_, _| {}).unwrap();
    assert_eq!(first.files_ingested, 1);
    assert_eq!(first.entities_created, 1);
    std::thread::sleep(std::time::Duration::from_millis(5));
    std::fs::write(&file, "The service listens on port 9443.").unwrap();
    let second = ingest_dir_with_progress(&file, &engine, |_, _| {}).unwrap();
    assert_eq!(second.files_ingested, 1, "edited file counts as ingested");
    assert_eq!(second.files_unchanged, 0);
    assert_eq!(second.entities_created, 0, "same entity reused");
    let third = ingest_dir_with_progress(&file, &engine, |_, _| {}).unwrap();
    assert_eq!(third.files_unchanged, 1);
    assert_eq!(third.files_ingested, 0);
    let now = memnoth_engine::now_ms();
    let names: Vec<String> = engine
        .entities_as_of(now)
        .unwrap()
        .into_iter()
        .map(|entity| entity.name)
        .collect();
    assert_eq!(names.len(), 1, "one entry per file: {names:?}");
    let id = engine.entities_as_of(now).unwrap()[0].id;
    let current: Vec<String> = engine
        .observations_for(id, now)
        .unwrap()
        .into_iter()
        .map(|observation| observation.content)
        .collect();
    assert_eq!(current, vec!["The service listens on port 9443."]);
    let total: i64 = engine
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM observations WHERE entity_id = ?1",
            rusqlite::params![id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(total, 2, "old text stays in history");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn path_spellings_share_one_file_entity() {
    let dir = std::env::temp_dir().join(format!(
        "memnoth-ingest-spellings-{}-{}",
        std::process::id(),
        memnoth_engine::now_ms()
    ));
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    let file = dir.join("docs").join("a.md");
    std::fs::write(&file, "Redis cache note.").unwrap();
    let engine = memnoth_engine::open_in_memory().unwrap();
    let one = ingest_dir_with_progress(&file, &engine, |_, _| {}).unwrap();
    assert_eq!(one.files_ingested, 1);
    let other = dir.join("docs").join(".").join("a.md");
    let two = ingest_dir_with_progress(&other, &engine, |_, _| {}).unwrap();
    assert_eq!(two.files_unchanged, 1);
    assert_eq!(two.entities_created, 0);
    let dir_root = ingest_dir_with_progress(&dir.join("docs"), &engine, |_, _| {}).unwrap();
    assert_eq!(dir_root.files_unchanged, 1);
    let count = engine
        .entities_as_of(memnoth_engine::now_ms())
        .unwrap()
        .len();
    assert_eq!(count, 1, "all spellings use one entry");
    let _ = std::fs::remove_dir_all(&dir);
}
