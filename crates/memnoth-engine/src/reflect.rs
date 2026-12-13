//! Reflection: derive a higher-level belief from the observations a vault
//! already holds, with provenance and without an LLM.
//!
//! # Why this exists
//!
//! A vault that only appends facts grows without ever learning. Some systems
//! abstract inside a model call: the input is a prompt, the output is a
//! rewritten memory, and the link between the two is not inspectable. That is
//! the one thing this lane refuses to copy.
//!
//! A reflection here is **arithmetic over rows that already exist**:
//!
//! - group an entity's current observations by `kind`,
//! - for every group at or above [`ReflectPolicy::min_sources`], synthesize one
//!   reflection whose content names the group and its sources,
//! - give it a confidence derived from its sources (never above the best of
//!   them), and
//! - enqueue it as a proposal, never as a belief: a reflection is an inference
//!   nobody stated, so it waits in the proposals queue — invisible to
//!   recall/search — until a person accepts it through the normal proposal
//!   path. A second pass over an unchanged vault joins the open proposal (or
//!   skips an already-accepted identical reflection) instead of duplicating it.
//!
//! # Provenance
//!
//! The `observations` table has no metadata column on purpose — a claim's
//! provenance is part of the claim. A reflection therefore carries its source
//! ids in its own text (`from observations #3, #4, #7`), which means provenance
//! survives search, export and copy-paste, and needs no migration to exist.
//! The proposal that carries it records the same source ids, the origin kind
//! (`reflection`) and the extractor identity in its provenance JSON, so the
//! queue card can show where the claim came from before anyone accepts it.
//!
//! # Idempotency
//!
//! Content is built deterministically from ids and text, so a second run over an
//! unchanged vault produces the same content and writes nothing. That property
//! is asserted by test, because a reflection pass that duplicates itself every
//! turn would be worse than no reflection pass at all.
//!
//! # Dreaming (the batch producer over this module)
//!
//! [`dream_propose`] is the deterministic-first sleep-time producer: it takes
//! no model call, gathers the observations (accepted reflections included)
//! that are still believed at `now` for the entities in a [`DreamScope`],
//! clusters them by entity, and enqueues one consolidation proposal per
//! cluster at or above the source floor. Like a reflection, a dream item is
//! a proposal, not a belief — it lives only in the proposals queue, carries
//! `origin_kind: "dream"` and its parent observation ids in provenance, and
//! is invisible to recall/search until a person accepts it through the
//! normal proposal path. The proposals substrate has no supersede column
//! (its knobs are owner and effective time), so parent linkage rides in
//! provenance and acceptance does not close the parents; a consolidation
//! summarises its parents, it does not replace them.
//!
//! Run size reuses the consolidation runner's existing caps rather than
//! inventing new ones: at most
//! [`CONSOLIDATION_BATCH_LIMIT`](crate::consolidation::CONSOLIDATION_BATCH_LIMIT)
//! items per run and at most
//! [`OBSERVATION_HISTORY_KEEP`](crate::consolidation::OBSERVATION_HISTORY_KEEP)
//! parents per entity cluster, both clamped in [`DreamPolicy`].

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::consolidation::{CONSOLIDATION_BATCH_LIMIT, OBSERVATION_HISTORY_KEEP};
use crate::model::{Entity, Observation};
use crate::store::MemoryEngine;

/// Observation kinds that carry enough signal to be worth reflecting on.
pub const REFLECTABLE_KINDS: [&str; 3] = ["fact", "decision", "gotcha"];

/// The kind stamped on a synthesized reflection: the proposal kind while it
/// waits in the queue, and the observation kind once a person accepts it.
pub const REFLECTION_KIND: &str = "reflection";

/// The proposal/observation kind of a dream consolidation item.
pub const DREAM_KIND: &str = "consolidation";

/// The `origin_kind` recorded in a dream item's provenance.
pub const DREAM_ORIGIN_KIND: &str = "dream";

/// Tunables for one reflection pass.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReflectPolicy {
    /// Minimum observations of one kind before a reflection is worth proposing.
    /// Values below `2` are clamped: a reflection of a single row is a copy.
    pub min_sources: usize,
    /// Kinds to reflect on. Empty → [`REFLECTABLE_KINDS`].
    pub kinds: Vec<String>,
    /// How many source texts appear in the reflection body.
    pub max_quoted: usize,
    /// Character cap per quoted source.
    pub quote_chars: usize,
}

impl Default for ReflectPolicy {
    fn default() -> Self {
        Self {
            min_sources: 3,
            kinds: REFLECTABLE_KINDS.iter().map(|s| s.to_string()).collect(),
            max_quoted: 3,
            quote_chars: 72,
        }
    }
}

