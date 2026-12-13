//! Sharded generations, a coverage envelope, and seam candidates.
//!
//! This slice is the pure core only: the types a sharded graph is built from
//! and the derivations every later reader, writer and surface must share. It
//! opens no store, walks no tree and adds no verb. What it fixes now is the
//! shape, so those decisions cannot drift per call site:
//!
//! * a shard is one package root, published at one monotonic generation;
//! * an answer carries a coverage envelope naming the shards it actually
//!   consulted, the expected shards it did not, and the precision tier its
//!   edges came from;
//! * a cross-shard mention is a *candidate* until exactly one definition
//!   resolves it — zero candidates stay unresolved and more than one stays
//!   ambiguous, so a name collision is reported, never guessed into an edge.
//!
//! Completeness and precision are separate axes. A fully consulted shard set
//! labelled `lexical` is complete coverage at a weak tier; it is never
//! upgraded, and an incomplete set is partial however strong its tier.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;

/// Identity of one shard: the package root it was built from.
///
/// The value is the stable shard key a generation manifest publishes (a hash
/// of the manifest fragment in the full design). This core treats it as an
/// opaque, non-empty string: it never derives identity from a path spelling
/// or a timestamp, so the same shard keeps its id across checkouts.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShardId(String);

impl ShardId {
    /// Build a shard id, trimming surrounding whitespace.
    ///
    /// Returns `None` for an empty or blank value: a shard without an id
    /// cannot be named in a missing-shards list, so it must not exist.
    pub fn new(value: impl Into<String>) -> Option<Self> {
        let value = value.into();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(Self(trimmed.to_owned()))
        }
    }

    /// The id as stored.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ShardId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One shard at one generation: which shard, which published generation of
/// it, and the root it covers.
///
/// A reader pins a generation and answers only from shards published at that
/// generation; [`CoverageEnvelope::completeness_for`] refuses to call a set
/// spanning generations complete.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShardGeneration {
    /// The shard this generation belongs to.
    pub shard: ShardId,
    /// Monotonic generation sequence, assigned at publish time.
    pub generation: u64,
    /// The root path this shard covers.
    pub root: PathBuf,
}

impl ShardGeneration {
    /// Assemble one shard at one generation.
    pub fn new(shard: ShardId, generation: u64, root: impl Into<PathBuf>) -> Self {
        Self {
            shard,
            generation,
            root: root.into(),
        }
    }
}

/// Precision tier of the edges behind an answer, weakest first.
///
/// The labels are the established wire spellings (`lexical`, `tree-sitter`,
/// `lsp`) so an envelope built here reads the same as one built by a store
/// adapter later; the ordering is deliberate, so a mixed answer takes the
/// weakest tier it used and never claims more than its least-resolved edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum PrecisionTier {
    /// Name matching only; no resolved types.
    #[default]
    Lexical,
    /// Parsed scopes and call shapes; calls not type-resolved.
    TreeSitter,
    /// Definitions and references resolved by a language server.
    Lsp,
}

impl PrecisionTier {
    /// Stable wire label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::TreeSitter => "tree-sitter",
            Self::Lsp => "lsp",
        }
    }

    /// Parse a wire label, accepting both spellings of the middle tier.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "lexical" => Some(Self::Lexical),
            "tree-sitter" | "tree_sitter" | "treesitter" => Some(Self::TreeSitter),
            "lsp" => Some(Self::Lsp),
            _ => None,
        }
    }

    /// The weaker of two tiers, used when an answer mixes sources.
    pub fn weakest(self, other: Self) -> Self {
        self.min(other)
    }
}

/// How much of the expected shard set an envelope actually consulted.
///
/// `Complete` is a strong claim and this type is built so it cannot be made
/// by omission: any shard the caller expected but did not consult, any shard
/// the envelope itself lists as missing, and any mixture of generations all
/// land on `Partial`, and an envelope over no shards at all is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Completeness {
    /// Every expected shard was consulted at one pinned generation.
    Complete,
    /// Some expected shards were not consulted, or generations were mixed.
    Partial,
    /// Nothing was consulted; the envelope carries no answer.
    #[default]
    None,
}

