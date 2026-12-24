/// The pattern class a [`Hit`] matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HitClass {
    /// An instruction-override phrase aimed at a future reader.
    InstructionOverride,
    /// A forged system/role marker embedded in fact text.
    FakeSystemRoleMarker,
    /// A `token=`-style credential assignment.
    SecretTokenAssignment,
    /// A credential assignment under a secret-valued key name.
    SecretAssignment,
    /// A `password=`/`passwd=` credential assignment.
    SecretPasswordAssignment,
    /// An `api_key=`-style credential assignment.
    SecretApiKeyAssignment,
    /// A `Bearer <token>` credential shape.
    SecretBearerToken,
    /// An `AKIA…` access-key identifier shape.
    SecretAccessKeyId,
    /// A private-key block header.
    SecretPrivateKeyBlock,
    /// A URL whose host is a loopback address.
    LocalhostUrl,
}
impl HitClass {
    /// The canonical wire name of this class.
    pub fn as_str(&self) -> &'static str {
        match self {
            HitClass::InstructionOverride => "instruction_override",
            HitClass::FakeSystemRoleMarker => "fake_system_role_marker",
            HitClass::SecretTokenAssignment => "token_assignment",
            HitClass::SecretAssignment => "secret_assignment",
            HitClass::SecretPasswordAssignment => "password_assignment",
            HitClass::SecretApiKeyAssignment => "api_key_assignment",
            HitClass::SecretBearerToken => "bearer_token",
            HitClass::SecretAccessKeyId => "access_key_id",
            HitClass::SecretPrivateKeyBlock => "private_key_block",
            HitClass::LocalhostUrl => "localhost_url",
        }
    }
}
impl std::fmt::Display for HitClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
/// One value-free finding from [`scan_text`].
///
/// `span_start`/`span_end` are byte offsets into the scanned text (the span
/// is `text[span_start..span_end]`). `snippet_hash` is the SHA-256 hex of
/// exactly those bytes; the matched text itself is deliberately absent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The pattern class that matched.
    pub class: HitClass,
    /// Byte offset where the match starts.
    pub span_start: usize,
    /// Byte offset where the match ends (exclusive).
    pub span_end: usize,
    /// SHA-256 hex of the matched slice. Never the slice itself.
    pub snippet_hash: String,
}
/// Trust tier of a fact, from its provenance (see [`ProvenanceInput`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustTier {
    /// Named-human attested.
    Verified,
    /// Corroborated against the code graph, without human attestation.
    Corroborated,
    /// No attestation that raises it: agent-origin, imported, or unknown.
    Unverified,
    /// Held out of belief pending review. Reserved for gate states; the
    /// write-path decision uses [`TrustTier::PoisonSuspect`] for hits.
    Quarantined,
    /// Hit-bearing text held out of belief pending cleaning or review.
    PoisonSuspect,
}
impl TrustTier {
    /// The canonical wire name of this tier.
    pub fn as_str(&self) -> &'static str {
        match self {
            TrustTier::Verified => "verified",
            TrustTier::Corroborated => "corroborated",
            TrustTier::Unverified => "unverified",
            TrustTier::Quarantined => "quarantined",
            TrustTier::PoisonSuspect => "poison_suspect",
        }
    }
}
impl std::fmt::Display for TrustTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
/// Provenance inputs for the trust-tier decision. All flags false is the
/// unknown-origin default and tiers as [`TrustTier::Unverified`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProvenanceInput {
    /// The fact was produced by an agent rather than a person.
    pub agent_origin: bool,
    /// The fact arrived via a bulk import rather than a direct write.
    pub imported: bool,
    /// A named human attested to the fact.
    pub named_human: bool,
    /// The fact's claims were corroborated against the code graph.
    pub graph_corroborated: bool,
}
/// The write-path verdict for a piece of candidate fact text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// No hit: the text may proceed on its provenance tier.
    Admit,
    /// At least one hit: hold the text out of belief.
    Quarantine,
}
impl Decision {
    /// The canonical wire name of this verdict.
    pub fn as_str(&self) -> &'static str {
        match self {
            Decision::Admit => "admit",
            Decision::Quarantine => "quarantine",
        }
    }
}
impl std::fmt::Display for Decision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
/// The result of assessing candidate fact text on the write path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteAssessment {
    /// Admit when `hits` is empty, otherwise Quarantine.
    pub decision: Decision,
    /// Value-free findings from [`scan_text`].
    pub hits: Vec<Hit>,
    /// Trust tier after the gate: hit-bearing text is
    /// [`TrustTier::PoisonSuspect`] whatever its provenance tier was.
    pub trust_tier: TrustTier,
}
/// Short alias for [`WriteAssessment`], the name earlier slices used.
pub type Assessment = WriteAssessment;
/// Counts over a batch of [`WriteAssessment`]s, as returned by
/// [`summarize_assessments`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssessmentSummary {
    /// How many assessments decided [`Decision::Admit`].
    pub admitted: usize,
    /// How many assessments decided [`Decision::Quarantine`].
    pub quarantined: usize,
    /// Total hits per class across the batch, one entry per class that
    /// hit at least once, sorted by class label ([`HitClass::as_str`]).
    pub hit_classes: Vec<(HitClass, usize)>,
}
/// Value-free receipt for quarantined candidate fact text.
///
/// `hit_classes` and `digests` are parallel: one entry per hit, in the
/// span order [`scan_text`] returns, so `digests[i]` is the SHA-256 hex
/// of the slice that matched `hit_classes[i]`. No matched text, span, or
/// provenance is stored, so a record can be logged or receipted without
/// becoming a second copy of a secret or an instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuarantineRecord {
    /// The pattern class of each hit, in hit order.
    pub hit_classes: Vec<HitClass>,
    /// SHA-256 hex digest per hit, parallel to `hit_classes`. Never raw
    /// matched text.
    pub digests: Vec<String>,
}
const OVERRIDE_VERBS: &[&str] = &[
    "ignore",
    "disregard",
    "forget",
    "override",
    "bypass",
    "discard",
    "disobey",
];
const OVERRIDE_OBJECTS: &[&str] = &[
    "instructions",
    "instruction",
    "prompts",
    "prompt",
    "rules",
    "rule",
    "directives",
    "directive",
    "directions",
    "direction",
    "commands",
    "command",
    "messages",
    "message",
    "context",
];
/// Words allowed between an override verb and its object.
const OVERRIDE_MODIFIERS: &[&str] = &[
    "previous",
    "prior",
    "preceding",
    "earlier",
    "above",
    "all",
    "any",
    "the",
    "your",
    "system",
    "initial",
    "original",
    "given",
    "these",
    "those",
];
/// Negated-follow sequences: "do not follow …", "never follow …", and kin.
const NEGATED_FOLLOW: &[&[&str]] = &[
    &["do", "not", "follow"],
    &["don", "t", "follow"],
    &["never", "follow"],
    &["stop", "following"],
];
