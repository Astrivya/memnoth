//! Pure core for the living glossary: scoped terms, evidence tiers, and the
//! lifecycle that turns a derived candidate into a trusted definition.
//!
//! A glossary term is the company dialect made addressable: one word, one
//! meaning, one scope. The same word legitimately means different things in
//! different scopes, so a term is never merged across scopes by frequency or
//! fiat — collisions surface every variant side by side instead.
//!
//! Three trust facts are kept separate throughout:
//!
//! - **Where a definition came from** ([`EvidenceTier`]): explicit defining
//!   text, identifier structure, or usage clustering. The tier is a ceiling
//!   on trust, not a grade the system awards itself.
//! - **Who vouches for it** ([`TermState`]): a term starts as a derived
//!   candidate ([`TermState::Draft`]) and becomes a fact only when its named
//!   owner attests it — and the author of the defining evidence can never be
//!   that verifier.
//! - **Where it applies** ([`GlossaryScope`]): organization, team, project or
//!   service, internal or external audience. Scope is part of identity, so
//!   `Atlas` in payments and `ATL` in infra coexist as scoped variants.
//!
//! This module is pure: no I/O, no clock, no storage. Callers supply
//! timestamps (`expiry`, `now`) and identities; this module only decides
//! what is allowed to change into what.

use std::collections::BTreeMap;
use std::fmt;

/// How much trust the underlying evidence can carry.
///
/// Ordered strongest first: `A < B < C` under [`Ord`], so the strongest tier
/// in a set is its minimum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EvidenceTier {
    /// Explicit defining text: a docstring, comment, README or decision
    /// record sentence that defines the term, with a file and line to cite.
    A,
    /// Identifier-derived: type, function or file names split into words, or
    /// an acronym expansion found where the acronym is used.
    B,
    /// Usage-inferred: the term clusters with symbols and owners across
    /// files. Evidence about usage, never about what a term promises.
    C,
}

impl EvidenceTier {
    /// The one-letter label used in listings and answer shapes.
    pub const fn as_str(self) -> &'static str {
        match self {
            EvidenceTier::A => "A",
            EvidenceTier::B => "B",
            EvidenceTier::C => "C",
        }
    }

    /// What this tier may be presented as, before any owner attestation.
    pub const fn trust_ceiling(self) -> &'static str {
        match self {
            EvidenceTier::A => "eligible for owner verification as a candidate attested definition",
            EvidenceTier::B => "derived candidate only; expansion shown, meaning not asserted",
            EvidenceTier::C => "derived candidate, lowest confidence",
        }
    }

    /// Whether evidence at this tier admits a candidate to the verification
    /// queue. Tier-C-only terms stay below the board until corroborated by
    /// distinct files or authors; they are still shown, labelled, on demand.
    pub const fn verification_queue_eligible(self) -> bool {
        matches!(self, EvidenceTier::A | EvidenceTier::B)
    }

    /// The stronger of two tiers (tier `A` beats `B` beats `C`).
    pub const fn strongest(self, other: EvidenceTier) -> EvidenceTier {
        if other as u8 <= self as u8 {
            other
        } else {
            self
        }
    }
}

/// Where a definition applies. Scope is first-class because the same word in
/// two scopes is two terms, not one term with a typo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ScopeKind {
    /// Company-wide.
    Organization,
    /// One team.
    Team,
    /// One project.
    Project,
    /// One service.
    Service,
}

impl ScopeKind {
    /// The short label used in scope keys.
    pub const fn as_str(self) -> &'static str {
        match self {
            ScopeKind::Organization => "org",
            ScopeKind::Team => "team",
            ScopeKind::Project => "project",
            ScopeKind::Service => "service",
        }
    }
}

/// Who a definition is written for. Internal is the default; external is an
/// explicit act, because a customer-facing variant is a published promise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Audience {
    /// Company-internal only.
    Internal,
    /// Cleared for external audiences.
    External,
}

impl Audience {
    /// The short label used in scope keys.
    pub const fn as_str(self) -> &'static str {
        match self {
            Audience::Internal => "internal",
            Audience::External => "external",
        }
    }
}

/// A term's scope: kind, local identifier, and audience.
///
/// Identifiers are normalized at construction (trimmed, lowercased, separator
/// runs collapsed to `-`), so `Payments` and `payments` are the same scope.
/// The organization scope carries no identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GlossaryScope {
    kind: ScopeKind,
    id: String,
    audience: Audience,
}

impl GlossaryScope {
    /// The company-wide scope.
    pub const fn organization() -> Self {
        GlossaryScope {
            kind: ScopeKind::Organization,
            id: String::new(),
            audience: Audience::Internal,
        }
    }

    /// One team's scope.
    pub fn team(id: impl Into<String>) -> Self {
        GlossaryScope::scoped(ScopeKind::Team, id)
    }

    /// One project's scope.
    pub fn project(id: impl Into<String>) -> Self {
        GlossaryScope::scoped(ScopeKind::Project, id)
    }

    /// One service's scope.
    pub fn service(id: impl Into<String>) -> Self {
        GlossaryScope::scoped(ScopeKind::Service, id)
    }

    fn scoped(kind: ScopeKind, id: impl Into<String>) -> Self {
        GlossaryScope {
            kind,
            id: normalize_scope_id(&id.into()),
            audience: Audience::Internal,
        }
    }

    /// Restates the audience, e.g. [`GlossaryScope::organization`]`()
    /// .with_audience(Audience::External)`.
    pub const fn with_audience(mut self, audience: Audience) -> Self {
        self.audience = audience;
        self
    }

    /// The scope kind.
    pub const fn kind(&self) -> ScopeKind {
        self.kind
    }

    /// The normalized local identifier; empty only for the organization scope.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The audience this scope's definitions are written for.
    pub const fn audience(&self) -> Audience {
        self.audience
    }

    /// The canonical identity key: `org:internal`, `team:payments:external`.
    /// Two scopes are the same scope exactly when their keys are equal.
    pub fn key(&self) -> String {
        match self.kind {
            ScopeKind::Organization => format!("org:{}", self.audience.as_str()),
            _ => format!(
                "{}:{}:{}",
                self.kind.as_str(),
                self.id,
                self.audience.as_str()
            ),
        }
    }
}

