use super::*;

const NOW: i64 = 1_000_000;
const EXPIRY: i64 = 2_000_000;

fn bundle() -> BundleRef {
    BundleRef::new("payments-incident", 9, "bundlehash9")
}

fn hypothesis() -> HypothesisRef {
    HypothesisRef::new("hyp-1", "hypstatementhash")
}

fn fixer() -> ActorRef {
    ActorRef::new("fixer-1", CommanderRole::Fixer, "sess-fixer")
}

fn investigator() -> ActorRef {
    ActorRef::new("inv-1", CommanderRole::Investigator, "sess-inv")
}

fn comms() -> ActorRef {
    ActorRef::new("comms-1", CommanderRole::Comms, "sess-comms")
}

fn verifier() -> ActorRef {
    ActorRef::new("ver-1", CommanderRole::Verifier, "sess-ver")
}

fn commander() -> ActorRef {
    ActorRef::new("cmdr-1", CommanderRole::Commander, "sess-cmdr")
}

fn evidence() -> Vec<EvidenceAnchor> {
    vec![EvidenceAnchor::new(
        "alerts/payments",
        "rev-42",
        NOW - 60_000,
        "evidencehash",
    )]
}

fn w1_draft() -> ActionPacketDraft {
    ActionPacketDraft {
        id: "act-w1".to_string(),
        incident_id: "inc-1".to_string(),
        bundle_ref: bundle(),
        action: ProposedAction::PullRequestDraft {
            branch: "fix/charge-retry".to_string(),
            diff_hash: "diffhash".to_string(),
            target: "payments/main".to_string(),
        },
        evidence_refs: evidence(),
        blast_radius_symbols: vec!["charge".to_string(), "retry".to_string()],
        verify: Some(VerifyEvidence::new("cargo test", "outhash", verifier())),
        rollback: "revert diffhash".to_string(),
        proposed_by: fixer(),
    }
}

fn approved_w1() -> ActionPacket {
    let mut packet = ActionPacket::draft(w1_draft()).unwrap();
    packet.approve(commander(), NOW, EXPIRY).unwrap();
    packet
}

fn w1_proposed() -> ProposedAction {
    ProposedAction::PullRequestDraft {
        branch: "fix/charge-retry".to_string(),
        diff_hash: "diffhash".to_string(),
        target: "payments/main".to_string(),
    }
}

fn w2_proposed() -> ProposedAction {
    ProposedAction::CommandDraft {
        command: "deploy revert payments@a1b2c3".to_string(),
        target: "payments-service".to_string(),
        dry_run_preview: Some("would roll back 1 release".to_string()),
    }
}

#[test]
fn draft_seals_hash_and_round_trips() {
    let packet = ActionPacket::draft(w1_draft()).unwrap();
    assert_eq!(packet.format, ACTION_PACKET_FORMAT);
    assert_eq!(packet.state, ActionState::Draft);
    assert_eq!(packet.packet_hash.len(), 64);
    assert!(packet.packet_hash_matches());
    packet.validate().unwrap();
    packet.check_drift().unwrap();

    // Deterministic: drafting the same core twice seals identically.
    let again = ActionPacket::draft(w1_draft()).unwrap();
    assert_eq!(again.packet_hash, packet.packet_hash);

    let json = serde_json::to_string(&packet).unwrap();
    let parsed: ActionPacket = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed, packet);
}

#[test]
fn approval_binds_hash_scope_and_expiry() {
    let mut packet = ActionPacket::draft(w1_draft()).unwrap();
    let bound_hash = packet.packet_hash.clone();
    let capability = packet.approve(commander(), NOW, EXPIRY).unwrap().clone();
    assert_eq!(capability.packet_hash, bound_hash);
    assert_eq!(
        capability.scope,
        CapabilityScope {
            write_class: WriteClass::PullRequest,
            target: "payments/main".to_string(),
        }
    );
    assert_eq!(capability.expires_at_ms, EXPIRY);
    assert_eq!(capability.capability_id.len(), 64);
    assert!(matches!(packet.state, ActionState::Approved { .. }));
    assert_eq!(
        packet.state.capability(),
        Some(&capability),
        "approved state expiry and capability expiry agree"
    );
    // Approval must not change the sealed hash.
    assert_eq!(packet.packet_hash, bound_hash);
    assert!(packet.packet_hash_matches());
}