impl Completeness {
    /// Stable wire label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::None => "none",
        }
    }

    /// Whether this state licenses a verdict that needs full coverage
    /// (for example "unused"): only `Complete` does.
    pub fn allows_verdict(self) -> bool {
        self == Self::Complete
    }
}

/// What one answer consulted: the shards present, the expected shards that
/// are missing, and the precision tier its edges came from.
///
/// Construct through [`CoverageEnvelope::new`] to get the lists normalised
/// (sorted, deduplicated, a shard both present and listed missing resolves
/// to present). The fields stay public for the store adapters that will
/// build envelopes row by row, so every derivation on this type recomputes
/// from the fields as given instead of trusting that invariant — a
/// hand-built envelope gets the same honest answer as a normalised one.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CoverageEnvelope {
    /// Shards actually consulted, each at the generation it was read at.
    pub shards: Vec<ShardGeneration>,
    /// Expected shards that were not consulted, named so the caller can
    /// say exactly which coverage is absent.
    pub missing_shards: Vec<ShardId>,
    /// The tier the consulted edges came from.
    pub precision: PrecisionTier,
}

impl CoverageEnvelope {
    /// Build an envelope with both lists normalised: sorted, deduplicated,
    /// and with any shard that is present removed from the missing list.
    pub fn new(
        shards: Vec<ShardGeneration>,
        missing_shards: Vec<ShardId>,
        precision: PrecisionTier,
    ) -> Self {
        let present: BTreeSet<ShardId> = shards.iter().map(|s| s.shard.clone()).collect();
        let mut shards = shards;
        shards.sort();
        shards.dedup();
        let mut missing: Vec<ShardId> = missing_shards
            .into_iter()
            .filter(|id| !present.contains(id))
            .collect();
        missing.sort();
        missing.dedup();
        Self {
            shards,
            missing_shards: missing,
            precision,
        }
    }

    /// Ids of the shards present, in sorted order.
    pub fn present_ids(&self) -> BTreeSet<ShardId> {
        self.shards.iter().map(|s| s.shard.clone()).collect()
    }

    /// Expected shards not consulted: the envelope's own missing list union
    /// `expected`, minus anything present, sorted and deduplicated.
    ///
    /// An empty `expected` means "no wider expectation than the envelope
    /// itself carries".
    pub fn effective_missing(&self, expected: &[ShardId]) -> Vec<ShardId> {
        let present = self.present_ids();
        let mut missing: BTreeSet<ShardId> = self
            .missing_shards
            .iter()
            .filter(|id| !present.contains(*id))
            .cloned()
            .collect();
        for id in expected {
            if !present.contains(id) {
                missing.insert(id.clone());
            }
        }
        missing.into_iter().collect()
    }

    /// The generation every present shard was read at, when they agree.
    ///
    /// `None` when no shard is present, or when the present shards span
    /// more than one generation — in that case there is no pinned
    /// generation to attribute the answer to.
    pub fn pinned_generation(&self) -> Option<u64> {
        let mut generations = self.shards.iter().map(|s| s.generation);
        let first = generations.next()?;
        if generations.all(|g| g == first) {
            Some(first)
        } else {
            None
        }
    }

    /// Completeness against a caller's expected shard set.
    ///
    /// Never `Complete` when a shard is missing — whether the envelope
    /// lists it or the caller expected it — and never `Complete` over a
    /// mixture of generations. An envelope over no shards is `None`: it
    /// consulted nothing, so it claims nothing.
    pub fn completeness_for(&self, expected: &[ShardId]) -> Completeness {
        if self.shards.is_empty() {
            return Completeness::None;
        }
        if self.pinned_generation().is_none() || !self.effective_missing(expected).is_empty() {
            return Completeness::Partial;
        }
        Completeness::Complete
    }

