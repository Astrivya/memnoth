impl ActionPacket {
    /// Draft a packet: validate the core fields and role separation,
    /// then seal it with its packet hash. The packet starts in `Draft`;
    /// no capability exists until a human approves.
    pub fn draft(draft: ActionPacketDraft) -> Result<Self, IncidentError> {
        let mut packet = ActionPacket {
            format: ACTION_PACKET_FORMAT.to_string(),
            id: draft.id,
            incident_id: draft.incident_id,
            bundle_ref: draft.bundle_ref,
            action: draft.action,
            evidence_refs: draft.evidence_refs,
            blast_radius_symbols: draft.blast_radius_symbols,
            verify: draft.verify,
            rollback: draft.rollback,
            proposed_by: draft.proposed_by,
            packet_hash: String::new(),
            state: ActionState::Draft,
        };
        packet.validate()?;
        packet.packet_hash = packet.recomputed_packet_hash();
        Ok(packet)
    }

    /// Validate format, required fields, and role separation. Called by
    /// [`ActionPacket::draft`] and by incident-packet minting, so a
    /// hand-assembled packet cannot skip the checks by avoiding `draft`.
    pub fn validate(&self) -> Result<(), IncidentError> {
        if self.format != ACTION_PACKET_FORMAT {
            return Err(IncidentError::UnsupportedFormat(self.format.clone()));
        }
        require_non_empty("action id", &self.id)?;
        require_non_empty("incident_id", &self.incident_id)?;
        self.bundle_ref.validate()?;
        self.action.validate()?;
        for anchor in &self.evidence_refs {
            anchor.validate()?;
        }
        if matches!(
            self.action.write_class(),
            WriteClass::PullRequest | WriteClass::CommandDraft
        ) {
            require_non_empty("rollback", &self.rollback)?;
        }
        require_non_empty("proposed_by principal_id", &self.proposed_by.principal_id)?;
        match &self.action {
            ProposedAction::PullRequestDraft { .. } => {
                require_role(
                    &self.proposed_by,
                    CommanderRole::Fixer,
                    "fixer for a W1 pull-request draft",
                )?;
            }
            ProposedAction::CommsDraft { .. } => {
                require_role(
                    &self.proposed_by,
                    CommanderRole::Comms,
                    "comms for a W3 comms draft",
                )?;
            }
            ProposedAction::HypothesisAccept { .. } => {
                require_role(
                    &self.proposed_by,
                    CommanderRole::Investigator,
                    "investigator for a W4 hypothesis-accept",
                )?;
            }
            ProposedAction::CommandDraft { .. } => {}
        }
        if let Some(verify) = &self.verify {
            require_non_empty("verify command", &verify.command)?;
            require_non_empty("verify output_hash", &verify.output_hash)?;
            require_non_empty("verifier principal_id", &verify.verifier.principal_id)?;
            require_role(
                &verify.verifier,
                CommanderRole::Verifier,
                "verifier for verify evidence",
            )?;
            if verify.verifier.principal_id == self.proposed_by.principal_id {
                return Err(IncidentError::VerifierIsAuthor {
                    principal: verify.verifier.principal_id.clone(),
                });
            }
        }
        Ok(())
    }

    /// The canonical value the packet hash seals: every core field, and
    /// none of `format`, `packet_hash`, `state`, or the capability.
    fn core_value(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "incident_id": self.incident_id,
            "bundle_ref": self.bundle_ref,
            "action": self.action,
            "evidence_refs": self.evidence_refs,
            "blast_radius_symbols": self.blast_radius_symbols,
            "verify": self.verify,
            "rollback": self.rollback,
            "proposed_by": self.proposed_by,
        })
    }

    /// The packet hash this packet's core fields produce right now.
    pub fn recomputed_packet_hash(&self) -> String {
        sha256_hex(&canonical_json(&self.core_value()))
    }

    /// Whether the stored packet hash matches the core fields.
    pub fn packet_hash_matches(&self) -> bool {
        self.recomputed_packet_hash() == self.packet_hash
    }

    /// The refuse-on-drift check, pure and non-mutating: the stored
    /// packet hash must still seal the current core fields. Approval
    /// and consumption both run it; a mismatch names both hashes.
    pub fn check_drift(&self) -> Result<(), IncidentError> {
        let recomputed = self.recomputed_packet_hash();
        if recomputed == self.packet_hash {
            Ok(())
        } else {
            Err(IncidentError::hash_mismatch(
                self.packet_hash.clone(),
                recomputed,
            ))
        }
    }

    /// Approve this draft as a named human: mint the single-use
    /// capability bound to the packet hash, scope, and expiry, and move
    /// to `Approved`.
    ///
    /// Refusals: approving a packet that has drifted since drafting
    /// moves it to `Refused` ([`RefusalReason::HashMismatch`]) — the
    /// bytes under review are no longer the bytes that were drafted.
    /// Approving as the packet's own author, or with an expiry not in
    /// the future, fails without a transition: a different approver, or
    /// a corrected expiry, can still approve the same draft.
    pub fn approve(
        &mut self,
        approver: ActorRef,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<&ApprovalCapability, IncidentError> {
        if self.state != ActionState::Draft {
            return Err(self.invalid_transition("approved"));
        }
        require_non_empty("approver principal_id", &approver.principal_id)?;
        if approver.principal_id == self.proposed_by.principal_id {
            return Err(IncidentError::AuthorIsApprover {
                principal: approver.principal_id,
            });
        }
        if expires_at_ms <= now_ms {
            return Err(IncidentError::InvalidExpiry {
                expires_at_ms,
                now_ms,
            });
        }
        if let Err(err) = self.check_drift() {
            let detail = err.to_string();
            self.set_refused(RefusalReason::HashMismatch, detail, now_ms);
            return Err(err);
        }
        let scope = self.action.scope();
        let capability = ApprovalCapability {
            capability_id: derive_capability_id(
                &self.id,
                &self.packet_hash,
                &scope,
                &approver.principal_id,
                expires_at_ms,
            ),
            packet_hash: self.packet_hash.clone(),
            scope,
            expires_at_ms,
        };
        self.state = ActionState::Approved {
            approver,
            approved_at_ms: now_ms,
            expires_at_ms,
            capability,
        };
        match &self.state {
            ActionState::Approved { capability, .. } => Ok(capability),
            _ => unreachable!("state was just set to Approved"),
        }
    }

    /// Refuse this packet with a reason: a human rejection from `Draft`
    /// or `Approved`. Terminal states refuse the refusal.
    pub fn refuse(
        &mut self,
        reason: RefusalReason,
        detail: impl Into<String>,
        now_ms: i64,
    ) -> Result<(), IncidentError> {
        match self.state {
            ActionState::Draft | ActionState::Approved { .. } => {
                self.set_refused(reason, detail.into(), now_ms);
                Ok(())
            }
            _ => Err(self.invalid_transition("refused")),
        }
    }

    /// Consume the approval capability exactly once: the presented hash
    /// and scope must match the capability's binding, the packet must
    /// not have drifted, and `now_ms` must be before expiry. Success
    /// moves the packet to `Executed`; every later consume is an invalid
    /// transition, which is the single-use property.
    ///
    /// A consume attempted on an approved packet that fails drift,
    /// expiry, or scope moves it to `Refused` with the matching reason:
    /// the capability is spent by the attempt either way, so a mismatched
    /// presentation cannot be retried into a match.
    pub fn consume_capability(
        &mut self,
        presented_packet_hash: &str,
        presented_scope: &CapabilityScope,
        now_ms: i64,
    ) -> Result<(), IncidentError> {
        let capability = match &self.state {
            ActionState::Approved { capability, .. } => capability.clone(),
            _ => return Err(self.invalid_transition("executed")),
        };
        if now_ms >= capability.expires_at_ms {
            let err = IncidentError::ExpiredCapability {
                expires_at_ms: capability.expires_at_ms,
                now_ms,
            };
            let detail = err.to_string();
            self.set_refused(RefusalReason::ExpiredCapability, detail, now_ms);
            return Err(err);
        }
        if let Err(err) = self.check_drift() {
            let detail = err.to_string();
            self.set_refused(RefusalReason::HashMismatch, detail, now_ms);
            return Err(err);
        }
        if presented_packet_hash != capability.packet_hash {
            let err = IncidentError::hash_mismatch(
                capability.packet_hash.clone(),
                presented_packet_hash.to_string(),
            );
            let detail = err.to_string();
            self.set_refused(RefusalReason::HashMismatch, detail, now_ms);
            return Err(err);
        }
        if *presented_scope != capability.scope {
            let err = IncidentError::ScopeMismatch {
                expected: capability.scope.clone(),
                found: presented_scope.clone(),
            };
            let detail = err.to_string();
            self.set_refused(RefusalReason::ScopeMismatch, detail, now_ms);
            return Err(err);
        }
        self.state = ActionState::Executed {
            executed_at_ms: now_ms,
        };
        Ok(())
    }

    fn set_refused(&mut self, reason: RefusalReason, detail: String, now_ms: i64) {
        self.state = ActionState::Refused {
            reason,
            detail,
            refused_at_ms: now_ms,
        };
    }

    fn invalid_transition(&self, to: &'static str) -> IncidentError {
        IncidentError::InvalidTransition {
            action_id: self.id.clone(),
            from: self.state.as_str(),
            to,
        }
    }
}
/// One incident investigation result: a bundle-revision reference, the
/// hypothesis refs it rests on, and one [`ActionPacket`] per proposed
/// action, sealed under a content hash over the whole packet.
///
/// The content hash covers the actions' lifecycle states too, so it is a
/// snapshot seal: after an action is approved, executed, or refused,
/// call [`IncidentPacket::reseal_content_hash`] to re-seal the new
/// snapshot before [`IncidentPacket::verify`] will pass. Drift inside an
/// action is caught either way, by the action's own packet hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncidentPacket {
    /// Always [`INCIDENT_PACKET_FORMAT`] in a minted packet.
    pub format: String,
    /// Incident packet identifier.
    pub id: String,
    /// Bundle revision the whole investigation is pinned to.
    pub bundle_ref: BundleRef,
    /// Hypotheses this packet rests on (proposed, not yet accepted
    /// unless a W4 action below is approved and consumed).
    pub hypothesis_refs: Vec<HypothesisRef>,
    /// Proposed actions, each with its own approval lifecycle.
    pub actions: Vec<ActionPacket>,
    /// SHA-256 (hex) of the canonical form of every other field.
    pub content_hash: String,
}
impl IncidentPacket {
    /// Mint an incident packet: validate the refs, check every action
    /// belongs to this incident and bundle revision and is undrifted,
    /// then seal the packet with its content hash.
    pub fn mint(
        id: impl Into<String>,
        bundle_ref: BundleRef,
        hypothesis_refs: Vec<HypothesisRef>,
        actions: Vec<ActionPacket>,
    ) -> Result<Self, IncidentError> {
        let mut packet = IncidentPacket {
            format: INCIDENT_PACKET_FORMAT.to_string(),
            id: id.into(),
            bundle_ref,
            hypothesis_refs,
            actions,
            content_hash: String::new(),
        };
        packet.validate_contents()?;
        packet.content_hash = packet.recomputed_content_hash();
        Ok(packet)
    }

