//! Past-commit graph answers: an anchored query, the materialisation tier
//! that paid for it, and symbol-version continuity between anchors.
//!
//! This slice is the pure core only: the types a past-commit question is
//! asked in, the answer shape it comes back in, and the derivations every
//! later store adapter and surface must share. It opens no store, runs no
//! git command, checks nothing out and adds no verb. What it fixes now is
//! the shape, so those decisions cannot drift per call site:
//!
//! * a past question names two coordinates — the commit reference it is
//!   anchored at and the symbol or name it asks about — and neither may be
//!   blank;
//! * a materialisation plan is picked cheapest-first from the retained
//!   generations and fragments on offer — an exact cached generation for
//!   the anchor, else fragment reuse only when every needed fragment is
//!   retained for that anchor, else a cold parse — and its cost estimates
//!   are pure counts of the fragments demanded, never measured time;
//! * executing a plan is fail-closed against the plan's own fields: a
//!   cached plan must name its generation, a reuse plan must list the
//!   fragments it reuses and no missing ones, and a cold plan reports
//!   its missing fragments for the caller to parse rather than claiming
//!   reuse it did not earn;
//! * an answer always states which materialisation tier produced it
//!   (cached generation, fragment reuse, or cold parse), always states the
//!   precision its edges carried *at the anchor*, and lists its witnesses
//!   pinned to files and lines as they stood at that anchor;
//! * continuity between symbol versions is fail-closed: exactly one
//!   matching successor resolves, none is unknown, and more than one is an
//!   ambiguity the answer refuses on — candidate identities are listed,
//!   never merged by guesswork; and a claimed chain of continuations is
//!   checked link by link, reporting the first step that breaks the
//!   generation sequence or the matching predicate rather than smoothing
//!   over it;
//! * a past-versus-past diff classifies each changed symbol and carries a
//!   verdict evaluated at the later endpoint, so a deletion or a rename is
//!   visible as the break it is rather than invisible.
//!
//! Resolution is always time-local in everything built on this core: edges
//! for an anchored generation resolve against that generation's own symbol
//! table, and no definition from after the anchor may answer a reference
//! from before it. That discipline lives in the adapters that mint
//! [`SymbolVersion`] rows; this module's part is to make the honest answer
//! shapes unrepresentable to fake — an answer cannot be built without a
//! tier and a precision, and a continuity claim cannot be built without
//! exactly one surviving successor.

use std::collections::{BTreeMap, BTreeSet};

/// One past-commit question: the anchor it is asked at and its subject.
///
/// `commit` is an opaque reference string, stored exactly as the caller
/// named it apart from surrounding whitespace. Resolving it — a commit id
/// (short or long), a tag, a relative revision, a generation id or a root
/// prefix — is the anchor layer's job, not this type's: this core never
/// interprets the string against a repository, so an unknown or ambiguous
/// reference stays visible to the caller instead of being silently
/// reinterpreted here.
///
/// `subject` is the symbol or name the question is about, likewise stored
/// as named. Whether that subject existed at the anchor is a fact the
/// anchored generation answers; absence at the anchor is a positive
/// historical fact, distinct from absence everywhere, and is reported by
/// the surface rather than collapsed here.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PastQuery {
    /// The commit reference the question is anchored at, as named.
    pub commit: String,
    /// The symbol or name asked about, as named.
    pub subject: String,
}

impl PastQuery {
    /// Assemble a query, trimming surrounding whitespace from both parts.
    ///
    /// Returns `None` when either part is blank: a question with no anchor
    /// or no subject cannot be answered honestly at any tier, so it must
    /// not exist as a value a caller can pass down.
    pub fn new(commit: impl Into<String>, subject: impl Into<String>) -> Option<Self> {
        let commit: String = commit.into();
        let subject: String = subject.into();
        let commit = commit.trim().to_owned();
        let subject = subject.trim().to_owned();
        if commit.is_empty() || subject.is_empty() {
            return None;
        }
        Some(Self { commit, subject })
    }

    /// Whether the subject is this symbol or name, ignoring surrounding
    /// whitespace on the asked spelling.
    pub fn asks_about(&self, subject: &str) -> bool {
        self.subject == subject.trim()
    }
}

/// How an anchored generation was obtained, cheapest first.
///
/// The variants are the three materialisation tiers, in the order they
/// must be tried: an exact cached generation costs no parsing at all,
/// fragment reuse parses only the blobs no retained fragment covers, and a
/// cold parse parses the whole tree. Ordering is by cost, so a mixed or
/// escalating answer never reports a cheaper tier than the dearest step
/// that actually produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum MaterialisationTier {
    /// The anchor's tree mapped to a retained generation: zero parses.
    CachedGeneration,
    /// Some fragments were reused and only unseen blobs were parsed.
    FragmentReuse,
    /// No reusable fragment covered the tree; it was parsed whole.
    #[default]
    ColdParse,
}

impl MaterialisationTier {
    /// The stable label used on every surface, text-first.
    pub fn label(self) -> &'static str {
        match self {
            Self::CachedGeneration => "cached_generation",
            Self::FragmentReuse => "fragment_reuse",
            Self::ColdParse => "cold_parse",
        }
    }

    /// Parse a label back, accepting the hyphenated spellings too.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "cached-generation" | "cached" => Some(Self::CachedGeneration),
            "fragment-reuse" => Some(Self::FragmentReuse),
            "cold-parse" | "cold" => Some(Self::ColdParse),
            _ => None,
        }
    }

    /// Pick the tier for one materialisation from what was available.
    ///
    /// A retained generation for the anchor's tree wins outright. Failing
    /// that, any reusable fragment makes the run a reuse materialisation;
    /// with neither, the tree is parsed cold. The caller reports the tier
    /// this returns on the answer, so the user always knows whether the
    /// past was free or paid for in parse time.
    pub fn select(has_cached_generation: bool, has_reusable_fragments: bool) -> Self {
        if has_cached_generation {
            Self::CachedGeneration
        } else if has_reusable_fragments {
            Self::FragmentReuse
        } else {
            Self::ColdParse
        }
    }

    /// Whether this tier answered without parsing anything.
    pub fn is_cached(self) -> bool {
        self == Self::CachedGeneration
    }

    /// Whether this tier may have parsed blobs to produce its generation.
    pub fn may_parse(self) -> bool {
        !self.is_cached()
    }
}

/// One retained generation an anchor could be answered from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CachedGeneration {
    /// The commit this generation was retained for, as named.
    pub commit: String,
    /// The retained generation's identifier, as named.
    pub generation_id: String,
}

impl CachedGeneration {
    /// Assemble a retained generation, trimming both parts. Returns
    /// `None` when either part is blank: an unnamed commit or an unnamed
    /// generation cannot be the answer to a named anchor.
    pub fn new(commit: impl Into<String>, generation_id: impl Into<String>) -> Option<Self> {
        let commit: String = commit.into();
        let generation_id: String = generation_id.into();
        let commit = commit.trim().to_owned();
        let generation_id = generation_id.trim().to_owned();
        if commit.is_empty() || generation_id.is_empty() {
            return None;
        }
        Some(Self {
            commit,
            generation_id,
        })
    }

    /// Whether this entry names a usable generation for `commit`.
    ///
    /// Recomputed from the fields as given, so a hand-built entry with a
    /// blank generation id gets the same reading as a constructed one:
    /// it names nothing and matches nothing.
    fn matches(&self, commit: &str) -> bool {
        self.commit.trim() == commit && !self.generation_id.trim().is_empty()
    }
}

/// One retained fragment an anchor could be built from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FragmentRef {
    /// The commit this fragment was retained for, as named.
    pub commit: String,
    /// The retained fragment's identifier, as named.
    pub fragment_id: String,
}

impl FragmentRef {
    /// Assemble a retained fragment, trimming both parts. Returns `None`
    /// when either part is blank: an unnamed commit or an unnamed
    /// fragment cannot cover a named need.
    pub fn new(commit: impl Into<String>, fragment_id: impl Into<String>) -> Option<Self> {
        let commit: String = commit.into();
        let fragment_id: String = fragment_id.into();
        let commit = commit.trim().to_owned();
        let fragment_id = fragment_id.trim().to_owned();
        if commit.is_empty() || fragment_id.is_empty() {
            return None;
        }
        Some(Self {
            commit,
            fragment_id,
        })
    }

    /// Whether this fragment covers a need at `commit`.
    ///
    /// Coverage is anchor-local: a fragment retained for another commit
    /// under the same key may hold different content, so it is not cover
    /// for this anchor however it is keyed. Recomputed from the fields as
    /// given, so a hand-built blank fragment id covers nothing.
    fn covers(&self, commit: &str) -> bool {
        self.commit.trim() == commit && !self.fragment_id.trim().is_empty()
    }
}

/// Estimated cost units for materialising one anchor at each tier.
///
/// Pure counts derived from the fragments demanded, never measured time:
/// a cached generation costs nothing, reuse costs one unit per needed
/// fragment assembled, and a cold parse costs more units per needed
/// fragment parsed. For a non-empty need the estimates therefore always
/// order cached, then reuse, then cold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MaterialisationCostEstimate {
    /// Units for the cached-generation tier.
    pub cached_generation: u64,
    /// Units for the fragment-reuse tier.
    pub fragment_reuse: u64,
    /// Units for the cold-parse tier.
    pub cold_parse: u64,
}

/// Units charged per needed fragment when it is assembled by reuse.
const FRAGMENT_REUSE_COST_PER_FRAGMENT: u64 = 1;
/// Units charged per needed fragment when it is parsed cold.
const COLD_PARSE_COST_PER_FRAGMENT: u64 = 4;

impl MaterialisationCostEstimate {
    /// The estimate recorded for one tier.
    pub fn for_tier(self, tier: MaterialisationTier) -> u64 {
        match tier {
            MaterialisationTier::CachedGeneration => self.cached_generation,
            MaterialisationTier::FragmentReuse => self.fragment_reuse,
            MaterialisationTier::ColdParse => self.cold_parse,
        }
    }

