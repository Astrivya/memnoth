/// Count an incident packet by lifecycle state and write class, and
/// find the earliest live approval expiry. Pure counting over the
/// packet as-is: it does not verify hashes, so verify first when
/// integrity matters.
pub fn packet_summary(packet: &IncidentPacket) -> PacketSummary {
    let mut summary = PacketSummary {
        incident_id: packet.id.clone(),
        hypothesis_count: packet.hypothesis_refs.len(),
        action_count: packet.actions.len(),
        draft_count: 0,
        approved_count: 0,
        executed_count: 0,
        refused_count: 0,
        w1_count: 0,
        w2_count: 0,
        w3_count: 0,
        w4_count: 0,
        oldest_expiry_ms: None,
    };
    for action in &packet.actions {
        match &action.state {
            ActionState::Draft => summary.draft_count += 1,
            ActionState::Approved { expires_at_ms, .. } => {
                summary.approved_count += 1;
                summary.oldest_expiry_ms = Some(match summary.oldest_expiry_ms {
                    Some(oldest) => oldest.min(*expires_at_ms),
                    None => *expires_at_ms,
                });
            }
            ActionState::Executed { .. } => summary.executed_count += 1,
            ActionState::Refused { .. } => summary.refused_count += 1,
        }
        match action.action.write_class() {
            WriteClass::PullRequest => summary.w1_count += 1,
            WriteClass::CommandDraft => summary.w2_count += 1,
            WriteClass::CommsDraft => summary.w3_count += 1,
            WriteClass::HypothesisAccept => summary.w4_count += 1,
        }
    }
    summary
}
/// Render a [`PacketSummary`] as deterministic plain text: one header line
/// with the action and hypothesis totals, then one line with the four
/// lifecycle-state counts. Pure formatting over the summary's fields — it
/// counts nothing, reads no clock, and touches no packet. Rendering layers
/// can use this instead of reformatting the counts themselves.
pub fn render_packet_summary_text(summary: &PacketSummary) -> String {
    format!(
        "packet actions={} hypotheses={}\ndraft={} approved={} executed={} refused={}",
        summary.action_count,
        summary.hypothesis_count,
        summary.draft_count,
        summary.approved_count,
        summary.executed_count,
        summary.refused_count,
    )
}
/// Canonical JSON: object keys sorted, no insignificant whitespace,
/// arrays in order, scalars exactly as `serde_json` renders them.
fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}