/// One synthesized reflection, and whether this run was the one that
/// enqueued it. A reflection is a proposal, not a belief: `proposal_id`
/// names the queue card, and no observation exists until a person accepts it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reflection {
    /// Entity the reflection belongs to.
    pub entity_id: i64,
    /// Entity name at pass time.
    pub entity_name: String,
    /// Kind of the sources it was built from (`fact`, `decision`, …).
    pub source_kind: String,
    /// The enqueued proposal id (`None` on a dry run, or when an identical
    /// reflection is already believed).
    pub proposal_id: Option<i64>,
    /// The synthesized text, including its provenance clause.
    pub content: String,
    /// Ids of the observations it was built from.
    pub sources: Vec<i64>,
    /// Derived confidence (never above the best source).
    pub confidence: f64,
    /// `false` on a dry run, or when an identical reflection was already
    /// proposed (joined) or already believed.
    pub created: bool,
}

/// Confidence of a reflection over `sources`.
///
/// The mean of the sources, discounted by corroboration breadth
/// (`n/(n+1)`) and capped below the best source: a claim about claims is never
/// stronger than the claims it summarises. The discount is deliberate — three
/// weak facts do not add up to one strong fact, they add up to a weak theme.
pub fn reflection_confidence(sources: &[Observation]) -> f64 {
    if sources.is_empty() {
        return 0.0;
    }
    let mean = sources
        .iter()
        .map(|o| o.confidence.clamp(0.0, 1.0))
        .sum::<f64>()
        / sources.len() as f64;
    let n = sources.len() as f64;
    let corroboration = n / (n + 1.0);
    let best = sources
        .iter()
        .map(|o| o.confidence.clamp(0.0, 1.0))
        .fold(0.0_f64, f64::max);
    (mean * corroboration).min(best).clamp(0.0, 1.0)
}

/// Build the reflection text for a group. Pure and total, so the same inputs
/// always produce the same bytes — the property idempotency rests on.
pub fn reflection_text(
    entity_name: &str,
    kind: &str,
    sources: &[Observation],
    policy: &ReflectPolicy,
) -> String {
    let plural = if sources.len() == 1 { "" } else { "s" };
    let mut quoted: Vec<String> = sources
        .iter()
        .take(policy.max_quoted.max(1))
        .map(|o| {
            let text: String = o.content.chars().take(policy.quote_chars.max(1)).collect();
            text.replace('\n', " ")
        })
        .collect();
    if sources.len() > quoted.len() {
        quoted.push(format!("+{} more", sources.len() - quoted.len()));
    }
    let ids = sources
        .iter()
        .map(|o| format!("#{}", o.id))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "{} {}{} about {}: {} (from observations {})",
        sources.len(),
        kind,
        plural,
        entity_name,
        quoted.join(" | "),
        ids
    )
}

/// Reflect one entity at instant `now`.
///
/// Only observations valid at `now` are read, so a superseded or contradicted
/// fact stops contributing the moment it is invalidated — a reflection is a
/// claim about current beliefs. `apply == true` enqueues one proposal per
/// due group (never an observation); `apply == false` plans without writing.
pub fn reflect_entity(
    engine: &MemoryEngine,
    entity_id: i64,
    now: i64,
    policy: &ReflectPolicy,
    apply: bool,
) -> Result<Vec<Reflection>> {
    let Some(entity) = engine.entity_at(entity_id, now)? else {
        return Ok(Vec::new());
    };
    let observations = engine.observations_for(entity_id, now)?;
    let existing = existing_contents(engine, entity_id, now)?;
    let kinds: Vec<String> = if policy.kinds.is_empty() {
        REFLECTABLE_KINDS.iter().map(|s| s.to_string()).collect()
    } else {
        policy.kinds.clone()
    };

    let mut out = Vec::new();
    for kind in kinds {
        let mut sources: Vec<&Observation> = observations
            .iter()
            .filter(|o| o.kind == kind && o.kind != REFLECTION_KIND)
            .collect();
        if sources.len() < policy.min_sources.max(2) {
            continue;
        }
        // Stable order by id: the same vault must produce the same text.
        sources.sort_by_key(|o| o.id);
        let owned: Vec<Observation> = sources.into_iter().cloned().collect();
        let content = reflection_text(&entity.name, &kind, &owned, policy);
        let confidence = reflection_confidence(&owned);
        if existing.contains(&content) {
            // Already believed (an accepted reflection, or a grandfathered
            // pre-gate row): there is nothing to propose again.
            out.push(Reflection {
                entity_id,
                entity_name: entity.name.clone(),
                source_kind: kind.clone(),
                proposal_id: None,
                content,
                sources: owned.iter().map(|o| o.id).collect(),
                confidence,
                created: false,
            });
            continue;
        }
        // The one write path: enqueue a proposal through the same substrate
        // every other inferred write uses. Proposal dedupe (content hash +
        // canonical entity, while the first card is still open) is the
        // idempotency key here, so a second pass joins the open card instead
        // of writing a second belief. No observation is written; recall and
        // search cannot see a proposal.
        let (proposal_id, created) = if apply {
            let provenance = serde_json::json!({
                "origin_kind": "reflection",
                "extractor_id": "reflect",
                "extractor_version": env!("CARGO_PKG_VERSION"),
                "source_kind": kind,
                "sources": owned.iter().map(|o| o.id).collect::<Vec<_>>(),
            })
            .to_string();
            let (id, created) = engine.propose_belief_with(
                &entity.name,
                entity.kind,
                &content,
                REFLECTION_KIND,
                confidence,
                &provenance,
                now,
                None,
                None,
            )?;
            (Some(id), created)
        } else {
            (None, false)
        };
        out.push(Reflection {
            entity_id,
            entity_name: entity.name.clone(),
            source_kind: kind,
            proposal_id,
            content,
            sources: owned.iter().map(|o| o.id).collect(),
            confidence,
            created,
        });
    }
    Ok(out)
}

