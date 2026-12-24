use super::*;

const BUILT_AT_MS: i64 = 1_700_000_000_000;
const EXPIRES_AT_MS: i64 = BUILT_AT_MS + 86_400_000;

fn scope() -> PersonaScope {
    PersonaScope::new(ScopeKind::Service, "payments/refunds")
}

fn evidence() -> EvidenceRef {
    EvidenceRef::at("CODEOWNERS", "a1b2c3d4e5f60718", Some(12))
}

fn facet(subject_key: &str) -> PersonaFacet {
    PersonaFacet::new(subject_key, IdentityStrength::Strong, vec![evidence()])
}

fn valid_build() -> PersonaCardBuild {
    PersonaCardBuild {
        scope: scope(),
        world_ref: "a1b2c3d4e5f60718".to_string(),
        deriving_principal_key: "principal-key-1".to_string(),
        derivation_version: "derivation/1".to_string(),
        expires_at_ms: EXPIRES_AT_MS,
        built_at_ms: BUILT_AT_MS,
        declared_facets: vec![facet("team-payments")],
        derived_facets: vec![
            facet("contributor-a").with_basis_summary("41% surviving lines, 23 touches"),
        ],
        attested_facets: vec![PersonaFacet::attested(
            "deputy-b",
            IdentityStrength::Strong,
            vec![evidence()],
            "verifier-c",
        )],
        operational_facets: vec![facet("payments-primary")],
    }
}

fn evidence_facet(subject_key: &str) -> PersonaEvidenceFacet {
    PersonaEvidenceFacet::new(
        subject_key,
        IdentityStrength::Strong,
        vec![PersonaEvidenceRef::new(evidence())],
    )
}

fn valid_evidence_inputs() -> PersonaEvidenceInputs {
    PersonaEvidenceInputs {
        scope: scope(),
        world_ref: "a1b2c3d4e5f60718".to_string(),
        deriving_principal_key: "principal-key-1".to_string(),
        built_at_ms: BUILT_AT_MS,
        expires_at_ms: EXPIRES_AT_MS,
        declared_facets: vec![evidence_facet("team-payments")],
        derived_facets: vec![
            evidence_facet("contributor-a").with_basis_summary("41% surviving lines, 23 touches"),
        ],
        attested_facets: vec![PersonaEvidenceFacet::attested(
            "deputy-b",
            IdentityStrength::Strong,
            vec![PersonaEvidenceRef::new(evidence())],
            "verifier-c",
        )],
        operational_facets: vec![evidence_facet("payments-primary")],
    }
}

#[test]
fn display_name_comes_from_scope_and_world_only() {
    let card = build_persona_card(valid_build()).unwrap();
    assert_eq!(
        card.display_name(),
        "payments/refunds expertise model @a1b2c3d4e5f6"
    );
    assert_eq!(
        scope_derived_display_name(&scope(), "a1b2c3d4e5f60718").unwrap(),
        card.display_name()
    );
    assert!(
        card.banner()
            .contains("SYNTHETIC payments/refunds expertise model")
    );
    assert!(card.banner().contains("not a person; cannot approve"));
}

#[test]
fn layers_stay_in_separate_vecs() {
    let card = build_persona_card(valid_build()).unwrap();
    assert_eq!(card.declared_facets()[0].subject_key, "team-payments");
    assert_eq!(card.derived_facets()[0].subject_key, "contributor-a");
    assert_eq!(card.attested_facets()[0].subject_key, "deputy-b");
    assert_eq!(card.operational_facets()[0].subject_key, "payments-primary");
    assert_eq!(card.facets(FacetLayer::Operational).len(), 1);
    assert_eq!(card.evidence_refs().len(), 4);
}

#[test]
fn attested_facet_requires_verifier_ref() {
    let mut build = valid_build();
    build.attested_facets = vec![facet("deputy-b")];
    assert_eq!(
        build_persona_card(build),
        Err(PersonaError::MissingVerifierRef {
            subject_key: "deputy-b".to_string(),
        })
    );

    let mut build = valid_build();
    build.attested_facets = vec![PersonaFacet::attested(
        "deputy-b",
        IdentityStrength::Weak,
        vec![evidence()],
        "  ",
    )];
    assert!(matches!(
        build_persona_card(build),
        Err(PersonaError::MissingVerifierRef { .. })
    ));
}

