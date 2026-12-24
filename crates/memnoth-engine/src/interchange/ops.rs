/// Quarantine lines for a record whose windows, confidence, identity, or
/// provenance break the interchange rules: a blank external id, a valid
/// window that ends at or before it starts, recorded time implausibly
/// before valid time, an invalidated time before valid time, a confidence
/// outside 0..=1, or missing attribution. An empty result means the record
/// is well-formed — it says nothing about whether its content is true.
pub fn validate_interchange_record(record: &InterchangeRecord) -> Vec<LossLine> {
    let mut loss = Vec::new();
    if record.external_id.trim().is_empty() {
        loss.push(LossLine::new(
            "external_id",
            LossDisposition::Quarantined,
            "external id is blank".to_string(),
        ));
    }
    loss.extend(interval_loss(
        record.valid_from_ms,
        record.valid_to_ms,
        record.recorded_at_ms,
        record.invalidated_at_ms,
    ));
    if let Some(confidence) = record.confidence
        && !valid_confidence(confidence)
    {
        loss.push(LossLine::new(
            "confidence",
            LossDisposition::Quarantined,
            format!("confidence {confidence} is outside 0..=1; import drops it to unmodelled"),
        ));
    }
    if !record.provenance.is_attributable() {
        loss.push(LossLine::new(
            "provenance",
            LossDisposition::Quarantined,
            "actor and source reference are required for attribution".to_string(),
        ));
    }
    loss
}
/// Map a vault-side record into interchange form. Fields with no
/// interchange counterpart (the embedding, unresolved local supersession
/// links) and fields that only survive weakened (an unmodelled external
/// id, an unnamed kind, out-of-range confidence, missing provenance)
/// are reported in the result's loss list; nothing vanishes silently.
pub fn export_record(local: &LocalRecord) -> ExportedRecord {
    let mut loss = Vec::new();

    let external_id = match &local.external_id {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => {
            loss.push(LossLine::new(
                "external_id",
                LossDisposition::Approximated,
                format!(
                    "no external id assigned; exported as local:{} and the \
                     receiver must treat it as provisional",
                    local.local_id
                ),
            ));
            format!("local:{}", local.local_id)
        }
    };

    let kind = InterchangeKind::from_label(&local.kind);
    if !kind.is_known() {
        loss.push(LossLine::new(
            "kind",
            LossDisposition::Approximated,
            if kind.as_str().is_empty() {
                "blank local kind exported as unnamed other".to_string()
            } else {
                format!(
                    "local kind '{}' has no interchange name; preserved \
                     verbatim as other",
                    kind.as_str()
                )
            },
        ));
    }

    let confidence = match local.confidence {
        None => None,
        Some(value) if valid_confidence(value) => Some(value),
        Some(value) => {
            loss.push(LossLine::new(
                "confidence",
                LossDisposition::Approximated,
                format!("confidence {value} is outside 0..=1; exported as unmodelled"),
            ));
            None
        }
    };

    loss.extend(interval_loss(
        local.valid_from_ms,
        local.valid_to_ms,
        local.recorded_at_ms,
        local.invalidated_at_ms,
    ));

    let mut extensions = BTreeMap::new();
    let provenance = provenance_from_local_json(&local.provenance_json, &mut extensions);
    if !provenance.is_attributable() {
        loss.push(LossLine::new(
            "provenance",
            LossDisposition::Approximated,
            "local provenance is missing, unreadable, or lacks actor/source; \
             exported partial and flagged"
                .to_string(),
        ));
    }
    if let Some(line) = metadata_to_extensions(&local.metadata_json, &mut extensions) {
        loss.push(line);
    }

    if let Some(embedding) = &local.embedding
        && !embedding.is_empty()
    {
        loss.push(LossLine::new(
            "embedding",
            LossDisposition::Dropped,
            format!(
                "embedding vector ({} values) has no interchange field",
                embedding.len()
            ),
        ));
    }
    if !local.supersedes_local_ids.is_empty() {
        loss.push(LossLine::new(
            "supersedes",
            LossDisposition::Dropped,
            format!(
                "{} local supersession link(s) have no external-id mapping \
                 in this export",
                local.supersedes_local_ids.len()
            ),
        ));
    }

    ExportedRecord {
        record: InterchangeRecord {
            external_id,
            kind,
            content: local.content.clone(),
            subject: local
                .subject
                .as_ref()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            confidence,
            valid_from_ms: local.valid_from_ms,
            valid_to_ms: local.valid_to_ms,
            recorded_at_ms: local.recorded_at_ms,
            invalidated_at_ms: local.invalidated_at_ms,
            provenance,
            supersedes: Vec::new(),
            extensions,
        },
        loss,
    }
}
/// Map an interchange record into local form, assigning it `local_id`.
/// Validation failures come back as quarantined loss lines and the values
/// are still mapped verbatim, so the caller decides the record's fate with
/// the full picture in hand. Supersession links to external ids cannot
/// resolve to local rows here and are reported dropped; extensions are
/// restored into provenance/metadata where their key says so and otherwise
/// preserved in metadata, each with its own approximated loss line.
pub fn import_record(record: &InterchangeRecord, local_id: i64) -> ImportedRecord {
    let mut loss = validate_interchange_record(record);

    let kind = record.kind.as_str().to_string();
    if !record.kind.is_known() {
        loss.push(LossLine::new(
            "kind",
            LossDisposition::Approximated,
            if kind.is_empty() {
                "unnamed other kind imported with a blank local kind".to_string()
            } else {
                format!("kind '{kind}' has no local name bound to it; imported verbatim")
            },
        ));
    }

    let confidence = record.confidence.filter(|value| valid_confidence(*value));

    let mut provenance_fields: serde_json::Map<String, serde_json::Value> =
        match serde_json::from_str::<serde_json::Value>(&record.provenance.to_local_json()) {
            Ok(serde_json::Value::Object(fields)) => fields,
            _ => serde_json::Map::new(),
        };
    let mut metadata_fields = serde_json::Map::new();
    let mut extension_keys: Vec<&String> = record.extensions.keys().collect();
    extension_keys.sort_unstable();
    for key in extension_keys {
        let value = extension_value(&record.extensions[key]);
        if let Some(rest) = key.strip_prefix("provenance.") {
            provenance_fields.insert(rest.to_string(), value);
        } else {
            metadata_fields.insert(key.clone(), value);
            loss.push(LossLine::new(
                "extensions",
                LossDisposition::Approximated,
                format!("extension '{key}' preserved in metadata, not interpreted"),
            ));
        }
    }
    if !record.supersedes.is_empty() {
        loss.push(LossLine::new(
            "supersedes",
            LossDisposition::Dropped,
            format!(
                "{} supersession link(s) to external ids cannot resolve to \
                 local rows during import",
                record.supersedes.len()
            ),
        ));
    }

    ImportedRecord {
        record: LocalRecord {
            local_id,
            external_id: Some(record.external_id.trim().to_string()),
            kind,
            content: record.content.clone(),
            subject: record.subject.clone(),
            confidence,
            valid_from_ms: record.valid_from_ms,
            valid_to_ms: record.valid_to_ms,
            recorded_at_ms: record.recorded_at_ms,
            invalidated_at_ms: record.invalidated_at_ms,
            provenance_json: serde_json::Value::Object(provenance_fields).to_string(),
            metadata_json: if metadata_fields.is_empty() {
                "{}".to_string()
            } else {
                serde_json::Value::Object(metadata_fields).to_string()
            },
            embedding: None,
            supersedes_local_ids: Vec::new(),
        },
        loss,
    }
}
/// The deny markers (trimmed, in the caller's order, blanks skipped) that
/// appear in `record`. Matching is a case-insensitive substring search
/// over the external id, content, subject, provenance actor/source/file,
/// and extension keys and values, joined with newlines so a marker cannot
/// match across a field boundary. An empty marker list excludes nothing.
pub fn denied_markers_in_record(record: &InterchangeRecord, deny_markers: &[&str]) -> Vec<String> {
    let mut haystack = String::new();
    let mut push_field = |text: &str| {
        haystack.push_str(text);
        haystack.push('\n');
    };
    push_field(&record.external_id);
    push_field(&record.content);
    if let Some(subject) = &record.subject {
        push_field(subject);
    }
    push_field(&record.provenance.actor);
    push_field(&record.provenance.source_ref);
    if let Some(file) = &record.provenance.file {
        push_field(file);
    }
    for (key, value) in &record.extensions {
        push_field(key);
        push_field(value);
    }
    let haystack = haystack.to_lowercase();

    let mut matched: Vec<String> = Vec::new();
    for marker in deny_markers {
        let marker = marker.trim();
        if marker.is_empty() || matched.iter().any(|seen| seen == marker) {
            continue;
        }
        if haystack.contains(&marker.to_lowercase()) {
            matched.push(marker.to_string());
        }
    }
    matched
}