/// Reflect every current entity.
///
/// Entities are visited in id order so a pass is reproducible; [`reflect_entity`]
/// decides per entity whether anything is due.
pub fn reflect_all(
    engine: &MemoryEngine,
    now: i64,
    policy: &ReflectPolicy,
    apply: bool,
) -> Result<Vec<Reflection>> {
    let mut out = Vec::new();
    for entity in engine.entities_current()? {
        out.extend(reflect_entity(engine, entity.id, now, policy, apply)?);
    }
    Ok(out)
}

/// Which entities one dream run covers. The engine has no scope column of
/// its own, so a scope is expressed in the vocabulary the rest of this
/// module already uses: entity ids.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DreamScope {
    /// Every entity believed at `now`.
    All,
    /// One entity, by id.
    Entity(i64),
    /// An explicit set of entities, by id (duplicates are collapsed).
    Entities(Vec<i64>),
}

/// Tunables for one dream run. The caps default to the consolidation
/// runner's own constants and are clamped to them, so a caller can ask for
/// less than a batch but never for more than the established limits allow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DreamPolicy {
    /// Source floor and quoting rules, shared with reflection passes.
    pub reflect: ReflectPolicy,
    /// Max consolidation items emitted per run, clamped to
    /// [`CONSOLIDATION_BATCH_LIMIT`].
    pub max_items: usize,
    /// Max parent observations considered per entity cluster, clamped to
    /// [`OBSERVATION_HISTORY_KEEP`]. The most recent parents win.
    pub max_parents: usize,
    /// Optional recency window in milliseconds: only observations with
    /// `valid_from >= now - window_ms` are gathered. `None` gathers every
    /// observation still believed at `now`.
    pub window_ms: Option<i64>,
}

impl Default for DreamPolicy {
    fn default() -> Self {
        Self {
            reflect: ReflectPolicy::default(),
            max_items: CONSOLIDATION_BATCH_LIMIT,
            max_parents: OBSERVATION_HISTORY_KEEP,
            window_ms: None,
        }
    }
}

/// One planned or enqueued dream item: a consolidation proposal over the
/// parent observations of a single entity. Like [`Reflection`], it is a
/// proposal, not a belief, until a person accepts it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DreamItem {
    /// Entity the item belongs to.
    pub entity_id: i64,
    /// Entity name at run time.
    pub entity_name: String,
    /// The enqueued proposal id (`None` on a dry run, or when an identical
    /// item is already believed).
    pub proposal_id: Option<i64>,
    /// The synthesized consolidation text, including its provenance clause.
    pub content: String,
    /// Ids of the observations it was built from (the provenance `parents`).
    pub parents: Vec<i64>,
    /// Derived confidence (never above the best parent), computed with
    /// [`reflection_confidence`].
    pub confidence: f64,
    /// `false` on a dry run, when an open identical proposal was joined, or
    /// when an identical item was already believed.
    pub created: bool,
}

/// What one dream run planned or enqueued. Counts make the producer's
/// restraint visible: clusters below the source floor and clusters dropped
/// by the batch cap are reported, never silently swallowed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DreamReport {
    /// `true` when the run planned without writing.
    pub dry_run: bool,
    /// Entities in scope that were considered.
    pub entities_considered: usize,
    /// Observations gathered as candidate parents across the scope (after
    /// the window filter, before the per-cluster parent cap; consolidation
    /// items themselves are never parents).
    pub observations_seen: usize,
    /// In-scope entities whose cluster was below the source floor.
    pub below_floor: usize,
    /// Eligible clusters not emitted because the per-run item cap was hit.
    pub capped_items: usize,
    /// The planned or enqueued items, in entity-id order.
    pub items: Vec<DreamItem>,
}

