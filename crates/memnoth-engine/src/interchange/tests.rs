use super::*;

const VALID_FROM: i64 = 1_700_000_000_000;

fn sample_local() -> LocalRecord {
    LocalRecord {
            local_id: 7,
            external_id: Some("urn:example:fact:1".to_string()),
            kind: "fact".to_string(),
            content: "Retries use exponential backoff, max 3".to_string(),
            subject: Some("error handling".to_string()),
            confidence: Some(0.9),
            valid_from_ms: VALID_FROM,
            valid_to_ms: None,
            recorded_at_ms: Some(VALID_FROM + 3_600_000),
            invalidated_at_ms: None,
            provenance_json: r#"{"run_id":"run-1","agent":"child-a","user":"priya","turn":3,"file":"src/lib.rs","line":42,"source_ref":"session-9"}"#
                .to_string(),
            metadata_json: "{}".to_string(),
            embedding: Some(vec![0.1, 0.2, 0.3]),
            supersedes_local_ids: Vec::new(),
        }
}

fn sample_record() -> InterchangeRecord {
    let mut record = InterchangeRecord::new(
        "urn:example:fact:1",
        InterchangeKind::Fact,
        "Retries use exponential backoff, max 3",
        VALID_FROM,
        InterchangeProvenance {
            actor: "child-a".to_string(),
            source_ref: "session-9".to_string(),
            ..InterchangeProvenance::default()
        },
    );
    record.subject = Some("error handling".to_string());
    record.confidence = Some(0.9);
    record.recorded_at_ms = Some(VALID_FROM + 3_600_000);
    record
}

fn loss_fields(loss: &[LossLine]) -> Vec<&str> {
    loss.iter().map(|line| line.field.as_str()).collect()
}

#[test]
fn export_import_round_trip_preserves_core_fields() {
    let exported = export_record(&sample_local());
    // Only the embedding has no interchange field.
    assert_eq!(loss_fields(&exported.loss), ["embedding"]);
    assert_eq!(exported.loss[0].disposition, LossDisposition::Dropped);
    assert_eq!(exported.record.external_id, "urn:example:fact:1");
    assert_eq!(exported.record.kind, InterchangeKind::Fact);
    assert!(exported.record.provenance.is_attributable());
    assert_eq!(exported.record.provenance.turn, Some(3));
    assert_eq!(exported.record.provenance.line, Some(42));

    let imported = import_record(&exported.record, 7);
    assert!(imported.loss.is_empty(), "{:?}", imported.loss);
    assert_eq!(imported.record.local_id, 7);
    assert_eq!(imported.record.kind, "fact");
    assert_eq!(
        imported.record.content,
        "Retries use exponential backoff, max 3"
    );
    assert_eq!(imported.record.subject.as_deref(), Some("error handling"));
    assert_eq!(imported.record.confidence, Some(0.9));
    assert_eq!(imported.record.valid_from_ms, VALID_FROM);
    assert_eq!(imported.record.recorded_at_ms, Some(VALID_FROM + 3_600_000));
    assert!(imported.record.embedding.is_none());
    let provenance: serde_json::Value =
        serde_json::from_str(&imported.record.provenance_json).unwrap();
    assert_eq!(provenance["agent"], "child-a");
    assert_eq!(provenance["source_ref"], "session-9");
    assert_eq!(provenance["line"], 42);
}

#[test]
fn export_labels_every_unrepresentable_field() {
    let mut local = sample_local();
    local.external_id = None;
    local.kind = "gotcha".to_string();
    local.confidence = Some(1.5);
    local.provenance_json = "{}".to_string();
    local.embedding = None;
    local.supersedes_local_ids = vec![3, 4];

    let exported = export_record(&local);
    assert_eq!(exported.record.external_id, "local:7");
    assert_eq!(
        exported.record.kind,
        InterchangeKind::Other("gotcha".to_string())
    );
    assert_eq!(exported.record.confidence, None);
    let fields = loss_fields(&exported.loss);
    for expected in [
        "external_id",
        "kind",
        "confidence",
        "provenance",
        "supersedes",
    ] {
        assert!(fields.contains(&expected), "{expected} in {fields:?}");
    }
    let supersedes = exported
        .loss
        .iter()
        .find(|line| line.field == "supersedes")
        .unwrap();
    assert_eq!(supersedes.disposition, LossDisposition::Dropped);
    assert!(supersedes.detail.contains("2 local supersession link(s)"));
}