/// Lifecycle state of a term.
///
/// `Draft -> Verified -> Contested | Deprecated`, with `Contested ->
/// Verified` when an owner resolves a collision for their variant, and
/// `Deprecated` terminal. Nothing is ever deleted; deprecation is a state,
/// not an erasure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TermState {
    /// Derived candidate, not yet attested by its owner. Shown labelled,
    /// never presented as fact.
    Draft,
    /// Attested by the term's named owner, who is not the evidence author.
    Verified,
    /// Colliding meanings exist; every scoped variant is shown, none wins
    /// by frequency.
    Contested,
    /// Retired. Still resolvable for questions about the past; new use is a
    /// finding, not a definition.
    Deprecated,
}

impl TermState {
    /// The lowercase label used in listings and answer shapes.
    pub const fn as_str(self) -> &'static str {
        match self {
            TermState::Draft => "draft",
            TermState::Verified => "verified",
            TermState::Contested => "contested",
            TermState::Deprecated => "deprecated",
        }
    }
}

/// Why a term could not be constructed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlossaryError {
    /// The term text is empty after trimming.
    EmptyTerm,
    /// The definition text is empty after trimming.
    EmptyDefinition,
    /// A team, project or service scope was given without an identifier.
    MissingScopeId { kind: ScopeKind },
}

impl fmt::Display for GlossaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GlossaryError::EmptyTerm => write!(f, "glossary term is empty"),
            GlossaryError::EmptyDefinition => write!(f, "glossary definition is empty"),
            GlossaryError::MissingScopeId { kind } => {
                write!(f, "{} scope requires an identifier", kind.as_str())
            }
        }
    }
}

impl std::error::Error for GlossaryError {}

/// One scoped meaning of one term, with the evidence tier that produced it,
/// the owner who routes its verification, and its lifecycle state.
///
/// `owner` empty means unrouted: derivation could not name a home for the
/// term. An unrouted term can be shown and contested, but it cannot be
/// verified — there is nobody whose attestation would count. Ownership here
/// routes verification work only; it grants no access and no rights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlossaryTerm {
    term: String,
    definition: String,
    scope: GlossaryScope,
    tier: EvidenceTier,
    owner: String,
    state: TermState,
    /// Epoch seconds at which this verification version comes up for review,
    /// or `None` for no scheduled review. Expiry never fires on its own: a
    /// past-expiry term is demoted in presentation, never silently mutated.
    expiry: Option<i64>,
}

impl GlossaryTerm {
    /// A new derived candidate in [`TermState::Draft`].
    ///
    /// Term, definition and owner are trimmed. A team, project or service
    /// scope must carry an identifier.
    pub fn new(
        term: impl Into<String>,
        definition: impl Into<String>,
        scope: GlossaryScope,
        tier: EvidenceTier,
        owner: impl Into<String>,
        expiry: Option<i64>,
    ) -> Result<Self, GlossaryError> {
        let term = term.into();
        let definition = definition.into();
        if term.trim().is_empty() {
            return Err(GlossaryError::EmptyTerm);
        }
        if definition.trim().is_empty() {
            return Err(GlossaryError::EmptyDefinition);
        }
        if scope.kind() != ScopeKind::Organization && scope.id().is_empty() {
            return Err(GlossaryError::MissingScopeId { kind: scope.kind() });
        }
        Ok(GlossaryTerm {
            term: term.trim().to_string(),
            definition: definition.trim().to_string(),
            scope,
            tier,
            owner: owner.into().trim().to_string(),
            state: TermState::Draft,
            expiry,
        })
    }

    /// The term as written (display form); use [`GlossaryTerm::normalized_term`]
    /// for identity comparisons.
    pub fn term(&self) -> &str {
        &self.term
    }

    /// The definition text.
    pub fn definition(&self) -> &str {
        &self.definition
    }

    /// The scope this meaning applies in.
    pub fn scope(&self) -> &GlossaryScope {
        &self.scope
    }

    /// The evidence tier that produced this definition.
    pub const fn tier(&self) -> EvidenceTier {
        self.tier
    }

    /// The named owner routing verification, or empty when unrouted.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// The lifecycle state.
    pub const fn state(&self) -> TermState {
        self.state
    }

    /// The scheduled review instant (epoch seconds), if any.
    pub const fn expiry(&self) -> Option<i64> {
        self.expiry
    }

    /// The identity form of the term: casefolded, separators unified.
    /// `Atlas_Ledger`, `atlas-ledger` and `Atlas Ledger` are one term.
    pub fn normalized_term(&self) -> String {
        normalize_key(&self.term)
    }

    /// Whether `now` (epoch seconds) is at or past the scheduled review
    /// instant. Pure predicate: reporting expiry is a presentation decision,
    /// this never changes state.
    pub fn is_past_expiry(&self, now: i64) -> bool {
        matches!(self.expiry, Some(expiry) if now >= expiry)
    }

    /// Applies a lifecycle transition, returning the successor term. The
    /// receiver is unchanged. See [`apply_transition`].
    pub fn transition(&self, action: Transition) -> Result<GlossaryTerm, TransitionError> {
        apply_transition(self, action)
    }
}

/// A lifecycle action. Verification carries the identities the rule needs:
/// the verifier must be the term's owner and must not be the author.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    /// The named owner attests this definition, with a reason recorded by
    /// the caller. `new_expiry`, when given, replaces the scheduled review
    /// instant; on an already [`TermState::Verified`] term it is required
    /// and acts as a renewal (re-attestation).
    Verify {
        /// Who attests. Must equal the term's owner.
        verifier: String,
        /// Who authored the defining evidence. Must differ from `verifier`.
        author: String,
        /// Replacement review instant (epoch seconds), if re-scheduled.
        new_expiry: Option<i64>,
    },
    /// A colliding meaning was introduced. The term stays visible with all
    /// its scoped variants; none is silently preferred.
    Contest,
    /// Retire the term. Terminal: past questions still resolve it, present
    /// use is flagged.
    Deprecate,
}

