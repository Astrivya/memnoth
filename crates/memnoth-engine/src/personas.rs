//! Synthetic teammate persona cards: a pure, evidence-built model of
//! expertise for a scope — never a person.
//!
//! A card binds a scope to four strictly separate evidence layers
//! (declared, derived, attested, operational), pinning every facet to at
//! least one evidence reference. Layers are never merged: an operational
//! rotation facet is not expertise, and a derived facet is not an
//! attestation.
//!
//! The display name is derived from the scope and the world reference at
//! build time. There is deliberately no caller-supplied name, author-as-
//! subject, approval, assignment, signing, paging, or access-grant field
//! anywhere on the card or its build input: the authority envelope is
//! [`ZeroAuthority`], whose authority flags are fixed to `false` by
//! construction and have no setters. Advisory pre-review and rehearsal
//! use are recorded separately and grant nothing.
//!
//! Cards can also be built from raw facet evidence via
//! [`build_persona_card_from_evidence`]. Evidence that has expired at
//! the build instant is skipped, never re-layered into a weaker layer:
//! an expired attested facet is not downgraded to derived, because a
//! derived facet is not an attestation and layers are never merged.
//! [`build_persona_card_from_evidence_with_report`] additionally
//! surfaces every facet omitted that way as a [`SkippedFacet`].

use std::fmt;

/// Format identifier for this card shape.
pub const PERSONA_CARD_FORMAT: &str = "mn-persona-card/1";

/// Derivation version stamped on cards built from facet evidence by
/// [`build_persona_card_from_evidence`].
pub const PERSONA_DERIVATION_VERSION: &str = "derivation/1";

/// Errors rejected at build or validation time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersonaError {
    /// Scope reference is empty or whitespace only.
    EmptyScopeReference,
    /// Scope reference contains control characters.
    InvalidScopeReference,
    /// World reference (commit or digest) is empty or whitespace only.
    EmptyWorldRef,
    /// World reference contains control characters.
    InvalidWorldRef,
    /// Derivation version is empty or whitespace only.
    EmptyDerivationVersion,
    /// Deriving principal key is empty or whitespace only.
    EmptyDerivingPrincipalKey,
    /// A card was asked to be built already expired.
    ExpiredAtBuild {
        /// Expiry instant supplied by the caller (ms since epoch).
        expires_at_ms: i64,
        /// Build instant supplied by the caller (ms since epoch).
        built_at_ms: i64,
    },
    /// The card has expired at the validation instant.
    CardExpired {
        /// Expiry instant stored on the card (ms since epoch).
        expires_at_ms: i64,
        /// Validation instant (ms since epoch).
        now_ms: i64,
    },
    /// Display name is not the scope-derived name for this card.
    DisplayNameMismatch {
        /// Name re-derived from scope and world reference.
        expected: String,
        /// Name stored on the card.
        actual: String,
    },
    /// The authority envelope carries a non-zero authority flag.
    NonZeroAuthority,
    /// A facet subject key is empty or whitespace only.
    EmptyFacetSubject {
        /// Layer the facet sits in.
        layer: FacetLayer,
    },
    /// A facet carries no evidence reference.
    MissingEvidenceRef {
        /// Layer the facet sits in.
        layer: FacetLayer,
        /// Subject key of the offending facet.
        subject_key: String,
    },
    /// An evidence reference has an empty source URI.
    EmptyEvidenceSource {
        /// Layer the facet sits in.
        layer: FacetLayer,
        /// Subject key of the offending facet.
        subject_key: String,
    },
    /// An evidence reference names an empty source commit.
    EmptyEvidenceCommit {
        /// Layer the facet sits in.
        layer: FacetLayer,
        /// Subject key of the offending facet.
        subject_key: String,
    },
    /// An evidence reference has a zero source line.
    InvalidEvidenceLine {
        /// Layer the facet sits in.
        layer: FacetLayer,
        /// Subject key of the offending facet.
        subject_key: String,
    },
    /// An attested facet has no verifier reference.
    MissingVerifierRef {
        /// Subject key of the offending attested facet.
        subject_key: String,
    },
    /// A non-attested facet carries a verifier reference.
    UnexpectedVerifierRef {
        /// Layer the facet sits in.
        layer: FacetLayer,
        /// Subject key of the offending facet.
        subject_key: String,
    },
}

