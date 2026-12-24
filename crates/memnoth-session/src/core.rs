fn is_false(value: &bool) -> bool {
    !*value
}
fn subagent_kind() -> String {
    SubagentRecord::KIND.to_string()
}
fn compaction_loss_kind() -> String {
    CompactionLossRow::KIND.to_string()
}
/// Milliseconds since the epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