    /// Estimates for a demand of `needed_count` distinct fragments.
    fn from_needed_count(needed_count: usize) -> Self {
        let needed = needed_count as u64;
        Self {
            cached_generation: 0,
            fragment_reuse: needed.saturating_mul(FRAGMENT_REUSE_COST_PER_FRAGMENT),
            cold_parse: needed.saturating_mul(COLD_PARSE_COST_PER_FRAGMENT),
        }
    }
}

/// The cheapest honest way to materialise one [`PastQuery`]'s anchor.
///
/// `tier` is that way; `generation_id` names it when the tier is
/// [`MaterialisationTier::CachedGeneration`] and is `None` otherwise.
/// `cost_estimate` records every tier's estimate in cost units, and
/// `estimated_cost_units` is the chosen tier's estimate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterialisationPlan {
    /// The anchor's commit reference, as the query named it.
    pub commit: String,
    /// The tier chosen for this anchor.
    pub tier: MaterialisationTier,
    /// The retained generation to use, when the tier is cached.
    pub generation_id: Option<String>,
    /// Needed fragments the chosen tier reuses, sorted. Populated only
    /// for fragment reuse; a cold parse reuses nothing by definition.
    pub reused_fragments: Vec<String>,
    /// Needed fragments with no retained cover for the anchor, sorted.
    /// Populated only when that shortage forces a cold parse; a cached
    /// generation supersedes the fragments, so the list stays empty
    /// there even when fragments are absent.
    pub missing_fragments: Vec<String>,
    /// The chosen tier's estimated cost in units.
    pub estimated_cost_units: u64,
    /// Estimated cost in units at every tier, for the same demand.
    pub cost_estimate: MaterialisationCostEstimate,
}

impl MaterialisationPlan {
    /// Whether this plan answers from a retained generation.
    pub fn is_cached(&self) -> bool {
        self.tier == MaterialisationTier::CachedGeneration
    }
}

/// Plan how to materialise `query`'s anchor, cheapest tier first.
///
/// `cached` is the retained generations on offer and `fragment_index`
/// maps each needed-fragment key to the fragment retained under it. The
/// fragments the anchor demands arrive as a parameter rather than a
/// [`PastQuery`] field, so asking a question does not change its shape;
/// they are trimmed and deduplicated here, and re-derived on every call
/// rather than trusted.
///
/// Selection is strict precedence:
///
/// * a cached generation naming the anchor's commit wins outright, even
///   when fragments are missing — when several retained generations name
///   the commit, the smallest generation id wins, so the choice does not
///   depend on the order they were offered in;
/// * failing that, fragment reuse is chosen only when the demand is
///   non-empty and every needed fragment is present in the index *and*
///   retained for this anchor — a fragment retained for another commit
///   is not cover, whatever key it sits under;
/// * otherwise the anchor is parsed cold, and the needed fragments with
///   no cover for the anchor are listed as missing.
///
/// The result is a pure function of its inputs: the same query, demand,
/// cached generations and index always produce the same plan, whatever
/// order the demand or the cached generations were offered in. Cost
/// estimates are counts of the distinct fragments demanded (see
/// [`MaterialisationCostEstimate`]), never measured time.
pub fn plan_materialisation(
    query: &PastQuery,
    cached: &[CachedGeneration],
    fragment_index: &BTreeMap<String, FragmentRef>,
    needed_fragments: &[String],
) -> MaterialisationPlan {
    let needed: BTreeSet<String> = needed_fragments
        .iter()
        .map(|fragment| fragment.trim().to_owned())
        .collect();
    let cost_estimate = MaterialisationCostEstimate::from_needed_count(needed.len());

    let cached_generation = cached
        .iter()
        .filter(|entry| entry.matches(&query.commit))
        .map(|entry| entry.generation_id.trim())
        .min()
        .map(ToOwned::to_owned);

    let (tier, generation_id, reused_fragments, missing_fragments) =
        if let Some(generation_id) = cached_generation {
            (
                MaterialisationTier::CachedGeneration,
                Some(generation_id),
                Vec::new(),
                Vec::new(),
            )
        } else {
            let mut reused: Vec<String> = Vec::new();
            let mut missing: Vec<String> = Vec::new();
            for fragment in &needed {
                match fragment_index.get(fragment) {
                    Some(retained) if retained.covers(&query.commit) => {
                        reused.push(fragment.clone());
                    }
                    _ => missing.push(fragment.clone()),
                }
            }
            if !needed.is_empty() && missing.is_empty() {
                (MaterialisationTier::FragmentReuse, None, reused, Vec::new())
            } else {
                (MaterialisationTier::ColdParse, None, Vec::new(), missing)
            }
        };

    MaterialisationPlan {
        commit: query.commit.clone(),
        estimated_cost_units: cost_estimate.for_tier(tier),
        tier,
        generation_id,
        reused_fragments,
        missing_fragments,
        cost_estimate,
    }
}

/// What executing one [`MaterialisationPlan`] came to.
///
/// The first three variants are the plan's tier carried through honestly:
/// a cached generation named, the fragments a reuse plan reuses, or the
/// fragments a cold plan is missing. A cold outcome parses nothing here —
/// it is the instruction for the caller to parse those missing fragments,
/// and it never claims reuse for them. [`Self::Refused`] is the fail-closed
/// remainder: the plan contradicted its own tier, so there is no honest
/// outcome to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaterialisationOutcome {
    /// Answered from the retained generation with this id; nothing parsed.
    Cached {
        /// The retained generation's identifier, trimmed as the planner
        /// records it.
        generation_id: String,
    },
    /// Assembled from exactly these retained fragments.
    Reused {
        /// The needed fragments the plan reuses for the anchor.
        fragments: Vec<String>,
    },
    /// Nothing reusable covered the tree; the caller must parse the
    /// missing fragments itself before the anchor can be answered.
    ColdParse {
        /// Needed fragments with no retained cover for the anchor.
        missing: Vec<String>,
    },
    /// The plan contradicted its own tier, so execution refused it.
    Refused,
}

impl MaterialisationOutcome {
    /// The tier that produced this outcome, when it produced one.
    pub fn tier(&self) -> Option<MaterialisationTier> {
        match self {
            Self::Cached { .. } => Some(MaterialisationTier::CachedGeneration),
            Self::Reused { .. } => Some(MaterialisationTier::FragmentReuse),
            Self::ColdParse { .. } => Some(MaterialisationTier::ColdParse),
            Self::Refused => None,
        }
    }

    /// Whether this outcome can be acted on, as opposed to refused.
    pub fn is_servable(&self) -> bool {
        !matches!(self, Self::Refused)
    }

    /// The generation served, when the outcome is cached.
    pub fn generation_id(&self) -> Option<&str> {
        match self {
            Self::Cached { generation_id } => Some(generation_id),
            _ => None,
        }
    }

    /// The fragments reused, when the outcome is reuse.
    pub fn fragments(&self) -> &[String] {
        match self {
            Self::Reused { fragments } => fragments,
            _ => &[],
        }
    }

    /// The fragments left to parse, when the outcome is cold.
    pub fn missing(&self) -> &[String] {
        match self {
            Self::ColdParse { missing } => missing,
            _ => &[],
        }
    }
}

/// Execute `plan`: carry its tier through to the outcome it honestly earns.
///
/// Pure and fail-closed — it opens nothing and parses nothing, and it
/// recomputes the reading from the plan's fields as given, so a hand-built
/// plan gets the same verdict as a planned one:
///
/// * a [`MaterialisationTier::CachedGeneration`] plan yields
///   [`MaterialisationOutcome::Cached`] naming its generation, but is
///   refused when the generation id is `None` or blank, or when the plan
///   also lists reused or missing fragments a cached generation
///   supersedes;
/// * a [`MaterialisationTier::FragmentReuse`] plan yields
///   [`MaterialisationOutcome::Reused`] with its fragments, but is refused
///   when it reuses nothing, when any fragment is still missing, or when
///   it also names a generation;
/// * a [`MaterialisationTier::ColdParse`] plan yields
///   [`MaterialisationOutcome::ColdParse`] with its missing fragments for
///   the caller to parse — never a reuse claim — but is refused when it
///   lists reused fragments or names a generation, either of which
///   contradicts a cold parse.
///
/// A plan produced by [`plan_materialisation`] always satisfies these
/// checks. Execution does not re-derive fragment cover against an index:
/// retention is the planner's job, and this function only refuses
/// contradictions within the plan itself. The generation id is reported
/// trimmed, as the planner records it; fragment lists are carried exactly
/// as the plan lists them.
pub fn execute_plan(plan: &MaterialisationPlan) -> MaterialisationOutcome {
    match plan.tier {
        MaterialisationTier::CachedGeneration => {
            let generation_id = plan
                .generation_id
                .as_deref()
                .map(str::trim)
                .filter(|generation_id| !generation_id.is_empty());
            match generation_id {
                Some(generation_id)
                    if plan.reused_fragments.is_empty() && plan.missing_fragments.is_empty() =>
                {
                    MaterialisationOutcome::Cached {
                        generation_id: generation_id.to_owned(),
                    }
                }
                _ => MaterialisationOutcome::Refused,
            }
        }
        MaterialisationTier::FragmentReuse => {
            if plan.generation_id.is_some()
                || plan.reused_fragments.is_empty()
                || !plan.missing_fragments.is_empty()
            {
                MaterialisationOutcome::Refused
            } else {
                MaterialisationOutcome::Reused {
                    fragments: plan.reused_fragments.clone(),
                }
            }
        }
        MaterialisationTier::ColdParse => {
            if plan.generation_id.is_some() || !plan.reused_fragments.is_empty() {
                MaterialisationOutcome::Refused
            } else {
                MaterialisationOutcome::ColdParse {
                    missing: plan.missing_fragments.clone(),
                }
            }
        }
    }
}