#[test]
fn unknown_provenance_and_metadata_keys_ride_in_extensions() {
    let mut local = sample_local();
    local.embedding = None;
    local.provenance_json =
        r#"{"agent":"child-a","source_ref":"session-9","ticket":"ENG-1"}"#.to_string();
    local.metadata_json = r#"{"team":"core","provenance.ticket":"from-metadata"}"#.to_string();

    let exported = export_record(&local);
    assert!(
        exported.loss.is_empty(),
        "preserved keys are not loss: {:?}",
        exported.loss
    );
    assert_eq!(
        exported.record.extensions.get("provenance.ticket").unwrap(),
        "ENG-1"
    );
    assert_eq!(exported.record.extensions.get("team").unwrap(), "core");
    assert_eq!(
        exported
            .record
            .extensions
            .get("metadata.provenance.ticket")
            .unwrap(),
        "from-metadata"
    );

    let imported = import_record(&exported.record, 7);
    let provenance: serde_json::Value =
        serde_json::from_str(&imported.record.provenance_json).unwrap();
    assert_eq!(provenance["ticket"], "ENG-1");
    let metadata: serde_json::Value = serde_json::from_str(&imported.record.metadata_json).unwrap();
    assert_eq!(metadata["team"], "core");
    assert_eq!(metadata["metadata.provenance.ticket"], "from-metadata");
}

#[test]
fn import_quarantines_bad_windows_identity_and_provenance() {
    let mut record = sample_record();
    record.external_id = "  ".to_string();
    record.valid_to_ms = Some(VALID_FROM - 1);
    record.recorded_at_ms = Some(VALID_FROM - RECORDED_SKEW_TOLERANCE_MS - 1);
    record.invalidated_at_ms = Some(VALID_FROM - 5);
    record.provenance.actor = String::new();
    record.confidence = Some(2.0);

    let lines = validate_interchange_record(&record);
    let fields = loss_fields(&lines);
    for expected in [
        "external_id",
        "valid_to",
        "recorded_at",
        "invalidated_at",
        "confidence",
        "provenance",
    ] {
        assert!(fields.contains(&expected), "{expected} in {fields:?}");
    }
    assert!(
        lines
            .iter()
            .all(|line| line.disposition == LossDisposition::Quarantined)
    );

    // Import still maps the values, drops the bad confidence to
    // unmodelled, and carries the quarantine lines to the caller.
    let imported = import_record(&record, 1);
    assert_eq!(imported.record.confidence, None);
    assert!(imported.loss.iter().any(|line| {
        line.field == "valid_to" && line.disposition == LossDisposition::Quarantined
    }));
}

#[test]
fn import_reports_unresolved_links_extensions_and_unknown_kind() {
    let mut record = sample_record();
    record.kind = InterchangeKind::Other("custom-kind".to_string());
    record.supersedes = vec!["urn:example:fact:0".to_string()];
    record
        .extensions
        .insert("x-transport".to_string(), "retry-queue".to_string());
    record.provenance.source_ref = String::new();

    let imported = import_record(&record, 9);
    assert_eq!(imported.record.kind, "custom-kind");
    assert!(imported.record.supersedes_local_ids.is_empty());
    let metadata: serde_json::Value = serde_json::from_str(&imported.record.metadata_json).unwrap();
    assert_eq!(metadata["x-transport"], "retry-queue");

    let extensions = imported
        .loss
        .iter()
        .find(|line| line.field == "extensions")
        .unwrap();
    assert_eq!(extensions.disposition, LossDisposition::Approximated);
    assert!(extensions.detail.contains("x-transport"));
    let supersedes = imported
        .loss
        .iter()
        .find(|line| line.field == "supersedes")
        .unwrap();
    assert_eq!(supersedes.disposition, LossDisposition::Dropped);
    let provenance = imported
        .loss
        .iter()
        .find(|line| line.field == "provenance")
        .unwrap();
    assert_eq!(provenance.disposition, LossDisposition::Quarantined);
}

#[test]
fn well_formed_record_validates_clean() {
    assert!(validate_interchange_record(&sample_record()).is_empty());
    assert!(sample_record().valid_at(VALID_FROM));
    assert!(!sample_record().valid_at(VALID_FROM - 1));
}

#[test]
fn unmodelled_confidence_is_never_invented() {
    let mut local = sample_local();
    local.embedding = None;
    local.confidence = None;
    let exported = export_record(&local);
    assert_eq!(exported.record.confidence, None);
    assert!(!loss_fields(&exported.loss).contains(&"confidence"));
    let imported = import_record(&exported.record, 7);
    assert_eq!(imported.record.confidence, None);
}

#[test]
fn publish_denylist_matches_case_insensitive_substrings() {
    let mut record = sample_record();
    record.content = "Internal-Only: rollout plan".to_string();
    let denied = denied_markers_in_record(&record, &["internal-only", "client:acme", " "]);
    assert_eq!(denied, ["internal-only"]);
    assert!(is_excluded_from_publish(&record, &["internal-only"]));
    assert_eq!(
        publish_exclusion(&record, &["internal-only"]).unwrap(),
        PublishExclusion {
            external_id: "urn:example:fact:1".to_string(),
            matched_marker: "internal-only".to_string(),
        }
    );

    // No markers configured excludes nothing, and a marker split
    // across the content/subject boundary does not match.
    assert!(!is_excluded_from_publish(&record, &[]));
    record.content = "rollout plan".to_string();
    assert_eq!(
        denied_markers_in_record(&record, &["planerror handling"]),
        Vec::<String>::new()
    );
}