#[test]
fn author_cannot_approve_own_packet() {
    let mut packet = ActionPacket::draft(w1_draft()).unwrap();
    let self_approval = ActorRef::new("fixer-1", CommanderRole::Commander, "sess-other");
    let err = packet.approve(self_approval, NOW, EXPIRY).unwrap_err();
    assert!(
        matches!(err, IncidentError::AuthorIsApprover { .. }),
        "{err:?}"
    );
    // No transition: a different human can still approve this draft.
    assert_eq!(packet.state, ActionState::Draft);
    packet.approve(commander(), NOW, EXPIRY).unwrap();
}

#[test]
fn drift_at_approval_refuses_the_packet() {
    let mut packet = ActionPacket::draft(w1_draft()).unwrap();
    packet.rollback = "revert something else".to_string();
    assert!(!packet.packet_hash_matches());
    assert!(matches!(
        packet.check_drift(),
        Err(IncidentError::HashMismatch { .. })
    ));
    let err = packet.approve(commander(), NOW, EXPIRY).unwrap_err();
    assert!(matches!(err, IncidentError::HashMismatch { .. }), "{err:?}");
    assert!(matches!(
        packet.state,
        ActionState::Refused {
            reason: RefusalReason::HashMismatch,
            ..
        }
    ));
}

#[test]
fn consume_executes_exactly_once() {
    let mut packet = approved_w1();
    let capability = packet.state.capability().unwrap().clone();
    packet
        .consume_capability(&capability.packet_hash, &capability.scope, NOW + 1)
        .unwrap();
    assert_eq!(
        packet.state,
        ActionState::Executed {
            executed_at_ms: NOW + 1
        }
    );
    // Single-use: the same capability presented again is spent.
    let err = packet
        .consume_capability(&capability.packet_hash, &capability.scope, NOW + 2)
        .unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidTransition { .. }),
        "{err:?}"
    );
    assert!(matches!(packet.state, ActionState::Executed { .. }));
}

#[test]
fn consume_from_draft_has_no_capability_to_spend() {
    let mut packet = ActionPacket::draft(w1_draft()).unwrap();
    let hash = packet.packet_hash.clone();
    let scope = packet.action.scope();
    let err = packet
        .consume_capability(&hash, &scope, NOW + 1)
        .unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidTransition { .. }),
        "{err:?}"
    );
    assert_eq!(packet.state, ActionState::Draft);
}

#[test]
fn expired_capability_is_refused_at_and_after_expiry() {
    let mut packet = approved_w1();
    let capability = packet.state.capability().unwrap().clone();
    let err = packet
        .consume_capability(&capability.packet_hash, &capability.scope, EXPIRY)
        .unwrap_err();
    assert!(
        matches!(err, IncidentError::ExpiredCapability { .. }),
        "{err:?}"
    );
    assert!(matches!(
        packet.state,
        ActionState::Refused {
            reason: RefusalReason::ExpiredCapability,
            ..
        }
    ));
    // One millisecond before expiry the same shape succeeds.
    let mut packet = approved_w1();
    let capability = packet.state.capability().unwrap().clone();
    packet
        .consume_capability(&capability.packet_hash, &capability.scope, EXPIRY - 1)
        .unwrap();
    assert!(matches!(packet.state, ActionState::Executed { .. }));
}