    /// Completeness against the envelope's own missing list.
    pub fn completeness(&self) -> Completeness {
        self.completeness_for(&[])
    }

    /// Whether [`CoverageEnvelope::completeness`] licenses a full-coverage
    /// verdict.
    pub fn is_complete(&self) -> bool {
        self.completeness().allows_verdict()
    }
}

/// One candidate definition a cross-shard mention could land on: the shard
/// declaring it, the symbol, and where it is declared.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeamEndpoint {
    /// Shard declaring the candidate.
    pub shard: ShardId,
    /// Declared symbol name.
    pub symbol: String,
    /// File declaring it, shard-relative or binding-relative as stored.
    pub file: PathBuf,
    /// Declaration line, 1-based as stored.
    pub line: u32,
}

/// A mention in one shard plus every candidate definition other shards
/// offered for it. This is a candidate, not an edge: only
/// [`SeamEdgeCandidate::resolve`] may promote it, and only on exactly one
/// surviving candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeamEdgeCandidate {
    /// The mentioned name crossing the shard seam.
    pub name: String,
    /// Shard containing the mention.
    pub from_shard: ShardId,
    /// File containing the mention.
    pub from_file: PathBuf,
    /// Mention line, 1-based as stored.
    pub from_line: u32,
    /// Candidate definitions collected from the boundary index.
    pub candidates: Vec<SeamEndpoint>,
}

/// Outcome of resolving one [`SeamEdgeCandidate`].
///
/// Fail-closed by construction: there is no variant for "probably this
/// one", so a resolver cannot return a guessed edge even by mistake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeamResolution {
    /// Exactly one distinct cross-shard candidate survived.
    Resolved(SeamEndpoint),
    /// No candidate survived; the mention crosses no seam.
    Unresolved,
    /// More than one distinct candidate survived; candidates are listed
    /// sorted so the caller can ask for disambiguation instead of
    /// silently taking the first.
    Ambiguous(Vec<SeamEndpoint>),
}

impl SeamResolution {
    /// Whether the candidate resolved to exactly one endpoint.
    pub fn is_resolved(&self) -> bool {
        matches!(self, Self::Resolved(_))
    }

    /// The resolved endpoint, when resolved.
    pub fn endpoint(&self) -> Option<&SeamEndpoint> {
        match self {
            Self::Resolved(endpoint) => Some(endpoint),
            Self::Unresolved | Self::Ambiguous(_) => None,
        }
    }
}

impl SeamEdgeCandidate {
    /// Resolve this candidate under the exactly-one rule.
    ///
    /// A candidate survives when it is declared in a shard other than the
    /// mentioning shard (a same-shard hit is an ordinary intra-shard
    /// reference, not a seam), its symbol is non-blank, and its symbol
    /// matches the mentioned name exactly, ignoring surrounding
    /// whitespace. Surviving duplicates collapse, so repeated index rows
    /// for one definition cannot manufacture ambiguity. One survivor
    /// resolves, none is unresolved, and two or more are ambiguous with
    /// the sorted candidate list attached.
    pub fn resolve(&self) -> SeamResolution {
        let name = self.name.trim();
        if name.is_empty() {
            return SeamResolution::Unresolved;
        }
        let mut surviving: BTreeSet<SeamEndpoint> = BTreeSet::new();
        for candidate in &self.candidates {
            if candidate.shard == self.from_shard {
                continue;
            }
            let symbol = candidate.symbol.trim();
            if symbol.is_empty() || symbol != name {
                continue;
            }
            surviving.insert(candidate.clone());
        }
        match surviving.len() {
            0 => SeamResolution::Unresolved,
            1 => SeamResolution::Resolved(
                surviving.into_iter().next().expect("length checked above"),
            ),
            _ => SeamResolution::Ambiguous(surviving.into_iter().collect()),
        }
    }
}

