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