#[test]
fn publish_denylist_searches_subject_provenance_and_extensions() {
    let mut record = sample_record();
    record.subject = Some("client:acme migration".to_string());
    assert!(is_excluded_from_publish(&record, &["CLIENT:ACME"]));

    record.subject = None;
    record.provenance.file = Some("notes/client-acme/plan.md".to_string());
    assert!(is_excluded_from_publish(&record, &["client-acme"]));

    record.provenance.file = None;
    record
        .extensions
        .insert("audience".to_string(), "internal-only".to_string());
    assert!(is_excluded_from_publish(&record, &["internal-only"]));
    assert!(!is_excluded_from_publish(&record, &["public-ok"]));
}

#[test]
fn record_json_round_trip_preserves_unknown_kind_verbatim() {
    let mut record = sample_record();
    record.kind = InterchangeKind::Other("custom-kind".to_string());
    let json = serde_json::to_string(&record).unwrap();
    assert!(json.contains(r#""kind":"custom-kind""#), "{json}");
    let parsed: InterchangeRecord = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, record);
    assert_eq!(parsed.kind.as_str(), "custom-kind");
    assert!(!parsed.kind.is_known());
    assert_eq!(
        InterchangeKind::from_label("FACT"),
        InterchangeKind::Fact,
        "known names match case-insensitively"
    );
}

fn caps(names: &[&str]) -> Vec<Cap> {
    names.iter().map(|name| Cap::new(name)).collect()
}

#[test]
fn negotiate_full_overlap_agrees_in_local_order() {
    let result = negotiate(
        &caps(&["kv", "sync", "search"]),
        &caps(&["search", "kv", "sync"]),
    );
    assert_eq!(result.agreed, caps(&["kv", "sync", "search"]));
    assert_eq!(result.refused, Vec::<Cap>::new());
}

#[test]
fn negotiate_partial_overlap_splits_in_local_order() {
    let result = negotiate(
        &caps(&["kv", "sync", "search", "presence"]),
        &caps(&["presence", "sync", "telemetry"]),
    );
    assert_eq!(result.agreed, caps(&["sync", "presence"]));
    // `telemetry` is advertised only remotely: never offered locally,
    // so it lands in neither result list.
    assert_eq!(result.refused, caps(&["kv", "search"]));
}

#[test]
fn negotiate_disjoint_refuses_everything_local() {
    let result = negotiate(&caps(&["kv", "sync"]), &caps(&["search"]));
    assert_eq!(result.agreed, Vec::<Cap>::new());
    assert_eq!(result.refused, caps(&["kv", "sync"]));
}

#[test]
fn negotiate_dedupes_both_sides_keeping_first_occurrence() {
    let result = negotiate(
        &caps(&["kv", "sync", "kv", "search", "sync"]),
        &caps(&["sync", "kv", "sync"]),
    );
    assert_eq!(result.agreed, caps(&["kv", "sync"]));
    assert_eq!(result.refused, caps(&["search"]));
}

#[test]
fn negotiate_empty_sides_and_exact_name_matching() {
    let nothing_local = negotiate(&[], &caps(&["kv"]));
    assert_eq!(nothing_local, NegotiationResult::default());

    let nothing_remote = negotiate(&caps(&["kv", "kv"]), &[]);
    assert_eq!(nothing_remote.refused, caps(&["kv"]));

    // Names match exactly: the case differs, so the remote side does
    // not advertise this capability.
    let cased = negotiate(&caps(&["Kv"]), &caps(&["kv"]));
    assert_eq!(cased.agreed, Vec::<Cap>::new());
    assert_eq!(cased.refused, caps(&["Kv"]));
}

#[test]
fn render_negotiation_text_full_overlap() {
    let result = negotiate(
        &caps(&["kv", "sync", "search"]),
        &caps(&["search", "kv", "sync"]),
    );
    assert_eq!(
        render_negotiation_text(&result),
        "agreed: kv, sync, search\nrefused: none"
    );
}

#[test]
fn render_negotiation_text_partial_overlap() {
    let result = negotiate(
        &caps(&["kv", "sync", "search", "presence"]),
        &caps(&["presence", "sync", "telemetry"]),
    );
    assert_eq!(
        render_negotiation_text(&result),
        "agreed: sync, presence\nrefused: kv, search"
    );
}

#[test]
fn render_negotiation_text_disjoint() {
    let result = negotiate(&caps(&["kv", "sync"]), &caps(&["search"]));
    assert_eq!(
        render_negotiation_text(&result),
        "agreed: none\nrefused: kv, sync"
    );
}

#[test]
fn render_negotiation_text_empty_result_shows_none_on_both_lines() {
    assert_eq!(
        render_negotiation_text(&NegotiationResult::default()),
        "agreed: none\nrefused: none"
    );
}
