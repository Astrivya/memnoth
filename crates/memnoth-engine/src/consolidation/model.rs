/// How two entities were judged to be the same thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuplicateReason {
    /// Identical comparison forms — `Postgres` and `postgres`.
    SameCanonical,
    /// One form is the other plus at most two characters — `user`/`users`,
    /// `postgres`/`postgresql`. Bounded on purpose: a loose prefix rule starts
    /// pairing unrelated names, and every false pair costs a human a review.
    PrefixVariant,
}
impl DuplicateReason {
    /// Stable string form of the reason, as it appears in a report.
    pub fn as_str(self) -> &'static str {
        match self {
            DuplicateReason::SameCanonical => "same_canonical",
            DuplicateReason::PrefixVariant => "prefix_variant",
        }
    }
}
/// One pair a human should look at, with both live entities attached.
#[derive(Debug, Clone)]
pub struct DuplicateCandidate {
    /// Which rule flagged the pair.
    pub reason: DuplicateReason,
    /// One of the two entities, as it appeared in the scan.
    pub left: Entity,
    /// The other entity of the pair.
    pub right: Entity,
}
/// What a merge did, counted rather than asserted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeOutcome {
    /// Id of the consolidation job the merge was recorded under.
    pub job_id: i64,
    /// The surviving entity.
    pub into: i64,
    /// The entity that was closed.
    pub from: i64,
    /// Relations moved from the closed entity onto the survivor.
    pub relations_repointed: usize,
    /// Relations that became duplicates or self-loops and were dropped, with
    /// the surviving edge kept.
    pub relations_collapsed: usize,
    /// Observations moved from the closed entity onto the survivor.
    pub observations_moved: usize,
    /// Access counts summed across both entities.
    pub accesses_merged: i64,
    /// Canonical-name aliases the merge recorded.
    pub aliases_added: Vec<String>,
}
/// W1 write-time triage verdict (Graphiti offset-index shape, zero-LLM).
/// Exact pre-pass + candidate scope decide without a model; W2 adds the LLM
/// call on top of the same categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriageVerdict {
    /// Same endpoint, same normalized content — merge/dedupe.
    Duplicate,
    /// Overlapping intervals with conflicting content — link, don't overwrite.
    Contradiction,
    /// Default: unrelated event — preserve as new.
    Neither,
}
impl TriageVerdict {
    /// Stable string form for metrics (triage accuracy per class).
    pub fn as_str(self) -> &'static str {
        match self {
            TriageVerdict::Duplicate => "duplicate",
            TriageVerdict::Contradiction => "contradiction",
            TriageVerdict::Neither => "neither",
        }
    }
}
/// A live row reduced to what the dup pre-pass reads: the canonical name, the
/// summary, and the validity window it overlaps.
type LiveSameKind = (Option<String>, Option<String>, i64, Option<i64>);
/// The same row plus the kind it belongs to, for the global collision scan.
type GlobalCandidate = (String, Option<String>, Option<String>, i64, Option<i64>);
/// W2 runner tunables (phase spec: batch loader 50, LLM batch 8/call).
pub const CONSOLIDATION_BATCH_LIMIT: usize = 50;
/// Max candidates per LLM triage call.
pub const LLM_BATCH_SIZE: usize = 8;
/// Near-dup cosine threshold: merge-or-keep with evidence fold at/above.
pub const NEAR_DUP_COSINE: f64 = 0.97;
/// Observation-history bound per entity (bounded trim, never delete).
pub const OBSERVATION_HISTORY_KEEP: usize = 20;
/// One candidate in a write-time triage call.
#[derive(Debug, Clone)]
pub struct TriageCandidate {
    /// Offset index into the request's candidate list (what the LLM returns).
    pub idx: usize,
    /// Live entity id behind the candidate.
    pub entity_id: i64,
    /// Normalized comparison form.
    pub canonical: String,
    /// Stored summary (empty when none).
    pub summary: String,
    /// Entity kind string (the endpoint scope).
    pub endpoint: String,
}
/// Input to one triage call: the newcomer plus its candidate set.
#[derive(Debug, Clone)]
pub struct TriageRequest {
    /// Newcomer kind string.
    pub new_kind: String,
    /// Newcomer normalized form.
    pub new_canonical: String,
    /// Newcomer summary (empty when none).
    pub new_summary: String,
    /// Candidates with stable offset indices.
    pub candidates: Vec<TriageCandidate>,
}
/// Output of one triage call: offset indices only. The engine range-validates
/// before applying — an out-of-range or doubly-claimed index is refused, never
/// applied.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TriageResponse {
    /// Candidate offsets judged duplicates of the newcomer.
    pub dup_idx: Vec<usize>,
    /// Candidate offsets judged contradicted by the newcomer.
    pub contradicted_idx: Vec<usize>,
}
/// Outcome of one runner batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsolidationOutcome {
    /// Rows scanned (batch size).
    pub scanned: usize,
    /// Rows refined in place (neither verdict: marked + proof bumped).
    pub refined: usize,
    /// New rows created (dup contradiction paths that open successors).
    pub created: usize,
    /// Merges applied.
    pub merged: usize,
    /// Contradiction journeys synthesized.
    pub contradicted: usize,
    /// Skipped by stale-verify (already consolidated under this watermark).
    pub skipped_stale: usize,
    /// Eligible candidate ids the policy plan deferred past this run
    /// (over a cap). Empty when no policy was supplied, and empty when
    /// nothing was deferred; candidates excluded by kind or watermark
    /// are not deferred and do not appear here.
    pub deferred_ids: Vec<i64>,
    /// Suggested actions recorded as proposals instead of applied,
    /// under a propose-only resolved autonomy. Zero on the apply path
    /// (including the no-policy path).
    pub proposed: usize,
}
/// The journal entry for one merge, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRecord {
    /// Id of the consolidation job the action belongs to.
    pub job_id: i64,
    /// Which step of the merge the row records, e.g. `merge_entity`.
    pub action_type: String,
    /// Name of the entity the step was applied to — the absorbed one.
    pub target: String,
    /// Wall-clock milliseconds at which the merge was applied.
    pub applied_at: i64,
}