/// Why a seam candidate did not resolve to a pinned endpoint.
///
/// Carried on every non-resolved [`ResolvedSeam`] so a caller can tell
/// "nothing matched" from "several matched" from "matched, but no current
/// generation exists to pin it to" without re-running the resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SeamRejectionReason {
    /// No candidate survived the exactly-one rule in
    /// [`SeamEdgeCandidate::resolve`]: the name was blank, every offered
    /// definition was same-shard or differently named, or none was offered.
    NoSurvivingCandidate,
    /// More than one distinct candidate survived; see the candidate list
    /// carried on [`ResolvedSeam::Ambiguous`].
    MultipleCandidates,
    /// Exactly one candidate survived, but its shard has no entry in the
    /// generations list, so there is no current generation to pin the seam
    /// to. Fail-closed: an unpinned edge is reported, never emitted.
    MissingShardGeneration,
}

impl SeamRejectionReason {
    /// Stable wire label.
    pub fn label(self) -> &'static str {
        match self {
            Self::NoSurvivingCandidate => "no-surviving-candidate",
            Self::MultipleCandidates => "multiple-candidates",
            Self::MissingShardGeneration => "missing-shard-generation",
        }
    }
}

/// One mention's seam outcome against a set of shard generations.
///
/// [`ResolvedSeam::Resolved`] is the only state that licenses drawing an
/// edge, and it is reached only when both gates pass: the candidate
/// resolves under the exactly-one rule of [`SeamEdgeCandidate::resolve`],
/// and the endpoint's shard is present in the generations list at a
/// current generation. Everything else is carried, with its
/// [`SeamRejectionReason`], never dropped and never guessed into an edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedSeam {
    /// Exactly one candidate survived and is pinned to its shard's current
    /// generation: the highest generation for that shard in the list, so a
    /// superseded entry can never pin a seam.
    Resolved {
        /// The single surviving definition the mention lands on.
        endpoint: SeamEndpoint,
        /// Shard declaring `endpoint` (the same value as `endpoint.shard`,
        /// denormalised so the pin reads without opening the endpoint).
        shard: ShardId,
        /// Current generation of `shard`: the highest generation listed
        /// for it.
        generation: u64,
    },
    /// No candidate survived, or the survivor's shard has no current
    /// generation to pin to. `candidate` is the mention as offered, so the
    /// caller can report exactly which mention stayed unresolved.
    Unresolved {
        /// The mention that did not resolve, as offered.
        candidate: SeamEdgeCandidate,
        /// Why it did not resolve.
        reason: SeamRejectionReason,
    },
    /// More than one distinct candidate survived. `candidates` is the
    /// sorted surviving list from [`SeamEdgeCandidate::resolve`]; the
    /// mention is reported for disambiguation, not resolved.
    Ambiguous {
        /// The mention that did not resolve, as offered.
        candidate: SeamEdgeCandidate,
        /// Surviving candidates, sorted.
        candidates: Vec<SeamEndpoint>,
        /// Why it did not resolve.
        reason: SeamRejectionReason,
    },
}

impl ResolvedSeam {
    /// Whether the mention resolved to a pinned endpoint.
    pub fn is_resolved(&self) -> bool {
        matches!(self, Self::Resolved { .. })
    }

    /// The pinned endpoint, when resolved.
    pub fn endpoint(&self) -> Option<&SeamEndpoint> {
        match self {
            Self::Resolved { endpoint, .. } => Some(endpoint),
            Self::Unresolved { .. } | Self::Ambiguous { .. } => None,
        }
    }

    /// The pinned generation, when resolved.
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Resolved { generation, .. } => Some(*generation),
            Self::Unresolved { .. } | Self::Ambiguous { .. } => None,
        }
    }

    /// Why the mention did not resolve, when it did not.
    pub fn reason(&self) -> Option<SeamRejectionReason> {
        match self {
            Self::Resolved { .. } => None,
            Self::Unresolved { reason, .. } | Self::Ambiguous { reason, .. } => Some(*reason),
        }
    }
}