/// Whether `plan` can be executed without being refused.
///
/// A convenience wrapper over [`execute_plan`]: consistent plans are
/// servable at every tier, inconsistent ones are not. Servable does not
/// mean answered without parsing — a cold plan is servable because its
/// outcome instructs the caller to parse the missing fragments, so the
/// cost of answering still shows in the outcome's tier.
pub fn plan_is_servable(plan: &MaterialisationPlan) -> bool {
    execute_plan(plan).is_servable()
}

/// The three facts a surface reports about one [`MaterialisationPlan`].
///
/// Every field is recomputed from the plan as given, so a hand-built plan
/// gets the same audit as a planned one. Servability delegates to
/// [`plan_is_servable`] (and so to [`execute_plan`]), which refuses a plan
/// that contradicts its own tier; the tier label and the cost units are
/// read straight from the plan's own fields. The label is the plan's
/// claimed tier even when the plan is refused — a refusal does not erase
/// what the plan said it was going to do, it only makes it unservable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanAudit {
    /// Whether [`execute_plan`] can act on the plan without refusing it.
    pub servable: bool,
    /// The stable label of the plan's chosen tier, refused or not.
    pub tier_label: &'static str,
    /// The chosen tier's estimated cost in units, as the plan recorded it.
    pub cost_units: usize,
}

/// Audit `plan` into the three facts a surface reports about it.
///
/// Pure and fail-closed: nothing is opened or parsed, and no estimate is
/// recomputed. `servable` is [`plan_is_servable`] of the plan as given,
/// `tier_label` is its tier's stable label, and `cost_units` is the plan's
/// recorded chosen-tier estimate in units.
pub fn audit_plan(plan: &MaterialisationPlan) -> PlanAudit {
    PlanAudit {
        servable: plan_is_servable(plan),
        tier_label: plan.tier.label(),
        cost_units: plan.estimated_cost_units as usize,
    }
}

/// Render a [`MaterialisationOutcome`] as one line of text, with no
/// trailing newline.
///
/// The line states the tier that produced the outcome and the payload it
/// carries: the cached generation's id, the fragments a reuse assembled,
/// or the fragments a cold parse still has to parse — `none` when a cold
/// outcome is missing nothing. A refusal renders as `refused` alone.
pub fn render_outcome_text(outcome: &MaterialisationOutcome) -> String {
    match outcome.tier() {
        Some(MaterialisationTier::CachedGeneration) => {
            format!(
                "cached generation={}",
                outcome.generation_id().unwrap_or("")
            )
        }
        Some(MaterialisationTier::FragmentReuse) => {
            format!("reused fragments={}", outcome.fragments().join(","))
        }
        Some(MaterialisationTier::ColdParse) => {
            let missing = outcome.missing();
            if missing.is_empty() {
                "cold parse missing=none".to_owned()
            } else {
                format!("cold parse missing={}", missing.join(","))
            }
        }
        None => "refused".to_owned(),
    }
}

/// Precision tier of the edges behind an answer, weakest first, as they
/// stood *at the anchor*.
///
/// Time travel neither upgrades nor downgrades a tier: an index imported
/// at a strong tier answers at that tier at its own commit and at no
/// other, and a lexical generation stays lexical however it is reached.
/// The labels are the established wire spellings, plus the imported-index
/// tier; ordering is deliberate so a mixed answer takes the weakest tier
/// it used and never claims more than its least-resolved edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum AnchorPrecision {
    /// Name matching only; no resolved types.
    #[default]
    Lexical,
    /// Parsed scopes and call shapes; calls not type-resolved.
    TreeSitter,
    /// Definitions and references resolved by a language server.
    Lsp,
    /// Symbol identity taken from an imported per-commit index.
    Scip,
}

impl AnchorPrecision {
    /// The stable wire label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Lexical => "lexical",
            Self::TreeSitter => "tree-sitter",
            Self::Lsp => "lsp",
            Self::Scip => "scip",
        }
    }

    /// Parse a wire label, accepting both spellings of the middle tier.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "lexical" => Some(Self::Lexical),
            "tree-sitter" | "tree_sitter" | "treesitter" => Some(Self::TreeSitter),
            "lsp" => Some(Self::Lsp),
            "scip" => Some(Self::Scip),
            _ => None,
        }
    }

    /// The weaker of two tiers, used when an answer mixes sources.
    pub fn weakest(self, other: Self) -> Self {
        self.min(other)
    }
}

/// One occurrence pinned to the anchor: where, as of that commit, and what
/// kind of row it is.
///
/// The file and line are the anchor's coordinates, never today's: a
/// witness that cannot be located in the anchored tree is not a witness
/// to anything the question asked.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PastWitness {
    /// File, workspace-relative, as of the anchor.
    pub file: String,
    /// Line the occurrence is on, 1-based as of the anchor.
    pub line: u32,
    /// Row kind at the anchor (`definition`, `call`, `reference`, …) as
    /// the producing tier labelled it.
    pub kind: String,
}

/// One symbol as minted at one generation: its identity for continuity
/// purposes, plus the shape hashes continuity and diffing compare.
///
/// Identity is the version id — unique per minted version, never reused
/// for a different declaration shape. Name, container and file say where
/// the declaration lived at that generation; the hashes say what it
/// looked like. A blank hash means "not recorded" and must never be
/// treated as matching another blank hash: two unknowns are not evidence
/// of sameness.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymbolVersion {
    /// Unique id of this minted version.
    pub id: String,
    /// Generation that minted this version.
    pub generation: u64,
    /// Declared name at that generation.
    pub name: String,
    /// Enclosing declaration, when known.
    pub container: Option<String>,
    /// Declaration kind label as stored.
    pub kind: String,
    /// Defining file, workspace-relative, at that generation.
    pub file: String,
    /// Declaration line, 1-based, at that generation.
    pub line: u32,
    /// Hash of the declaration signature; blank when not recorded.
    pub signature_hash: String,
    /// Hash of the declaration body; blank when not recorded.
    pub body_hash: String,
}

impl SymbolVersion {
    /// Whether two hashes are both recorded and equal.
    ///
    /// Blank never matches, on either side: an unrecorded hash is the
    /// absence of evidence, and absence cannot manufacture a match.
    fn recorded_hash_eq(mine: &str, other: &str) -> bool {
        !mine.is_empty() && mine == other
    }

    /// Whether this version continues `source` across an anchor boundary.
    ///
    /// A version continues an earlier one when it is a different minted
    /// version and either its signature hash matches the source's within
    /// the same container — the same declaration, possibly moved or with
    /// its body edited — or its body hash matches the source's — the same
    /// body under a new name or in a new place. The second clause is a
    /// rename or move candidate, not a proof: when several versions
    /// qualify, [`resolve_continuity`] refuses rather than choosing.
    fn continues(&self, source: &SymbolVersion) -> bool {
        if self.id == source.id {
            return false;
        }
        let same_signature = Self::recorded_hash_eq(&self.signature_hash, &source.signature_hash)
            && self.container == source.container;
        let same_body = Self::recorded_hash_eq(&self.body_hash, &source.body_hash);
        same_signature || same_body
    }
}

/// Outcome of resolving one symbol version's continuity at a later anchor.
///
/// Fail-closed by construction: there is no variant for "probably this
/// one", so a resolver cannot return a guessed successor even by mistake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContinuityResolution {
    /// Exactly one distinct successor version matched.
    Resolved(SymbolVersion),
    /// No successor matched; the version has no continuation there.
    Unknown,
    /// More than one distinct successor matched; the sorted candidate
    /// list is attached so the caller can refuse with the candidates
    /// named instead of silently taking the first.
    Ambiguous(Vec<SymbolVersion>),
}

impl ContinuityResolution {
    /// Whether the source resolved to exactly one successor.
    pub fn is_resolved(&self) -> bool {
        matches!(self, Self::Resolved(_))
    }

    /// The resolved successor, when resolved.
    pub fn version(&self) -> Option<&SymbolVersion> {
        match self {
            Self::Resolved(version) => Some(version),
            Self::Unknown | Self::Ambiguous(_) => None,
        }
    }

    /// Every matching successor: one when resolved, the refused candidate
    /// set when ambiguous, none when unknown.
    pub fn candidates(&self) -> &[SymbolVersion] {
        match self {
            Self::Resolved(version) => std::slice::from_ref(version),
            Self::Ambiguous(candidates) => candidates,
            Self::Unknown => &[],
        }
    }

    /// The refusal this resolution becomes on an answer, when ambiguous.
    ///
    /// `subject` names what was being continued; a blank subject cannot
    /// name a refusal, so it yields `None` like every non-ambiguous
    /// outcome.
    pub fn refusal_for(&self, subject: &str) -> Option<ContinuityRefusal> {
        match self {
            Self::Ambiguous(candidates) => ContinuityRefusal::new(subject, candidates.clone()),
            Self::Resolved(_) | Self::Unknown => None,
        }
    }
}

/// Resolve a symbol version's continuity against the versions minted at a
/// later anchor.
///
/// A candidate survives when it continues `source` (see
/// [`SymbolVersion::continues`]): a different minted version sharing the
/// recorded signature hash within the same container, or sharing the
/// recorded body hash. Surviving duplicates collapse, so repeated rows
/// for one successor cannot manufacture ambiguity. One survivor resolves,
/// none is unknown — the version simply has no continuation there — and
/// two or more are ambiguous, with the sorted candidate list attached for
/// the caller to refuse on.
pub fn resolve_continuity(
    source: &SymbolVersion,
    candidates: &[SymbolVersion],
) -> ContinuityResolution {
    let mut surviving: BTreeSet<SymbolVersion> = BTreeSet::new();
    for candidate in candidates {
        if candidate.continues(source) {
            surviving.insert(candidate.clone());
        }
    }
    match surviving.len() {
        0 => ContinuityResolution::Unknown,
        1 => ContinuityResolution::Resolved(
            surviving.into_iter().next().expect("length checked above"),
        ),
        _ => ContinuityResolution::Ambiguous(surviving.into_iter().collect()),
    }
}

/// One version in a claimed chain of symbol continuations.
///
/// The event carries the minted [`SymbolVersion`] itself rather than a
/// copy of its generation, so the generation the chain check reads and
/// the version the matching predicate reads can never disagree: there is
/// one source for both.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContinuityEvent {
    /// The symbol version minted at this step of the chain.
    pub version: SymbolVersion,
}

