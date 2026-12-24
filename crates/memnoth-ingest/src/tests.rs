use super::*;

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
