/// Scan `text` for poison shapes and return value-free hits, sorted by span.
///
/// Matching is ASCII case-insensitive over the original bytes, so spans are
/// byte offsets into `text`. Overlapping hits from different classes are
/// all kept; exact duplicates are removed.
pub fn scan_text(text: &str) -> Vec<Hit> {
    let lower = ascii_lower_bytes(text);
    let mut hits = Vec::new();
    scan_instruction_override(text, &lower, &mut hits);
    scan_fake_role_markers(text, &lower, &mut hits);
    scan_secret_assignments(text, &lower, &mut hits);
    scan_bearer_tokens(text, &lower, &mut hits);
    scan_access_key_ids(text, &mut hits);
    scan_private_key_blocks(text, &lower, &mut hits);
    scan_localhost_urls(text, &lower, &mut hits);
    hits.sort_by(|a, b| {
        (a.span_start, a.span_end, a.class.as_str()).cmp(&(
            b.span_start,
            b.span_end,
            b.class.as_str(),
        ))
    });
    hits.dedup();
    hits
}
/// Render `assessment` as value-free plain text: the decision label on the
/// first line (`admitted` for [`Decision::Admit`], `quarantined` for
/// [`Decision::Quarantine`]), then one line per hit in the order
/// `assessment.hits` holds them — the scan order [`assess_write`] produces.
///
/// Each hit line is `class=<label> span=<start>..<end> digest=<prefix>`,
/// where `<label>` is the hit class wire name and `<prefix>` is the first
/// 12 hex characters of its `snippet_hash`. No matched text or snippet
/// appears anywhere in the rendering, so it can be logged or shown without
/// becoming a second copy of a secret or an instruction. An admitted
/// assessment carries no hits and renders as its decision label alone.
pub fn render_assessment_text(assessment: &WriteAssessment) -> String {
    let mut out = match assessment.decision {
        Decision::Admit => "admitted".to_string(),
        Decision::Quarantine => "quarantined".to_string(),
    };
    for hit in &assessment.hits {
        out.push_str(&format!(
            "\nclass={} span={}..{} digest={}",
            hit.class.as_str(),
            hit.span_start,
            hit.span_end,
            digest_prefix(&hit.snippet_hash)
        ));
    }
    out
}
/// Render `summary` as plain text: an `admitted: N` line, a
/// `quarantined: N` line, then one `class <label>: <count>` line per
/// `hit_classes` entry, in the order the summary holds them — the stored
/// order [`summarize_assessments`] produces, with no re-sorting here.
///
/// Lines are joined with `\n` and there is no trailing newline, so an
/// empty summary renders as exactly its two count lines. Rendering is
/// value-free: counts and class labels only, never matched text.
pub fn render_summary_text(summary: &AssessmentSummary) -> String {
    let mut out = format!(
        "admitted: {}\nquarantined: {}",
        summary.admitted, summary.quarantined
    );
    for (class, count) in &summary.hit_classes {
        out.push_str(&format!("\nclass {}: {}", class.as_str(), count));
    }
    out
}
/// Render quarantine `records` as value-free plain text: one line per
/// record, in the order given, each of the form
/// `quarantine classes=<labels> digests=<prefixes>`. `<labels>` is the
/// record's hit-class wire names joined with commas in `hit_classes` order;
/// `<prefixes>` is each digest's 12-hex-character prefix (see
/// [`digest_prefix`]) joined with commas in `digests` order. Classes and
/// digests stay parallel and in stored order — nothing here re-sorts.
///
/// Lines are joined with `\n` and there is no trailing newline. No matched
/// text or full digest appears, so the text can be logged or shown without
/// becoming a second copy of a secret or an instruction. An empty slice
/// renders as exactly `no quarantines`.
pub fn render_quarantine_records_text(records: &[QuarantineRecord]) -> String {
    if records.is_empty() {
        return "no quarantines".to_string();
    }
    records
        .iter()
        .map(|record| {
            let classes = record
                .hit_classes
                .iter()
                .map(|class| class.as_str())
                .collect::<Vec<_>>()
                .join(",");
            let digests = record
                .digests
                .iter()
                .map(|digest| digest_prefix(digest))
                .collect::<Vec<_>>()
                .join(",");
            format!("quarantine classes={classes} digests={digests}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}
