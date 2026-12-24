/// Whether any deny marker appears in `record` (see
/// [`denied_markers_in_record`]).
pub fn is_excluded_from_publish(record: &InterchangeRecord, deny_markers: &[&str]) -> bool {
    !denied_markers_in_record(record, deny_markers).is_empty()
}
/// The publish exclusion for `record`, if one applies: the record's
/// external id and the first matching deny marker — the pair a publish
/// ledger entry needs. `None` means the record carries no deny marker.
pub fn publish_exclusion(
    record: &InterchangeRecord,
    deny_markers: &[&str],
) -> Option<PublishExclusion> {
    denied_markers_in_record(record, deny_markers)
        .into_iter()
        .next()
        .map(|matched_marker| PublishExclusion {
            external_id: record.external_id.clone(),
            matched_marker,
        })
}
/// Negotiate capabilities between a local and a remote peer by pure
/// intersection. A local capability is agreed when the remote list
/// advertises the same name (exact, case-sensitive match — see [`Cap`]);
/// otherwise it is refused. Both lists preserve local order and keep only
/// the first occurrence of a duplicated local capability, so the result
/// is deterministic for duplicated inputs on either side. Remote-only
/// capabilities are not reported: they were never offered locally.
///
/// An empty local list agrees and refuses nothing; an empty remote list
/// refuses every (deduplicated) local capability.
pub fn negotiate(local_caps: &[Cap], remote_caps: &[Cap]) -> NegotiationResult {
    let remote: HashSet<&str> = remote_caps.iter().map(|cap| cap.as_str()).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut result = NegotiationResult::default();
    for cap in local_caps {
        if !seen.insert(cap.as_str()) {
            continue;
        }
        if remote.contains(cap.as_str()) {
            result.agreed.push(cap.clone());
        } else {
            result.refused.push(cap.clone());
        }
    }
    result
}
fn valid_confidence(value: f64) -> bool {
    value.is_finite() && (0.0..=1.0).contains(&value)
}
fn interval_loss(
    valid_from_ms: i64,
    valid_to_ms: Option<i64>,
    recorded_at_ms: Option<i64>,
    invalidated_at_ms: Option<i64>,
) -> Vec<LossLine> {
    let mut loss = Vec::new();
    if let Some(valid_to) = valid_to_ms
        && valid_to <= valid_from_ms
    {
        loss.push(LossLine::new(
            "valid_to",
            LossDisposition::Quarantined,
            "valid_to is not after valid_from".to_string(),
        ));
    }
    if let Some(recorded_at) = recorded_at_ms {
        let earliest = valid_from_ms
            .checked_sub(RECORDED_SKEW_TOLERANCE_MS)
            .unwrap_or(i64::MIN);
        if recorded_at < earliest {
            loss.push(LossLine::new(
                "recorded_at",
                LossDisposition::Quarantined,
                "recorded_at precedes valid_from by more than the tolerated skew".to_string(),
            ));
        }
    }
    if let Some(invalidated_at) = invalidated_at_ms
        && invalidated_at < valid_from_ms
    {
        loss.push(LossLine::new(
            "invalidated_at",
            LossDisposition::Quarantined,
            "invalidated_at is before valid_from".to_string(),
        ));
    }
    loss
}
/// Fold a local metadata JSON string into `extensions`. Object keys keep
/// their names unless they collide (then they gain a `metadata.` prefix);
/// a non-object or unreadable value is preserved verbatim under `metadata`
/// and, when unreadable, reported as an approximated loss.
fn metadata_to_extensions(
    json: &str,
    extensions: &mut BTreeMap<String, String>,
) -> Option<LossLine> {
    let trimmed = json.trim();
    if trimmed.is_empty() || trimmed == "{}" {
        return None;
    }
    match serde_json::from_str::<serde_json::Value>(trimmed) {
        Ok(serde_json::Value::Object(fields)) => {
            for (key, value) in fields {
                let stored_key = if extensions.contains_key(&key) || key.starts_with("provenance.")
                {
                    format!("metadata.{key}")
                } else {
                    key
                };
                let stored = match value {
                    serde_json::Value::String(text) => text,
                    other => other.to_string(),
                };
                extensions.insert(stored_key, stored);
            }
            None
        }
        Ok(_) => {
            extensions.insert("metadata".to_string(), trimmed.to_string());
            None
        }
        Err(_) => {
            extensions.insert("metadata".to_string(), trimmed.to_string());
            Some(LossLine::new(
                "metadata",
                LossDisposition::Approximated,
                "metadata is not valid JSON; preserved verbatim in extensions".to_string(),
            ))
        }
    }
}
/// An extension value back into JSON form: parse it when it was stored as
/// JSON text, otherwise keep it as the plain string it is.
fn extension_value(stored: &str) -> serde_json::Value {
    serde_json::from_str::<serde_json::Value>(stored)
        .unwrap_or_else(|_| serde_json::Value::String(stored.to_string()))
}