impl ContinuityEvent {
    /// Wrap one minted version as a chain event.
    pub fn new(version: SymbolVersion) -> Self {
        Self { version }
    }

    /// The generation that minted this event's version.
    pub fn generation(&self) -> u64 {
        self.version.generation
    }
}

/// Verdict on one claimed chain of continuations, from
/// [`check_continuity`].
///
/// `Ok` when every step advanced exactly one generation and continued
/// its predecessor. Otherwise the first failing step is reported — never
/// a later one, and never smoothed over: later steps may be consistent
/// among themselves and still not repair the break before them. In every
/// failure variant, `index` is the position of the later event of the
/// failing pair, i.e. the first event that breaks the relation to the
/// event before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContinuityReport {
    /// Every step advanced one generation and continued its predecessor.
    /// An empty or single-event chain is vacuously `Ok`.
    Ok,
    /// A step jumped ahead by more than one generation, leaving the
    /// generations between unclaimed.
    Gap {
        /// Position of the later event of the failing pair.
        index: usize,
        /// The generation exactly one step on from the predecessor.
        expected_generation: u64,
        /// The generation the later event actually carries.
        found_generation: u64,
    },
    /// A step did not advance at all: its generation is the predecessor's
    /// generation again, or an earlier one.
    OutOfOrder {
        /// Position of the later event of the failing pair.
        index: usize,
        /// The predecessor event's generation.
        previous_generation: u64,
        /// The generation the later event actually carries.
        found_generation: u64,
    },
    /// Generations were consecutive, but the later version does not
    /// continue its predecessor under the matching predicate in
    /// [`SymbolVersion::continues`].
    BrokenLink {
        /// Position of the later event of the failing pair.
        index: usize,
    },
}

impl ContinuityReport {
    /// Whether the chain held at every step.
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Ok)
    }

    /// Position of the first failing event, when the chain broke.
    pub fn failure_index(&self) -> Option<usize> {
        match self {
            Self::Ok => None,
            Self::Gap { index, .. } | Self::OutOfOrder { index, .. } => Some(*index),
            Self::BrokenLink { index } => Some(*index),
        }
    }
}

/// Check a claimed chain of continuations, link by link.
///
/// Each adjacent pair must, in this order:
///
/// * advance: the later event's generation is greater than its
///   predecessor's — a repeat or a step backwards is
///   [`ContinuityReport::OutOfOrder`];
/// * advance by exactly one generation, with no generation skipped —
///   a larger jump is [`ContinuityReport::Gap`], naming the generation
///   that was expected; and
/// * continue: the later version continues the earlier under the same
///   predicate [`resolve_continuity`] uses
///   ([`SymbolVersion::continues`]), reused here rather than
///   re-derived — a consecutive pair that matches neither hash is
///   [`ContinuityReport::BrokenLink`].
///
/// Generation faults outrank a broken link at the same step, because the
/// sequence must be walkable before its links mean anything. Only the
/// first failing step is reported. The starting generation is
/// unconstrained — a chain may begin at any generation — and an empty or
/// single-event chain has no step to fail, so it is `Ok`.
pub fn check_continuity(events: &[ContinuityEvent]) -> ContinuityReport {
    for (window, pair) in events.windows(2).enumerate() {
        let (previous, current) = (&pair[0], &pair[1]);
        let index = window + 1;
        let previous_generation = previous.generation();
        let found_generation = current.generation();
        if found_generation <= previous_generation {
            return ContinuityReport::OutOfOrder {
                index,
                previous_generation,
                found_generation,
            };
        }
        if let Some(expected_generation) = previous_generation.checked_add(1) {
            if found_generation != expected_generation {
                return ContinuityReport::Gap {
                    index,
                    expected_generation,
                    found_generation,
                };
            }
        }
        if !current.version.continues(&previous.version) {
            return ContinuityReport::BrokenLink { index };
        }
    }
    ContinuityReport::Ok
}

/// Render a [`ContinuityReport`] as one line of text, with no trailing
/// newline.
///
/// The line states the verdict and, for a failure, the first failing
/// index together with the generations that step expected or continued
/// from, so a surface can show the break without re-deriving it from the
/// report's variants.
pub fn render_continuity_text(report: &ContinuityReport) -> String {
    match *report {
        ContinuityReport::Ok => "continuity: ok".to_owned(),
        ContinuityReport::Gap {
            index,
            expected_generation,
            found_generation,
        } => format!(
            "continuity: gap at index {index} expected generation {expected_generation} found {found_generation}"
        ),
        ContinuityReport::OutOfOrder {
            index,
            previous_generation,
            found_generation,
        } => format!(
            "continuity: out-of-order at index {index} previous generation {previous_generation} found {found_generation}"
        ),
        ContinuityReport::BrokenLink { index } => {
            format!("continuity: broken-link at index {index}")
        }
    }
}

/// One ambiguous-continuity refusal on an answer: the subject that could
/// not be continued, and every candidate that claimed to continue it.
///
/// A refusal is not an absence of an answer. It is the answer's honest
/// remainder — the part of the question that was asked and could not be
/// resolved without guessing — and it stays on the answer, with its
/// candidates named, so a surface can show exactly what was withheld and
/// why.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ContinuityRefusal {
    /// The subject whose continuity was refused, as named.
    pub subject: String,
    /// Every distinct candidate version, sorted.
    pub candidates: Vec<SymbolVersion>,
}

impl ContinuityRefusal {
    /// Assemble a refusal with its candidates normalised: sorted and
    /// deduplicated, so the same successor listed twice cannot inflate
    /// the refusal. Returns `None` for a blank subject, which cannot name
    /// what was refused.
    pub fn new(subject: impl Into<String>, candidates: Vec<SymbolVersion>) -> Option<Self> {
        let subject: String = subject.into();
        let subject = subject.trim().to_owned();
        if subject.is_empty() {
            return None;
        }
        let unique: BTreeSet<SymbolVersion> = candidates.into_iter().collect();
        Some(Self {
            subject,
            candidates: unique.into_iter().collect(),
        })
    }
}

/// The answer to one [`PastQuery`]: what it cost, what it found, how
/// strongly its edges were established, and what it refused.
///
/// Construct through [`PastAnswer::new`] to get the lists normalised
/// (witnesses sorted and deduplicated, refusals sorted by subject with
/// their candidates normalised). The fields stay public for the adapters
/// that will build answers row by row, so every derivation here
/// recomputes from the fields as given instead of trusting that
/// invariant — a hand-built answer gets the same honest reading as a
/// normalised one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastAnswer {
    /// The materialisation tier that produced this answer.
    pub tier: MaterialisationTier,
    /// Occurrences pinned to the anchor, at the anchor's coordinates.
    pub witnesses: Vec<PastWitness>,
    /// The weakest precision tier over the returned paths, at the anchor.
    pub precision: AnchorPrecision,
    /// Subjects whose continuity was ambiguous and therefore refused.
    pub refusals: Vec<ContinuityRefusal>,
}

impl PastAnswer {
    /// Build an answer with its lists normalised: witnesses sorted and
    /// deduplicated, refusals sorted by subject with each candidate list
    /// sorted and deduplicated.
    pub fn new(
        tier: MaterialisationTier,
        witnesses: Vec<PastWitness>,
        precision: AnchorPrecision,
        refusals: Vec<ContinuityRefusal>,
    ) -> Self {
        let mut witnesses = witnesses;
        witnesses.sort();
        witnesses.dedup();
        let mut refusals: Vec<ContinuityRefusal> = refusals
            .into_iter()
            .map(|refusal| {
                let mut candidates = refusal.candidates;
                candidates.sort();
                candidates.dedup();
                ContinuityRefusal {
                    subject: refusal.subject,
                    candidates,
                }
            })
            .collect();
        refusals.sort();
        refusals.dedup();
        Self {
            tier,
            witnesses,
            precision,
            refusals,
        }
    }

    /// Whether any part of this answer was refused as ambiguous.
    pub fn has_refusals(&self) -> bool {
        !self.refusals.is_empty()
    }

    /// The subjects refused, in refusal order.
    pub fn refused_subjects(&self) -> Vec<&str> {
        self.refusals.iter().map(|r| r.subject.as_str()).collect()
    }
}

/// How one symbol changed between two past anchors.
///
/// The five kinds are exhaustive for a symbol present at either endpoint:
/// appearing, disappearing, keeping its signature with a new body,
/// changing its signature, or keeping its body under a new identity (name,
/// container or file). A symbol identical at both endpoints has no kind —
/// [`classify_past_change`] returns `None` — and produces no row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PastChangeKind {
    /// Present only at the later anchor.
    Added,
    /// Same signature, different body.
    ModifiedBody,
    /// Different signature, at the same identity.
    ModifiedSignature,
    /// Same recorded body under a changed name, container or file.
    Renamed,
    /// Present only at the earlier anchor.
    Deleted,
}

impl PastChangeKind {
    /// The stable label used on every surface, text-first.
    pub fn label(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::ModifiedBody => "modified-body",
            Self::ModifiedSignature => "modified-signature",
            Self::Renamed => "renamed",
            Self::Deleted => "deleted",
        }
    }

    /// Parse a label back, accepting the underscored spellings too.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "added" => Some(Self::Added),
            "modified-body" => Some(Self::ModifiedBody),
            "modified-signature" => Some(Self::ModifiedSignature),
            "renamed" => Some(Self::Renamed),
            "deleted" => Some(Self::Deleted),
            _ => None,
        }
    }

    /// The default verdict for this change kind, at the later endpoint.
    ///
    /// A body-only edit breaks nothing by itself: it answers "zero breaks"
    /// about the past exactly as it must about today. A signature change,
    /// a rename and a deletion each strand whatever referenced the earlier
    /// shape, so they break by default; an addition strands nothing.
    /// Surfaces holding resolved call edges may refine a break to a
    /// warning from that edge data — this core assigns the kind's default
    /// and claims no more.
    pub fn verdict(self) -> DiffVerdict {
        match self {
            Self::Added | Self::ModifiedBody => DiffVerdict::Safe,
            Self::ModifiedSignature | Self::Renamed | Self::Deleted => DiffVerdict::Breaks,
        }
    }
}

