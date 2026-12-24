/// Render a [`NegotiationResult`] as two human-readable lines: `agreed:` and
/// `refused:`, each holding that side's capability labels in the order the
/// result stores them, separated by `, `. An empty side renders as `none`.
/// Pure: no vault access, no network, no clock — only the result is read.
pub fn render_negotiation_text(result: &NegotiationResult) -> String {
    let render = |caps: &[Cap]| {
        if caps.is_empty() {
            "none".to_string()
        } else {
            caps.iter()
                .map(|cap| cap.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    format!(
        "agreed: {}\nrefused: {}",
        render(&result.agreed),
        render(&result.refused)
    )
}
/// Read the known provenance keys out of a local JSON string. Unknown keys
/// are preserved into `extensions` under a `provenance.` prefix so they
/// ride along instead of vanishing. Anything unreadable — blank, not a
/// JSON object — yields a default (unattributable) provenance.
fn provenance_from_local_json(
    json: &str,
    extensions: &mut BTreeMap<String, String>,
) -> InterchangeProvenance {
    let mut provenance = InterchangeProvenance::default();
    let Ok(serde_json::Value::Object(fields)) =
        serde_json::from_str::<serde_json::Value>(json.trim())
    else {
        return provenance;
    };
    let text = |key: &str| fields.get(key).and_then(|v| v.as_str()).map(str::to_string);
    provenance.actor = text("agent").unwrap_or_default();
    provenance.source_ref = text("source_ref").unwrap_or_default();
    provenance.source_hash = text("source_hash").filter(|s| !s.trim().is_empty());
    provenance.run_id = text("run_id").filter(|s| !s.trim().is_empty());
    provenance.user = text("user").filter(|s| !s.trim().is_empty());
    provenance.turn = fields.get("turn").and_then(|v| v.as_u64());
    provenance.file = text("file").filter(|s| !s.trim().is_empty());
    provenance.line = fields
        .get("line")
        .and_then(|v| v.as_u64())
        .and_then(|n| usize::try_from(n).ok());
    for (key, value) in &fields {
        if !matches!(
            key.as_str(),
            "agent" | "source_ref" | "source_hash" | "run_id" | "user" | "turn" | "file" | "line"
        ) {
            let stored = match value {
                serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            extensions.insert(format!("provenance.{key}"), stored);
        }
    }
    provenance
}
