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
fn ingest_report_default() {
    let report = IngestReport::default();
    assert_eq!(report.files_seen, 0);
    assert_eq!(report.files_ingested, 0);
    assert_eq!(report.files_unchanged, 0);
    assert_eq!(report.entities_created, 0);
    assert_eq!(report.relations_created, 0);
    assert_eq!(report.observations_created, 0);
    assert_eq!(report.calls_created, 0);
    assert_eq!(report.calls_unresolved, 0);
}