impl DreamReport {
    /// How many items this run actually enqueued as new proposals.
    pub fn created_count(&self) -> usize {
        self.items.iter().filter(|item| item.created).count()
    }
}

/// Build the consolidation text for one entity cluster. Pure and total, so
/// the same inputs always produce the same bytes — the property the
/// proposal dedupe rests on.
pub fn dream_text(entity_name: &str, sources: &[Observation], policy: &DreamPolicy) -> String {
    let plural = if sources.len() == 1 { "" } else { "s" };
    let mut quoted: Vec<String> = sources
        .iter()
        .take(policy.reflect.max_quoted.max(1))
        .map(|o| {
            let text: String = o
                .content
                .chars()
                .take(policy.reflect.quote_chars.max(1))
                .collect();
            text.replace('\n', " ")
        })
        .collect();
    if sources.len() > quoted.len() {
        quoted.push(format!("+{} more", sources.len() - quoted.len()));
    }
    let ids = sources
        .iter()
        .map(|o| format!("#{}", o.id))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "consolidation of {} observation{} about {}: {} (from observations {})",
        sources.len(),
        plural,
        entity_name,
        quoted.join(" | "),
        ids
    )
}

fn dream_scope_entities(
    engine: &MemoryEngine,
    scope: &DreamScope,
    now: i64,
) -> Result<Vec<Entity>> {
    let mut entities: Vec<Entity> = match scope {
        DreamScope::All => engine.entities_as_of(now)?,
        DreamScope::Entity(id) => engine.entity_at(*id, now)?.into_iter().collect(),
        DreamScope::Entities(ids) => {
            let mut found = Vec::new();
            for id in ids {
                if let Some(entity) = engine.entity_at(*id, now)? {
                    found.push(entity);
                }
            }
            found
        }
    };
    entities.sort_by_key(|e| e.id);
    entities.dedup_by_key(|e| e.id);
    Ok(entities)
}

/// Run one deterministic dream pass over `scope` at instant `now` with the
/// default [`DreamPolicy`], enqueueing consolidation proposals. No model
/// call is made; see [`dream_propose_with_policy`].
pub fn dream_propose(engine: &MemoryEngine, scope: &DreamScope, now: i64) -> Result<DreamReport> {
    dream_propose_with_policy(engine, scope, now, &DreamPolicy::default(), true)
}

