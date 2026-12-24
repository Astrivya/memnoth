/// Parse and classify one body line.
///
/// Rows are told apart by shape (and by the `record` marker for the two that
/// share fields): a message has a `role`, a turn receipt has a `prefix_hash`,
/// a write receipt has both sides, a checkpoint has `turn_id` and `label`.
/// That keeps older files readable without a migration.
fn parse_body_line(line: &str, path: &Path) -> Result<BodyRow> {
    let value: Value = serde_json::from_str(line)
        .with_context(|| format!("malformed line in {}", path.display()))?;
    if value.get("record").and_then(Value::as_str) == Some(ApprovalRecord::KIND) {
        Ok(BodyRow::Approval(
            serde_json::from_value(value)
                .with_context(|| format!("malformed approval line in {}", path.display()))?,
        ))
    } else if value.get("record").and_then(Value::as_str) == Some(SubagentRecord::KIND) {
        Ok(BodyRow::Subagent(
            serde_json::from_value(value)
                .with_context(|| format!("malformed subagent line in {}", path.display()))?,
        ))
    } else if value.get("record").and_then(Value::as_str) == Some(CompactionLossRow::KIND) {
        let row: CompactionLossRow = serde_json::from_value(value)
            .with_context(|| format!("malformed compaction loss line in {}", path.display()))?;
        // The payload is opaque here, but it is a record object or it is
        // nothing this crate can carry honestly: a bare string under `loss`
        // would load as a row no reader could ever interpret.
        if !row.loss.is_object() {
            anyhow::bail!(
                "malformed compaction loss line in {}: `loss` is not a JSON object",
                path.display()
            );
        }
        Ok(BodyRow::CompactionLoss(row))
    } else if value.get("before").is_some() && value.get("after").is_some() {
        Ok(BodyRow::Write(serde_json::from_value(value).with_context(
            || format!("malformed write receipt line in {}", path.display()),
        )?))
    } else if value.get("prefix_hash").is_some() && value.get("role").is_none() {
        Ok(BodyRow::Receipt(
            serde_json::from_value(value)
                .with_context(|| format!("malformed receipt line in {}", path.display()))?,
        ))
    } else if value.get("turn_id").is_some() && value.get("label").is_some() {
        Ok(BodyRow::Checkpoint(
            serde_json::from_value(value)
                .with_context(|| format!("malformed checkpoint line in {}", path.display()))?,
        ))
    } else {
        Ok(BodyRow::Message(
            serde_json::from_value(value)
                .with_context(|| format!("malformed message line in {}", path.display()))?,
        ))
    }
}