#[test]
fn verifier_ref_on_non_attested_facet_is_rejected() {
    let mut sneaky = facet("contributor-a");
    sneaky.verifier_ref = Some("verifier-c".to_string());
    let mut build = valid_build();
    build.derived_facets = vec![sneaky];
    assert_eq!(
        build_persona_card(build),
        Err(PersonaError::UnexpectedVerifierRef {
            layer: FacetLayer::Derived,
            subject_key: "contributor-a".to_string(),
        })
    );
}

#[test]
fn facet_without_evidence_is_rejected() {
    let mut build = valid_build();
    build.declared_facets = vec![PersonaFacet::new(
        "team-payments",
        IdentityStrength::Strong,
        Vec::new(),
    )];
    assert_eq!(
        build_persona_card(build),
        Err(PersonaError::MissingEvidenceRef {
            layer: FacetLayer::Declared,
            subject_key: "team-payments".to_string(),
        })
    );

    let mut build = valid_build();
    build.derived_facets = vec![PersonaFacet::new(
        "contributor-a",
        IdentityStrength::Strong,
        vec![EvidenceRef::new("  ")],
    )];
    assert!(matches!(
        build_persona_card(build),
        Err(PersonaError::EmptyEvidenceSource { .. })
    ));

    let mut build = valid_build();
    build.derived_facets = vec![PersonaFacet::new(
        "contributor-a",
        IdentityStrength::Strong,
        vec![EvidenceRef::at("src/lib.rs", "a1b2c3d4", Some(0))],
    )];
    assert!(matches!(
        build_persona_card(build),
        Err(PersonaError::InvalidEvidenceLine { .. })
    ));
}

#[test]
fn expired_card_is_invalid() {
    let mut build = valid_build();
    build.expires_at_ms = BUILT_AT_MS;
    assert_eq!(
        build_persona_card(build),
        Err(PersonaError::ExpiredAtBuild {
            expires_at_ms: BUILT_AT_MS,
            built_at_ms: BUILT_AT_MS,
        })
    );

    let card = build_persona_card(valid_build()).unwrap();
    assert!(card.validate(EXPIRES_AT_MS - 1).is_ok());
    assert!(card.is_expired(EXPIRES_AT_MS));
    assert_eq!(
        card.validate(EXPIRES_AT_MS),
        Err(PersonaError::CardExpired {
            expires_at_ms: EXPIRES_AT_MS,
            now_ms: EXPIRES_AT_MS,
        })
    );
}

#[test]
fn authority_flags_are_zero_by_construction() {
    let card = build_persona_card(valid_build()).unwrap();
    let authority = card.authority();
    assert!(!authority.can_approve());
    assert!(!authority.can_attest());
    assert!(!authority.can_be_assigned());
    assert!(!authority.can_be_paged());
    assert!(!authority.can_grant_access());
    assert!(authority.has_zero_authority());
    assert!(authority.can_pre_review_advisory());
    assert!(authority.can_rehearse());

    let mut tampered = card.clone();
    tampered.authority = ZeroAuthority {
        can_approve: true,
        ..ZeroAuthority::new()
    };
    assert_eq!(
        tampered.validate(BUILT_AT_MS),
        Err(PersonaError::NonZeroAuthority)
    );
}

#[test]
fn tampered_display_name_is_rejected() {
    let mut card = build_persona_card(valid_build()).unwrap();
    card.display_name = "a-person-name expertise model @a1b2c3d4e5f6".to_string();
    assert!(matches!(
        card.validate(BUILT_AT_MS),
        Err(PersonaError::DisplayNameMismatch { .. })
    ));
}

#[test]
fn blank_build_fields_are_rejected() {
    let mut build = valid_build();
    build.scope.reference = "  ".to_string();
    assert_eq!(
        build_persona_card(build),
        Err(PersonaError::EmptyScopeReference)
    );

    let mut build = valid_build();
    build.world_ref = String::new();
    assert_eq!(build_persona_card(build), Err(PersonaError::EmptyWorldRef));

    let mut build = valid_build();
    build.derivation_version = " ".to_string();
    assert_eq!(
        build_persona_card(build),
        Err(PersonaError::EmptyDerivationVersion)
    );

    let mut build = valid_build();
    build.deriving_principal_key = String::new();
    assert_eq!(
        build_persona_card(build),
        Err(PersonaError::EmptyDerivingPrincipalKey)
    );
}