/// Run one deterministic dream pass over `scope` at instant `now`.
///
/// Gathers the observations still believed at `now` (accepted beliefs,
/// accepted reflections included; consolidation items are never re-dreamed),
/// clusters them by entity, and emits one consolidation proposal per
/// cluster at or above the reflect source floor via
/// [`MemoryEngine::propose_belief_with`]. Each item's provenance records
/// `origin_kind: "dream"`, the extractor identity and `parents` — the
/// source observation ids. The substrate offers no supersede linkage, so
/// parents are summarised, never closed, when an item is accepted later.
///
/// `apply == false` is a dry run: the same report is planned and nothing
/// is written. Items per run and parents per cluster are clamped to
/// [`CONSOLIDATION_BATCH_LIMIT`] and [`OBSERVATION_HISTORY_KEEP`].
pub fn dream_propose_with_policy(
    engine: &MemoryEngine,
    scope: &DreamScope,
    now: i64,
    policy: &DreamPolicy,
    apply: bool,
) -> Result<DreamReport> {
    let max_items = policy.max_items.clamp(1, CONSOLIDATION_BATCH_LIMIT);
    let max_parents = policy.max_parents.clamp(1, OBSERVATION_HISTORY_KEEP);
    let floor = policy.reflect.min_sources.max(2);
    let window_from = policy.window_ms.map(|w| now.saturating_sub(w.max(0)));

    let entities = dream_scope_entities(engine, scope, now)?;
    let mut report = DreamReport {
        dry_run: !apply,
        entities_considered: entities.len(),
        observations_seen: 0,
        below_floor: 0,
        capped_items: 0,
        items: Vec::new(),
    };

    for entity in &entities {
        let believed = engine.observations_for(entity.id, now)?;
        // An identical item that is already believed needs no new card.
        let believed_contents: std::collections::HashSet<String> = believed
            .iter()
            .filter(|o| o.kind == DREAM_KIND)
            .map(|o| o.content.clone())
            .collect();
        let mut parents: Vec<Observation> = believed
            .into_iter()
            .filter(|o| o.kind != DREAM_KIND)
            .filter(|o| window_from.is_none_or(|from| o.valid_from >= from))
            .collect();
        report.observations_seen += parents.len();
        if parents.len() < floor {
            report.below_floor += 1;
            continue;
        }
        if report.items.len() >= max_items {
            report.capped_items += 1;
            continue;
        }
        // Most recent parents first (the per-cluster cap), then id order so
        // the same vault produces the same text.
        parents.sort_by(|a, b| {
            b.valid_from
                .cmp(&a.valid_from)
                .then_with(|| b.id.cmp(&a.id))
        });
        parents.truncate(max_parents);
        parents.sort_by_key(|o| o.id);

        let content = dream_text(&entity.name, &parents, policy);
        let confidence = reflection_confidence(&parents);
        let parent_ids: Vec<i64> = parents.iter().map(|o| o.id).collect();
        if believed_contents.contains(&content) {
            report.items.push(DreamItem {
                entity_id: entity.id,
                entity_name: entity.name.clone(),
                proposal_id: None,
                content,
                parents: parent_ids,
                confidence,
                created: false,
            });
            continue;
        }
        // The one write path, shared with every other inferred write.
        // Proposal dedupe (content hash + canonical entity while the card
        // is open) is the idempotency key: a second run joins the open
        // card instead of writing a second one. No observation is written,
        // so recall and search cannot see the draft.
        let (proposal_id, created) = if apply {
            let provenance = serde_json::json!({
                "origin_kind": DREAM_ORIGIN_KIND,
                "extractor_id": "dream",
                "extractor_version": env!("CARGO_PKG_VERSION"),
                "parents": parent_ids,
                "entity_id": entity.id,
            })
            .to_string();
            let (id, created) = engine.propose_belief_with(
                &entity.name,
                entity.kind,
                &content,
                DREAM_KIND,
                confidence,
                &provenance,
                now,
                None,
                None,
            )?;
            (Some(id), created)
        } else {
            (None, false)
        };
        report.items.push(DreamItem {
            entity_id: entity.id,
            entity_name: entity.name.clone(),
            proposal_id,
            content,
            parents: parent_ids,
            confidence,
            created,
        });
    }
    Ok(report)
}

/// Current reflection observations attached to an entity.
pub fn reflections_for(
    engine: &MemoryEngine,
    entity_id: i64,
    as_of: i64,
) -> Result<Vec<Observation>> {
    Ok(engine
        .observations_for(entity_id, as_of)?
        .into_iter()
        .filter(|o| o.kind == REFLECTION_KIND)
        .collect())
}