#[test]
fn drifted_packet_is_refused_at_consumption() {
    // Presented hash is not the bound hash.
    let mut packet = approved_w1();
    let capability = packet.state.capability().unwrap().clone();
    let err = packet
        .consume_capability("otherhash", &capability.scope, NOW + 1)
        .unwrap_err();
    assert!(matches!(err, IncidentError::HashMismatch { .. }), "{err:?}");
    assert!(matches!(
        packet.state,
        ActionState::Refused {
            reason: RefusalReason::HashMismatch,
            ..
        }
    ));

    // Core fields edited after approval drift against the bound hash.
    let mut packet = approved_w1();
    let capability = packet.state.capability().unwrap().clone();
    packet.rollback = "quietly edited rollback".to_string();
    let err = packet
        .consume_capability(&capability.packet_hash, &capability.scope, NOW + 1)
        .unwrap_err();
    assert!(matches!(err, IncidentError::HashMismatch { .. }), "{err:?}");
    assert!(matches!(
        packet.state,
        ActionState::Refused {
            reason: RefusalReason::HashMismatch,
            ..
        }
    ));
}

#[test]
fn out_of_scope_consumption_is_refused() {
    let mut packet = approved_w1();
    let capability = packet.state.capability().unwrap().clone();
    let wrong_scope = CapabilityScope {
        write_class: WriteClass::CommandDraft,
        target: "payments/main".to_string(),
    };
    let err = packet
        .consume_capability(&capability.packet_hash, &wrong_scope, NOW + 1)
        .unwrap_err();
    assert!(
        matches!(err, IncidentError::ScopeMismatch { .. }),
        "{err:?}"
    );
    assert!(matches!(
        packet.state,
        ActionState::Refused {
            reason: RefusalReason::ScopeMismatch,
            ..
        }
    ));
}

#[test]
fn role_separation_is_checked_at_draft() {
    // A W1 draft must be authored by the fixer role.
    let mut draft = w1_draft();
    draft.proposed_by = investigator();
    assert!(matches!(
        ActionPacket::draft(draft),
        Err(IncidentError::RoleMismatch { .. })
    ));

    // A W3 draft must be authored by the comms role.
    let comms_by_fixer = ActionPacketDraft {
        action: ProposedAction::CommsDraft {
            channel: "status-page".to_string(),
            draft_text: "Investigating elevated charge failures.".to_string(),
        },
        proposed_by: fixer(),
        verify: None,
        rollback: String::new(),
        ..w1_draft()
    };
    assert!(matches!(
        ActionPacket::draft(comms_by_fixer),
        Err(IncidentError::RoleMismatch { .. })
    ));

    // The verifier is never the author (fixer≠verifier).
    let mut draft = w1_draft();
    draft.verify = Some(VerifyEvidence::new(
        "cargo test",
        "outhash",
        ActorRef::new("fixer-1", CommanderRole::Verifier, "sess-other"),
    ));
    assert!(matches!(
        ActionPacket::draft(draft),
        Err(IncidentError::VerifierIsAuthor { .. })
    ));

    // Verify evidence must come from the verifier role.
    let mut draft = w1_draft();
    draft.verify = Some(VerifyEvidence::new(
        "cargo test",
        "outhash",
        ActorRef::new("ver-1", CommanderRole::Investigator, "sess-ver"),
    ));
    assert!(matches!(
        ActionPacket::draft(draft),
        Err(IncidentError::RoleMismatch { .. })
    ));
}

#[test]
fn human_refusal_and_terminal_states() {
    let mut packet = ActionPacket::draft(w1_draft()).unwrap();
    packet
        .refuse(RefusalReason::RejectedByCommander, "blast too wide", NOW)
        .unwrap();
    assert!(matches!(
        packet.state,
        ActionState::Refused {
            reason: RefusalReason::RejectedByCommander,
            ..
        }
    ));
    // Refused is terminal: no approve, no re-refuse.
    assert!(packet.approve(commander(), NOW, EXPIRY).is_err());
    assert!(
        packet
            .refuse(RefusalReason::RejectedByCommander, "again", NOW)
            .is_err()
    );
}

#[test]
fn expiry_must_be_in_the_future_to_approve() {
    let mut packet = ActionPacket::draft(w1_draft()).unwrap();
    let err = packet.approve(commander(), NOW, NOW).unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidExpiry { .. }),
        "{err:?}"
    );
    assert_eq!(packet.state, ActionState::Draft);
}