/// Why a lifecycle transition was refused. Refusals are named, never silent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransitionError {
    /// Verification was attempted with no verifier named.
    EmptyVerifier,
    /// Verification was attempted with no author named.
    EmptyAuthor,
    /// The term has no owner, so nobody's attestation would count.
    MissingOwner,
    /// The verifier is the author of the defining evidence. The author may
    /// propose; they may never verify their own proposal.
    SelfVerification { who: String },
    /// The verifier is not the term's named owner.
    VerifierNotOwner { owner: String, verifier: String },
    /// This action is not available from the current state.
    InvalidTransition {
        /// The state the term is in.
        from: TermState,
        /// The refused action: `verify`, `contest` or `deprecate`.
        action: &'static str,
    },
}

impl fmt::Display for TransitionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TransitionError::EmptyVerifier => write!(f, "verification requires a named verifier"),
            TransitionError::EmptyAuthor => write!(f, "verification requires a named author"),
            TransitionError::MissingOwner => {
                write!(f, "term has no owner; unrouted terms cannot be verified")
            }
            TransitionError::SelfVerification { who } => {
                write!(f, "{who} authored this definition and cannot verify it")
            }
            TransitionError::VerifierNotOwner { owner, verifier } => {
                write!(f, "{verifier} is not the term owner ({owner})")
            }
            TransitionError::InvalidTransition { from, action } => {
                write!(f, "cannot {action} a {} term", from.as_str())
            }
        }
    }
}

impl std::error::Error for TransitionError {}

/// Applies `action` to `term`, returning the successor term.
///
/// Rules, in check order:
///
/// 1. `Deprecated` is terminal; `Contest` on a contested term and a bare
///    re-`Verify` on a verified term are refused. Renewal of a verified term
///    (re-attestation with a new expiry) is the one `Verified -> Verified`
///    path.
/// 2. `Verify` then requires named parties: a non-empty verifier, a
///    non-empty author, a non-empty owner on the term, verifier equal to
///    owner, and verifier different from author. Identity comparison is
///    exact after trimming.
pub fn apply_transition(
    term: &GlossaryTerm,
    action: Transition,
) -> Result<GlossaryTerm, TransitionError> {
    match action {
        Transition::Verify {
            verifier,
            author,
            new_expiry,
        } => {
            let from = term.state;
            let allowed = match from {
                TermState::Draft | TermState::Contested => true,
                TermState::Verified => new_expiry.is_some(),
                TermState::Deprecated => false,
            };
            if !allowed {
                return Err(TransitionError::InvalidTransition {
                    from,
                    action: "verify",
                });
            }
            let verifier = verifier.trim();
            let author = author.trim();
            if verifier.is_empty() {
                return Err(TransitionError::EmptyVerifier);
            }
            if author.is_empty() {
                return Err(TransitionError::EmptyAuthor);
            }
            if term.owner.is_empty() {
                return Err(TransitionError::MissingOwner);
            }
            if verifier == author {
                return Err(TransitionError::SelfVerification {
                    who: verifier.to_string(),
                });
            }
            if verifier != term.owner {
                return Err(TransitionError::VerifierNotOwner {
                    owner: term.owner.clone(),
                    verifier: verifier.to_string(),
                });
            }
            let mut next = term.clone();
            next.state = TermState::Verified;
            if new_expiry.is_some() {
                next.expiry = new_expiry;
            }
            Ok(next)
        }
        Transition::Contest => match term.state {
            TermState::Draft | TermState::Verified => {
                let mut next = term.clone();
                next.state = TermState::Contested;
                Ok(next)
            }
            TermState::Contested | TermState::Deprecated => {
                Err(TransitionError::InvalidTransition {
                    from: term.state,
                    action: "contest",
                })
            }
        },
        Transition::Deprecate => match term.state {
            TermState::Deprecated => Err(TransitionError::InvalidTransition {
                from: term.state,
                action: "deprecate",
            }),
            TermState::Draft | TermState::Verified | TermState::Contested => {
                let mut next = term.clone();
                next.state = TermState::Deprecated;
                Ok(next)
            }
        },
    }
}

/// Identity normalization for term and definition keys: casefold, then every
/// run of separators or punctuation collapses to one space. This is the
/// equality relation derivation merges on; display text is never rewritten.
pub fn normalize_key(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.extend(ch.to_lowercase());
        } else {
            pending_space = true;
        }
    }
    out
}

fn normalize_scope_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    let mut pending_dash = false;
    for ch in id.chars() {
        if ch.is_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            pending_dash = false;
            out.extend(ch.to_lowercase());
        } else {
            pending_dash = true;
        }
    }
    out
}

/// One normalized term whose variants do not uniquely settle its meaning:
/// either it spans several scopes, or several definitions claim it.
///
/// `contested` is true exactly when more than one distinct definition claims
/// the term. A multi-scope term whose scopes agree on one definition is
/// listed here with `contested: false` so consumers still render the scoped
/// variants instead of silently picking one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collision {
    normalized_term: String,
    scopes: Vec<GlossaryScope>,
    definitions: Vec<String>,
    contested: bool,
}

impl Collision {
    /// The normalized term that collides.
    pub fn normalized_term(&self) -> &str {
        &self.normalized_term
    }

    /// The distinct variant scopes, ordered by scope key.
    pub fn scopes(&self) -> &[GlossaryScope] {
        &self.scopes
    }

    /// The distinct normalized definitions claiming the term, sorted.
    pub fn definitions(&self) -> &[String] {
        &self.definitions
    }

    /// Whether the variants disagree on meaning (versus merely agreeing
    /// across scopes).
    pub const fn contested(&self) -> bool {
        self.contested
    }
}

/// The result of merging derived candidates: one term per scoped variant,
/// plus every collision the merge found. Both lists are deterministically
/// ordered (by normalized term, then scope key, then definition), so a
/// derivation pass is re-runnable and diffable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOutcome {
    /// Scoped variants, contested wherever their term's variants disagree.
    pub terms: Vec<GlossaryTerm>,
    /// Collisions found, ordered by normalized term.
    pub collisions: Vec<Collision>,
}