/// Resolve every seam candidate against the current shard generations.
///
/// The current generation of a shard is the highest generation listed for
/// it in `generations` — the same definition the store's current-generation
/// read uses — so an entry superseded by a higher one for the same shard
/// can never pin a seam. A candidate becomes [`ResolvedSeam::Resolved`]
/// only when it resolves under the exactly-one rule and its endpoint's
/// shard has a current generation; a survivor whose shard is absent from
/// `generations` stays [`ResolvedSeam::Unresolved`]
/// ([`SeamRejectionReason::MissingShardGeneration`]) rather than pinning
/// to a generation nobody asserted.
///
/// One output per input candidate: nothing is dropped. Output order is
/// deterministic — mentions are processed sorted by name, mentioning
/// shard, file and line, then by their offered candidates — so the same
/// inputs in any order yield the same output.
pub fn resolve_seams(
    candidates: &[SeamEdgeCandidate],
    generations: &[ShardGeneration],
) -> Vec<ResolvedSeam> {
    let mut current: BTreeMap<ShardId, u64> = BTreeMap::new();
    for entry in generations {
        let slot = current
            .entry(entry.shard.clone())
            .or_insert(entry.generation);
        if entry.generation > *slot {
            *slot = entry.generation;
        }
    }

    let mut ordered: Vec<&SeamEdgeCandidate> = candidates.iter().collect();
    ordered.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.from_shard.cmp(&b.from_shard))
            .then_with(|| a.from_file.cmp(&b.from_file))
            .then_with(|| a.from_line.cmp(&b.from_line))
            .then_with(|| a.candidates.cmp(&b.candidates))
    });

    ordered
        .into_iter()
        .map(|candidate| match candidate.resolve() {
            SeamResolution::Resolved(endpoint) => match current.get(&endpoint.shard) {
                Some(&generation) => {
                    let shard = endpoint.shard.clone();
                    ResolvedSeam::Resolved {
                        endpoint,
                        shard,
                        generation,
                    }
                }
                None => ResolvedSeam::Unresolved {
                    candidate: candidate.clone(),
                    reason: SeamRejectionReason::MissingShardGeneration,
                },
            },
            SeamResolution::Unresolved => ResolvedSeam::Unresolved {
                candidate: candidate.clone(),
                reason: SeamRejectionReason::NoSurvivingCandidate,
            },
            SeamResolution::Ambiguous(surviving) => ResolvedSeam::Ambiguous {
                candidate: candidate.clone(),
                candidates: surviving,
                reason: SeamRejectionReason::MultipleCandidates,
            },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shard(id: &str) -> ShardId {
        ShardId::new(id).expect("non-blank fixture id")
    }

    fn generation(id: &str, generation: u64) -> ShardGeneration {
        ShardGeneration::new(shard(id), generation, format!("crates/{id}"))
    }

    fn endpoint(shard_id: &str, symbol: &str, file: &str, line: u32) -> SeamEndpoint {
        SeamEndpoint {
            shard: shard(shard_id),
            symbol: symbol.to_owned(),
            file: PathBuf::from(file),
            line,
        }
    }

    fn candidate(from_shard: &str, candidates: Vec<SeamEndpoint>) -> SeamEdgeCandidate {
        SeamEdgeCandidate {
            name: "Charge".to_owned(),
            from_shard: shard(from_shard),
            from_file: PathBuf::from("src/checkout.rs"),
            from_line: 88,
            candidates,
        }
    }

    fn mention(
        name: &str,
        from_shard: &str,
        from_file: &str,
        from_line: u32,
        candidates: Vec<SeamEndpoint>,
    ) -> SeamEdgeCandidate {
        SeamEdgeCandidate {
            name: name.to_owned(),
            from_shard: shard(from_shard),
            from_file: PathBuf::from(from_file),
            from_line,
            candidates,
        }
    }

    #[test]
    fn shard_id_rejects_blank_and_trims() {
        assert_eq!(ShardId::new(""), None);
        assert_eq!(ShardId::new("  \t "), None);
        assert_eq!(shard(" api ").as_str(), "api");
        assert_eq!(shard("api").to_string(), "api");
    }

    #[test]
    fn precision_tier_labels_parse_and_weaken() {
        assert_eq!(PrecisionTier::Lexical.label(), "lexical");
        assert_eq!(PrecisionTier::TreeSitter.label(), "tree-sitter");
        assert_eq!(PrecisionTier::Lsp.label(), "lsp");
        assert_eq!(
            PrecisionTier::parse("tree_sitter"),
            Some(PrecisionTier::TreeSitter)
        );
        assert_eq!(PrecisionTier::parse("nonsense"), None);
        assert_eq!(PrecisionTier::default(), PrecisionTier::Lexical);
        assert_eq!(
            PrecisionTier::Lsp.weakest(PrecisionTier::Lexical),
            PrecisionTier::Lexical
        );
    }

    #[test]
    fn envelope_at_one_generation_with_nothing_missing_is_complete() {
        let envelope = CoverageEnvelope::new(
            vec![generation("api", 42), generation("auth", 42)],
            vec![],
            PrecisionTier::Lexical,
        );
        assert_eq!(envelope.completeness(), Completeness::Complete);
        assert!(envelope.is_complete());
        assert_eq!(
            envelope.completeness_for(&[shard("api"), shard("auth")]),
            Completeness::Complete
        );
        assert_eq!(envelope.pinned_generation(), Some(42));
        // Weak precision is a separate axis: it does not demote coverage.
        assert_eq!(envelope.precision, PrecisionTier::Lexical);
    }

    #[test]
    fn envelope_never_claims_complete_when_shards_are_missing() {
        let listed_missing = CoverageEnvelope::new(
            vec![generation("api", 42)],
            vec![shard("auth")],
            PrecisionTier::TreeSitter,
        );
        assert_eq!(listed_missing.completeness(), Completeness::Partial);
        assert!(!listed_missing.is_complete());

        // Missing only in the caller's expectation, not in the envelope.
        let clean = CoverageEnvelope::new(
            vec![generation("api", 42)],
            vec![],
            PrecisionTier::TreeSitter,
        );
        assert_eq!(
            clean.completeness_for(&[shard("api"), shard("auth")]),
            Completeness::Partial
        );
        assert_eq!(
            clean.effective_missing(&[shard("auth"), shard("auth")]),
            vec![shard("auth")]
        );
    }

    #[test]
    fn envelope_over_no_shards_claims_nothing() {
        let empty = CoverageEnvelope::default();
        assert_eq!(empty.completeness(), Completeness::None);
        assert_eq!(empty.pinned_generation(), None);

        let only_missing = CoverageEnvelope::new(vec![], vec![shard("auth")], PrecisionTier::Lsp);
        assert_eq!(only_missing.completeness(), Completeness::None);
        assert!(!only_missing.completeness().allows_verdict());
    }

    #[test]
    fn envelope_mixed_generations_is_partial_not_complete() {
        let envelope = CoverageEnvelope::new(
            vec![generation("api", 42), generation("auth", 43)],
            vec![],
            PrecisionTier::TreeSitter,
        );
        assert_eq!(envelope.pinned_generation(), None);
        assert_eq!(envelope.completeness(), Completeness::Partial);
    }

    #[test]
    fn envelope_constructor_normalises_and_present_wins_over_missing() {
        let envelope = CoverageEnvelope::new(
            vec![
                generation("auth", 7),
                generation("api", 7),
                generation("api", 7),
            ],
            vec![shard("api"), shard("billing"), shard("billing")],
            PrecisionTier::Lexical,
        );
        assert_eq!(envelope.shards.len(), 2);
        assert_eq!(envelope.shards[0].shard, shard("api"));
        assert_eq!(envelope.missing_shards, vec![shard("billing")]);

        // A hand-built literal bypassing the constructor gets the same
        // answer: the derivation recomputes instead of trusting the lists.
        let hand_built = CoverageEnvelope {
            shards: vec![generation("api", 7)],
            missing_shards: vec![shard("api")],
            precision: PrecisionTier::Lexical,
        };
        assert_eq!(hand_built.completeness(), Completeness::Complete);
    }

    #[test]
    fn seam_resolves_on_exactly_one_cross_shard_candidate() {
        let hit = endpoint("auth", "Charge", "src/client.rs", 41);
        let resolution = candidate("app", vec![hit.clone()]).resolve();
        assert_eq!(resolution, SeamResolution::Resolved(hit));
        assert!(resolution.is_resolved());
        assert_eq!(resolution.endpoint().map(|e| e.line), Some(41));
    }

    #[test]
    fn seam_is_unresolved_with_no_surviving_candidate() {
        assert_eq!(
            candidate("app", vec![]).resolve(),
            SeamResolution::Unresolved
        );
        // A same-shard definition is an ordinary local reference, not a seam.
        let local = endpoint("app", "Charge", "src/checkout.rs", 12);
        assert_eq!(
            candidate("app", vec![local]).resolve(),
            SeamResolution::Unresolved
        );
        // A differently named definition does not match the mention.
        let other = endpoint("auth", "Refund", "src/client.rs", 41);
        assert_eq!(
            candidate("app", vec![other]).resolve(),
            SeamResolution::Unresolved
        );
    }

    #[test]
    fn seam_is_ambiguous_and_lists_candidates_when_more_than_one_survives() {
        let billing = endpoint("billing", "Charge", "src/pay.rs", 9);
        let auth = endpoint("auth", "Charge", "src/client.rs", 41);
        let resolution = candidate("app", vec![billing.clone(), auth.clone()]).resolve();
        // Sorted by shard, regardless of the order candidates arrived in.
        assert_eq!(resolution, SeamResolution::Ambiguous(vec![auth, billing]));
        assert!(!resolution.is_resolved());
        assert_eq!(resolution.endpoint(), None);
    }

    #[test]
    fn seam_duplicate_candidate_rows_collapse_to_one_resolution() {
        let hit = endpoint("auth", "Charge", "src/client.rs", 41);
        let resolution = candidate("app", vec![hit.clone(), hit.clone()]).resolve();
        assert_eq!(resolution, SeamResolution::Resolved(hit));
    }

    #[test]
    fn seam_resolves_at_its_shards_current_generation() {
        let hit = endpoint("auth", "Charge", "src/client.rs", 41);
        let generations = vec![generation("app", 7), generation("auth", 7)];
        let outcomes = resolve_seams(&[candidate("app", vec![hit.clone()])], &generations);
        assert_eq!(
            outcomes,
            vec![ResolvedSeam::Resolved {
                endpoint: hit,
                shard: shard("auth"),
                generation: 7,
            }]
        );
        assert!(outcomes[0].is_resolved());
        assert_eq!(outcomes[0].generation(), Some(7));
        assert_eq!(outcomes[0].reason(), None);
        assert_eq!(outcomes[0].endpoint().map(|e| e.line), Some(41));
    }

    #[test]
    fn superseded_generation_never_pins_a_seam() {
        let hit = endpoint("auth", "Charge", "src/client.rs", 41);
        // Generation 1 for auth is superseded by generation 2 in the same
        // list, in either order; only the current generation may pin.
        for generations in [
            vec![generation("auth", 1), generation("auth", 2)],
            vec![generation("auth", 2), generation("auth", 1)],
        ] {
            let outcomes = resolve_seams(&[candidate("app", vec![hit.clone()])], &generations);
            assert_eq!(outcomes.len(), 1);
            assert_eq!(outcomes[0].generation(), Some(2));
            assert_ne!(outcomes[0].generation(), Some(1));
        }
    }

    #[test]
    fn ambiguous_seam_stays_ambiguous_with_reason_and_candidates() {
        let billing = endpoint("billing", "Charge", "src/pay.rs", 9);
        let auth = endpoint("auth", "Charge", "src/client.rs", 41);
        let offered = candidate("app", vec![billing.clone(), auth.clone()]);
        let generations = vec![generation("auth", 3), generation("billing", 3)];
        let outcomes = resolve_seams(std::slice::from_ref(&offered), &generations);
        assert_eq!(
            outcomes,
            vec![ResolvedSeam::Ambiguous {
                candidate: offered,
                candidates: vec![auth, billing],
                reason: SeamRejectionReason::MultipleCandidates,
            }]
        );
        assert!(!outcomes[0].is_resolved());
        assert_eq!(outcomes[0].endpoint(), None);
        assert_eq!(outcomes[0].generation(), None);
        assert_eq!(
            outcomes[0].reason(),
            Some(SeamRejectionReason::MultipleCandidates)
        );
        assert_eq!(
            SeamRejectionReason::MultipleCandidates.label(),
            "multiple-candidates"
        );
    }

    #[test]
    fn seam_with_no_surviving_candidate_is_carried_unresolved() {
        let offered = candidate("app", vec![]);
        let outcomes = resolve_seams(std::slice::from_ref(&offered), &[generation("auth", 1)]);
        assert_eq!(
            outcomes,
            vec![ResolvedSeam::Unresolved {
                candidate: offered,
                reason: SeamRejectionReason::NoSurvivingCandidate,
            }]
        );
        assert_eq!(
            outcomes[0].reason().map(SeamRejectionReason::label),
            Some("no-surviving-candidate")
        );
    }

    #[test]
    fn seam_whose_shard_has_no_generation_is_carried_unresolved() {
        let hit = endpoint("auth", "Charge", "src/client.rs", 41);
        let offered = candidate("app", vec![hit]);
        // Auth is absent from the generations list: no current generation
        // exists to pin the seam to, so it is reported, not emitted.
        let outcomes = resolve_seams(std::slice::from_ref(&offered), &[generation("billing", 1)]);
        assert_eq!(
            outcomes,
            vec![ResolvedSeam::Unresolved {
                candidate: offered,
                reason: SeamRejectionReason::MissingShardGeneration,
            }]
        );
        assert_eq!(
            outcomes[0].reason().map(SeamRejectionReason::label),
            Some("missing-shard-generation")
        );
        assert!(!outcomes[0].is_resolved());
    }

    #[test]
    fn resolve_seams_output_is_sorted_regardless_of_input_order() {
        let charge = endpoint("auth", "Charge", "src/client.rs", 41);
        let refund = endpoint("billing", "Refund", "src/pay.rs", 12);
        let charge_mention = mention("Charge", "app", "src/checkout.rs", 88, vec![charge]);
        let refund_mention = mention("Refund", "app", "src/refunds.rs", 5, vec![refund]);
        let missing_mention = mention("Payout", "app", "src/payouts.rs", 3, vec![]);
        let generations = vec![generation("auth", 4), generation("billing", 4)];

        let forward = resolve_seams(
            &[
                charge_mention.clone(),
                refund_mention.clone(),
                missing_mention.clone(),
            ],
            &generations,
        );
        let shuffled = resolve_seams(
            &[missing_mention, refund_mention, charge_mention],
            &generations,
        );
        assert_eq!(forward, shuffled);

        // Sorted by mentioned name: Charge, Payout, Refund.
        let names: Vec<&str> = forward
            .iter()
            .map(|outcome| match outcome {
                ResolvedSeam::Resolved { endpoint, .. } => endpoint.symbol.as_str(),
                ResolvedSeam::Unresolved { candidate, .. } => candidate.name.as_str(),
                ResolvedSeam::Ambiguous { candidate, .. } => candidate.name.as_str(),
            })
            .collect();
        assert_eq!(names, vec!["Charge", "Payout", "Refund"]);
    }

    #[test]
    fn resolve_seams_over_no_candidates_is_empty() {
        assert!(resolve_seams(&[], &[generation("auth", 1)]).is_empty());
        assert!(resolve_seams(&[], &[]).is_empty());
    }
}