fn all_class_actions() -> Vec<ActionPacket> {
    let command = ActionPacketDraft {
        id: "act-w2".to_string(),
        action: ProposedAction::CommandDraft {
            command: "deploy revert payments@a1b2c3".to_string(),
            target: "payments-service".to_string(),
            dry_run_preview: Some("would roll back 1 release".to_string()),
        },
        verify: None,
        rollback: "re-deploy payments@a1b2c3".to_string(),
        proposed_by: investigator(),
        ..w1_draft()
    };
    let comms_draft = ActionPacketDraft {
        id: "act-w3".to_string(),
        action: ProposedAction::CommsDraft {
            channel: "status-page".to_string(),
            draft_text: "Investigating elevated charge failures.".to_string(),
        },
        verify: None,
        rollback: String::new(),
        proposed_by: comms(),
        ..w1_draft()
    };
    let accept = ActionPacketDraft {
        id: "act-w4".to_string(),
        action: ProposedAction::HypothesisAccept {
            hypothesis: hypothesis(),
        },
        verify: None,
        rollback: String::new(),
        proposed_by: investigator(),
        ..w1_draft()
    };
    vec![
        ActionPacket::draft(w1_draft()).unwrap(),
        ActionPacket::draft(command).unwrap(),
        ActionPacket::draft(comms_draft).unwrap(),
        ActionPacket::draft(accept).unwrap(),
    ]
}

#[test]
fn write_classes_map_to_scopes_as_data() {
    let actions = all_class_actions();
    let classes: Vec<WriteClass> = actions.iter().map(|a| a.action.write_class()).collect();
    assert_eq!(
        classes,
        vec![
            WriteClass::PullRequest,
            WriteClass::CommandDraft,
            WriteClass::CommsDraft,
            WriteClass::HypothesisAccept,
        ]
    );
    assert_eq!(actions[1].action.scope().target, "payments-service");
    assert_eq!(actions[2].action.scope().target, "status-page");
    assert_eq!(actions[3].action.scope().target, "hyp-1");
    for action in &actions {
        assert!(action.packet_hash_matches());
        assert_eq!(action.state, ActionState::Draft);
    }
}

#[test]
fn incident_packet_mints_verifies_and_detects_tamper() {
    let packet =
        IncidentPacket::mint("inc-1", bundle(), vec![hypothesis()], all_class_actions()).unwrap();
    assert_eq!(packet.format, INCIDENT_PACKET_FORMAT);
    assert_eq!(packet.content_hash.len(), 64);
    packet.verify().unwrap();
    assert!(packet.content_hash_matches());
    assert_eq!(
        packet.find_action("act-w2").unwrap().action.write_class(),
        WriteClass::CommandDraft
    );
    assert!(packet.find_action("missing").is_none());

    let parsed = IncidentPacket::parse(&packet.to_canonical_json()).unwrap();
    assert_eq!(parsed, packet);

    // Tampering with a contained action breaks verification even
    // before the incident content hash is consulted.
    let mut tampered = packet.clone();
    tampered.actions[0].rollback = "edited after mint".to_string();
    assert!(matches!(
        tampered.verify(),
        Err(IncidentError::HashMismatch { .. })
    ));
    assert!(IncidentPacket::parse(&tampered.to_canonical_json()).is_err());

    // Unknown format is refused even with a self-consistent hash.
    let mut wrong_format = packet;
    wrong_format.format = "mn-incident-packet/0".to_string();
    wrong_format.reseal_content_hash();
    assert!(matches!(
        wrong_format.verify(),
        Err(IncidentError::UnsupportedFormat(_))
    ));
}

#[test]
fn incident_packet_cross_checks_actions() {
    // An action drafted for another incident cannot join this packet.
    let mut foreign = w1_draft();
    foreign.incident_id = "inc-other".to_string();
    let foreign = ActionPacket::draft(foreign).unwrap();
    assert!(matches!(
        IncidentPacket::mint("inc-1", bundle(), vec![], vec![foreign]),
        Err(IncidentError::IncidentMismatch { .. })
    ));

    // Nor can one pinned to another bundle revision.
    let mut foreign = w1_draft();
    foreign.bundle_ref = BundleRef::new("payments-incident", 8, "bundlehash8");
    let foreign = ActionPacket::draft(foreign).unwrap();
    assert!(matches!(
        IncidentPacket::mint("inc-1", bundle(), vec![], vec![foreign]),
        Err(IncidentError::BundleMismatch { .. })
    ));

    // Nor one whose hash no longer seals its fields.
    let mut drifted = ActionPacket::draft(w1_draft()).unwrap();
    drifted.id = "act-w1-edited".to_string();
    assert!(matches!(
        IncidentPacket::mint("inc-1", bundle(), vec![], vec![drifted]),
        Err(IncidentError::HashMismatch { .. })
    ));
}

