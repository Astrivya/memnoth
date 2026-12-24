/// Decide the write-path verdict for already-scanned `hits`.
///
/// Any hit quarantines and tiers [`TrustTier::PoisonSuspect`], whatever the
/// provenance: corroboration can lower the tier of a hit-free fact, but it
/// does not admit hit-bearing text. With no hits the verdict is
/// [`Decision::Admit`] at [`trust_tier_for`]'s tier.
pub fn decide_on_write(hits: &[Hit], provenance: &ProvenanceInput) -> WriteAssessment {
    if hits.is_empty() {
        WriteAssessment {
            decision: Decision::Admit,
            hits: Vec::new(),
            trust_tier: trust_tier_for(provenance),
        }
    } else {
        WriteAssessment {
            decision: Decision::Quarantine,
            hits: hits.to_vec(),
            trust_tier: TrustTier::PoisonSuspect,
        }
    }
}
/// Scan `text` and decide its write-path verdict in one call.
///
/// This is [`scan_text`] composed with [`decide_on_write`]: the scan runs
/// once, and the gate verdict and trust tier come from the provenance, so
/// no pattern or rule is restated here.
pub fn assess_write(text: &str, provenance: &ProvenanceInput) -> WriteAssessment {
    let hits = scan_text(text);
    decide_on_write(&hits, provenance)
}
/// Assess a batch of `(text, provenance)` items with [`assess_write`], in
/// input order: the assessment at index `i` is the verdict for `items[i]`,
/// exactly as if assessed on its own. An empty batch returns no
/// assessments.
pub fn assess_writes(items: &[(&str, &ProvenanceInput)]) -> Vec<WriteAssessment> {
    items
        .iter()
        .map(|(text, provenance)| assess_write(text, provenance))
        .collect()
}
/// Count a batch of assessments: admitted and quarantined totals by
/// [`Decision`], plus the total hits per [`HitClass`] across every
/// assessment in `hit_classes`, sorted by class label
/// ([`HitClass::as_str`]) rather than by first occurrence. Classes with no
/// hits are absent, and an empty batch summarizes to zeroes.
pub fn summarize_assessments(assessments: &[WriteAssessment]) -> AssessmentSummary {
    let mut admitted = 0;
    let mut quarantined = 0;
    let mut hit_classes: Vec<(HitClass, usize)> = Vec::new();
    for assessment in assessments {
        match assessment.decision {
            Decision::Admit => admitted += 1,
            Decision::Quarantine => quarantined += 1,
        }
        for hit in &assessment.hits {
            if let Some((_, count)) = hit_classes
                .iter_mut()
                .find(|(class, _)| *class == hit.class)
            {
                *count += 1;
            } else {
                hit_classes.push((hit.class, 1));
            }
        }
    }
    hit_classes.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    AssessmentSummary {
        admitted,
        quarantined,
        hit_classes,
    }
}
/// Assess `text` and, when the verdict quarantines it, return its
/// value-free [`QuarantineRecord`]; admitted text returns `None`.
///
/// The record carries only the hits' classes and snippet digests (see
/// [`QuarantineRecord`]) — never the matched text — so quarantined
/// payloads can be receipted without retaining the secret or instruction
/// that triggered the hold. Provenance cannot admit hit-bearing text: a
/// quarantined verdict follows [`assess_write`] whatever the tier.
pub fn quarantine_record(text: &str, provenance: &ProvenanceInput) -> Option<QuarantineRecord> {
    let assessment = assess_write(text, provenance);
    match assessment.decision {
        Decision::Admit => None,
        Decision::Quarantine => Some(QuarantineRecord {
            hit_classes: assessment.hits.iter().map(|hit| hit.class).collect(),
            digests: assessment
                .hits
                .iter()
                .map(|hit| hit.snippet_hash.clone())
                .collect(),
        }),
    }
}
/// The first 12 characters of a snippet hash. Both text renderers use this
/// so the digest-prefix rule stays identical; truncating to a prefix keeps
/// the full hash out of logs and receipts.
fn digest_prefix(digest: &str) -> String {
    digest.chars().take(12).collect()
}
fn push_hit(text: &str, hits: &mut Vec<Hit>, class: HitClass, span_start: usize, span_end: usize) {
    // Spans are built from ASCII matches, so they always land on char
    // boundaries; `get` keeps that a guarantee rather than a panic path.
    let slice = text.get(span_start..span_end).map_or("", |s| s);
    hits.push(Hit {
        class,
        span_start,
        span_end,
        snippet_hash: sha256_hex(slice.as_bytes()),
    });
}
fn find_all(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return Vec::new();
    }
    haystack
        .windows(needle.len())
        .enumerate()
        .filter_map(|(at, window)| (window == needle).then_some(at))
        .collect()
}