#[test]
fn evidence_builder_builds_card_with_scope_derived_name_and_const_derivation_version() {
    let card = build_persona_card_from_evidence(valid_evidence_inputs()).unwrap();
    assert_eq!(
        card.display_name(),
        "payments/refunds expertise model @a1b2c3d4e5f6"
    );
    assert_eq!(card.derivation_version(), PERSONA_DERIVATION_VERSION);
    assert_eq!(card.expires_at_ms(), EXPIRES_AT_MS);
    assert_eq!(card.declared_facets()[0].subject_key, "team-payments");
    assert_eq!(card.derived_facets()[0].subject_key, "contributor-a");
    assert_eq!(card.attested_facets()[0].subject_key, "deputy-b");
    assert_eq!(
        card.attested_facets()[0].verifier_ref.as_deref(),
        Some("verifier-c")
    );
    assert_eq!(card.operational_facets()[0].subject_key, "payments-primary");
    assert!(card.validate(BUILT_AT_MS).is_ok());
}

#[test]
fn evidence_builder_rejects_attested_facet_without_verifier() {
    let mut inputs = valid_evidence_inputs();
    inputs.attested_facets = vec![evidence_facet("deputy-b")];
    assert_eq!(
        build_persona_card_from_evidence(inputs),
        Err(PersonaError::MissingVerifierRef {
            subject_key: "deputy-b".to_string(),
        })
    );

    let mut inputs = valid_evidence_inputs();
    inputs.attested_facets = vec![PersonaEvidenceFacet::attested(
        "deputy-b",
        IdentityStrength::Weak,
        vec![PersonaEvidenceRef::new(evidence())],
        "  ",
    )];
    assert!(matches!(
        build_persona_card_from_evidence(inputs),
        Err(PersonaError::MissingVerifierRef { .. })
    ));
}

#[test]
fn evidence_builder_skips_expired_evidence_without_downgrading_layer() {
    let mut inputs = valid_evidence_inputs();
    // Sole attested evidence expired at the build instant: the
    // facet is skipped, not moved into the derived layer.
    inputs.attested_facets = vec![PersonaEvidenceFacet::attested(
        "deputy-b",
        IdentityStrength::Strong,
        vec![PersonaEvidenceRef::expiring(evidence(), BUILT_AT_MS)],
        "verifier-c",
    )];
    // One expired and one live reference: the facet survives on
    // its live evidence only.
    inputs.derived_facets = vec![PersonaEvidenceFacet::new(
        "contributor-a",
        IdentityStrength::Strong,
        vec![
            PersonaEvidenceRef::expiring(
                EvidenceRef::at("src/stale.rs", "a1b2c3d4e5f60718", Some(1)),
                BUILT_AT_MS - 1,
            ),
            PersonaEvidenceRef::expiring(evidence(), EXPIRES_AT_MS),
        ],
    )];
    let card = build_persona_card_from_evidence(inputs).unwrap();
    assert!(card.attested_facets().is_empty());
    assert_eq!(card.derived_facets().len(), 1);
    assert_eq!(card.derived_facets()[0].subject_key, "contributor-a");
    assert!(
        card.derived_facets()
            .iter()
            .all(|facet| facet.subject_key != "deputy-b")
    );
    assert_eq!(card.derived_facets()[0].evidence_refs.len(), 1);
    assert_eq!(
        card.derived_facets()[0].evidence_refs[0].source_uri,
        "CODEOWNERS"
    );
    assert_eq!(card.declared_facets()[0].subject_key, "team-payments");
    assert_eq!(card.operational_facets()[0].subject_key, "payments-primary");
    assert!(card.validate(BUILT_AT_MS).is_ok());
}

#[test]
fn evidence_report_lists_fully_expired_attested_facet() {
    let mut inputs = valid_evidence_inputs();
    // Sole attested evidence expired at the build instant: the
    // facet is omitted entirely and reported as skipped.
    inputs.attested_facets = vec![PersonaEvidenceFacet::attested(
        "deputy-b",
        IdentityStrength::Strong,
        vec![PersonaEvidenceRef::expiring(evidence(), BUILT_AT_MS)],
        "verifier-c",
    )];
    let expected_card = build_persona_card_from_evidence(inputs.clone()).unwrap();
    let report = build_persona_card_from_evidence_with_report(inputs).unwrap();
    assert_eq!(report.card, expected_card);
    assert!(report.card.attested_facets().is_empty());
    assert_eq!(
        report.skipped,
        vec![SkippedFacet {
            layer: FacetLayer::Attested,
            subject_key: "deputy-b".to_string(),
            reason: SkipReason::ExpiredEvidence,
        }]
    );
}