/// The verdict on one past-versus-past change, evaluated at the later
/// endpoint of the pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiffVerdict {
    /// The change strands references to the earlier shape.
    Breaks,
    /// The change risks stranding references; edge data decides.
    Warns,
    /// The change strands nothing by itself.
    Safe,
}

impl DiffVerdict {
    /// The stable label used on every surface, text-first.
    pub fn label(self) -> &'static str {
        match self {
            Self::Breaks => "breaks",
            Self::Warns => "warns",
            Self::Safe => "safe",
        }
    }

    /// Parse a label back.
    pub fn parse(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "breaks" => Some(Self::Breaks),
            "warns" => Some(Self::Warns),
            "safe" => Some(Self::Safe),
            _ => None,
        }
    }
}

/// One symbol's classified change between two past anchors, with its
/// verdict: the row a past-versus-past diff is made of.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PastDiffVerdict {
    /// The symbol or name the change is about.
    pub symbol: String,
    /// How it changed between the endpoints.
    pub change: PastChangeKind,
    /// The verdict at the later endpoint.
    pub verdict: DiffVerdict,
}

impl PastDiffVerdict {
    /// Assemble a verdict row, taking the change kind's default verdict.
    pub fn new(symbol: impl Into<String>, change: PastChangeKind) -> Self {
        Self {
            symbol: symbol.into(),
            change,
            verdict: change.verdict(),
        }
    }
}

