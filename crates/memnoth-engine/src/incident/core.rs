fn require_role(
    actor: &ActorRef,
    required: CommanderRole,
    context: &'static str,
) -> Result<(), IncidentError> {
    if actor.role == required {
        Ok(())
    } else {
        Err(IncidentError::RoleMismatch {
            required: context,
            principal: actor.principal_id.clone(),
            found: actor.role,
        })
    }
}
/// Deterministic capability identifier over the binding fields. Not a
/// secret: see the module docs. A later slice swaps this derivation for
/// a keyed one without changing the fields it binds.
fn derive_capability_id(
    action_id: &str,
    packet_hash: &str,
    scope: &CapabilityScope,
    approver_principal: &str,
    expires_at_ms: i64,
) -> String {
    sha256_hex(&format!(
        "mn-incident-capability/1\u{1f}{action_id}\u{1f}{packet_hash}\u{1f}{}\u{1f}{}\u{1f}{approver_principal}\u{1f}{expires_at_ms}",
        scope.write_class, scope.target,
    ))
}
/// SHA-256 (hex) of the canonical JSON of `packet` with `content_hash`
/// removed — the hash a minted packet seals itself with.
pub fn compute_content_hash(packet: &IncidentPacket) -> String {
    let mut preimage = serde_json::to_value(packet).unwrap_or_default();
    if let Value::Object(fields) = &mut preimage {
        fields.remove("content_hash");
    }
    sha256_hex(&canonical_json(&preimage))
}
/// Approve the action with `action_id` inside `packet`. Free-function
/// form of [`IncidentPacket::approve_action`]; see it for the rules.
pub fn approve_action(
    packet: &mut IncidentPacket,
    action_id: &str,
    approver: ActorRef,
    now_ms: i64,
    expires_at_ms: i64,
) -> Result<(), IncidentError> {
    packet.approve_action(action_id, approver, now_ms, expires_at_ms)
}
/// Refuse the action with `action_id` inside `packet`. Free-function
/// form of [`IncidentPacket::refuse_action`]; see it for the rules.
pub fn refuse_action(
    packet: &mut IncidentPacket,
    action_id: &str,
    reason: RefusalReason,
    detail: impl Into<String>,
    now_ms: i64,
) -> Result<(), IncidentError> {
    packet.refuse_action(action_id, reason, detail, now_ms)
}
/// Apply one [`ActionTransition`] to the action with `action_id`,
/// purely: clone `packet`, run the same transition the mutating
/// helpers run on the clone, and return the clone.
///
/// The input packet is never changed — on success the returned packet
/// carries the transitioned action and a re-sealed content hash, so it
/// verifies; on refusal (illegal transition, unknown id, drift,
/// expiry, or scope) the error is returned and the input stands. The
/// transition rules are exactly [`ActionPacket::approve`],
/// [`ActionPacket::refuse`], and [`ActionPacket::consume_capability`]
/// as reached through [`IncidentPacket::approve_action`] and its
/// siblings; nothing is re-derived here.
pub fn transition_action(
    packet: &IncidentPacket,
    action_id: &str,
    transition: ActionTransition,
) -> Result<IncidentPacket, IncidentError> {
    let mut cloned = packet.clone();
    match transition {
        ActionTransition::Approve {
            approver,
            now_ms,
            expires_at_ms,
        } => cloned.approve_action(action_id, approver, now_ms, expires_at_ms)?,
        ActionTransition::Refuse {
            reason,
            detail,
            now_ms,
        } => cloned.refuse_action(action_id, reason, detail, now_ms)?,
        ActionTransition::Execute { now_ms } => cloned.execute_action(action_id, now_ms)?,
    }
    Ok(cloned)
}
fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}