impl fmt::Display for PersonaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PersonaError::EmptyScopeReference => f.write_str("scope reference is empty"),
            PersonaError::InvalidScopeReference => {
                f.write_str("scope reference contains control characters")
            }
            PersonaError::EmptyWorldRef => f.write_str("world reference is empty"),
            PersonaError::InvalidWorldRef => {
                f.write_str("world reference contains control characters")
            }
            PersonaError::EmptyDerivationVersion => f.write_str("derivation version is empty"),
            PersonaError::EmptyDerivingPrincipalKey => {
                f.write_str("deriving principal key is empty")
            }
            PersonaError::ExpiredAtBuild {
                expires_at_ms,
                built_at_ms,
            } => write!(
                f,
                "card expires at {expires_at_ms} at or before build time {built_at_ms}"
            ),
            PersonaError::CardExpired {
                expires_at_ms,
                now_ms,
            } => write!(f, "card expired at {expires_at_ms}; now is {now_ms}"),
            PersonaError::DisplayNameMismatch { expected, actual } => write!(
                f,
                "display name {actual:?} is not the scope-derived name {expected:?}"
            ),
            PersonaError::NonZeroAuthority => f.write_str("card authority envelope is not zero"),
            PersonaError::EmptyFacetSubject { layer } => {
                write!(f, "{} facet subject key is empty", layer.as_str())
            }
            PersonaError::MissingEvidenceRef { layer, subject_key } => write!(
                f,
                "{} facet for {subject_key:?} has no evidence reference",
                layer.as_str()
            ),
            PersonaError::EmptyEvidenceSource { layer, subject_key } => write!(
                f,
                "{} facet for {subject_key:?} has an evidence reference with an empty source",
                layer.as_str()
            ),
            PersonaError::EmptyEvidenceCommit { layer, subject_key } => write!(
                f,
                "{} facet for {subject_key:?} has an evidence reference with an empty commit",
                layer.as_str()
            ),
            PersonaError::InvalidEvidenceLine { layer, subject_key } => write!(
                f,
                "{} facet for {subject_key:?} has an evidence reference with line zero",
                layer.as_str()
            ),
            PersonaError::MissingVerifierRef { subject_key } => write!(
                f,
                "attested facet for {subject_key:?} has no verifier reference"
            ),
            PersonaError::UnexpectedVerifierRef { layer, subject_key } => write!(
                f,
                "{} facet for {subject_key:?} carries a verifier reference; only attested facets may",
                layer.as_str()
            ),
        }
    }
}

impl std::error::Error for PersonaError {}

/// The evidence layer a facet list belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetLayer {
    /// Declared ownership of the scope (for example a CODEOWNERS entry).
    Declared,
    /// Expertise derived from authorship and decision evidence.
    Derived,
    /// Expertise accepted by a named human verifier.
    Attested,
    /// Imported operational rotation data, kept apart from expertise.
    Operational,
}

impl FacetLayer {
    /// All layers, in card order.
    pub const ALL: [FacetLayer; 4] = [
        FacetLayer::Declared,
        FacetLayer::Derived,
        FacetLayer::Attested,
        FacetLayer::Operational,
    ];

    /// Canonical short name of this layer.
    pub const fn as_str(self) -> &'static str {
        match self {
            FacetLayer::Declared => "declared",
            FacetLayer::Derived => "derived",
            FacetLayer::Attested => "attested",
            FacetLayer::Operational => "operational",
        }
    }
}

/// The evidence layer a facet sits in. Alias for [`FacetLayer`], the
/// type every facet list on a card is already keyed by.
pub type PersonaLayer = FacetLayer;

/// How the scope is identified. A scope is never a bare person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeKind {
    /// A path or path prefix.
    Path,
    /// A single code symbol.
    Symbol,
    /// A service.
    Service,
    /// A project.
    Project,
    /// A cohort aggregated over a service or project.
    Cohort,
}

