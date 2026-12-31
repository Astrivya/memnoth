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
