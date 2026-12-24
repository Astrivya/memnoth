/// Derive the display name from a scope and a world reference.
///
/// The result is always `"<scope> expertise model @<short world ref>"`;
/// no caller-supplied or subject-derived name is consulted.
pub fn scope_derived_display_name(
    scope: &PersonaScope,
    world_ref: &str,
) -> Result<String, PersonaError> {
    let reference = trimmed_scope_reference(scope)?;
    let world = trimmed_world_ref(world_ref)?;
    Ok(format!(
        "{} expertise model @{}",
        reference,
        short_world_ref(&world)
    ))
}
/// Build a card from raw facet evidence, as
/// [`build_persona_card_from_evidence`] does, and also report the
/// facets that expiry filtering omitted entirely.
///
/// A facet is reported in [`PersonaBuildReport::skipped`] only when
/// it started with evidence and every reference had expired at
/// `built_at_ms`; its layer and subject key are captured before
/// filtering drops it. A facet with at least one live reference
/// survives on that reference alone and is not reported. A facet
/// that started with no evidence is not reported either: it is kept
/// empty so the usual validation rejects it. The card in the report
/// is identical to the one [`build_persona_card_from_evidence`]
/// builds from the same input.
pub fn build_persona_card_from_evidence_with_report(
    inputs: PersonaEvidenceInputs,
) -> Result<PersonaBuildReport, PersonaError> {
    let built_at_ms = inputs.built_at_ms;
    let (declared_facets, declared_skipped) = evidence_facets_to_persona_facets_with_skipped(
        FacetLayer::Declared,
        inputs.declared_facets,
        built_at_ms,
    );
    let (derived_facets, derived_skipped) = evidence_facets_to_persona_facets_with_skipped(
        FacetLayer::Derived,
        inputs.derived_facets,
        built_at_ms,
    );
    let (attested_facets, attested_skipped) = evidence_facets_to_persona_facets_with_skipped(
        FacetLayer::Attested,
        inputs.attested_facets,
        built_at_ms,
    );
    let (operational_facets, operational_skipped) = evidence_facets_to_persona_facets_with_skipped(
        FacetLayer::Operational,
        inputs.operational_facets,
        built_at_ms,
    );
    let mut skipped = Vec::new();
    skipped.extend(declared_skipped);
    skipped.extend(derived_skipped);
    skipped.extend(attested_skipped);
    skipped.extend(operational_skipped);
    let card = build_persona_card(PersonaCardBuild {
        scope: inputs.scope,
        world_ref: inputs.world_ref,
        deriving_principal_key: inputs.deriving_principal_key,
        derivation_version: PERSONA_DERIVATION_VERSION.to_string(),
        expires_at_ms: inputs.expires_at_ms,
        built_at_ms,
        declared_facets,
        derived_facets,
        attested_facets,
        operational_facets,
    })?;
    Ok(PersonaBuildReport { card, skipped })
}
/// Render a [`PersonaBuildReport`] as plain text: a first line
/// `persona <display name> facets=<total facets across layers>`, then
/// one `<layer> <subject_key> <reason>` line per skipped facet in
/// stored order. Lines are joined with `\n` and there is no trailing
/// newline, so a clean report renders as exactly its first line.
pub fn render_build_report_text(report: &PersonaBuildReport) -> String {
    let facets = FacetLayer::ALL
        .iter()
        .map(|layer| report.card.facets(*layer).len())
        .sum::<usize>();
    let mut out = format!("persona {} facets={}", report.card.display_name(), facets);
    for skipped in &report.skipped {
        out.push_str(&format!(
            "\n{} {} {}",
            skipped.layer.as_str(),
            skipped.subject_key,
            skipped.reason.as_str()
        ));
    }
    out
}
