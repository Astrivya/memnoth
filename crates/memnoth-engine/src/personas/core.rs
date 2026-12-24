/// Facet count for each evidence layer, in layer declaration order.
///
/// Every layer is present even when it holds no facets, so callers can
/// rely on a fixed-length result aligned with [`FacetLayer::ALL`]. This
/// is pure: it reads the card through its accessors and never mutates it.
pub fn facet_counts(card: &PersonaCard) -> Vec<(FacetLayer, usize)> {
    FacetLayer::ALL
        .iter()
        .map(|layer| (*layer, card.facets(*layer).len()))
        .collect()
}
/// Total number of facets across every layer of a card.
///
/// Derived from [`facet_counts`] so the two cannot drift.
pub fn total_facets(card: &PersonaCard) -> usize {
    facet_counts(card).iter().map(|(_, count)| *count).sum()
}
/// Validate a card at `now_ms`: unexpired, scope-derived name intact,
/// zero authority, and every facet evidence-backed with layer rules
/// honoured (attested facets require a verifier reference; no other
/// layer may carry one).
pub fn validate_persona_card(card: &PersonaCard, now_ms: i64) -> Result<(), PersonaError> {
    if card.is_expired(now_ms) {
        return Err(PersonaError::CardExpired {
            expires_at_ms: card.expires_at_ms,
            now_ms,
        });
    }
    trimmed_scope_reference(&card.scope)?;
    trimmed_world_ref(&card.world_ref)?;
    if non_empty_trimmed(&card.derivation_version).is_none() {
        return Err(PersonaError::EmptyDerivationVersion);
    }
    if non_empty_trimmed(&card.deriving_principal_key).is_none() {
        return Err(PersonaError::EmptyDerivingPrincipalKey);
    }
    let expected = scope_derived_display_name(&card.scope, &card.world_ref)?;
    if card.display_name != expected {
        return Err(PersonaError::DisplayNameMismatch {
            expected,
            actual: card.display_name.clone(),
        });
    }
    if !card.authority.has_zero_authority() {
        return Err(PersonaError::NonZeroAuthority);
    }
    for layer in FacetLayer::ALL {
        validate_facets(layer, card.facets(layer))?;
    }
    Ok(())
}
fn trimmed_scope_reference(scope: &PersonaScope) -> Result<String, PersonaError> {
    let trimmed = scope.reference.trim();
    if trimmed.is_empty() {
        return Err(PersonaError::EmptyScopeReference);
    }
    if trimmed.chars().any(char::is_control) {
        return Err(PersonaError::InvalidScopeReference);
    }
    Ok(trimmed.to_string())
}
fn trimmed_world_ref(world_ref: &str) -> Result<String, PersonaError> {
    let trimmed = world_ref.trim();
    if trimmed.is_empty() {
        return Err(PersonaError::EmptyWorldRef);
    }
    if trimmed.chars().any(char::is_control) {
        return Err(PersonaError::InvalidWorldRef);
    }
    Ok(trimmed.to_string())
}
fn non_empty_trimmed(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
fn short_world_ref(world_ref: &str) -> String {
    world_ref.chars().take(12).collect()
}
/// Convert one layer of raw evidence facets, dropping expired
/// references. Returns the surviving facets plus the facets omitted
/// entirely because every reference expired; each skipped facet's
/// layer and subject key are captured before filtering drops it. A
/// facet that started with no evidence is kept empty, not reported
/// as skipped, so the usual validation rejects it.
fn evidence_facets_to_persona_facets_with_skipped(
    layer: FacetLayer,
    facets: Vec<PersonaEvidenceFacet>,
    built_at_ms: i64,
) -> (Vec<PersonaFacet>, Vec<SkippedFacet>) {
    let mut persona_facets = Vec::new();
    let mut skipped = Vec::new();
    for facet in facets {
        let PersonaEvidenceFacet {
            subject_key,
            basis_summary,
            identity_strength,
            evidence_refs: raw_evidence_refs,
            verifier_ref,
        } = facet;
        let skipped_subject_key = subject_key.trim().to_string();
        let had_evidence = !raw_evidence_refs.is_empty();
        let evidence_refs: Vec<EvidenceRef> = raw_evidence_refs
            .into_iter()
            .filter(|evidence| !evidence.is_expired_at(built_at_ms))
            .map(|evidence| evidence.evidence)
            .collect();
        if had_evidence && evidence_refs.is_empty() {
            skipped.push(SkippedFacet {
                layer,
                subject_key: skipped_subject_key,
                reason: SkipReason::ExpiredEvidence,
            });
            continue;
        }
        persona_facets.push(PersonaFacet {
            subject_key,
            basis_summary,
            identity_strength,
            evidence_refs,
            verifier_ref,
        });
    }
    (persona_facets, skipped)
}
fn normalize_facets(facets: Vec<PersonaFacet>) -> Vec<PersonaFacet> {
    facets
        .into_iter()
        .map(|mut facet| {
            facet.subject_key = facet.subject_key.trim().to_string();
            facet.basis_summary = facet.basis_summary.trim().to_string();
            facet.verifier_ref = facet
                .verifier_ref
                .map(|verifier| verifier.trim().to_string());
            for evidence in &mut facet.evidence_refs {
                evidence.source_uri = evidence.source_uri.trim().to_string();
                if let Some(commit) = &mut evidence.source_commit {
                    *commit = commit.trim().to_string();
                }
            }
            facet
        })
        .collect()
}
fn validate_facets(layer: FacetLayer, facets: &[PersonaFacet]) -> Result<(), PersonaError> {
    for facet in facets {
        let subject_key = facet.subject_key.trim();
        if subject_key.is_empty() {
            return Err(PersonaError::EmptyFacetSubject { layer });
        }
        if facet.evidence_refs.is_empty() {
            return Err(PersonaError::MissingEvidenceRef {
                layer,
                subject_key: subject_key.to_string(),
            });
        }
        for evidence in &facet.evidence_refs {
            if evidence.source_uri.trim().is_empty() {
                return Err(PersonaError::EmptyEvidenceSource {
                    layer,
                    subject_key: subject_key.to_string(),
                });
            }
            if evidence
                .source_commit
                .as_deref()
                .is_some_and(|commit| commit.trim().is_empty())
            {
                return Err(PersonaError::EmptyEvidenceCommit {
                    layer,
                    subject_key: subject_key.to_string(),
                });
            }
            if evidence.source_line == Some(0) {
                return Err(PersonaError::InvalidEvidenceLine {
                    layer,
                    subject_key: subject_key.to_string(),
                });
            }
        }
        match layer {
            FacetLayer::Attested => {
                let verifier_ok = facet
                    .verifier_ref
                    .as_deref()
                    .is_some_and(|verifier| !verifier.trim().is_empty());
                if !verifier_ok {
                    return Err(PersonaError::MissingVerifierRef {
                        subject_key: subject_key.to_string(),
                    });
                }
            }
            _ => {
                if facet.verifier_ref.is_some() {
                    return Err(PersonaError::UnexpectedVerifierRef {
                        layer,
                        subject_key: subject_key.to_string(),
                    });
                }
            }
        }
    }
    Ok(())
}