    /// Check this packet end to end: format, non-empty ids, hypothesis
    /// refs, every action's own validity, incident and bundle
    /// cross-references, every action's packet hash, and finally the
    /// content hash recomputed from the remaining fields.
    pub fn verify(&self) -> Result<(), IncidentError> {
        if self.format != INCIDENT_PACKET_FORMAT {
            return Err(IncidentError::UnsupportedFormat(self.format.clone()));
        }
        self.validate_contents()?;
        let recomputed = self.recomputed_content_hash();
        if recomputed != self.content_hash {
            return Err(IncidentError::hash_mismatch(
                self.content_hash.clone(),
                recomputed,
            ));
        }
        Ok(())
    }

    fn validate_contents(&self) -> Result<(), IncidentError> {
        require_non_empty("incident packet id", &self.id)?;
        self.bundle_ref.validate()?;
        for hypothesis in &self.hypothesis_refs {
            hypothesis.validate()?;
        }
        for action in &self.actions {
            action.validate()?;
            if action.incident_id != self.id {
                return Err(IncidentError::IncidentMismatch {
                    expected: self.id.clone(),
                    found: action.incident_id.clone(),
                });
            }
            if action.bundle_ref != self.bundle_ref {
                return Err(IncidentError::BundleMismatch {
                    expected: self.bundle_ref.clone(),
                    found: action.bundle_ref.clone(),
                });
            }
            action.check_drift()?;
        }
        Ok(())
    }