#[test]
fn evidence_report_does_not_list_partially_surviving_facet() {
    let mut inputs = valid_evidence_inputs();
    // One expired and one live reference: the facet survives on
    // its live evidence only and is not a skipped facet.
    inputs.derived_facets = vec![PersonaEvidenceFacet::new(
        "contributor-a",
        IdentityStrength::Strong,
        vec![
            PersonaEvidenceRef::expiring(
                EvidenceRef::at("src/stale.rs", "a1b2c3d4e5f60718", Some(1)),
                BUILT_AT_MS - 1,
            ),
            PersonaEvidenceRef::expiring(evidence(), EXPIRES_AT_MS),
        ],
    )];
    let report = build_persona_card_from_evidence_with_report(inputs).unwrap();
    assert!(report.skipped.is_empty());
    assert_eq!(report.card.derived_facets().len(), 1);
    assert_eq!(report.card.derived_facets()[0].subject_key, "contributor-a");
    assert_eq!(report.card.derived_facets()[0].evidence_refs.len(), 1);
    assert_eq!(
        report.card.derived_facets()[0].evidence_refs[0].source_uri,
        "CODEOWNERS"
    );
}

#[test]
fn evidence_report_skipped_empty_for_clean_build() {
    let expected_card = build_persona_card_from_evidence(valid_evidence_inputs()).unwrap();
    let report = build_persona_card_from_evidence_with_report(valid_evidence_inputs()).unwrap();
    assert!(report.skipped.is_empty());
    assert_eq!(report.card, expected_card);
}

#[test]
fn render_build_report_text_clean_report_has_no_skipped_lines() {
    let report = build_persona_card_from_evidence_with_report(valid_evidence_inputs()).unwrap();
    assert_eq!(
        render_build_report_text(&report),
        "persona payments/refunds expertise model @a1b2c3d4e5f6 facets=4"
    );
}

#[test]
fn render_build_report_text_lists_skipped_facets_in_stored_order() {
    let mut inputs = valid_evidence_inputs();
    inputs.declared_facets = vec![PersonaEvidenceFacet::new(
        "team-stale",
        IdentityStrength::Strong,
        vec![PersonaEvidenceRef::expiring(evidence(), BUILT_AT_MS)],
    )];
    inputs.attested_facets = vec![PersonaEvidenceFacet::attested(
        "deputy-b",
        IdentityStrength::Strong,
        vec![PersonaEvidenceRef::expiring(evidence(), BUILT_AT_MS)],
        "verifier-c",
    )];
    let report = build_persona_card_from_evidence_with_report(inputs).unwrap();
    assert_eq!(
        render_build_report_text(&report),
        "persona payments/refunds expertise model @a1b2c3d4e5f6 facets=2\n\
             declared team-stale expired_evidence\n\
             attested deputy-b expired_evidence"
    );
}

#[test]
fn facet_counts_are_exact_and_in_layer_declaration_order() {
    let card = build_persona_card(valid_build()).unwrap();
    assert_eq!(
        facet_counts(&card),
        vec![
            (FacetLayer::Declared, 1),
            (FacetLayer::Derived, 1),
            (FacetLayer::Attested, 1),
            (FacetLayer::Operational, 1),
        ]
    );
    assert_eq!(total_facets(&card), 4);
    assert_eq!(
        total_facets(&card),
        facet_counts(&card)
            .iter()
            .map(|(_, count)| *count)
            .sum::<usize>()
    );
}

#[test]
fn facet_counts_include_layers_with_zero_facets() {
    let mut build = valid_build();
    build.declared_facets = vec![facet("team-payments"), facet("team-billing")];
    build.derived_facets = Vec::new();
    build.attested_facets = Vec::new();
    build.operational_facets = Vec::new();
    let card = build_persona_card(build).unwrap();
    assert_eq!(
        facet_counts(&card),
        vec![
            (FacetLayer::Declared, 2),
            (FacetLayer::Derived, 0),
            (FacetLayer::Attested, 0),
            (FacetLayer::Operational, 0),
        ]
    );
    assert_eq!(total_facets(&card), 2);
}