impl ScopeKind {
    /// Canonical short name of this scope kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            ScopeKind::Path => "path",
            ScopeKind::Symbol => "symbol",
            ScopeKind::Service => "service",
            ScopeKind::Project => "project",
            ScopeKind::Cohort => "cohort",
        }
    }
}

/// The scope a card models expertise for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaScope {
    /// What kind of thing the reference names.
    pub kind: ScopeKind,
    /// Scope reference, such as a path, symbol, or service name.
    pub reference: String,
}

impl PersonaScope {
    /// Build a scope from a kind and a reference.
    pub fn new(kind: ScopeKind, reference: impl Into<String>) -> Self {
        PersonaScope {
            kind,
            reference: reference.into(),
        }
    }
}

/// How strongly a facet subject identity is established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityStrength {
    /// Identity linked by a strong key (signed-in or canonical key).
    Strong,
    /// Identity linked only weakly (for example a bare email string).
    Weak,
}

/// One pinned piece of source evidence behind a facet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceRef {
    /// Source URI or path of the evidence.
    pub source_uri: String,
    /// Commit the evidence was read at, if pinned.
    pub source_commit: Option<String>,
    /// Line in the source, if applicable; must be positive when present.
    pub source_line: Option<u64>,
}

impl EvidenceRef {
    /// Evidence at a source with no pinned commit or line.
    pub fn new(source_uri: impl Into<String>) -> Self {
        EvidenceRef {
            source_uri: source_uri.into(),
            source_commit: None,
            source_line: None,
        }
    }

    /// Evidence pinned to a commit and, optionally, a line.
    pub fn at(
        source_uri: impl Into<String>,
        source_commit: impl Into<String>,
        source_line: Option<u64>,
    ) -> Self {
        EvidenceRef {
            source_uri: source_uri.into(),
            source_commit: Some(source_commit.into()),
            source_line,
        }
    }
}

/// One claim in one evidence layer. The layer is fixed by which vector
/// of the card holds the facet, so a facet cannot misdeclare its layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaFacet {
    /// Opaque subject key (org-scoped alias, team handle, or rotation
    /// alias) — never a display name presented as the card's author.
    pub subject_key: String,
    /// Short basis summary shown beside the evidence (may be empty for
    /// declared facets, which cite their source directly).
    pub basis_summary: String,
    /// How strongly the subject identity is established.
    pub identity_strength: IdentityStrength,
    /// Evidence backing this facet; at least one is required.
    pub evidence_refs: Vec<EvidenceRef>,
    /// Verifier reference for attested facets; required there and
    /// forbidden in every other layer.
    pub verifier_ref: Option<String>,
}

impl PersonaFacet {
    /// A facet with no verifier reference, for a non-attested layer.
    pub fn new(
        subject_key: impl Into<String>,
        identity_strength: IdentityStrength,
        evidence_refs: Vec<EvidenceRef>,
    ) -> Self {
        PersonaFacet {
            subject_key: subject_key.into(),
            basis_summary: String::new(),
            identity_strength,
            evidence_refs,
            verifier_ref: None,
        }
    }

    /// An attested facet carrying its verifier reference.
    pub fn attested(
        subject_key: impl Into<String>,
        identity_strength: IdentityStrength,
        evidence_refs: Vec<EvidenceRef>,
        verifier_ref: impl Into<String>,
    ) -> Self {
        PersonaFacet {
            verifier_ref: Some(verifier_ref.into()),
            ..PersonaFacet::new(subject_key, identity_strength, evidence_refs)
        }
    }

    /// Attach a basis summary.
    pub fn with_basis_summary(mut self, basis_summary: impl Into<String>) -> Self {
        self.basis_summary = basis_summary.into();
        self
    }
}

/// The fixed authority envelope of a card.
///
/// Authority flags are private, minted `false`, and have no setters, so
/// a card cannot carry approval, attestation-as-a-person, assignment,
/// paging, or access-grant authority. Advisory pre-review and rehearsal
/// seating are uses, not authority, and are recorded separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZeroAuthority {
    can_approve: bool,
    can_attest: bool,
    can_be_assigned: bool,
    can_be_paged: bool,
    can_grant_access: bool,
    can_pre_review_advisory: bool,
    can_rehearse: bool,
}

