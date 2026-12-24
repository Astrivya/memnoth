/// Build an incident packet from its bundle pin, hypothesis refs, and
/// proposed actions, authored by `author`, and seal it.
///
/// Role rules follow [`ActionPacket::validate`]: a W1 pull-request draft
/// must be proposed by the fixer role, a W3 comms draft by the comms
/// role, and a W4 hypothesis-accept by an investigator; a W2 command
/// draft may be proposed by any role, provided the author principal is
/// named. Every action is checked against the same single author, so a
/// mixed-class packet needs an author whose role satisfies each class it
/// carries. All actions start in `Draft` with `proposed_by` set to
/// `author`, and the packet is sealed through
/// [`IncidentPacket::mint`]'s content hash ([`compute_content_hash`]).
///
/// [`ProposedAction`] carries no ids, evidence, or rollback, so the
/// builder derives them deterministically: the packet id is the bundle
/// id, action ids are `<bundle_id>-act-<n>-<class>` in input order,
/// evidence and blast-radius lists start empty, verification starts
/// absent, and the rollback for W1/W2 (where slice 1 requires one) is
/// stamped from the action's own identifiers — reverting the W1 diff,
/// reversing the W2 command on its target. Callers with concrete
/// evidence anchors or an explicit rollback plan should draft each
/// action with [`ActionPacket::draft`] and mint with
/// [`IncidentPacket::mint`] instead of using this shorthand.
pub fn build_packet(
    bundle_ref: BundleRef,
    hypotheses: Vec<HypothesisRef>,
    actions: Vec<ProposedAction>,
    author: ActorRef,
) -> Result<IncidentPacket, IncidentError> {
    bundle_ref.validate()?;
    require_non_empty("author principal_id", &author.principal_id)?;
    for hypothesis in &hypotheses {
        hypothesis.validate()?;
    }
    let incident_id = bundle_ref.bundle_id.clone();
    let mut packets = Vec::with_capacity(actions.len());
    for (index, action) in actions.into_iter().enumerate() {
        action.validate()?;
        match action.write_class() {
            WriteClass::PullRequest => require_role(
                &author,
                CommanderRole::Fixer,
                "fixer for a W1 pull-request draft",
            )?,
            WriteClass::CommandDraft => {}
            WriteClass::CommsDraft => {
                require_role(&author, CommanderRole::Comms, "comms for a W3 comms draft")?
            }
            WriteClass::HypothesisAccept => require_role(
                &author,
                CommanderRole::Investigator,
                "investigator for a W4 hypothesis-accept",
            )?,
        }
        let rollback = match &action {
            ProposedAction::PullRequestDraft {
                branch, diff_hash, ..
            } => format!("revert {diff_hash} (branch {branch})"),
            ProposedAction::CommandDraft {
                command, target, ..
            } => {
                format!("reverse `{command}` on {target}")
            }
            ProposedAction::CommsDraft { .. } | ProposedAction::HypothesisAccept { .. } => {
                String::new()
            }
        };
        packets.push(ActionPacket::draft(ActionPacketDraft {
            id: format!(
                "{incident_id}-act-{}-{}",
                index + 1,
                action.write_class().as_str().to_ascii_lowercase()
            ),
            incident_id: incident_id.clone(),
            bundle_ref: bundle_ref.clone(),
            action,
            evidence_refs: Vec::new(),
            blast_radius_symbols: Vec::new(),
            verify: None,
            rollback,
            proposed_by: author.clone(),
        })?);
    }
    IncidentPacket::mint(incident_id, bundle_ref, hypotheses, packets)
}
/// Execute the action with `action_id` inside `packet`. Free-function
/// form of [`IncidentPacket::execute_action`]; see it for the rules.
pub fn execute_action(
    packet: &mut IncidentPacket,
    action_id: &str,
    now_ms: i64,
) -> Result<(), IncidentError> {
    packet.execute_action(action_id, now_ms)
}
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&serde_json::to_string(text).unwrap_or_default()),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (index, key) in keys.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(key).unwrap_or_default());
                out.push(':');
                write_canonical(&fields[*key], out);
            }
            out.push('}');
        }
    }
}