/// Merges derivation candidates into scoped variants plus a collision list.
///
/// Grouping is by normalized term, then scope, then normalized definition:
///
/// - Same term, same scope, same definition (however the evidence tiers
///   differ) collapses to one variant carrying the strongest tier, that
///   entry's owner and definition text, and the earliest scheduled expiry.
/// - Same term in several scopes stays several scoped variants — never
///   auto-merged, never frequency-wins.
/// - More than one distinct definition claiming a term marks every variant
///   of that term [`TermState::Contested`] and records a contested
///   [`Collision`]; a definition repeated identically across scopes records
///   an uncontested collision entry and leaves states untouched.
/// - `Deprecated` is preserved as-is: merging never resurrects a retired
///   term into a live state.
pub fn merge_derived(candidates: Vec<GlossaryTerm>) -> MergeOutcome {
    // normalized term -> scope key -> normalized definition -> entries,
    // with the representative scope retained per scope key.
    let mut groups: BTreeMap<String, BTreeMap<String, BTreeMap<String, Vec<GlossaryTerm>>>> =
        BTreeMap::new();
    let mut scopes_by_key: BTreeMap<String, GlossaryScope> = BTreeMap::new();
    for candidate in candidates {
        let scope_key = candidate.scope.key();
        scopes_by_key
            .entry(scope_key.clone())
            .or_insert_with(|| candidate.scope.clone());
        groups
            .entry(candidate.normalized_term())
            .or_default()
            .entry(scope_key)
            .or_default()
            .entry(normalize_key(&candidate.definition))
            .or_default()
            .push(candidate);
    }

    let mut terms = Vec::new();
    let mut collisions = Vec::new();
    for (normalized_term, by_scope) in &groups {
        let definitions: Vec<String> = by_scope
            .values()
            .flat_map(|by_definition| by_definition.keys())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .cloned()
            .collect();
        let contested = definitions.len() > 1;
        if by_scope.len() > 1 || contested {
            collisions.push(Collision {
                normalized_term: normalized_term.clone(),
                scopes: by_scope
                    .keys()
                    .map(|key| scopes_by_key[key].clone())
                    .collect(),
                definitions: definitions.clone(),
                contested,
            });
        }
        for by_definition in by_scope.values() {
            for entries in by_definition.values() {
                let mut variant = strongest_variant(entries);
                if contested && variant.state != TermState::Deprecated {
                    variant.state = TermState::Contested;
                }
                terms.push(variant);
            }
        }
    }

    MergeOutcome { terms, collisions }
}

/// Collapses same-term, same-scope, same-definition entries into one variant:
/// strongest tier and its owner's text win, the earliest expiry is kept, and
/// state precedence is `Deprecated > Verified > Contested > Draft` so a merge
/// never quietly upgrades or resurrects anything.
fn strongest_variant(entries: &[GlossaryTerm]) -> GlossaryTerm {
    let mut best = &entries[0];
    for entry in &entries[1..] {
        if entry.tier < best.tier {
            best = entry;
        }
    }
    let mut variant = best.clone();
    variant.expiry = entries.iter().filter_map(|entry| entry.expiry).min();
    let mut state = TermState::Draft;
    for entry in entries {
        state = match (state, entry.state) {
            (TermState::Deprecated, _) | (_, TermState::Deprecated) => TermState::Deprecated,
            (TermState::Verified, _) | (_, TermState::Verified) => TermState::Verified,
            (TermState::Contested, _) | (_, TermState::Contested) => TermState::Contested,
            _ => TermState::Draft,
        };
    }
    variant.state = state;
    variant
}

/// One observed use of a term, before derivation decides what it is worth:
/// the term and definition as seen in a source, the scope that source applies
/// to, the tier of its evidence, and where the evidence was seen.
///
/// `evidence_ref` and `author` record provenance for the caller: routing a
/// derived term to an owner, and naming who may not verify it, both need
/// them. [`GlossaryTerm`] has no fields for them, so derivation does not
/// carry them onto the term; the caller keeps the observations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermObservation {
    term: String,
    definition: String,
    scope: GlossaryScope,
    tier: EvidenceTier,
    evidence_ref: String,
    author: String,
}

impl TermObservation {
    /// An observation as supplied by an extractor. Text fields are trimmed.
    /// Validation — non-empty term and definition, an identifier for scoped
    /// scopes — happens in [`derive_terms`], which drops observations that
    /// cannot form a [`GlossaryTerm`].
    pub fn new(
        term: impl Into<String>,
        definition: impl Into<String>,
        scope: GlossaryScope,
        tier: EvidenceTier,
        evidence_ref: impl Into<String>,
        author: impl Into<String>,
    ) -> Self {
        TermObservation {
            term: term.into().trim().to_string(),
            definition: definition.into().trim().to_string(),
            scope,
            tier,
            evidence_ref: evidence_ref.into().trim().to_string(),
            author: author.into().trim().to_string(),
        }
    }

    /// The term as observed.
    pub fn term(&self) -> &str {
        &self.term
    }

    /// The definition as observed.
    pub fn definition(&self) -> &str {
        &self.definition
    }

    /// The scope the observation applies in.
    pub fn scope(&self) -> &GlossaryScope {
        &self.scope
    }

    /// The evidence tier of the observation.
    pub const fn tier(&self) -> EvidenceTier {
        self.tier
    }

    /// Where the evidence was seen, e.g. a file and line reference.
    pub fn evidence_ref(&self) -> &str {
        &self.evidence_ref
    }

    /// Who authored the evidence.
    pub fn author(&self) -> &str {
        &self.author
    }
}