#[test]
fn wire_names_round_trip() {
    for (class, name) in [
        (WriteClass::PullRequest, "W1"),
        (WriteClass::CommandDraft, "W2"),
        (WriteClass::CommsDraft, "W3"),
        (WriteClass::HypothesisAccept, "W4"),
    ] {
        assert_eq!(class.to_string(), name);
        assert_eq!(name.parse::<WriteClass>().unwrap(), class);
    }
    assert_eq!(
        "verifier".parse::<CommanderRole>().unwrap(),
        CommanderRole::Verifier
    );
    assert_eq!(CommanderRole::Comms.to_string(), "comms");
    assert!("nope".parse::<WriteClass>().is_err());
    assert!("nope".parse::<CommanderRole>().is_err());
}

#[test]
fn build_packet_seals_hash_and_starts_every_action_draft() {
    let packet = build_packet(
        bundle(),
        vec![hypothesis()],
        vec![w1_proposed(), w2_proposed()],
        fixer(),
    )
    .unwrap();
    assert_eq!(packet.format, INCIDENT_PACKET_FORMAT);
    assert_eq!(packet.id, "payments-incident");
    assert_eq!(packet.bundle_ref, bundle());
    assert_eq!(packet.hypothesis_refs, vec![hypothesis()]);
    // Sealed with the existing content-hash function, and verifiable.
    assert_eq!(packet.content_hash.len(), 64);
    assert_eq!(packet.content_hash, compute_content_hash(&packet));
    assert!(packet.content_hash_matches());
    packet.verify().unwrap();
    assert_eq!(packet.actions.len(), 2);
    assert_eq!(packet.actions[0].id, "payments-incident-act-1-w1");
    assert_eq!(packet.actions[1].id, "payments-incident-act-2-w2");
    for action in &packet.actions {
        assert_eq!(action.state, ActionState::Draft);
        assert_eq!(action.incident_id, packet.id);
        assert_eq!(action.proposed_by, fixer());
        assert!(action.packet_hash_matches());
    }
    // Rollback is stamped from each action's own identifiers (W1/W2).
    assert_eq!(
        packet.actions[0].rollback,
        "revert diffhash (branch fix/charge-retry)"
    );
    assert_eq!(
        packet.actions[1].rollback,
        "reverse `deploy revert payments@a1b2c3` on payments-service"
    );
    // Deterministic: rebuilding the same inputs seals identically.
    let again = build_packet(
        bundle(),
        vec![hypothesis()],
        vec![w1_proposed(), w2_proposed()],
        fixer(),
    )
    .unwrap();
    assert_eq!(again, packet);
}