    /// The content hash this packet's fields produce right now.
    pub fn recomputed_content_hash(&self) -> String {
        compute_content_hash(self)
    }

    /// Whether the stored content hash matches the recomputed hash.
    pub fn content_hash_matches(&self) -> bool {
        self.recomputed_content_hash() == self.content_hash
    }

    /// Re-seal the content hash over the current fields. Call after a
    /// lifecycle transition on a contained action when the packet is
    /// meant to snapshot the new state.
    pub fn reseal_content_hash(&mut self) {
        self.content_hash = self.recomputed_content_hash();
    }

    /// The action with this id, if the packet carries one.
    pub fn find_action(&self, action_id: &str) -> Option<&ActionPacket> {
        self.actions.iter().find(|action| action.id == action_id)
    }

    /// The action with this id, mutably, if the packet carries one.
    pub fn find_action_mut(&mut self, action_id: &str) -> Option<&mut ActionPacket> {
        self.actions
            .iter_mut()
            .find(|action| action.id == action_id)
    }

    /// Approve the contained action with `action_id` by delegating to
    /// [`ActionPacket::approve`], then re-seal the packet.
    ///
    /// Every approval rule is the contained action's own: only a `Draft`
    /// can be approved, the approver must not be the action's author,
    /// `expires_at_ms` must be after `now_ms`, and a drifted action is
    /// moved to `Refused`. The content hash is re-sealed afterwards —
    /// including when drift moved the action to `Refused` — so the
    /// packet still verifies as a snapshot of the new state; the error
    /// is returned either way. An unknown `action_id` is refused with
    /// [`IncidentError::ActionNotFound`] and changes nothing.
    pub fn approve_action(
        &mut self,
        action_id: &str,
        approver: ActorRef,
        now_ms: i64,
        expires_at_ms: i64,
    ) -> Result<(), IncidentError> {
        let result = {
            let action =
                self.find_action_mut(action_id)
                    .ok_or_else(|| IncidentError::ActionNotFound {
                        action_id: action_id.to_string(),
                    })?;
            action.approve(approver, now_ms, expires_at_ms).map(|_| ())
        };
        self.reseal_content_hash();
        result
    }