impl ZeroAuthority {
    /// The only zero-authority envelope: every authority flag `false`.
    pub const fn new() -> Self {
        ZeroAuthority {
            can_approve: false,
            can_attest: false,
            can_be_assigned: false,
            can_be_paged: false,
            can_grant_access: false,
            can_pre_review_advisory: true,
            can_rehearse: true,
        }
    }

    /// Whether the card can approve anything. Always `false`.
    pub const fn can_approve(self) -> bool {
        self.can_approve
    }

    /// Whether the card can attest as a person. Always `false`.
    pub const fn can_attest(self) -> bool {
        self.can_attest
    }

    /// Whether work can be assigned to the card. Always `false`.
    pub const fn can_be_assigned(self) -> bool {
        self.can_be_assigned
    }

    /// Whether the card can be paged. Always `false`.
    pub const fn can_be_paged(self) -> bool {
        self.can_be_paged
    }

    /// Whether the card can grant access. Always `false`.
    pub const fn can_grant_access(self) -> bool {
        self.can_grant_access
    }

    /// Whether the card may be used for advisory pre-review.
    pub const fn can_pre_review_advisory(self) -> bool {
        self.can_pre_review_advisory
    }

    /// Whether the card may fill a rehearsal seat.
    pub const fn can_rehearse(self) -> bool {
        self.can_rehearse
    }

    /// Whether every authority flag is zero.
    pub const fn has_zero_authority(self) -> bool {
        !self.can_approve
            && !self.can_attest
            && !self.can_be_assigned
            && !self.can_be_paged
            && !self.can_grant_access
    }
}

impl Default for ZeroAuthority {
    fn default() -> Self {
        ZeroAuthority::new()
    }
}

/// Build input for [`build_persona_card`].
///
/// There is deliberately no display-name, approval, assignment, or
/// signature field here: the name is derived from the scope, and the
/// authority envelope is fixed at build time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaCardBuild {
    /// The scope the card models.
    pub scope: PersonaScope,
    /// World the evidence was read at (commit or digest), used for the
    /// scope-derived display name.
    pub world_ref: String,
    /// Opaque key of the principal deriving the card.
    pub deriving_principal_key: String,
    /// Derivation version that produced the derived layer.
    pub derivation_version: String,
    /// Expiry instant for the card (ms since epoch).
    pub expires_at_ms: i64,
    /// Build instant (ms since epoch); expiry must be after this.
    pub built_at_ms: i64,
    /// Declared-layer facets.
    pub declared_facets: Vec<PersonaFacet>,
    /// Derived-layer facets.
    pub derived_facets: Vec<PersonaFacet>,
    /// Attested-layer facets; each requires a verifier reference.
    pub attested_facets: Vec<PersonaFacet>,
    /// Operational-layer facets, kept separate from expertise.
    pub operational_facets: Vec<PersonaFacet>,
}

/// A built persona card: scope-derived name, four separate facet
/// layers, pinned evidence, expiry, and a zero-authority envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaCard {
    scope: PersonaScope,
    display_name: String,
    world_ref: String,
    deriving_principal_key: String,
    derivation_version: String,
    declared_facets: Vec<PersonaFacet>,
    derived_facets: Vec<PersonaFacet>,
    attested_facets: Vec<PersonaFacet>,
    operational_facets: Vec<PersonaFacet>,
    expires_at_ms: i64,
    authority: ZeroAuthority,
}

impl PersonaCard {
    /// The scope this card models.
    pub fn scope(&self) -> &PersonaScope {
        &self.scope
    }

    /// Scope-derived display name, minted at build time.
    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    /// World (commit or digest) the evidence was read at.
    pub fn world_ref(&self) -> &str {
        &self.world_ref
    }

    /// Opaque key of the deriving principal.
    pub fn deriving_principal_key(&self) -> &str {
        &self.deriving_principal_key
    }

    /// Derivation version that produced the derived layer.
    pub fn derivation_version(&self) -> &str {
        &self.derivation_version
    }