#[test]
fn build_packet_refuses_wrong_role_author() {
    // W1 must be proposed by the fixer role.
    let err = build_packet(bundle(), vec![], vec![w1_proposed()], investigator()).unwrap_err();
    assert!(
        matches!(
            err,
            IncidentError::RoleMismatch {
                found: CommanderRole::Investigator,
                ..
            }
        ),
        "{err:?}"
    );

    // W3 must be proposed by the comms role.
    let w3 = ProposedAction::CommsDraft {
        channel: "status-page".to_string(),
        draft_text: "Investigating elevated charge failures.".to_string(),
    };
    assert!(matches!(
        build_packet(bundle(), vec![], vec![w3.clone()], fixer()),
        Err(IncidentError::RoleMismatch {
            found: CommanderRole::Fixer,
            ..
        })
    ));

    // W4 must be proposed by an investigator.
    let w4 = ProposedAction::HypothesisAccept {
        hypothesis: hypothesis(),
    };
    assert!(matches!(
        build_packet(bundle(), vec![hypothesis()], vec![w4], fixer()),
        Err(IncidentError::RoleMismatch {
            found: CommanderRole::Fixer,
            ..
        })
    ));

    // W2 may be proposed by any role, comms included...
    let packet = build_packet(bundle(), vec![], vec![w2_proposed()], comms()).unwrap();
    assert_eq!(packet.actions.len(), 1);
    assert_eq!(packet.actions[0].state, ActionState::Draft);
    packet.verify().unwrap();

    // ...but "any role" still requires a named principal.
    let anonymous = ActorRef::new("", CommanderRole::Fixer, "sess-anon");
    assert!(matches!(
        build_packet(bundle(), vec![], vec![w3], anonymous),
        Err(IncidentError::EmptyField { .. })
    ));
}

#[test]
fn packet_summary_counts_by_state_and_class_and_finds_oldest_expiry() {
    let mut packet =
        IncidentPacket::mint("inc-1", bundle(), vec![hypothesis()], all_class_actions()).unwrap();
    packet.actions[0].approve(commander(), NOW, EXPIRY).unwrap();
    packet.actions[1]
        .approve(commander(), NOW, EXPIRY + 500_000)
        .unwrap();
    let capability = packet.actions[1].state.capability().unwrap().clone();
    packet.actions[1]
        .consume_capability(&capability.packet_hash, &capability.scope, NOW + 1)
        .unwrap();
    packet.actions[2]
        .refuse(RefusalReason::RejectedByCommander, "wording", NOW)
        .unwrap();
    // act-w4 stays Draft.

    let summary = packet_summary(&packet);
    assert_eq!(summary.incident_id, "inc-1");
    assert_eq!(summary.hypothesis_count, 1);
    assert_eq!(summary.action_count, 4);
    assert_eq!(summary.draft_count, 1);
    assert_eq!(summary.approved_count, 1);
    assert_eq!(summary.executed_count, 1);
    assert_eq!(summary.refused_count, 1);
    assert_eq!(summary.w1_count, 1);
    assert_eq!(summary.w2_count, 1);
    assert_eq!(summary.w3_count, 1);
    assert_eq!(summary.w4_count, 1);
    assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));

    // A fresh build is all Draft with no live expiry; an empty
    // packet counts zero everywhere.
    let built = build_packet(bundle(), vec![], vec![w1_proposed()], fixer()).unwrap();
    let summary = packet_summary(&built);
    assert_eq!(summary.draft_count, 1);
    assert_eq!(summary.w1_count, 1);
    assert_eq!(summary.oldest_expiry_ms, None);

    let empty = IncidentPacket::mint("inc-empty", bundle(), vec![], vec![]).unwrap();
    let summary = packet_summary(&empty);
    assert_eq!(summary.action_count, 0);
    assert_eq!(summary.draft_count + summary.approved_count, 0);
    assert_eq!(summary.executed_count + summary.refused_count, 0);
    assert_eq!(summary.oldest_expiry_ms, None);
}

#[test]
fn render_packet_summary_text_is_exact_for_an_all_draft_packet() {
    let packet = build_packet(
        bundle(),
        vec![hypothesis()],
        vec![w1_proposed(), w2_proposed()],
        fixer(),
    )
    .unwrap();
    let text = render_packet_summary_text(&packet_summary(&packet));
    assert_eq!(
        text,
        "packet actions=2 hypotheses=1\ndraft=2 approved=0 executed=0 refused=0"
    );
}