/// Contents of reflections already current for `entity_id` — the idempotency key.
fn existing_contents(
    engine: &MemoryEngine,
    entity_id: i64,
    now: i64,
) -> Result<std::collections::HashSet<String>> {
    Ok(reflections_for(engine, entity_id, now)?
        .into_iter()
        .map(|o| o.content)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::EntityKind;

    fn engine() -> MemoryEngine {
        MemoryEngine::open_in_memory().expect("in-memory vault")
    }

    fn seed(engine: &MemoryEngine, name: &str, now: i64) -> i64 {
        let id = engine
            .add_entity(EntityKind::Concept, name, 0.8, now)
            .expect("add");
        for (i, text) in ["one", "two", "three"].iter().enumerate() {
            engine
                .add_observation(id, text, "fact", 0.6 + i as f64 * 0.1, now)
                .expect("observation");
        }
        id
    }

    #[test]
    fn three_facts_become_one_reflection_proposal_with_provenance() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        let policy = ReflectPolicy::default();

        let made = reflect_entity(&e, id, now, &policy, true).expect("reflect");
        assert_eq!(made.len(), 1);
        assert!(made[0].created);
        assert!(made[0].proposal_id.is_some());
        assert_eq!(made[0].sources.len(), 3);
        assert!(made[0].content.contains("from observations #"));
        // Never stronger than the best source, never above 1.0.
        assert!(made[0].confidence <= 0.8);
        assert!(made[0].confidence > 0.0);

        // The reflection landed as a proposal, not a belief: no reflection
        // observation exists, and the queue card carries the origin, the
        // extractor and the parent observation ids.
        assert!(reflections_for(&e, id, now).expect("stored").is_empty());
        let queue = e.list_proposals(Some("proposed"), now).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].id, made[0].proposal_id.expect("proposal id"));
        assert_eq!(queue[0].kind, REFLECTION_KIND);
        assert_eq!(queue[0].content, made[0].content);
        let provenance: serde_json::Value =
            serde_json::from_str(&queue[0].provenance).expect("provenance json");
        assert_eq!(provenance["origin_kind"], "reflection");
        assert_eq!(provenance["extractor_id"], "reflect");
        assert_eq!(
            provenance["sources"],
            serde_json::json!(made[0].sources),
            "parents ride on the proposal provenance"
        );
    }

    #[test]
    fn reflection_output_lands_as_proposal_not_belief() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);

        let made = reflect_entity(&e, id, now, &ReflectPolicy::default(), true).expect("reflect");
        assert_eq!(made.len(), 1);

        // Beliefs are unchanged: still exactly the three seeded facts, and
        // none of them is a reflection.
        let observations = e.observations_for(id, now).expect("observations");
        assert_eq!(observations.len(), 3);
        assert!(observations.iter().all(|o| o.kind != REFLECTION_KIND));
        // The queue holds the draft instead.
        let queue = e.list_proposals(Some("proposed"), now).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].kind, REFLECTION_KIND);
    }

    #[test]
    fn recall_does_not_surface_a_reflection_draft() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        let made = reflect_entity(&e, id, now, &ReflectPolicy::default(), true).expect("reflect");
        let proposal_id = made[0].proposal_id.expect("proposal id");

        // Before acceptance the draft is invisible to search/recall surfaces:
        // the reflection text names the entity, so a hit here would mean the
        // draft leaked into beliefs.
        let hits = e.search_observations("ledger", 10, now).expect("search");
        assert!(
            hits.iter().all(|(o, _)| o.kind != REFLECTION_KIND),
            "an unapproved reflection must not surface in search: {hits:?}"
        );
        assert!(reflections_for(&e, id, now).expect("stored").is_empty());

        // Acceptance through the normal proposal path is what makes it a
        // belief — and only then does search find it.
        let accepted = e
            .accept_proposal(proposal_id, "priya", now)
            .expect("accept");
        assert_eq!(accepted.status, "accepted");
        let stored = reflections_for(&e, id, now).expect("stored");
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].kind, REFLECTION_KIND);
        let hits = e.search_observations("ledger", 10, now).expect("search");
        assert!(
            hits.iter().any(|(o, _)| o.kind == REFLECTION_KIND),
            "an accepted reflection is searchable like any belief"
        );
    }

    #[test]
    fn a_second_pass_writes_nothing() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        let policy = ReflectPolicy::default();
        let first = reflect_entity(&e, id, now, &policy, true).expect("first");
        let again = reflect_entity(&e, id, now, &policy, true).expect("second");
        assert_eq!(again.len(), 1);
        assert!(!again[0].created);
        // The open card is joined, not duplicated, and still no belief exists.
        assert_eq!(again[0].proposal_id, first[0].proposal_id);
        assert_eq!(
            e.list_proposals(Some("proposed"), now)
                .expect("queue")
                .len(),
            1
        );
        assert!(reflections_for(&e, id, now).expect("stored").is_empty());
    }

    #[test]
    fn an_accepted_reflection_is_not_reproposed() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        let policy = ReflectPolicy::default();
        let first = reflect_entity(&e, id, now, &policy, true).expect("first");
        e.accept_proposal(first[0].proposal_id.expect("proposal id"), "priya", now)
            .expect("accept");

        let again = reflect_entity(&e, id, now, &policy, true).expect("second");
        assert_eq!(again.len(), 1);
        assert!(!again[0].created);
        assert_eq!(again[0].proposal_id, None);
        assert!(
            e.list_proposals(Some("proposed"), now)
                .expect("queue")
                .is_empty(),
            "a believed reflection must not be re-enqueued"
        );
        assert_eq!(reflections_for(&e, id, now).expect("stored").len(), 1);
    }

    #[test]
    fn below_the_source_floor_nothing_is_synthesized() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = e
            .add_entity(EntityKind::Concept, "thin", 0.8, now)
            .expect("add");
        for text in ["a", "b"] {
            e.add_observation(id, text, "fact", 0.8, now).expect("obs");
        }
        let made = reflect_entity(&e, id, now, &ReflectPolicy::default(), true).expect("reflect");
        assert!(made.is_empty());
        assert!(reflections_for(&e, id, now).expect("stored").is_empty());
        assert!(e.list_proposals(None, now).expect("queue").is_empty());
    }

    #[test]
    fn dry_run_plans_without_writing() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        let made = reflect_entity(&e, id, now, &ReflectPolicy::default(), false).expect("plan");
        assert_eq!(made.len(), 1);
        assert!(!made[0].created);
        assert!(made[0].proposal_id.is_none());
        assert!(reflections_for(&e, id, now).expect("stored").is_empty());
        assert!(e.list_proposals(None, now).expect("queue").is_empty());
    }

    #[test]
    fn an_invalidated_fact_stops_contributing() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        // Revoke one fact by closing its validity, then reflect as of later.
        let later = now + 1_000;
        e.connection()
            .execute(
                "UPDATE observations SET valid_to = ?1 WHERE entity_id = ?2 AND content = 'two'",
                rusqlite::params![later, id],
            )
            .expect("close");
        let made = reflect_entity(&e, id, later, &ReflectPolicy::default(), true).expect("reflect");
        assert!(
            made.is_empty(),
            "two live facts is below the floor of three"
        );
    }

    #[test]
    fn reflect_all_enqueues_every_entity_invisible_until_accepted() {
        let e = engine();
        let now = 1_000_000_000_000;
        seed(&e, "ledger", now);
        seed(&e, "atlas", now);
        let made = reflect_all(&e, now, &ReflectPolicy::default(), true).expect("pass");
        assert_eq!(made.len(), 2);
        assert!(made.iter().all(|r| r.created));
        assert_eq!(
            e.list_proposals(Some("proposed"), now)
                .expect("queue")
                .len(),
            2
        );

        // Nothing is a belief yet, so search cannot find a reflection.
        let hits = e.search_observations("ledger", 10, now).expect("search");
        assert!(
            hits.iter().all(|(o, _)| o.kind != REFLECTION_KIND),
            "draft reflections must not be searchable: {hits:?}"
        );

        // Accepting one card makes exactly that reflection a searchable belief.
        let ledger = made
            .iter()
            .find(|r| r.entity_name == "ledger")
            .expect("ledger reflection");
        e.accept_proposal(ledger.proposal_id.expect("proposal id"), "priya", now)
            .expect("accept");
        let hits = e.search_observations("ledger", 10, now).expect("search");
        assert!(
            hits.iter().any(|(o, _)| o.kind == REFLECTION_KIND),
            "an accepted reflection is searchable like any other observation"
        );
    }

    #[test]
    fn text_is_stable_for_the_same_inputs() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        let policy = ReflectPolicy::default();
        let obs = e.observations_for(id, now).expect("obs");
        let once = reflection_text("ledger", "fact", &obs, &policy);
        let twice = reflection_text("ledger", "fact", &obs, &policy);
        assert_eq!(once, twice);
    }

    fn consolidation_beliefs(e: &MemoryEngine, entity_id: i64, now: i64) -> usize {
        e.observations_for(entity_id, now)
            .expect("observations")
            .iter()
            .filter(|o| o.kind == DREAM_KIND)
            .count()
    }

    #[test]
    fn dream_propose_creates_consolidation_proposals_not_beliefs() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);

        let report = dream_propose(&e, &DreamScope::All, now).expect("dream");
        assert!(!report.dry_run);
        assert_eq!(report.created_count(), 1);
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.items[0].entity_id, id);
        assert_eq!(report.items[0].parents.len(), 3);
        assert!(report.items[0].proposal_id.is_some());
        assert!(report.items[0].confidence <= 0.8);

        // Proposals, not beliefs: no consolidation observation exists, the
        // three seeded facts are untouched, and search cannot see the draft.
        assert_eq!(consolidation_beliefs(&e, id, now), 0);
        assert_eq!(e.observations_for(id, now).expect("obs").len(), 3);
        let hits = e.search_observations("ledger", 10, now).expect("search");
        assert!(
            hits.iter().all(|(o, _)| o.kind != DREAM_KIND),
            "an unapproved dream item must not surface in search: {hits:?}"
        );

        // The queue card carries the dream origin and its parents.
        let queue = e.list_proposals(Some("proposed"), now).expect("queue");
        assert_eq!(queue.len(), 1);
        assert_eq!(
            queue[0].id,
            report.items[0].proposal_id.expect("proposal id")
        );
        assert_eq!(queue[0].kind, DREAM_KIND);
        let provenance: serde_json::Value =
            serde_json::from_str(&queue[0].provenance).expect("provenance json");
        assert_eq!(provenance["origin_kind"], "dream");
        assert_eq!(provenance["extractor_id"], "dream");
        assert_eq!(
            provenance["parents"],
            serde_json::json!(report.items[0].parents),
            "parents ride on the proposal provenance"
        );
    }

    #[test]
    fn dream_second_run_dedupes_no_new_cards() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);

        let first = dream_propose(&e, &DreamScope::All, now).expect("first");
        let second = dream_propose(&e, &DreamScope::All, now).expect("second");
        assert_eq!(second.created_count(), 0);
        assert_eq!(second.items.len(), 1);
        assert!(!second.items[0].created);
        // The open card is joined, not duplicated, and still no belief exists.
        assert_eq!(second.items[0].proposal_id, first.items[0].proposal_id);
        assert_eq!(
            e.list_proposals(Some("proposed"), now)
                .expect("queue")
                .len(),
            1
        );
        assert_eq!(consolidation_beliefs(&e, id, now), 0);
    }

    #[test]
    fn dream_dry_run_writes_nothing() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);

        let report =
            dream_propose_with_policy(&e, &DreamScope::All, now, &DreamPolicy::default(), false)
                .expect("plan");
        assert!(report.dry_run);
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.created_count(), 0);
        assert!(report.items[0].proposal_id.is_none());
        assert!(!report.items[0].created);
        assert!(e.list_proposals(None, now).expect("queue").is_empty());
        assert_eq!(consolidation_beliefs(&e, id, now), 0);
        assert_eq!(e.observations_for(id, now).expect("obs").len(), 3);
    }

    #[test]
    fn dream_includes_accepted_reflections_as_parents() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        // An accepted reflection is a belief like any other, so the next
        // dream run may build on it.
        let made = reflect_entity(&e, id, now, &ReflectPolicy::default(), true).expect("reflect");
        let reflection_id = e
            .accept_proposal(made[0].proposal_id.expect("proposal id"), "priya", now)
            .expect("accept")
            .observation_id
            .expect("observation id");

        let report = dream_propose(&e, &DreamScope::Entity(id), now).expect("dream");
        assert_eq!(report.items.len(), 1);
        assert!(
            report.items[0].parents.contains(&reflection_id),
            "the accepted reflection is a dream parent: {:?}",
            report.items[0].parents
        );
    }

    #[test]
    fn dream_scope_and_floor_limit_what_is_gathered() {
        let e = engine();
        let now = 1_000_000_000_000;
        let ledger = seed(&e, "ledger", now);
        let thin = e
            .add_entity(EntityKind::Concept, "thin", 0.8, now)
            .expect("add");
        for text in ["a", "b"] {
            e.add_observation(thin, text, "fact", 0.8, now)
                .expect("obs");
        }

        // Scoped to one entity: the other entity is not even considered.
        let scoped = dream_propose(&e, &DreamScope::Entity(ledger), now).expect("scoped");
        assert_eq!(scoped.entities_considered, 1);
        assert_eq!(scoped.items.len(), 1);
        assert_eq!(scoped.items[0].entity_id, ledger);

        // Whole vault: the thin entity is below the floor and reported.
        let all = dream_propose(&e, &DreamScope::All, now).expect("all");
        assert_eq!(all.entities_considered, 2);
        assert_eq!(all.below_floor, 1);
        assert_eq!(all.items.len(), 1);
        assert_eq!(all.items[0].entity_id, ledger);
    }

    #[test]
    fn dream_caps_reuse_consolidation_limits_and_count_the_rest() {
        assert_eq!(DreamPolicy::default().max_items, CONSOLIDATION_BATCH_LIMIT);
        assert_eq!(DreamPolicy::default().max_parents, OBSERVATION_HISTORY_KEEP);

        let e = engine();
        let now = 1_000_000_000_000;
        seed(&e, "ledger", now);
        seed(&e, "atlas", now);
        // An over-large ask is clamped, and a tight cap drops the overflow
        // cluster as a counted cap, not a silent skip.
        let policy = DreamPolicy {
            max_items: 1,
            ..DreamPolicy::default()
        };
        let report =
            dream_propose_with_policy(&e, &DreamScope::All, now, &policy, true).expect("dream");
        assert_eq!(report.items.len(), 1);
        assert_eq!(report.capped_items, 1);
        assert_eq!(
            e.list_proposals(Some("proposed"), now)
                .expect("queue")
                .len(),
            1
        );
    }

    #[test]
    fn an_accepted_dream_item_is_not_reproposed() {
        let e = engine();
        let now = 1_000_000_000_000;
        let id = seed(&e, "ledger", now);
        let first = dream_propose(&e, &DreamScope::All, now).expect("first");
        e.accept_proposal(
            first.items[0].proposal_id.expect("proposal id"),
            "priya",
            now,
        )
        .expect("accept");

        let again = dream_propose(&e, &DreamScope::All, now).expect("second");
        assert_eq!(again.items.len(), 1);
        assert!(!again.items[0].created);
        assert_eq!(again.items[0].proposal_id, None);
        assert!(
            e.list_proposals(Some("proposed"), now)
                .expect("queue")
                .is_empty(),
            "a believed consolidation must not be re-enqueued"
        );
        assert_eq!(consolidation_beliefs(&e, id, now), 1);
    }
}