    /// Expiry instant (ms since epoch). The card is invalid at and
    /// after this instant.
    pub const fn expires_at_ms(&self) -> i64 {
        self.expires_at_ms
    }

    /// The fixed zero-authority envelope.
    pub const fn authority(&self) -> ZeroAuthority {
        self.authority
    }

    /// Facets of one evidence layer.
    pub fn facets(&self, layer: FacetLayer) -> &[PersonaFacet] {
        match layer {
            FacetLayer::Declared => &self.declared_facets,
            FacetLayer::Derived => &self.derived_facets,
            FacetLayer::Attested => &self.attested_facets,
            FacetLayer::Operational => &self.operational_facets,
        }
    }

    /// Declared-layer facets.
    pub fn declared_facets(&self) -> &[PersonaFacet] {
        &self.declared_facets
    }

    /// Derived-layer facets.
    pub fn derived_facets(&self) -> &[PersonaFacet] {
        &self.derived_facets
    }

    /// Attested-layer facets.
    pub fn attested_facets(&self) -> &[PersonaFacet] {
        &self.attested_facets
    }

    /// Operational-layer facets, separate from expertise facets.
    pub fn operational_facets(&self) -> &[PersonaFacet] {
        &self.operational_facets
    }

    /// Every evidence reference on the card, layer by layer.
    pub fn evidence_refs(&self) -> Vec<&EvidenceRef> {
        let mut refs = Vec::new();
        for layer in FacetLayer::ALL {
            for facet in self.facets(layer) {
                refs.extend(facet.evidence_refs.iter());
            }
        }
        refs
    }

    /// Whether the card is expired at `now_ms` (at or past expiry).
    pub const fn is_expired(&self, now_ms: i64) -> bool {
        now_ms >= self.expires_at_ms
    }

    /// Validate this card at `now_ms`.
    pub fn validate(&self, now_ms: i64) -> Result<(), PersonaError> {
        validate_persona_card(self, now_ms)
    }

    /// Persistent synthetic banner text for display surfaces.
    pub fn banner(&self) -> String {
        format!(
            "SYNTHETIC {} \u{2014} not a person; cannot approve",
            self.display_name
        )
    }
}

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

/// One piece of facet evidence supplied to
/// [`build_persona_card_from_evidence`], with its own optional expiry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaEvidenceRef {
    /// The pinned evidence this input carries.
    pub evidence: EvidenceRef,
    /// Evidence expiry instant (ms since epoch); `None` means the
    /// evidence does not expire. Evidence at or before the build
    /// instant is expired and is skipped, not pinned into the card.
    pub expires_at_ms: Option<i64>,
}

impl PersonaEvidenceRef {
    /// Evidence with no expiry.
    pub fn new(evidence: EvidenceRef) -> Self {
        PersonaEvidenceRef {
            evidence,
            expires_at_ms: None,
        }
    }

    /// Evidence expiring at `expires_at_ms` (ms since epoch).
    pub fn expiring(evidence: EvidenceRef, expires_at_ms: i64) -> Self {
        PersonaEvidenceRef {
            evidence,
            expires_at_ms: Some(expires_at_ms),
        }
    }

    fn is_expired_at(&self, built_at_ms: i64) -> bool {
        self.expires_at_ms
            .is_some_and(|expires_at_ms| expires_at_ms <= built_at_ms)
    }
}

/// One facet of raw evidence, mirroring [`PersonaFacet`] before expiry
/// filtering. The verifier reference is required for attested facets
/// and rejected everywhere else, exactly as on the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaEvidenceFacet {
    /// Opaque subject key (org-scoped alias, team handle, or rotation
    /// alias) — never a display name presented as the card's author.
    pub subject_key: String,
    /// Short basis summary shown beside the evidence.
    pub basis_summary: String,
    /// How strongly the subject identity is established.
    pub identity_strength: IdentityStrength,
    /// Evidence backing this facet, each with its own expiry.
    pub evidence_refs: Vec<PersonaEvidenceRef>,
    /// Verifier reference for attested facets; required there and
    /// forbidden in every other layer.
    pub verifier_ref: Option<String>,
}