#[test]
fn render_packet_summary_text_is_exact_across_every_state() {
    let mut packet = build_packet(
        bundle(),
        vec![hypothesis()],
        vec![w1_proposed(), w2_proposed(), w2_proposed(), w2_proposed()],
        fixer(),
    )
    .unwrap();
    // act-1 (W1) stays Draft; the three W2 actions take the other states.
    approve_action(
        &mut packet,
        "payments-incident-act-2-w2",
        commander(),
        NOW,
        EXPIRY,
    )
    .unwrap();
    execute_action(&mut packet, "payments-incident-act-2-w2", NOW + 1).unwrap();
    refuse_action(
        &mut packet,
        "payments-incident-act-3-w2",
        RefusalReason::RejectedByCommander,
        "blast too wide",
        NOW,
    )
    .unwrap();
    approve_action(
        &mut packet,
        "payments-incident-act-4-w2",
        commander(),
        NOW,
        EXPIRY,
    )
    .unwrap();

    let text = render_packet_summary_text(&packet_summary(&packet));
    assert_eq!(
        text,
        "packet actions=4 hypotheses=1\ndraft=1 approved=1 executed=1 refused=1"
    );
}

fn packet_for_transitions() -> IncidentPacket {
    IncidentPacket::mint("inc-1", bundle(), vec![hypothesis()], all_class_actions()).unwrap()
}

#[test]
fn approve_action_helper_approves_and_reseals() {
    let mut packet = packet_for_transitions();
    assert_eq!(packet_summary(&packet).draft_count, 4);

    approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
    let action = packet.find_action("act-w1").unwrap();
    assert!(matches!(action.state, ActionState::Approved { .. }));
    let capability = action.state.capability().unwrap();
    assert_eq!(capability.packet_hash, action.packet_hash);
    assert_eq!(capability.expires_at_ms, EXPIRY);

    // Re-sealed onto the new state: the packet still verifies.
    packet.verify().unwrap();
    let summary = packet_summary(&packet);
    assert_eq!(summary.draft_count, 3);
    assert_eq!(summary.approved_count, 1);
    assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));

    // The method form drives the same transition on another action.
    packet
        .approve_action("act-w2", commander(), NOW, EXPIRY + 1)
        .unwrap();
    packet.verify().unwrap();
    let summary = packet_summary(&packet);
    assert_eq!(summary.approved_count, 2);
    assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));
}

#[test]
fn execute_and_refuse_helpers_drive_the_lifecycle() {
    let mut packet = packet_for_transitions();
    approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
    execute_action(&mut packet, "act-w1", NOW + 1).unwrap();
    assert!(matches!(
        packet.find_action("act-w1").unwrap().state,
        ActionState::Executed {
            executed_at_ms
        } if executed_at_ms == NOW + 1
    ));
    packet.verify().unwrap();

    refuse_action(
        &mut packet,
        "act-w2",
        RefusalReason::RejectedByCommander,
        "blast too wide",
        NOW,
    )
    .unwrap();
    assert!(matches!(
        packet.find_action("act-w2").unwrap().state,
        ActionState::Refused {
            reason: RefusalReason::RejectedByCommander,
            ..
        }
    ));
    packet.verify().unwrap();

    let summary = packet_summary(&packet);
    assert_eq!(summary.executed_count, 1);
    assert_eq!(summary.refused_count, 1);
    assert_eq!(summary.draft_count, 2);
    assert_eq!(summary.approved_count, 0);
    assert_eq!(summary.oldest_expiry_ms, None);
}

#[test]
fn transition_action_clones_and_leaves_the_original_draft() {
    let packet = packet_for_transitions();
    let transitioned = transition_action(
        &packet,
        "act-w3",
        ActionTransition::Approve {
            approver: commander(),
            now_ms: NOW,
            expires_at_ms: EXPIRY,
        },
    )
    .unwrap();

    // The input packet is untouched and still verifies as minted.
    assert_eq!(
        packet.find_action("act-w3").unwrap().state,
        ActionState::Draft
    );
    assert_eq!(packet_summary(&packet).draft_count, 4);
    packet.verify().unwrap();

    // The returned packet carries the transition and verifies.
    assert!(matches!(
        transitioned.find_action("act-w3").unwrap().state,
        ActionState::Approved { .. }
    ));
    let summary = packet_summary(&transitioned);
    assert_eq!(summary.approved_count, 1);
    assert_eq!(summary.draft_count, 3);
    assert_eq!(summary.oldest_expiry_ms, Some(EXPIRY));
    transitioned.verify().unwrap();
}