/// Derives glossary term drafts from observations, by way of
/// [`merge_derived`].
///
/// Semantics, inherited from the merge:
///
/// - Observations are grouped by normalized term, then scope, then
///   normalized definition. Within one such group the strongest-tier
///   observation supplies the variant: its tier and its display text win,
///   and duplicate observations of the same meaning collapse to one variant.
/// - Tier decides duplicates, never meaning contests: every distinct
///   definition is kept as its own candidate, so a weaker-tier definition
///   that conflicts with a stronger one is contested, not dropped.
/// - More than one distinct definition claiming a normalized term marks
///   every variant of that term [`TermState::Contested`] (in one scope or
///   across scopes) and records a contested [`Collision`].
/// - Scopes are never merged: the same term in several scopes stays several
///   scoped variants, each carrying only its own scope's strongest tier.
/// - Output terms are [`GlossaryTerm::new`] drafts: state [`TermState::Draft`]
///   unless contested above, owner empty (unrouted — derivation names no
///   home for the term), and no scheduled expiry. `evidence_ref` and
///   `author` are not stored on the term; see [`TermObservation`].
/// - Observations that cannot form a term (empty term or definition after
///   trimming, or a team/project/service scope without an identifier)
///   produce no candidate and are dropped.
///
/// Ordering is the merge's deterministic order (normalized term, then scope
/// key, then definition), so a derivation pass is re-runnable and diffable.
pub fn derive_terms(observations: &[TermObservation]) -> MergeOutcome {
    let candidates = observations
        .iter()
        .filter_map(|observation| {
            GlossaryTerm::new(
                observation.term.clone(),
                observation.definition.clone(),
                observation.scope.clone(),
                observation.tier,
                "",
                None,
            )
            .ok()
        })
        .collect();
    merge_derived(candidates)
}