    /// Refuse the contained action with `action_id` by delegating to
    /// [`ActionPacket::refuse`], then re-seal the packet.
    ///
    /// Only a `Draft` or `Approved` action can be refused; terminal
    /// states refuse the refusal with
    /// [`IncidentError::InvalidTransition`]. An unknown `action_id` is
    /// refused with [`IncidentError::ActionNotFound`] and changes
    /// nothing.
    pub fn refuse_action(
        &mut self,
        action_id: &str,
        reason: RefusalReason,
        detail: impl Into<String>,
        now_ms: i64,
    ) -> Result<(), IncidentError> {
        let result = {
            let action =
                self.find_action_mut(action_id)
                    .ok_or_else(|| IncidentError::ActionNotFound {
                        action_id: action_id.to_string(),
                    })?;
            action.refuse(reason, detail, now_ms)
        };
        self.reseal_content_hash();
        result
    }

    /// Execute the contained action with `action_id` by consuming its
    /// approval capability through [`ActionPacket::consume_capability`],
    /// then re-seal the packet.
    ///
    /// The hash and scope presented are the capability's own binding —
    /// the packet presents exactly what approval minted — so the checks
    /// that decide the outcome are the action's drift, expiry
    /// (`now_ms` strictly before `expires_at_ms`), and scope rules. For
    /// an action that is not `Approved` there is no capability to
    /// present; the presented values are then unreachable, because
    /// consumption refuses a non-approved state before checking them.
    /// A failed consumption from `Approved` moves the action to
    /// `Refused` (the capability is spent by the attempt) and the
    /// packet is re-sealed onto that state before the error is
    /// returned. An unknown `action_id` is refused with
    /// [`IncidentError::ActionNotFound`] and changes nothing.
    pub fn execute_action(&mut self, action_id: &str, now_ms: i64) -> Result<(), IncidentError> {
        let result = {
            let action =
                self.find_action_mut(action_id)
                    .ok_or_else(|| IncidentError::ActionNotFound {
                        action_id: action_id.to_string(),
                    })?;
            let (presented_hash, presented_scope) = match action.state.capability() {
                Some(capability) => (capability.packet_hash.clone(), capability.scope.clone()),
                None => (action.packet_hash.clone(), action.action.scope()),
            };
            action.consume_capability(&presented_hash, &presented_scope, now_ms)
        };
        self.reseal_content_hash();
        result
    }