#[test]
fn helpers_refuse_illegal_transitions_per_action_rules() {
    let mut packet = packet_for_transitions();

    // The author-as-approver rule is the action's own, via the helper.
    let self_approval = ActorRef::new("fixer-1", CommanderRole::Commander, "sess-other");
    let err = approve_action(&mut packet, "act-w1", self_approval, NOW, EXPIRY).unwrap_err();
    assert!(
        matches!(err, IncidentError::AuthorIsApprover { .. }),
        "{err:?}"
    );
    assert_eq!(
        packet.find_action("act-w1").unwrap().state,
        ActionState::Draft
    );

    // Executing a draft has no capability to spend.
    let err = execute_action(&mut packet, "act-w1", NOW + 1).unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidTransition { .. }),
        "{err:?}"
    );
    assert_eq!(
        packet.find_action("act-w1").unwrap().state,
        ActionState::Draft
    );

    // Approving an already-approved action is illegal.
    approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
    let err = approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidTransition { .. }),
        "{err:?}"
    );

    // Terminal states refuse every further transition.
    execute_action(&mut packet, "act-w1", NOW + 1).unwrap();
    let err = refuse_action(
        &mut packet,
        "act-w1",
        RefusalReason::RejectedByCommander,
        "too late",
        NOW,
    )
    .unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidTransition { .. }),
        "{err:?}"
    );
    let err = execute_action(&mut packet, "act-w1", NOW + 2).unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidTransition { .. }),
        "{err:?}"
    );
    packet.verify().unwrap();

    // The pure form refuses the same illegal transition and
    // leaves its input untouched.
    let packet = packet_for_transitions();
    let err = transition_action(
        &packet,
        "act-w1",
        ActionTransition::Execute { now_ms: NOW + 1 },
    )
    .unwrap_err();
    assert!(
        matches!(err, IncidentError::InvalidTransition { .. }),
        "{err:?}"
    );
    assert_eq!(packet_summary(&packet).draft_count, 4);
}

#[test]
fn execute_at_expiry_is_refused_and_counts_as_refused() {
    let mut packet = packet_for_transitions();
    approve_action(&mut packet, "act-w1", commander(), NOW, EXPIRY).unwrap();
    let err = execute_action(&mut packet, "act-w1", EXPIRY).unwrap_err();
    assert!(
        matches!(err, IncidentError::ExpiredCapability { .. }),
        "{err:?}"
    );
    assert!(matches!(
        packet.find_action("act-w1").unwrap().state,
        ActionState::Refused {
            reason: RefusalReason::ExpiredCapability,
            ..
        }
    ));
    // The failed attempt spent the capability, and the packet was
    // re-sealed onto that refusal.
    let summary = packet_summary(&packet);
    assert_eq!(summary.refused_count, 1);
    assert_eq!(summary.approved_count, 0);
    assert_eq!(summary.oldest_expiry_ms, None);
    packet.verify().unwrap();
}

#[test]
fn helpers_refuse_unknown_action_ids() {
    let mut packet = packet_for_transitions();
    let errors = [
        approve_action(&mut packet, "missing", commander(), NOW, EXPIRY).unwrap_err(),
        refuse_action(
            &mut packet,
            "missing",
            RefusalReason::RejectedByCommander,
            "gone",
            NOW,
        )
        .unwrap_err(),
        execute_action(&mut packet, "missing", NOW).unwrap_err(),
    ];
    for err in errors {
        assert!(
            matches!(err, IncidentError::ActionNotFound { ref action_id } if action_id == "missing"),
            "{err:?}"
        );
    }
    let err = transition_action(
        &packet,
        "missing",
        ActionTransition::Refuse {
            reason: RefusalReason::RejectedByCommander,
            detail: "gone".to_string(),
            now_ms: NOW,
        },
    )
    .unwrap_err();
    assert!(
        matches!(err, IncidentError::ActionNotFound { .. }),
        "{err:?}"
    );
    // Nothing changed and the packet still verifies as minted.
    assert_eq!(packet_summary(&packet).draft_count, 4);
    packet.verify().unwrap();
}
