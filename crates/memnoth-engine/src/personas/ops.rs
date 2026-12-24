/// Build a card from validated input, deriving its display name and
/// fixing its zero-authority envelope.
pub fn build_persona_card(input: PersonaCardBuild) -> Result<PersonaCard, PersonaError> {
    let reference = trimmed_scope_reference(&input.scope)?;
    let world_ref = trimmed_world_ref(&input.world_ref)?;
    let derivation_version =
        non_empty_trimmed(&input.derivation_version).ok_or(PersonaError::EmptyDerivationVersion)?;
    let deriving_principal_key = non_empty_trimmed(&input.deriving_principal_key)
        .ok_or(PersonaError::EmptyDerivingPrincipalKey)?;
    if input.expires_at_ms <= input.built_at_ms {
        return Err(PersonaError::ExpiredAtBuild {
            expires_at_ms: input.expires_at_ms,
            built_at_ms: input.built_at_ms,
        });
    }

    let declared_facets = normalize_facets(input.declared_facets);
    let derived_facets = normalize_facets(input.derived_facets);
    let attested_facets = normalize_facets(input.attested_facets);
    let operational_facets = normalize_facets(input.operational_facets);
    validate_facets(FacetLayer::Declared, &declared_facets)?;
    validate_facets(FacetLayer::Derived, &derived_facets)?;
    validate_facets(FacetLayer::Attested, &attested_facets)?;
    validate_facets(FacetLayer::Operational, &operational_facets)?;

    let scope = PersonaScope {
        kind: input.scope.kind,
        reference: reference.clone(),
    };
    let display_name = scope_derived_display_name(&scope, &world_ref)?;
    let card = PersonaCard {
        scope,
        display_name,
        world_ref,
        deriving_principal_key,
        derivation_version,
        declared_facets,
        derived_facets,
        attested_facets,
        operational_facets,
        expires_at_ms: input.expires_at_ms,
        authority: ZeroAuthority::new(),
    };
    validate_persona_card(&card, input.built_at_ms)?;
    Ok(card)
}
/// Build a card from raw facet evidence, stamping
/// [`PERSONA_DERIVATION_VERSION`] and delegating name derivation and
/// validation to [`build_persona_card`].
///
/// Expired-evidence rule (spec §4): evidence expired at `built_at_ms`
/// is skipped, never downgraded. A facet keeps only its live evidence
/// references; a facet whose evidence has all expired is omitted from
/// the card entirely — in particular an expired attested facet never
/// reappears in the derived layer, because layers are never merged and
/// a derived facet is not an attestation. Live facets are validated
/// exactly as on [`PersonaCardBuild`], so an attested facet without a
/// verifier reference is rejected, and the card expiry supplied in
/// `inputs` must be after the build instant. This entry point
/// discards the skipped-facet list; call
/// [`build_persona_card_from_evidence_with_report`] to surface it.
pub fn build_persona_card_from_evidence(
    inputs: PersonaEvidenceInputs,
) -> Result<PersonaCard, PersonaError> {
    Ok(build_persona_card_from_evidence_with_report(inputs)?.card)
}