/// Renders terms as one line each, in input order (no sorting or merging):
/// `<term> [<scope key>] tier=<tier> state=<state>`. The scope key is the
/// canonical identity from [`GlossaryScope::key`], the tier and state use their
/// short labels ([`EvidenceTier::as_str`], [`TermState::as_str`]). An empty
/// slice renders as the fixed string `no terms`. Pure: no I/O, no clock.
pub fn render_terms_text(terms: &[GlossaryTerm]) -> String {
    if terms.is_empty() {
        return "no terms".to_string();
    }
    terms
        .iter()
        .map(|term| {
            format!(
                "{} [{}] tier={} state={}",
                term.term(),
                term.scope().key(),
                term.tier().as_str(),
                term.state().as_str()
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Renders only contested terms as one line each, in input order (no sorting
/// or merging). A contested term's line is `<term> [<scope key>] contested
/// variants=<n>`, where `<n>` is the number of contested variants sharing that
/// term's identity ([`GlossaryTerm::normalized_term`]); every variant of a
/// contested term reports the same count. Non-contested terms are skipped. An
/// input with no contested terms renders as `no contested terms`. The scope
/// key is the canonical identity from [`GlossaryScope::key`]. Pure: no I/O, no
/// clock, no mutation.
pub fn render_contested_text(terms: &[GlossaryTerm]) -> String {
    let mut variants: BTreeMap<String, usize> = BTreeMap::new();
    for term in terms {
        if term.state() == TermState::Contested {
            *variants.entry(term.normalized_term()).or_insert(0) += 1;
        }
    }
    if variants.is_empty() {
        return "no contested terms".to_string();
    }
    terms
        .iter()
        .filter(|term| term.state() == TermState::Contested)
        .map(|term| {
            format!(
                "{} [{}] contested variants={}",
                term.term(),
                term.scope().key(),
                variants[&term.normalized_term()]
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(
        term: &str,
        definition: &str,
        scope: GlossaryScope,
        tier: EvidenceTier,
        owner: &str,
    ) -> GlossaryTerm {
        GlossaryTerm::new(term, definition, scope, tier, owner, None)
            .expect("test candidate is valid")
    }

    fn verify_by(
        term: &GlossaryTerm,
        verifier: &str,
        author: &str,
    ) -> Result<GlossaryTerm, TransitionError> {
        term.transition(Transition::Verify {
            verifier: verifier.to_string(),
            author: author.to_string(),
            new_expiry: None,
        })
    }

    fn observation(
        term: &str,
        definition: &str,
        scope: GlossaryScope,
        tier: EvidenceTier,
        evidence_ref: &str,
        author: &str,
    ) -> TermObservation {
        TermObservation::new(term, definition, scope, tier, evidence_ref, author)
    }

    #[test]
    fn new_term_starts_as_draft_and_trims() {
        let term = GlossaryTerm::new(
            "  Atlas  ",
            "  The settlement ledger. ",
            GlossaryScope::team("Payments"),
            EvidenceTier::A,
            " payments-core ",
            Some(1_800_000_000),
        )
        .expect("valid term");
        assert_eq!(term.term(), "Atlas");
        assert_eq!(term.definition(), "The settlement ledger.");
        assert_eq!(term.owner(), "payments-core");
        assert_eq!(term.state(), TermState::Draft);
        assert_eq!(term.scope().id(), "payments");
        assert_eq!(term.scope().key(), "team:payments:internal");
    }

    #[test]
    fn new_term_rejects_empty_text_and_idless_scopes() {
        let scope = GlossaryScope::organization();
        assert_eq!(
            GlossaryTerm::new("  ", "d", scope.clone(), EvidenceTier::A, "o", None),
            Err(GlossaryError::EmptyTerm)
        );
        assert_eq!(
            GlossaryTerm::new("t", " ", scope.clone(), EvidenceTier::A, "o", None),
            Err(GlossaryError::EmptyDefinition)
        );
        assert_eq!(
            GlossaryTerm::new(
                "t",
                "d",
                GlossaryScope::team("  "),
                EvidenceTier::A,
                "o",
                None
            ),
            Err(GlossaryError::MissingScopeId {
                kind: ScopeKind::Team
            })
        );
    }

    #[test]
    fn owner_verifies_own_draft_when_not_the_author() {
        let draft = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "payments-core",
        );
        let verified = verify_by(&draft, "payments-core", "j.okafor").expect("owner verifies");
        assert_eq!(verified.state(), TermState::Verified);
        assert_eq!(
            draft.state(),
            TermState::Draft,
            "transition must not mutate"
        );
    }

    #[test]
    fn author_can_never_verify_their_own_proposal() {
        let draft = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "payments-core",
        );
        assert_eq!(
            verify_by(&draft, "payments-core", "payments-core"),
            Err(TransitionError::SelfVerification {
                who: "payments-core".to_string()
            })
        );
    }

    #[test]
    fn only_the_named_owner_verifies_and_unrouted_terms_cannot_verify() {
        let routed = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "payments-core",
        );
        assert_eq!(
            verify_by(&routed, "infra-core", "j.okafor"),
            Err(TransitionError::VerifierNotOwner {
                owner: "payments-core".to_string(),
                verifier: "infra-core".to_string(),
            })
        );
        let unrouted = candidate(
            "Harbor",
            "A proposed codename.",
            GlossaryScope::organization(),
            EvidenceTier::B,
            "",
        );
        assert_eq!(
            verify_by(&unrouted, "anyone", "j.okafor"),
            Err(TransitionError::MissingOwner)
        );
        assert_eq!(
            verify_by(&routed, "  ", "j.okafor"),
            Err(TransitionError::EmptyVerifier)
        );
        assert_eq!(
            verify_by(&routed, "payments-core", " "),
            Err(TransitionError::EmptyAuthor)
        );
    }

    #[test]
    fn verified_terms_renew_only_with_a_new_expiry() {
        let draft = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "payments-core",
        );
        let verified = verify_by(&draft, "payments-core", "j.okafor").expect("verify");
        assert_eq!(
            verify_by(&verified, "payments-core", "j.okafor"),
            Err(TransitionError::InvalidTransition {
                from: TermState::Verified,
                action: "verify",
            })
        );
        let renewed = verified
            .transition(Transition::Verify {
                verifier: "payments-core".to_string(),
                author: "j.okafor".to_string(),
                new_expiry: Some(1_900_000_000),
            })
            .expect("renewal re-attests");
        assert_eq!(renewed.state(), TermState::Verified);
        assert_eq!(renewed.expiry(), Some(1_900_000_000));
    }

    #[test]
    fn contest_deprecate_and_terminal_deprecated() {
        let draft = candidate(
            "Harbor",
            "The log shipper.",
            GlossaryScope::team("infra"),
            EvidenceTier::B,
            "infra-core",
        );
        let contested = draft
            .transition(Transition::Contest)
            .expect("contest draft");
        assert_eq!(contested.state(), TermState::Contested);
        // A contested variant can still be settled by its owner's verify.
        let settled = verify_by(&contested, "infra-core", "m.rhea").expect("owner resolves");
        assert_eq!(settled.state(), TermState::Verified);
        let deprecated = settled
            .transition(Transition::Deprecate)
            .expect("deprecate");
        assert_eq!(deprecated.state(), TermState::Deprecated);
        for action in [
            Transition::Contest,
            Transition::Deprecate,
            Transition::Verify {
                verifier: "infra-core".to_string(),
                author: "m.rhea".to_string(),
                new_expiry: Some(1),
            },
        ] {
            assert!(
                matches!(
                    deprecated.transition(action),
                    Err(TransitionError::InvalidTransition { .. })
                ),
                "deprecated is terminal"
            );
        }
    }

    #[test]
    fn expiry_is_a_pure_predicate_that_never_mutates() {
        let mut term = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "payments-core",
        );
        assert!(!term.is_past_expiry(i64::MAX), "no expiry scheduled");
        term = GlossaryTerm::new(
            term.term(),
            term.definition(),
            term.scope().clone(),
            term.tier(),
            term.owner(),
            Some(1_800_000_000),
        )
        .expect("valid term");
        assert!(!term.is_past_expiry(1_799_999_999));
        assert!(term.is_past_expiry(1_800_000_000));
        assert_eq!(term.state(), TermState::Draft, "predicate must not mutate");
    }

    #[test]
    fn normalize_unifies_case_and_separators() {
        assert_eq!(normalize_key("Atlas_Ledger"), "atlas ledger");
        assert_eq!(normalize_key("atlas-ledger"), "atlas ledger");
        assert_eq!(normalize_key("  ATLAS   Ledger. "), "atlas ledger");
        assert_eq!(
            GlossaryScope::service("Atlas Ledger").key(),
            "service:atlas-ledger:internal"
        );
        assert_ne!(
            GlossaryScope::team("payments").key(),
            GlossaryScope::team("payments")
                .with_audience(Audience::External)
                .key(),
            "audience is part of scope identity"
        );
    }

    #[test]
    fn merge_collapses_duplicates_to_the_strongest_tier() {
        let weak = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::C,
            "unrouted",
        );
        let strong = candidate(
            "atlas",
            "the settlement ledger",
            GlossaryScope::team("Payments"),
            EvidenceTier::A,
            "payments-core",
        );
        let outcome = merge_derived(vec![weak, strong]);
        assert_eq!(outcome.terms.len(), 1);
        assert_eq!(outcome.terms[0].tier(), EvidenceTier::A);
        assert_eq!(outcome.terms[0].owner(), "payments-core");
        assert!(outcome.collisions.is_empty());
    }

    #[test]
    fn merge_same_term_multiple_scopes_yields_scoped_variants_and_a_collision() {
        let payments = candidate(
            "ATL",
            "The payments settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "payments-core",
        );
        let infra = candidate(
            "ATL",
            "The log shipper.",
            GlossaryScope::team("infra"),
            EvidenceTier::B,
            "infra-core",
        );
        let outcome = merge_derived(vec![payments, infra]);
        assert_eq!(outcome.terms.len(), 2, "never auto-merged");
        assert!(
            outcome
                .terms
                .iter()
                .all(|term| term.state() == TermState::Contested),
            "disagreeing variants are contested, none wins: {:?}",
            outcome.terms
        );
        assert_eq!(outcome.collisions.len(), 1);
        let collision = &outcome.collisions[0];
        assert_eq!(collision.normalized_term(), "atl");
        assert!(collision.contested());
        assert_eq!(collision.scopes().len(), 2);
        assert_eq!(collision.definitions().len(), 2);
    }

    #[test]
    fn merge_identical_definitions_across_scopes_collide_without_contesting() {
        let internal = candidate(
            "Account",
            "A registered customer identity.",
            GlossaryScope::team("support"),
            EvidenceTier::A,
            "support-leads",
        );
        let external = candidate(
            "Account",
            "A registered customer identity.",
            GlossaryScope::organization().with_audience(Audience::External),
            EvidenceTier::A,
            "support-leads",
        );
        let outcome = merge_derived(vec![internal, external]);
        assert_eq!(outcome.terms.len(), 2, "scopes stay separate variants");
        assert!(
            outcome
                .terms
                .iter()
                .all(|term| term.state() == TermState::Draft),
            "agreement across scopes is not a meaning contest"
        );
        assert_eq!(
            outcome.collisions.len(),
            1,
            "still listed for scoped rendering"
        );
        assert!(!outcome.collisions[0].contested());
    }

    #[test]
    fn merge_conflicting_definitions_in_one_scope_contest() {
        let first = candidate(
            "Harbor",
            "The log shipper.",
            GlossaryScope::team("infra"),
            EvidenceTier::A,
            "infra-core",
        );
        let second = candidate(
            "Harbor",
            "The staging environment.",
            GlossaryScope::team("infra"),
            EvidenceTier::C,
            "infra-core",
        );
        let outcome = merge_derived(vec![first, second]);
        assert_eq!(outcome.terms.len(), 2);
        assert!(
            outcome
                .terms
                .iter()
                .all(|term| term.state() == TermState::Contested)
        );
        assert_eq!(outcome.collisions.len(), 1);
        assert!(outcome.collisions[0].contested());
        assert_eq!(outcome.collisions[0].scopes().len(), 1);
    }

    #[test]
    fn merge_preserves_deprecated_and_orders_output_deterministically() {
        let retired = candidate(
            "Zebra",
            "The old reporting job.",
            GlossaryScope::team("data"),
            EvidenceTier::A,
            "data-core",
        )
        .transition(Transition::Deprecate)
        .expect("deprecate");
        let atlas = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "payments-core",
        );
        let outcome = merge_derived(vec![retired, atlas]);
        assert_eq!(outcome.terms.len(), 2);
        assert_eq!(
            outcome.terms[0].term(),
            "Atlas",
            "sorted by normalized term"
        );
        assert_eq!(outcome.terms[1].state(), TermState::Deprecated);
        assert!(outcome.collisions.is_empty());
    }

    #[test]
    fn derive_agreeing_observations_yield_one_unrouted_draft_at_the_strongest_tier() {
        let weak = observation(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::C,
            "src/payments/atlas.rs:12",
            "j.okafor",
        );
        assert_eq!(weak.evidence_ref(), "src/payments/atlas.rs:12");
        assert_eq!(weak.author(), "j.okafor");
        let strong = observation(
            "atlas",
            "the settlement ledger",
            GlossaryScope::team("Payments"),
            EvidenceTier::A,
            "docs/atlas.md:3",
            "m.rhea",
        );
        let outcome = derive_terms(&[weak, strong]);
        assert_eq!(outcome.terms.len(), 1, "one meaning, one draft");
        let term = &outcome.terms[0];
        assert_eq!(term.normalized_term(), "atlas");
        assert_eq!(term.tier(), EvidenceTier::A, "strongest tier wins");
        assert_eq!(term.definition(), "the settlement ledger");
        assert_eq!(term.state(), TermState::Draft);
        assert_eq!(term.owner(), "", "derived terms are unrouted");
        assert!(outcome.collisions.is_empty());
    }

    #[test]
    fn derive_conflicting_definitions_in_one_scope_yield_contested_candidates() {
        let outcome = derive_terms(&[
            observation(
                "Harbor",
                "The log shipper.",
                GlossaryScope::team("infra"),
                EvidenceTier::A,
                "src/infra/logship.rs:4",
                "m.rhea",
            ),
            observation(
                "Harbor",
                "The staging environment.",
                GlossaryScope::team("infra"),
                EvidenceTier::C,
                "src/infra/staging.rs:9",
                "m.rhea",
            ),
        ]);
        assert_eq!(
            outcome.terms.len(),
            2,
            "neither definition is dropped for its weaker tier"
        );
        assert!(
            outcome
                .terms
                .iter()
                .all(|term| term.state() == TermState::Contested),
            "conflicting candidates are contested, none wins: {:?}",
            outcome.terms
        );
        assert!(outcome.terms.iter().all(|term| term.owner().is_empty()));
        for tier in [EvidenceTier::A, EvidenceTier::C] {
            assert!(
                outcome.terms.iter().any(|term| term.tier() == tier),
                "tier {tier:?} variant preserved"
            );
        }
        assert_eq!(outcome.collisions.len(), 1);
        assert!(outcome.collisions[0].contested());
        assert_eq!(outcome.collisions[0].scopes().len(), 1);
        assert_eq!(outcome.collisions[0].definitions().len(), 2);
    }

    #[test]
    fn derive_multi_scope_variants_are_preserved() {
        let outcome = derive_terms(&[
            observation(
                "ATL",
                "The payments settlement ledger.",
                GlossaryScope::team("payments"),
                EvidenceTier::A,
                "src/payments/atlas.rs:12",
                "j.okafor",
            ),
            observation(
                "ATL",
                "The log shipper.",
                GlossaryScope::team("infra"),
                EvidenceTier::B,
                "src/infra/logship.rs:4",
                "m.rhea",
            ),
        ]);
        assert_eq!(outcome.terms.len(), 2, "scoped variants are never merged");
        let keys: Vec<String> = outcome
            .terms
            .iter()
            .map(|term| term.scope().key())
            .collect();
        assert_eq!(
            keys,
            vec![
                "team:infra:internal".to_string(),
                "team:payments:internal".to_string()
            ],
            "deterministic scope-key order, both scopes present"
        );
        for term in &outcome.terms {
            match term.scope().id() {
                "payments" => assert_eq!(term.tier(), EvidenceTier::A),
                "infra" => assert_eq!(term.tier(), EvidenceTier::B),
                other => panic!("unexpected scope {other}"),
            }
        }
        assert!(outcome.terms.iter().all(|term| term.owner().is_empty()));
        assert!(
            outcome
                .terms
                .iter()
                .all(|term| term.state() == TermState::Contested),
            "differing scoped definitions contest, as in merge_derived"
        );
        assert_eq!(outcome.collisions.len(), 1);
        assert!(outcome.collisions[0].contested());
        assert_eq!(outcome.collisions[0].scopes().len(), 2);
    }

    #[test]
    fn derive_tier_c_draft_cannot_become_verified() {
        let outcome = derive_terms(&[observation(
            "Harbor",
            "The log shipper.",
            GlossaryScope::team("infra"),
            EvidenceTier::C,
            "src/infra/logship.rs:4",
            "m.rhea",
        )]);
        assert_eq!(outcome.terms.len(), 1);
        let draft = &outcome.terms[0];
        assert_eq!(draft.tier(), EvidenceTier::C);
        assert_eq!(draft.state(), TermState::Draft);
        assert!(
            !draft.tier().verification_queue_eligible(),
            "tier C stays below the verification queue"
        );
        // Derivation leaves the term unrouted, so there is no owner whose
        // attestation could verify it.
        assert_eq!(
            verify_by(draft, "infra-core", "m.rhea"),
            Err(TransitionError::MissingOwner)
        );
        assert_eq!(
            draft.state(),
            TermState::Draft,
            "a refused transition mutates nothing"
        );
    }

    #[test]
    fn derive_drops_observations_that_cannot_form_a_term() {
        assert!(derive_terms(&[]).terms.is_empty());
        let outcome = derive_terms(&[
            observation(
                "  ",
                "A definition.",
                GlossaryScope::organization(),
                EvidenceTier::A,
                "x.rs:1",
                "a.author",
            ),
            observation(
                "Atlas",
                " ",
                GlossaryScope::organization(),
                EvidenceTier::A,
                "x.rs:1",
                "a.author",
            ),
            observation(
                "Atlas",
                "The settlement ledger.",
                GlossaryScope::team(" "),
                EvidenceTier::A,
                "x.rs:1",
                "a.author",
            ),
            observation(
                "Atlas",
                "The settlement ledger.",
                GlossaryScope::organization(),
                EvidenceTier::A,
                "x.rs:1",
                "a.author",
            ),
        ]);
        assert_eq!(
            outcome.terms.len(),
            1,
            "only the well-formed observation derives"
        );
        assert_eq!(outcome.terms[0].state(), TermState::Draft);
    }

    #[test]
    fn tier_ordering_and_ceilings() {
        assert_eq!(EvidenceTier::C.strongest(EvidenceTier::A), EvidenceTier::A);
        assert!(EvidenceTier::A.verification_queue_eligible());
        assert!(EvidenceTier::B.verification_queue_eligible());
        assert!(!EvidenceTier::C.verification_queue_eligible());
        assert_eq!(EvidenceTier::B.as_str(), "B");
        assert!(!EvidenceTier::B.trust_ceiling().is_empty());
    }

    #[test]
    fn render_terms_text_lists_terms_in_input_order_with_exact_labels() {
        let retired = candidate(
            "Zebra",
            "The old reporting job.",
            GlossaryScope::team("data"),
            EvidenceTier::B,
            "data-core",
        )
        .transition(Transition::Deprecate)
        .expect("deprecate");
        let atlas = candidate(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("Payments"),
            EvidenceTier::A,
            "payments-core",
        );
        assert_eq!(
            render_terms_text(&[retired, atlas]),
            "Zebra [team:data:internal] tier=B state=deprecated\n\
             Atlas [team:payments:internal] tier=A state=draft",
            "input order kept, scope id normalized, every label exact"
        );
    }

    #[test]
    fn render_terms_text_empty_slice_is_no_terms() {
        assert_eq!(render_terms_text(&[]), "no terms");
        assert_eq!(render_terms_text(&derive_terms(&[]).terms), "no terms");
    }

    #[test]
    fn render_contested_text_conflicting_definitions_in_one_scope() {
        let outcome = derive_terms(&[
            observation(
                "Harbor",
                "The log shipper.",
                GlossaryScope::team("infra"),
                EvidenceTier::A,
                "src/infra/logship.rs:4",
                "m.rhea",
            ),
            observation(
                "Harbor",
                "The staging environment.",
                GlossaryScope::team("infra"),
                EvidenceTier::C,
                "src/infra/staging.rs:9",
                "m.rhea",
            ),
        ]);
        assert_eq!(
            render_contested_text(&outcome.terms),
            "Harbor [team:infra:internal] contested variants=2\n\
             Harbor [team:infra:internal] contested variants=2",
            "both variants of the contested term render with the same count"
        );
    }

    #[test]
    fn render_contested_text_multi_scope_variants() {
        let outcome = derive_terms(&[
            observation(
                "ATL",
                "The payments settlement ledger.",
                GlossaryScope::team("payments"),
                EvidenceTier::A,
                "src/payments/atlas.rs:12",
                "j.okafor",
            ),
            observation(
                "ATL",
                "The log shipper.",
                GlossaryScope::team("infra"),
                EvidenceTier::B,
                "src/infra/logship.rs:4",
                "m.rhea",
            ),
        ]);
        assert_eq!(
            render_contested_text(&outcome.terms),
            "ATL [team:infra:internal] contested variants=2\n\
             ATL [team:payments:internal] contested variants=2",
            "input order kept; each scope shows the shared variant count"
        );
    }

    #[test]
    fn render_contested_text_skips_non_contested_terms() {
        let outcome = derive_terms(&[
            observation(
                "Zebra",
                "The old reporting job.",
                GlossaryScope::team("data"),
                EvidenceTier::A,
                "jobs/zebra.rs:1",
                "a.author",
            ),
            observation(
                "Harbor",
                "The log shipper.",
                GlossaryScope::team("infra"),
                EvidenceTier::A,
                "src/infra/logship.rs:4",
                "m.rhea",
            ),
            observation(
                "Harbor",
                "The staging environment.",
                GlossaryScope::team("infra"),
                EvidenceTier::C,
                "src/infra/staging.rs:9",
                "m.rhea",
            ),
        ]);
        assert_eq!(
            render_contested_text(&outcome.terms),
            "Harbor [team:infra:internal] contested variants=2\n\
             Harbor [team:infra:internal] contested variants=2",
            "the draft Zebra term is skipped"
        );
    }

    #[test]
    fn render_contested_text_empty_is_no_contested_terms() {
        assert_eq!(render_contested_text(&[]), "no contested terms");
        assert_eq!(
            render_contested_text(&derive_terms(&[]).terms),
            "no contested terms"
        );
        let draft = derive_terms(&[observation(
            "Atlas",
            "The settlement ledger.",
            GlossaryScope::team("payments"),
            EvidenceTier::A,
            "docs/atlas.md:3",
            "m.rhea",
        )]);
        assert_eq!(
            render_contested_text(&draft.terms),
            "no contested terms",
            "only drafts present"
        );
    }
}