    /// The canonical JSON form of the whole packet, hash included.
    pub fn to_canonical_json(&self) -> String {
        canonical_json(&serde_json::to_value(self).unwrap_or_default())
    }

    /// Parse a packet from JSON and verify it. A tampered document is
    /// rejected here, naming the failing check; use plain deserialisation
    /// plus [`IncidentPacket::verify`] to inspect an unverified packet.
    pub fn parse(input: &str) -> Result<Self, IncidentError> {
        let packet: IncidentPacket = serde_json::from_str(input)
            .map_err(|err| IncidentError::InvalidJson(err.to_string()))?;
        packet.verify()?;
        Ok(packet)
    }
}
impl FromStr for IncidentPacket {
    type Err = IncidentError;

    fn from_str(input: &str) -> Result<Self, IncidentError> {
        IncidentPacket::parse(input)
    }
}
/// Counts over one incident packet: actions by lifecycle state, actions
/// by write class, and the earliest live approval expiry. Produced by
/// [`packet_summary`]; rendering layers read this instead of recounting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketSummary {
    /// Incident packet identifier the counts were taken from.
    pub incident_id: String,
    /// Hypothesis refs carried by the packet.
    pub hypothesis_count: usize,
    /// Proposed actions carried by the packet.
    pub action_count: usize,
    /// Actions still in `Draft`, awaiting approval.
    pub draft_count: usize,
    /// Actions in `Approved`, holding a live capability.
    pub approved_count: usize,
    /// Actions in `Executed`; their capabilities are spent.
    pub executed_count: usize,
    /// Actions in `Refused`, a terminal state.
    pub refused_count: usize,
    /// W1 pull-request drafts.
    pub w1_count: usize,
    /// W2 command drafts.
    pub w2_count: usize,
    /// W3 comms drafts.
    pub w3_count: usize,
    /// W4 hypothesis-accepts.
    pub w4_count: usize,
    /// Earliest approval expiry among approved actions, in milliseconds
    /// since the epoch; `None` when no action is approved.
    pub oldest_expiry_ms: Option<i64>,
}
/// One lifecycle transition on a contained action, for
/// [`transition_action`]: the pure counterpart of the mutating helpers
/// [`approve_action`], [`refuse_action`], and [`execute_action`]. Each
/// variant carries exactly the parameters the corresponding
/// [`ActionPacket`] transition takes — no rule lives here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionTransition {
    /// Approve a `Draft` action: the approver, the approval time, and
    /// the capability expiry, in milliseconds since the epoch.
    Approve {
        /// Who approves: a named principal, never the action's author.
        approver: ActorRef,
        /// When approval happens, in milliseconds since the epoch.
        now_ms: i64,
        /// Capability expiry, in milliseconds since the epoch.
        expires_at_ms: i64,
    },
    /// Refuse a `Draft` or `Approved` action, with its reason, detail,
    /// and the refusal time in milliseconds since the epoch.
    Refuse {
        /// Why the action was refused.
        reason: RefusalReason,
        /// Human-readable detail recorded at refusal time.
        detail: String,
        /// When refusal happens, in milliseconds since the epoch.
        now_ms: i64,
    },
    /// Execute an `Approved` action by consuming its capability.
    Execute {
        /// When consumption happens, in milliseconds since the epoch;
        /// must be strictly before the capability expiry.
        now_ms: i64,
    },
}