/// Classify one symbol's change between two past anchors.
///
/// `before` and `after` are the symbol's minted versions at the earlier
/// and later anchors; `None` means the symbol was absent at that endpoint.
/// Presence decides the outer kinds (added, deleted). When present at
/// both, a changed identity (name, container or file) over an equal
/// recorded body hash is a rename; otherwise a changed signature hash is
/// a signature modification, a changed body hash alone is a body
/// modification, and identical recorded shapes are no change at all —
/// `None`, and no row. Hashes compare as recorded strings here: this is a
/// classification of the versions as minted, and the stricter
/// recorded-evidence rule for *matching* lives in
/// [`resolve_continuity`].
///
/// `symbol` names the row; a blank spelling falls back to the version's
/// own name at whichever endpoint carries one.
pub fn classify_past_change(
    symbol: &str,
    before: Option<&SymbolVersion>,
    after: Option<&SymbolVersion>,
) -> Option<PastDiffVerdict> {
    let change = match (before, after) {
        (None, None) => return None,
        (None, Some(_)) => PastChangeKind::Added,
        (Some(_), None) => PastChangeKind::Deleted,
        (Some(before), Some(after)) => {
            let renamed = before.body_hash == after.body_hash
                && (before.name != after.name
                    || before.container != after.container
                    || before.file != after.file);
            if renamed {
                PastChangeKind::Renamed
            } else if before.signature_hash != after.signature_hash {
                PastChangeKind::ModifiedSignature
            } else if before.body_hash != after.body_hash {
                PastChangeKind::ModifiedBody
            } else {
                return None;
            }
        }
    };
    let trimmed = symbol.trim();
    let name = if !trimmed.is_empty() {
        trimmed.to_owned()
    } else {
        after.or(before)?.name.clone()
    };
    Some(PastDiffVerdict::new(name, change))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[allow(clippy::too_many_arguments)]
    fn version(
        id: &str,
        generation: u64,
        name: &str,
        container: Option<&str>,
        file: &str,
        line: u32,
        signature_hash: &str,
        body_hash: &str,
    ) -> SymbolVersion {
        SymbolVersion {
            id: id.to_owned(),
            generation,
            name: name.to_owned(),
            container: container.map(ToOwned::to_owned),
            kind: "function".to_owned(),
            file: file.to_owned(),
            line,
            signature_hash: signature_hash.to_owned(),
            body_hash: body_hash.to_owned(),
        }
    }

    fn witness(file: &str, line: u32, kind: &str) -> PastWitness {
        PastWitness {
            file: file.to_owned(),
            line,
            kind: kind.to_owned(),
        }
    }

    fn cached_generation(commit: &str, generation_id: &str) -> CachedGeneration {
        CachedGeneration::new(commit, generation_id).expect("non-blank retained generation")
    }

    fn fragment_ref(commit: &str, fragment_id: &str) -> FragmentRef {
        FragmentRef::new(commit, fragment_id).expect("non-blank retained fragment")
    }

    fn fragment_index(entries: &[(&str, &str, &str)]) -> BTreeMap<String, FragmentRef> {
        entries
            .iter()
            .map(|(key, commit, fragment_id)| (key.to_string(), fragment_ref(commit, fragment_id)))
            .collect()
    }

    fn needed(fragments: &[&str]) -> Vec<String> {
        fragments
            .iter()
            .map(|fragment| fragment.to_string())
            .collect()
    }

    fn query_at(commit: &str) -> PastQuery {
        PastQuery::new(commit, "charge").expect("non-blank query")
    }

    fn hand_plan(
        tier: MaterialisationTier,
        generation_id: Option<&str>,
        reused: &[&str],
        missing: &[&str],
    ) -> MaterialisationPlan {
        MaterialisationPlan {
            commit: "c1".to_owned(),
            tier,
            generation_id: generation_id.map(ToOwned::to_owned),
            reused_fragments: reused.iter().map(|fragment| fragment.to_string()).collect(),
            missing_fragments: missing
                .iter()
                .map(|fragment| fragment.to_string())
                .collect(),
            estimated_cost_units: 0,
            cost_estimate: MaterialisationCostEstimate::default(),
        }
    }

    fn audited_hand_plan(
        tier: MaterialisationTier,
        generation_id: Option<&str>,
        reused: &[&str],
        missing: &[&str],
        cost_units: u64,
    ) -> MaterialisationPlan {
        let mut plan = hand_plan(tier, generation_id, reused, missing);
        plan.estimated_cost_units = cost_units;
        plan
    }

    #[test]
    fn query_trims_and_refuses_blank_parts() {
        let query = PastQuery::new("  v1.2  ", "  charge  ").expect("non-blank parts");
        assert_eq!(query.commit, "v1.2");
        assert_eq!(query.subject, "charge");
        assert!(query.asks_about("charge"));
        assert!(query.asks_about("  charge "));
        assert!(!query.asks_about("refund"));

        assert_eq!(PastQuery::new("", "charge"), None);
        assert_eq!(PastQuery::new("v1.2", "  "), None);
        assert_eq!(PastQuery::new(" ", " "), None);
    }

    #[test]
    fn tier_labels_round_trip_and_selection_is_cheapest_first() {
        for tier in [
            MaterialisationTier::CachedGeneration,
            MaterialisationTier::FragmentReuse,
            MaterialisationTier::ColdParse,
        ] {
            assert_eq!(MaterialisationTier::parse(tier.label()), Some(tier));
        }
        assert_eq!(
            MaterialisationTier::parse("cached-generation"),
            Some(MaterialisationTier::CachedGeneration)
        );
        assert_eq!(MaterialisationTier::parse("nonsense"), None);

        assert!(MaterialisationTier::CachedGeneration < MaterialisationTier::FragmentReuse);
        assert!(MaterialisationTier::FragmentReuse < MaterialisationTier::ColdParse);

        assert_eq!(
            MaterialisationTier::select(true, true),
            MaterialisationTier::CachedGeneration
        );
        assert_eq!(
            MaterialisationTier::select(true, false),
            MaterialisationTier::CachedGeneration
        );
        assert_eq!(
            MaterialisationTier::select(false, true),
            MaterialisationTier::FragmentReuse
        );
        assert_eq!(
            MaterialisationTier::select(false, false),
            MaterialisationTier::ColdParse
        );

        assert!(MaterialisationTier::CachedGeneration.is_cached());
        assert!(!MaterialisationTier::CachedGeneration.may_parse());
        assert!(MaterialisationTier::FragmentReuse.may_parse());
        assert!(MaterialisationTier::ColdParse.may_parse());
        assert_eq!(
            MaterialisationTier::default(),
            MaterialisationTier::ColdParse
        );
    }

    #[test]
    fn precision_labels_round_trip_and_weakest_wins() {
        for tier in [
            AnchorPrecision::Lexical,
            AnchorPrecision::TreeSitter,
            AnchorPrecision::Lsp,
            AnchorPrecision::Scip,
        ] {
            assert_eq!(AnchorPrecision::parse(tier.label()), Some(tier));
        }
        assert_eq!(
            AnchorPrecision::parse("tree_sitter"),
            Some(AnchorPrecision::TreeSitter)
        );
        assert_eq!(AnchorPrecision::parse("nonsense"), None);

        assert!(AnchorPrecision::Lexical < AnchorPrecision::TreeSitter);
        assert!(AnchorPrecision::TreeSitter < AnchorPrecision::Lsp);
        assert!(AnchorPrecision::Lsp < AnchorPrecision::Scip);
        assert_eq!(
            AnchorPrecision::Scip.weakest(AnchorPrecision::Lexical),
            AnchorPrecision::Lexical
        );
        assert_eq!(
            AnchorPrecision::Lsp.weakest(AnchorPrecision::TreeSitter),
            AnchorPrecision::TreeSitter
        );
        assert_eq!(AnchorPrecision::default(), AnchorPrecision::Lexical);
    }

    #[test]
    fn unique_signature_successor_across_a_move_resolves() {
        let source = version("v1", 1, "charge", None, "src/pay.rs", 10, "sig-a", "body-a");
        let moved = version(
            "v2",
            2,
            "charge",
            None,
            "src/billing/pay.rs",
            44,
            "sig-a",
            "body-b",
        );
        let unrelated = version("v3", 2, "refund", None, "src/pay.rs", 60, "sig-c", "body-c");

        let resolution = resolve_continuity(&source, &[moved.clone(), unrelated]);
        assert!(resolution.is_resolved());
        assert_eq!(resolution.version(), Some(&moved));
        assert_eq!(resolution.candidates(), [moved].as_slice());
        assert_eq!(resolution.refusal_for("charge"), None);
    }

    #[test]
    fn unique_body_successor_under_a_new_name_resolves() {
        let source = version("v1", 1, "charge", None, "src/pay.rs", 10, "sig-a", "body-a");
        let renamed = version(
            "v2",
            2,
            "collect",
            None,
            "src/pay.rs",
            10,
            "sig-b",
            "body-a",
        );

        let resolution = resolve_continuity(&source, std::slice::from_ref(&renamed));
        assert_eq!(resolution.version(), Some(&renamed));
    }

    #[test]
    fn several_body_matches_are_ambiguous_and_refused_with_candidates() {
        let source = version("v1", 1, "charge", None, "src/pay.rs", 10, "sig-a", "body-a");
        let first = version(
            "v2",
            2,
            "collect",
            None,
            "src/pay.rs",
            10,
            "sig-b",
            "body-a",
        );
        let second = version("v3", 2, "settle", None, "src/pay.rs", 90, "sig-c", "body-a");

        let resolution = resolve_continuity(&source, &[second.clone(), first.clone()]);
        assert!(!resolution.is_resolved());
        assert_eq!(resolution.version(), None);
        // Candidates come back sorted, whatever order they were offered in.
        assert_eq!(resolution.candidates(), [first, second].as_slice());

        let refusal = resolution
            .refusal_for("charge")
            .expect("ambiguous resolutions refuse");
        assert_eq!(refusal.subject, "charge");
        assert_eq!(refusal.candidates.len(), 2);
        assert_eq!(resolution.refusal_for("  "), None);
    }

    #[test]
    fn no_successor_is_unknown_not_a_guess() {
        let source = version("v1", 1, "charge", None, "src/pay.rs", 10, "sig-a", "body-a");
        let edited = version(
            "v2",
            2,
            "charge",
            Some("Billing"),
            "src/pay.rs",
            10,
            "sig-z",
            "body-z",
        );

        let resolution = resolve_continuity(&source, &[edited]);
        assert_eq!(resolution, ContinuityResolution::Unknown);
        assert!(resolution.candidates().is_empty());
        assert_eq!(resolution.refusal_for("charge"), None);

        assert_eq!(
            resolve_continuity(&source, &[]),
            ContinuityResolution::Unknown
        );
    }

    #[test]
    fn blank_hashes_never_match_and_duplicates_do_not_manufacture_ambiguity() {
        let source = version("v1", 1, "charge", None, "src/pay.rs", 10, "", "");
        let blank = version("v2", 2, "charge", None, "src/pay.rs", 10, "", "");
        assert_eq!(
            resolve_continuity(&source, &[blank]),
            ContinuityResolution::Unknown
        );

        let recorded = version("v1", 1, "charge", None, "src/pay.rs", 10, "sig-a", "body-a");
        let successor = version("v2", 2, "charge", None, "src/pay.rs", 12, "sig-a", "body-b");
        let resolution = resolve_continuity(
            &recorded,
            &[successor.clone(), successor.clone(), recorded.clone()],
        );
        assert_eq!(resolution.version(), Some(&successor));
    }

    #[test]
    fn answer_normalises_lists_and_surfaces_refusals() {
        let dupe = witness("src/pay.rs", 10, "definition");
        let later = witness("src/pay.rs", 40, "call");
        let candidate = version(
            "v2",
            2,
            "collect",
            None,
            "src/pay.rs",
            10,
            "sig-b",
            "body-a",
        );
        let refusal = ContinuityRefusal::new("charge", vec![candidate.clone(), candidate])
            .expect("non-blank subject");

        let answer = PastAnswer::new(
            MaterialisationTier::ColdParse,
            vec![later, dupe.clone(), dupe],
            AnchorPrecision::TreeSitter,
            vec![refusal],
        );
        assert_eq!(answer.tier, MaterialisationTier::ColdParse);
        assert_eq!(answer.precision, AnchorPrecision::TreeSitter);
        assert_eq!(answer.witnesses.len(), 2);
        assert_eq!(answer.refusals.len(), 1);
        assert_eq!(answer.refusals[0].candidates.len(), 1);
        assert!(answer.has_refusals());
        assert_eq!(answer.refused_subjects(), ["charge"]);

        let clean = PastAnswer::new(
            MaterialisationTier::CachedGeneration,
            Vec::new(),
            AnchorPrecision::Scip,
            Vec::new(),
        );
        assert!(!clean.has_refusals());
        assert!(clean.refused_subjects().is_empty());

        assert_eq!(ContinuityRefusal::new("  ", vec![]), None);
    }

    #[test]
    fn change_kinds_and_verdicts_round_trip() {
        for kind in [
            PastChangeKind::Added,
            PastChangeKind::ModifiedBody,
            PastChangeKind::ModifiedSignature,
            PastChangeKind::Renamed,
            PastChangeKind::Deleted,
        ] {
            assert_eq!(PastChangeKind::parse(kind.label()), Some(kind));
        }
        assert_eq!(
            PastChangeKind::parse("modified_signature"),
            Some(PastChangeKind::ModifiedSignature)
        );
        assert_eq!(PastChangeKind::parse("nonsense"), None);

        for verdict in [DiffVerdict::Breaks, DiffVerdict::Warns, DiffVerdict::Safe] {
            assert_eq!(DiffVerdict::parse(verdict.label()), Some(verdict));
        }
        assert_eq!(DiffVerdict::parse("nonsense"), None);

        assert_eq!(PastChangeKind::Added.verdict(), DiffVerdict::Safe);
        assert_eq!(PastChangeKind::ModifiedBody.verdict(), DiffVerdict::Safe);
        assert_eq!(
            PastChangeKind::ModifiedSignature.verdict(),
            DiffVerdict::Breaks
        );
        assert_eq!(PastChangeKind::Renamed.verdict(), DiffVerdict::Breaks);
        assert_eq!(PastChangeKind::Deleted.verdict(), DiffVerdict::Breaks);
    }

    #[test]
    fn past_past_classification_covers_each_kind_and_no_change() {
        let before = version("v1", 1, "charge", None, "src/pay.rs", 10, "sig-a", "body-a");

        let added = version("v2", 2, "charge", None, "src/pay.rs", 10, "sig-a", "body-a");
        assert_eq!(
            classify_past_change("charge", None, Some(&added)),
            Some(PastDiffVerdict::new("charge", PastChangeKind::Added))
        );
        assert_eq!(
            classify_past_change("charge", Some(&before), None),
            Some(PastDiffVerdict::new("charge", PastChangeKind::Deleted))
        );

        let body_only = version("v2", 2, "charge", None, "src/pay.rs", 10, "sig-a", "body-b");
        let body_verdict =
            classify_past_change("charge", Some(&before), Some(&body_only)).expect("body change");
        assert_eq!(body_verdict.change, PastChangeKind::ModifiedBody);
        assert_eq!(body_verdict.verdict, DiffVerdict::Safe);

        let signature = version("v2", 2, "charge", None, "src/pay.rs", 10, "sig-b", "body-b");
        let signature_verdict = classify_past_change("charge", Some(&before), Some(&signature))
            .expect("signature change");
        assert_eq!(signature_verdict.change, PastChangeKind::ModifiedSignature);
        assert_eq!(signature_verdict.verdict, DiffVerdict::Breaks);

        let renamed = version(
            "v2",
            2,
            "collect",
            None,
            "src/pay.rs",
            10,
            "sig-b",
            "body-a",
        );
        let renamed_verdict =
            classify_past_change("charge", Some(&before), Some(&renamed)).expect("rename");
        assert_eq!(renamed_verdict.change, PastChangeKind::Renamed);
        assert_eq!(renamed_verdict.verdict, DiffVerdict::Breaks);

        let moved = version(
            "v2",
            2,
            "charge",
            None,
            "src/billing/pay.rs",
            10,
            "sig-a",
            "body-a",
        );
        let moved_verdict =
            classify_past_change("charge", Some(&before), Some(&moved)).expect("move");
        assert_eq!(moved_verdict.change, PastChangeKind::Renamed);

        let identical = before.clone();
        assert_eq!(
            classify_past_change("charge", Some(&before), Some(&identical)),
            None
        );
        assert_eq!(classify_past_change("charge", None, None), None);
    }

    #[test]
    fn plan_prefers_a_cached_generation_over_fragments() {
        let query = query_at("c1");
        let cached = vec![
            cached_generation("c2", "g-other"),
            cached_generation("c1", "g-2"),
            cached_generation("c1", "g-1"),
        ];
        let index = fragment_index(&[("frag-a", "c1", "blob-a"), ("frag-b", "c1", "blob-b")]);

        let plan = plan_materialisation(&query, &cached, &index, &needed(&["frag-a", "frag-b"]));
        assert_eq!(plan.tier, MaterialisationTier::CachedGeneration);
        assert!(plan.is_cached());
        assert_eq!(plan.commit, "c1");
        // Two retained generations name the anchor; the smallest id wins.
        assert_eq!(plan.generation_id.as_deref(), Some("g-1"));
        assert!(plan.reused_fragments.is_empty());
        assert!(plan.missing_fragments.is_empty());
        assert_eq!(plan.estimated_cost_units, 0);
        assert_eq!(plan.cost_estimate.cached_generation, 0);
        assert_eq!(plan.cost_estimate.fragment_reuse, 2);
        assert_eq!(plan.cost_estimate.cold_parse, 8);
        assert_eq!(
            plan.cost_estimate.for_tier(plan.tier),
            plan.estimated_cost_units
        );

        // A cached generation wins even when every needed fragment is gone.
        let plan = plan_materialisation(&query, &cached, &BTreeMap::new(), &needed(&["frag-x"]));
        assert_eq!(plan.tier, MaterialisationTier::CachedGeneration);
        assert!(plan.missing_fragments.is_empty());
        assert_eq!(plan.estimated_cost_units, 0);

        assert_eq!(CachedGeneration::new(" ", "g-1"), None);
        assert_eq!(CachedGeneration::new("c1", " "), None);
        assert_eq!(FragmentRef::new(" ", "blob-a"), None);
        assert_eq!(FragmentRef::new("c1", " "), None);
    }

    #[test]
    fn plan_reuses_fragments_only_when_every_need_is_covered() {
        let query = query_at("c1");
        let cached = vec![cached_generation("c2", "g-other")];
        let index = fragment_index(&[("frag-b", "c1", "blob-b"), ("frag-a", "c1", "blob-a")]);

        // Demand is trimmed and deduplicated before it is covered or costed.
        let plan = plan_materialisation(
            &query,
            &cached,
            &index,
            &needed(&["frag-b", " frag-a ", "frag-a"]),
        );
        assert_eq!(plan.tier, MaterialisationTier::FragmentReuse);
        assert!(!plan.is_cached());
        assert_eq!(plan.generation_id, None);
        assert_eq!(plan.reused_fragments, ["frag-a", "frag-b"]);
        assert!(plan.missing_fragments.is_empty());
        assert_eq!(plan.estimated_cost_units, 2);
        assert_eq!(
            plan.cost_estimate.for_tier(MaterialisationTier::ColdParse),
            8
        );
    }

    #[test]
    fn plan_parses_cold_when_a_needed_fragment_is_missing_or_for_another_commit() {
        let query = query_at("c1");
        let cached = vec![cached_generation("c2", "g-other")];
        let index = fragment_index(&[("frag-a", "c1", "blob-a")]);

        let plan = plan_materialisation(&query, &cached, &index, &needed(&["frag-a", "frag-b"]));
        assert_eq!(plan.tier, MaterialisationTier::ColdParse);
        assert_eq!(plan.generation_id, None);
        assert!(plan.reused_fragments.is_empty());
        assert_eq!(plan.missing_fragments, ["frag-b"]);
        assert_eq!(plan.estimated_cost_units, 8);
        assert_eq!(plan.estimated_cost_units, plan.cost_estimate.cold_parse);

        // Present under the key but retained for another commit is not
        // cover for this anchor, so it counts as missing.
        let index = fragment_index(&[("frag-b", "c2", "blob-b")]);
        let plan = plan_materialisation(&query, &cached, &index, &needed(&["frag-b"]));
        assert_eq!(plan.tier, MaterialisationTier::ColdParse);
        assert_eq!(plan.missing_fragments, ["frag-b"]);
        assert_eq!(plan.estimated_cost_units, 4);

        // No demand and no cache: nothing is reused, so the default tier
        // stands rather than a vacuous reuse claim.
        let plan = plan_materialisation(&query, &[], &BTreeMap::new(), &[]);
        assert_eq!(plan.tier, MaterialisationTier::ColdParse);
        assert!(plan.missing_fragments.is_empty());
        assert_eq!(plan.estimated_cost_units, 0);
    }

    #[test]
    fn plan_is_determined_by_its_inputs_not_their_order() {
        let query = query_at("c1");
        let cached = vec![
            cached_generation("c1", "g-2"),
            cached_generation("c2", "g-other"),
            cached_generation("c1", "g-1"),
        ];
        let mut cached_reversed = cached.clone();
        cached_reversed.reverse();
        let index = fragment_index(&[("frag-a", "c1", "blob-a"), ("frag-b", "c1", "blob-b")]);
        let index_reversed =
            fragment_index(&[("frag-b", "c1", "blob-b"), ("frag-a", "c1", "blob-a")]);

        let first = plan_materialisation(&query, &cached, &index, &needed(&["frag-a", "frag-b"]));
        let again = plan_materialisation(&query, &cached, &index, &needed(&["frag-a", "frag-b"]));
        let shuffled = plan_materialisation(
            &query,
            &cached_reversed,
            &index_reversed,
            &needed(&["frag-b", "frag-a", "frag-b"]),
        );
        assert_eq!(first, again);
        assert_eq!(first, shuffled);

        // The fragment-reuse plan is order-independent too.
        let no_cache: Vec<CachedGeneration> = Vec::new();
        let first = plan_materialisation(&query, &no_cache, &index, &needed(&["frag-a", "frag-b"]));
        let shuffled = plan_materialisation(
            &query,
            &no_cache,
            &index_reversed,
            &needed(&["frag-b", "frag-a"]),
        );
        assert_eq!(first, shuffled);
        assert_eq!(first.tier, MaterialisationTier::FragmentReuse);
    }

    #[test]
    fn execute_cached_plan_reports_its_generation() {
        let query = query_at("c1");
        let cached = vec![cached_generation("c1", "g-1")];

        // The cache wins even though the demanded fragment is absent.
        let plan = plan_materialisation(&query, &cached, &BTreeMap::new(), &needed(&["frag-x"]));
        assert_eq!(plan.tier, MaterialisationTier::CachedGeneration);

        let outcome = execute_plan(&plan);
        assert_eq!(
            outcome,
            MaterialisationOutcome::Cached {
                generation_id: "g-1".to_owned()
            }
        );
        assert_eq!(outcome.tier(), Some(MaterialisationTier::CachedGeneration));
        assert_eq!(outcome.generation_id(), Some("g-1"));
        assert!(outcome.fragments().is_empty());
        assert!(outcome.missing().is_empty());
        assert!(outcome.is_servable());
        assert!(plan_is_servable(&plan));
    }

    #[test]
    fn execute_reuse_plan_reports_the_fragments_it_reuses() {
        let query = query_at("c1");
        let index = fragment_index(&[("frag-a", "c1", "blob-a"), ("frag-b", "c1", "blob-b")]);

        let plan = plan_materialisation(&query, &[], &index, &needed(&["frag-b", "frag-a"]));
        assert_eq!(plan.tier, MaterialisationTier::FragmentReuse);

        let outcome = execute_plan(&plan);
        assert_eq!(
            outcome,
            MaterialisationOutcome::Reused {
                fragments: vec!["frag-a".to_owned(), "frag-b".to_owned()]
            }
        );
        assert_eq!(outcome.tier(), Some(MaterialisationTier::FragmentReuse));
        assert_eq!(outcome.fragments(), ["frag-a", "frag-b"]);
        assert_eq!(outcome.generation_id(), None);
        assert!(outcome.missing().is_empty());
        assert!(outcome.is_servable());
        assert!(plan_is_servable(&plan));
    }

    #[test]
    fn execute_cold_plan_reports_missing_and_claims_no_reuse() {
        let query = query_at("c1");
        let index = fragment_index(&[("frag-a", "c1", "blob-a")]);

        // Partial cover is not reuse: the planner discards it, and the cold
        // outcome lists only the fragment the caller must now parse.
        let plan = plan_materialisation(&query, &[], &index, &needed(&["frag-a", "frag-b"]));
        assert_eq!(plan.tier, MaterialisationTier::ColdParse);
        assert!(plan.reused_fragments.is_empty());

        let outcome = execute_plan(&plan);
        assert_eq!(
            outcome,
            MaterialisationOutcome::ColdParse {
                missing: vec!["frag-b".to_owned()]
            }
        );
        assert_eq!(outcome.tier(), Some(MaterialisationTier::ColdParse));
        assert_eq!(outcome.missing(), ["frag-b"]);
        assert!(outcome.fragments().is_empty());
        assert_eq!(outcome.generation_id(), None);
        // Servable, but at a parse: the outcome's tier still shows the cost.
        assert!(outcome.is_servable());
        assert!(plan_is_servable(&plan));

        // No demand and no cache is still a cold outcome, with nothing missing.
        let plan = plan_materialisation(&query, &[], &BTreeMap::new(), &[]);
        assert_eq!(
            execute_plan(&plan),
            MaterialisationOutcome::ColdParse {
                missing: Vec::new()
            }
        );
        assert!(plan_is_servable(&plan));
    }

    #[test]
    fn execute_refuses_a_cached_plan_with_no_usable_generation_id() {
        for generation_id in [None, Some(""), Some("  ")] {
            let plan = hand_plan(
                MaterialisationTier::CachedGeneration,
                generation_id,
                &[],
                &[],
            );
            let outcome = execute_plan(&plan);
            assert_eq!(outcome, MaterialisationOutcome::Refused);
            assert_eq!(outcome.tier(), None);
            assert_eq!(outcome.generation_id(), None);
            assert!(outcome.fragments().is_empty());
            assert!(outcome.missing().is_empty());
            assert!(!outcome.is_servable());
            assert!(!plan_is_servable(&plan));
        }

        // Surrounding whitespace does not hide the id the planner records.
        let plan = hand_plan(
            MaterialisationTier::CachedGeneration,
            Some(" g-1 "),
            &[],
            &[],
        );
        assert_eq!(
            execute_plan(&plan),
            MaterialisationOutcome::Cached {
                generation_id: "g-1".to_owned()
            }
        );

        // A cached generation supersedes the fragments, so a plan listing
        // some contradicts its own tier.
        for plan in [
            hand_plan(
                MaterialisationTier::CachedGeneration,
                Some("g-1"),
                &["frag-a"],
                &[],
            ),
            hand_plan(
                MaterialisationTier::CachedGeneration,
                Some("g-1"),
                &[],
                &["frag-a"],
            ),
        ] {
            assert_eq!(execute_plan(&plan), MaterialisationOutcome::Refused);
            assert!(!plan_is_servable(&plan));
        }
    }

    #[test]
    fn execute_refuses_a_reuse_plan_that_reuses_nothing_or_still_misses_fragments() {
        for plan in [
            // Reuses nothing: nothing was actually reused.
            hand_plan(MaterialisationTier::FragmentReuse, None, &[], &[]),
            // Still missing a fragment despite claiming reuse.
            hand_plan(
                MaterialisationTier::FragmentReuse,
                None,
                &["frag-a"],
                &["frag-b"],
            ),
            // Names a generation a reuse plan must not carry.
            hand_plan(
                MaterialisationTier::FragmentReuse,
                Some("g-1"),
                &["frag-a"],
                &[],
            ),
        ] {
            assert_eq!(execute_plan(&plan), MaterialisationOutcome::Refused);
            assert!(!plan_is_servable(&plan));
        }
    }

    #[test]
    fn execute_refuses_a_cold_plan_claiming_reuse_or_a_generation() {
        for plan in [
            hand_plan(
                MaterialisationTier::ColdParse,
                None,
                &["frag-a"],
                &["frag-b"],
            ),
            hand_plan(
                MaterialisationTier::ColdParse,
                Some("g-1"),
                &[],
                &["frag-b"],
            ),
        ] {
            // Refused outright, rather than silently dropping the claim or
            // reporting reuse that a cold parse never earned.
            assert_eq!(execute_plan(&plan), MaterialisationOutcome::Refused);
            assert!(!plan_is_servable(&plan));
        }
    }

    #[test]
    fn audit_plan_reports_each_tier_and_refusal_exactly() {
        // Cached: servable, the cached label, and its recorded cost units.
        let cached = audited_hand_plan(
            MaterialisationTier::CachedGeneration,
            Some("g-1"),
            &[],
            &[],
            0,
        );
        assert_eq!(
            audit_plan(&cached),
            PlanAudit {
                servable: true,
                tier_label: "cached_generation",
                cost_units: 0,
            }
        );

        // Reuse: servable, the reuse label, cost read from the plan field.
        let reuse = audited_hand_plan(
            MaterialisationTier::FragmentReuse,
            None,
            &["frag-a", "frag-b"],
            &[],
            2,
        );
        assert_eq!(
            audit_plan(&reuse),
            PlanAudit {
                servable: true,
                tier_label: "fragment_reuse",
                cost_units: 2,
            }
        );

        // Cold: servable at a parse, the cold label, the cold cost units.
        let cold = audited_hand_plan(MaterialisationTier::ColdParse, None, &[], &["frag-b"], 8);
        assert_eq!(
            audit_plan(&cold),
            PlanAudit {
                servable: true,
                tier_label: "cold_parse",
                cost_units: 8,
            }
        );

        // Refused: the plan still reports its own tier label and cost, but
        // servability comes from execute_plan, which refuses a cold plan
        // that names a generation it never earned.
        let refused = audited_hand_plan(
            MaterialisationTier::ColdParse,
            Some("g-1"),
            &[],
            &["frag-b"],
            3,
        );
        assert_eq!(
            audit_plan(&refused),
            PlanAudit {
                servable: false,
                tier_label: "cold_parse",
                cost_units: 3,
            }
        );
    }

    #[test]
    fn outcome_text_renders_each_variant_exactly() {
        let query = query_at("c1");

        // Cached: the retained generation's id is named.
        let cached = vec![cached_generation("c1", "g-1")];
        let plan = plan_materialisation(&query, &cached, &BTreeMap::new(), &needed(&["frag-x"]));
        assert_eq!(
            render_outcome_text(&execute_plan(&plan)),
            "cached generation=g-1"
        );

        // Reused: the assembled fragments are comma-joined.
        let index = fragment_index(&[("frag-a", "c1", "blob-a"), ("frag-b", "c1", "blob-b")]);
        let plan = plan_materialisation(&query, &[], &index, &needed(&["frag-b", "frag-a"]));
        assert_eq!(
            render_outcome_text(&execute_plan(&plan)),
            "reused fragments=frag-a,frag-b"
        );

        // Cold with a shortage: the missing fragments are comma-joined.
        let index = fragment_index(&[("frag-a", "c1", "blob-a")]);
        let plan = plan_materialisation(&query, &[], &index, &needed(&["frag-a", "frag-b"]));
        assert_eq!(
            render_outcome_text(&execute_plan(&plan)),
            "cold parse missing=frag-b"
        );

        // Cold with nothing to parse: an explicit `none`, not a blank tail.
        let plan = plan_materialisation(&query, &[], &BTreeMap::new(), &[]);
        assert_eq!(
            render_outcome_text(&execute_plan(&plan)),
            "cold parse missing=none"
        );

        // Refused: no tier and no payload, just the refusal word.
        let plan = hand_plan(MaterialisationTier::CachedGeneration, Some(" "), &[], &[]);
        assert_eq!(render_outcome_text(&execute_plan(&plan)), "refused");
    }

    fn continuity_event(version: SymbolVersion) -> ContinuityEvent {
        ContinuityEvent::new(version)
    }

    #[test]
    fn continuity_clean_sequence_is_ok() {
        // The starting generation is unconstrained; each step advances
        // exactly one generation and continues its predecessor, by
        // signature match first and then by body match alone.
        let events = [
            continuity_event(version(
                "v7",
                7,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v8",
                8,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-a",
                "body-b",
            )),
            continuity_event(version(
                "v9",
                9,
                "collect",
                None,
                "src/pay.rs",
                12,
                "sig-b",
                "body-b",
            )),
        ];

        let report = check_continuity(&events);
        assert_eq!(report, ContinuityReport::Ok);
        assert!(report.is_ok());
        assert_eq!(report.failure_index(), None);
        // The event's generation is its version's generation, read once.
        assert_eq!(events[1].generation(), 8);
        assert_eq!(events[1].generation(), events[1].version.generation);
    }

    #[test]
    fn continuity_gap_is_reported_at_the_first_gap_index() {
        let events = [
            continuity_event(version(
                "v1",
                1,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v2",
                2,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-a",
                "body-b",
            )),
            continuity_event(version(
                "v4",
                4,
                "charge",
                None,
                "src/pay.rs",
                15,
                "sig-a",
                "body-c",
            )),
            continuity_event(version(
                "v5",
                5,
                "charge",
                None,
                "src/pay.rs",
                18,
                "sig-a",
                "body-d",
            )),
        ];

        // Generation 3 was never claimed; the consistent 4-to-5 step after
        // the gap does not repair it, and the gap is at the later event.
        let report = check_continuity(&events);
        assert_eq!(
            report,
            ContinuityReport::Gap {
                index: 2,
                expected_generation: 3,
                found_generation: 4,
            }
        );
        assert!(!report.is_ok());
        assert_eq!(report.failure_index(), Some(2));
    }

    #[test]
    fn continuity_out_of_order_and_duplicate_generations_are_detected() {
        let decreasing = [
            continuity_event(version(
                "v5",
                5,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v4",
                4,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-a",
                "body-b",
            )),
        ];
        let report = check_continuity(&decreasing);
        assert_eq!(
            report,
            ContinuityReport::OutOfOrder {
                index: 1,
                previous_generation: 5,
                found_generation: 4,
            }
        );
        assert_eq!(report.failure_index(), Some(1));

        // Repeating a generation is not advancing by one, so it is out of
        // order rather than a gap.
        let duplicate = [
            continuity_event(version(
                "v5",
                5,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v5b",
                5,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-a",
                "body-b",
            )),
        ];
        assert_eq!(
            check_continuity(&duplicate),
            ContinuityReport::OutOfOrder {
                index: 1,
                previous_generation: 5,
                found_generation: 5,
            }
        );
    }

    #[test]
    fn continuity_empty_and_single_event_sequences_are_ok() {
        let report = check_continuity(&[]);
        assert_eq!(report, ContinuityReport::Ok);
        assert!(report.is_ok());
        assert_eq!(report.failure_index(), None);

        let single = [continuity_event(version(
            "v1",
            1,
            "charge",
            None,
            "src/pay.rs",
            10,
            "sig-a",
            "body-a",
        ))];
        assert_eq!(check_continuity(&single), ContinuityReport::Ok);
    }

    #[test]
    fn continuity_broken_link_is_detected_when_generations_are_consecutive() {
        // Consecutive generations whose hashes match neither clause of the
        // shared predicate: the link, not the sequence, is broken.
        let events = [
            continuity_event(version(
                "v1",
                1,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v2",
                2,
                "charge",
                Some("Billing"),
                "src/pay.rs",
                12,
                "sig-z",
                "body-z",
            )),
        ];
        let report = check_continuity(&events);
        assert_eq!(report, ContinuityReport::BrokenLink { index: 1 });
        assert!(!report.is_ok());
        assert_eq!(report.failure_index(), Some(1));

        // At a step with both faults, the generation fault is reported:
        // the sequence must be walkable before its links mean anything.
        let gapped = [
            continuity_event(version(
                "v1",
                1,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v3",
                3,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-z",
                "body-z",
            )),
        ];
        assert_eq!(
            check_continuity(&gapped),
            ContinuityReport::Gap {
                index: 1,
                expected_generation: 2,
                found_generation: 3,
            }
        );
    }

    #[test]
    fn continuity_report_text_renders_each_variant_exactly() {
        let ok_events = [
            continuity_event(version(
                "v1",
                1,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v2",
                2,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-a",
                "body-b",
            )),
        ];
        assert_eq!(
            render_continuity_text(&check_continuity(&ok_events)),
            "continuity: ok"
        );

        let gap_events = [
            continuity_event(version(
                "v1",
                1,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v3",
                3,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-a",
                "body-b",
            )),
        ];
        assert_eq!(
            render_continuity_text(&check_continuity(&gap_events)),
            "continuity: gap at index 1 expected generation 2 found 3"
        );

        let out_of_order_events = [
            continuity_event(version(
                "v5",
                5,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v4",
                4,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-a",
                "body-b",
            )),
        ];
        assert_eq!(
            render_continuity_text(&check_continuity(&out_of_order_events)),
            "continuity: out-of-order at index 1 previous generation 5 found 4"
        );

        let broken_link_events = [
            continuity_event(version(
                "v1",
                1,
                "charge",
                None,
                "src/pay.rs",
                10,
                "sig-a",
                "body-a",
            )),
            continuity_event(version(
                "v2",
                2,
                "charge",
                None,
                "src/pay.rs",
                12,
                "sig-z",
                "body-z",
            )),
        ];
        assert_eq!(
            render_continuity_text(&check_continuity(&broken_link_events)),
            "continuity: broken-link at index 1"
        );
    }
}