impl PersonaEvidenceFacet {
    /// A facet with no verifier reference, for a non-attested layer.
    pub fn new(
        subject_key: impl Into<String>,
        identity_strength: IdentityStrength,
        evidence_refs: Vec<PersonaEvidenceRef>,
    ) -> Self {
        PersonaEvidenceFacet {
            subject_key: subject_key.into(),
            basis_summary: String::new(),
            identity_strength,
            evidence_refs,
            verifier_ref: None,
        }
    }

    /// An attested facet carrying its verifier reference.
    pub fn attested(
        subject_key: impl Into<String>,
        identity_strength: IdentityStrength,
        evidence_refs: Vec<PersonaEvidenceRef>,
        verifier_ref: impl Into<String>,
    ) -> Self {
        PersonaEvidenceFacet {
            verifier_ref: Some(verifier_ref.into()),
            ..PersonaEvidenceFacet::new(subject_key, identity_strength, evidence_refs)
        }
    }

    /// Attach a basis summary.
    pub fn with_basis_summary(mut self, basis_summary: impl Into<String>) -> Self {
        self.basis_summary = basis_summary.into();
        self
    }
}

/// Build input for [`build_persona_card_from_evidence`].
///
/// There is deliberately no display-name or derivation-version field
/// here: the name is derived from the scope and world reference, and
/// the derivation version is stamped from [`PERSONA_DERIVATION_VERSION`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaEvidenceInputs {
    /// The scope the card models.
    pub scope: PersonaScope,
    /// World the evidence was read at (commit or digest), used for the
    /// scope-derived display name.
    pub world_ref: String,
    /// Opaque key of the principal deriving the card.
    pub deriving_principal_key: String,
    /// Build instant (ms since epoch); evidence expiry and card
    /// expiry are judged against it.
    pub built_at_ms: i64,
    /// Expiry instant for the card (ms since epoch); required, and
    /// must be after `built_at_ms`.
    pub expires_at_ms: i64,
    /// Declared-layer facet evidence.
    pub declared_facets: Vec<PersonaEvidenceFacet>,
    /// Derived-layer facet evidence.
    pub derived_facets: Vec<PersonaEvidenceFacet>,
    /// Attested-layer facet evidence; each live facet requires a
    /// verifier reference.
    pub attested_facets: Vec<PersonaEvidenceFacet>,
    /// Operational-layer facet evidence, kept separate from expertise.
    pub operational_facets: Vec<PersonaEvidenceFacet>,
}

/// Why a facet was omitted from a card built from facet evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Every evidence reference on the facet had expired at the build
    /// instant, so the facet was omitted entirely rather than kept on
    /// dead evidence or re-layered.
    ExpiredEvidence,
}

impl SkipReason {
    /// Canonical short name of this skip reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            SkipReason::ExpiredEvidence => "expired_evidence",
        }
    }
}

/// One facet omitted from a card built from facet evidence because
/// none of its evidence survived expiry filtering. A facet that keeps
/// at least one live reference is not a skipped facet: it appears on
/// the card with only its live references and is not listed here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFacet {
    /// Layer the facet was supplied in, captured before filtering.
    pub layer: PersonaLayer,
    /// Subject key of the omitted facet, captured before filtering
    /// and trimmed as facet normalization trims kept facets.
    pub subject_key: String,
    /// Why the facet was omitted.
    pub reason: SkipReason,
}

/// The card built by [`build_persona_card_from_evidence_with_report`]
/// together with the facets omitted during the build. `skipped` is
/// in layer order, then input order within each layer, and is empty
/// when every supplied facet kept at least one live reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersonaBuildReport {
    /// The built card, identical to the one
    /// [`build_persona_card_from_evidence`] builds from the same input.
    pub card: PersonaCard,
    /// Facets omitted entirely because all of their evidence expired.
    pub skipped: Vec<SkippedFacet>,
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

#[cfg(test)]
mod tests {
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
                evidence_facet("contributor-a")
                    .with_basis_summary("41% surviving lines, 23 touches"),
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
}
