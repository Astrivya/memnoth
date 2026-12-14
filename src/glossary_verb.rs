//! Wave-6 F46 — glossary auto-sync, wired to the local vault.
//!
//! `src/glossary.rs` is a pure core: it decides which lifecycle transitions are
//! legal, but it never opens a vault, reads a clock or stores a byte. This module
//! is the impure half. It reads real observations out of the local vault, turns
//! them into `TermObservation`s for the core to derive, and reports the result as
//! one JSON document — the same shape for a person (`text` is rendered by the
//! caller) and for a program.
//!
//! Three things are measured and never guessed:
//!
//! - **Provenance** comes from the observation the vault already recorded. An
//!   author, source or date that nobody recorded stays `null` and is named in
//!   `unknown`; the agent that wrote this module is never promoted to the person
//!   who vouched for a definition.
//! - **Precision** describes the evidence, not the build: a definition with a
//!   named author *and* a citable source is `measured`; one with a recorder but
//!   no location is `lexical`; an observation with no provenance at all is
//!   `unmeasured`. Counts are taken from the facts that were actually scanned.
//! - **Queue age** is the elapsed time since the defining observation was
//!   recorded. A verdict older than the review window is demoted in
//!   *presentation* only — the stored term is never silently mutated, exactly as
//!   `GlossaryTerm::is_past_expiry` promises.
//!
//! Accept and decline are not in-memory gestures. Each writes a
//! `glossary-verdict` observation to the entity that carries the term, with the
//! verifier in its provenance; the next sync replays those verdicts through
//! `apply_transition`. A verifier who authored the evidence is refused by the
//! core and the refusal is reported, not hidden.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use memnoth_engine::{Entity, MemoryEngine, open_vault, vault_history::current_facts};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::glossary::{
    EvidenceTier, GlossaryScope, GlossaryTerm, MergeOutcome, TermObservation, TermState,
    Transition, apply_transition, derive_terms, normalize_key,
};

/// The schema name of the report this module writes.
pub const SCHEMA: &str = "mn-glossary/1";

/// Observation kind used for persisted accept/decline verdicts.
pub const VERDICT_KIND: &str = "glossary-verdict";

/// Default number of days a verified definition may stand before review.
pub const DEFAULT_REVIEW_DAYS: i64 = 90;

const DAY_MS: i64 = 86_400_000;
const DAY_SECS: i64 = 86_400;

/// What the caller wants done.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum GlossaryAction {
    /// Read the vault and report terms, precision and queue age.
    #[default]
    Sync,
    /// Owner attestation of a derived proposal. The defining-evidence author is
    /// read from the vault; a verifier who is that author is refused.
    Accept {
        /// Normalized term, as reported by `sync`.
        term: String,
        /// Scope key, as reported by `sync`.
        scope: String,
        /// The named owner who attests. Must differ from the evidence author.
        verifier: String,
    },
    /// Retire a proposal. Still resolvable for questions about the past.
    Decline {
        /// Normalized term, as reported by `sync`.
        term: String,
        /// Scope key, as reported by `sync`.
        scope: String,
        /// Who decided, recorded as the verdict's provenance.
        by: String,
    },
}

/// Inputs to [`run`].
///
/// `vault` is the on-disk database; `None` opens an ephemeral in-memory vault,
/// which is the honest answer when no vault was selected rather than a claim
/// that an empty list means "no terms in the company". `at_ms` and the review
/// window are injected so queue age and demotion are testable without sleeping.
#[derive(Debug, Clone)]
pub struct GlossaryArgs {
    /// Vault database to read and, for accept/decline, write.
    pub vault: Option<PathBuf>,
    /// Wall clock in epoch milliseconds. Defaults to the system clock.
    pub at_ms: Option<i64>,
    /// Days a verified definition may stand before it is demoted for review.
    pub review_after_days: i64,
    /// Optional team scope id. `None` means the organization scope.
    pub scope: Option<String>,
    /// The action to run.
    pub action: GlossaryAction,
}

impl Default for GlossaryArgs {
    fn default() -> Self {
        Self {
            vault: None,
            at_ms: None,
            review_after_days: DEFAULT_REVIEW_DAYS,
            scope: None,
            action: GlossaryAction::Sync,
        }
    }
}

/// A persisted decision. Stored as JSON in the observation's `content`, so a
/// reader of the vault can see exactly what was decided without running this
/// module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Verdict {
    /// Normalized term the decision is about.
    term: String,
    /// Scope key the decision is about.
    scope: String,
    /// `accept` or `decline`; anything else is ignored on replay.
    decision: String,
    /// Who authored the defining evidence (never the verifier on an accept).
    author: String,
}

#[derive(Debug, Clone)]
struct VerdictRecord {
    verdict: Verdict,
    by: Option<String>,
    recorded_at: Option<i64>,
}

/// Persisted decisions keyed by `(normalized term, scope key)`.
type VerdictIndex = BTreeMap<(String, String), VerdictRecord>;

/// Where one defining observation came from, kept beside the derived term.
#[derive(Debug, Clone)]
struct Source {
    entity: String,
    entity_id: i64,
    author: Option<String>,
    agent: Option<String>,
    source: Option<String>,
    file: Option<String>,
    line: Option<i64>,
    recorded_at: Option<i64>,
    valid_from: i64,
    kind: String,
    evidence_ref: String,
    unknown: Vec<String>,
    note: Option<String>,
    precision: &'static str,
}

/// Everything a single invocation needs, gathered once.
struct Snapshot<'a> {
    engine: &'a MemoryEngine,
    args: &'a GlossaryArgs,
    now: i64,
    scope: GlossaryScope,
    observations: Vec<TermObservation>,
    sources: Vec<Source>,
    facts_scanned: usize,
}

/// Run a glossary action against the selected vault.
///
/// The returned `Value` is the report itself; the dispatcher wraps it in the
/// shared `--json` envelope. Every field is measured from the vault or is
/// explicitly `null`, so an empty report says "no observations" and not "all
/// definitions are fine".
pub fn run(args: &GlossaryArgs) -> Result<Value> {
    let engine = match &args.vault {
        Some(path) => open_vault(path).with_context(|| format!("open vault {}", path.display()))?,
        None => MemoryEngine::open_in_memory().context("open in-memory vault")?,
    };
    run_with(&engine, args)
}

/// The same action against an already-open engine.
///
/// Tests use this entry point to seed a real in-memory vault with attributed
/// observations and a real clock. It exercises the same vault reads, the same
/// pure core and the same JSON composer as [`run`].
pub fn run_with(engine: &MemoryEngine, args: &GlossaryArgs) -> Result<Value> {
    let now = args.at_ms.unwrap_or_else(memnoth_engine::now_ms);
    let scope = match &args.scope {
        Some(id) => GlossaryScope::team(id),
        None => GlossaryScope::organization(),
    };
    let (observations, sources, facts_scanned) = collect_observations(engine, now, &scope)?;
    let derived = derive_terms(&observations);

    match &args.action {
        GlossaryAction::Sync => Ok(build_receipt(&Snapshot {
            engine,
            args,
            now,
            scope,
            observations,
            sources,
            facts_scanned,
        })?),
        GlossaryAction::Accept {
            term,
            scope: scope_key,
            verifier,
        } => {
            let index = locate(&derived, term, scope_key).ok_or_else(|| {
                anyhow::anyhow!(
                    "no proposal for {term} in {scope_key}; run `glossary sync` to see the terms"
                )
            })?;
            let author = source_for(&derived.terms[index], &observations, &sources)
                .and_then(|source| source.author.clone())
                .unwrap_or_default();
            let verdict = Verdict {
                term: derived.terms[index].normalized_term(),
                scope: scope_key.clone(),
                decision: "accept".to_string(),
                author,
            };
            let observation_id = write_verdict(engine, verifier, now, &verdict)?;
            let mut receipt = build_receipt(&Snapshot {
                engine,
                args,
                now,
                scope,
                observations,
                sources,
                facts_scanned,
            })?;
            let decision = json!({
                "action": "accept",
                "term": term,
                "scope": scope_key,
                "by": verifier,
                "observation_id": observation_id,
                "outcome": receipt["terms"][index]["verdict_outcome"].clone(),
                "reason": receipt["terms"][index]["verdict_reason"].clone(),
            });
            if let Some(object) = receipt.as_object_mut() {
                object.insert("decision".to_string(), decision);
            }
            Ok(receipt)
        }
        GlossaryAction::Decline {
            term,
            scope: scope_key,
            by,
        } => {
            let index = locate(&derived, term, scope_key).ok_or_else(|| {
                anyhow::anyhow!(
                    "no proposal for {term} in {scope_key}; run `glossary sync` to see the terms"
                )
            })?;
            let author = source_for(&derived.terms[index], &observations, &sources)
                .and_then(|source| source.author.clone())
                .unwrap_or_default();
            let verdict = Verdict {
                term: derived.terms[index].normalized_term(),
                scope: scope_key.clone(),
                decision: "decline".to_string(),
                author,
            };
            let observation_id = write_verdict(engine, by, now, &verdict)?;
            let mut receipt = build_receipt(&Snapshot {
                engine,
                args,
                now,
                scope,
                observations,
                sources,
                facts_scanned,
            })?;
            let decision = json!({
                "action": "decline",
                "term": term,
                "scope": scope_key,
                "by": by,
                "observation_id": observation_id,
                "outcome": receipt["terms"][index]["verdict_outcome"].clone(),
                "reason": receipt["terms"][index]["verdict_reason"].clone(),
            });
            if let Some(object) = receipt.as_object_mut() {
                object.insert("decision".to_string(), decision);
            }
            Ok(receipt)
        }
    }
}

/// Index of a derived term by its reported identity.
fn locate(outcome: &MergeOutcome, term: &str, scope_key: &str) -> Option<usize> {
    let wanted = normalize_key(term);
    outcome.terms.iter().position(|candidate| {
        candidate.normalized_term() == wanted && candidate.scope().key() == scope_key
    })
}

/// Pick the observation that supplied a merged term's display text and tier.
fn source_for<'a>(
    term: &GlossaryTerm,
    observations: &[TermObservation],
    sources: &'a [Source],
) -> Option<&'a Source> {
    let term_key = term.normalized_term();
    let definition_key = normalize_key(term.definition());
    let scope_key = term.scope().key();
    observations
        .iter()
        .zip(sources)
        .find(|(observation, _)| {
            normalize_key(observation.term()) == term_key
                && normalize_key(observation.definition()) == definition_key
                && observation.scope().key() == scope_key
                && observation.tier() == term.tier()
        })
        .map(|(_, source)| source)
}

/// Read current facts and turn defining ones into observations for the core.
///
/// Persisted verdicts are excluded here and read separately, so accepting a
/// term cannot make the next sync derive a term called "glossary verdict".
fn collect_observations(
    engine: &MemoryEngine,
    now: i64,
    scope: &GlossaryScope,
) -> Result<(Vec<TermObservation>, Vec<Source>, usize)> {
    let mut observations = Vec::new();
    let mut sources = Vec::new();
    let mut facts_scanned = 0usize;
    for entity in engine
        .entities_as_of(now)
        .context("read entities from vault")?
    {
        for fact in current_facts(engine, entity.id, now).with_context(|| {
            format!(
                "read current facts for {} (entity {})",
                entity.name, entity.id
            )
        })? {
            facts_scanned += 1;
            let kind = fact["kind"].as_str().unwrap_or_default().to_string();
            if kind == VERDICT_KIND {
                continue;
            }
            let definition = fact["fact"].as_str().unwrap_or_default();
            if definition.trim().is_empty() || clean(Some(&entity.name)).is_none() {
                continue;
            }
            let source = source_from(&entity, &fact, &kind, now);
            observations.push(TermObservation::new(
                entity.name.clone(),
                definition,
                scope.clone(),
                tier_for_kind(&kind),
                source.evidence_ref.clone(),
                source.author.clone().unwrap_or_default(),
            ));
            sources.push(source);
        }
    }
    Ok((observations, sources, facts_scanned))
}

/// The ceiling a recorded observation kind can carry. This is a mapping from
/// what the vault actually stored, not a grade the glossary awards itself.
fn tier_for_kind(kind: &str) -> EvidenceTier {
    match kind {
        "definition" | "decision" | "gotcha" => EvidenceTier::A,
        "fact" | "concept" | "symbol" => EvidenceTier::B,
        _ => EvidenceTier::C,
    }
}

/// Precision of one observation, taken from its recorded provenance.
fn precision_for(fact: &Value) -> &'static str {
    let attributed = fact["author"].as_str().is_some_and(attributed_name);
    let cited = fact["source"].as_str().is_some_and(attributed_name);
    let recorded = fact["recorded"].as_bool().unwrap_or(false);
    if attributed && cited && recorded {
        "measured"
    } else if attributed || recorded {
        "lexical"
    } else {
        "unmeasured"
    }
}

fn attributed_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && !name.eq_ignore_ascii_case("unknown")
}

/// A field as recorded, or `None` when it is empty or the literal `"unknown"`.
fn clean(raw: Option<&str>) -> Option<String> {
    raw.and_then(|value| {
        let value = value.trim();
        (!value.is_empty() && !value.eq_ignore_ascii_case("unknown")).then(|| value.to_string())
    })
}

fn source_from(entity: &Entity, fact: &Value, kind: &str, now: i64) -> Source {
    let author = clean(fact["author"].as_str());
    let agent = clean(fact["agent"].as_str());
    let source = clean(fact["source"].as_str());
    let file = clean(fact["file"].as_str());
    // The vault's provenance projection keeps `line` as recorded text. A
    // numeric value in an older observation is read too; neither is invented.
    let line = fact["line"]
        .as_i64()
        .or_else(|| fact["line"].as_str().and_then(|text| text.parse().ok()));
    let recorded_at = fact["date"].as_i64();
    let valid_from = fact["valid_from"].as_i64().unwrap_or(now);
    let unknown = fact["unknown"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let evidence_ref = match (&file, line) {
        (Some(file), Some(line)) => format!("{file}:{line}"),
        (Some(file), None) => file.clone(),
        (None, _) => source
            .clone()
            .unwrap_or_else(|| format!("vault:entity/{}", entity.id)),
    };
    Source {
        entity: entity.name.clone(),
        entity_id: entity.id,
        author,
        agent,
        source,
        file,
        line,
        recorded_at,
        valid_from,
        kind: kind.to_string(),
        evidence_ref,
        unknown,
        note: clean(fact["note"].as_str()),
        precision: precision_for(fact),
    }
}

/// Persisted verdicts, keyed by the term identity they decide.
fn collect_verdicts(engine: &MemoryEngine, now: i64) -> Result<(VerdictIndex, usize)> {
    let mut verdicts: VerdictIndex = BTreeMap::new();
    let mut ignored = 0usize;
    for entity in engine
        .entities_as_of(now)
        .context("read entities for verdicts")?
    {
        for fact in current_facts(engine, entity.id, now).with_context(|| {
            format!(
                "read verdict facts for {} (entity {})",
                entity.name, entity.id
            )
        })? {
            if fact["kind"].as_str() != Some(VERDICT_KIND) {
                continue;
            }
            let Some(content) = fact["fact"].as_str() else {
                ignored += 1;
                continue;
            };
            let Ok(verdict) = serde_json::from_str::<Verdict>(content) else {
                ignored += 1;
                continue;
            };
            if !matches!(verdict.decision.as_str(), "accept" | "decline") {
                ignored += 1;
                continue;
            }
            let record = VerdictRecord {
                verdict,
                by: clean(fact["author"].as_str()),
                recorded_at: fact["date"].as_i64(),
            };
            let key = (
                normalize_key(&record.verdict.term),
                record.verdict.scope.clone(),
            );
            let newer = match verdicts.get(&key) {
                Some(existing) => {
                    record.recorded_at.unwrap_or(i64::MIN)
                        > existing.recorded_at.unwrap_or(i64::MIN)
                }
                None => true,
            };
            if newer {
                verdicts.insert(key, record);
            }
        }
    }
    Ok((verdicts, ignored))
}

/// Write one verdict observation. The verifier goes into provenance, never into
/// a field the next sync could mistake for the defining-evidence author.
fn write_verdict(engine: &MemoryEngine, by: &str, now: i64, verdict: &Verdict) -> Result<i64> {
    if !attributed_name(by) {
        bail!("a verdict needs a named verifier");
    }
    let entities = engine
        .find_entities_by_name(&verdict.term, now)
        .context("find the term entity")?;
    let entity = entities
        .first()
        .ok_or_else(|| anyhow::anyhow!("no entity for term {}", verdict.term))?;
    let content = serde_json::to_string(verdict).context("encode verdict")?;
    let provenance = json!({ "user": by, "agent": "memnoth", "surface": "glossary" }).to_string();
    engine
        .ingest_observation_attributed(
            entity.id,
            &content,
            VERDICT_KIND,
            1.0,
            now,
            &provenance,
            Some(now),
        )
        .context("persist verdict observation")
}

/// Whole-number days between a recorded instant and `now`, or `null` when
/// there is no recorded date or the date is in the future.
fn queue_age_days(recorded_at: Option<i64>, now: i64) -> Option<i64> {
    let recorded = recorded_at?;
    (recorded <= now).then_some((now - recorded) / DAY_MS)
}

fn expiry_secs(recorded_at: Option<i64>, review_days: i64) -> Option<i64> {
    recorded_at.map(|at| at / 1000 + review_days.saturating_mul(DAY_SECS))
}

/// Compose the report from derived terms plus the verdicts the vault holds.
fn build_receipt(snap: &Snapshot<'_>) -> Result<Value> {
    let derived = derive_terms(&snap.observations);
    let (verdicts, verdicts_ignored) = collect_verdicts(snap.engine, snap.now)?;
    let now_secs = snap.now / 1000;
    let review = snap.args.review_after_days;
    let mut precision_counts = BTreeMap::from([
        ("measured", 0usize),
        ("lexical", 0usize),
        ("unmeasured", 0usize),
    ]);
    let mut terms = Vec::new();
    let mut queue = Vec::new();
    let mut stale_demotions = 0usize;
    let mut oldest_age_days: Option<i64> = None;

    for term in &derived.terms {
        let source = source_for(term, &snap.observations, &snap.sources);
        let precision = source.map_or("unmeasured", |source| source.precision);
        *precision_counts.entry(precision).or_default() += 1;
        let key = (term.normalized_term(), term.scope().key());
        let verdict = verdicts.get(&key);
        let expiry = expiry_secs(source.and_then(|source| source.recorded_at), review);
        let stale = expiry.is_some_and(|expiry| now_secs >= expiry);
        let age_days = source.and_then(|source| queue_age_days(source.recorded_at, snap.now));
        if let Some(age) = age_days {
            oldest_age_days = Some(oldest_age_days.map_or(age, |oldest: i64| oldest.max(age)));
        }

        let mut stored_state = term.state();
        let mut verdict_outcome = Value::Null;
        let mut verdict_reason = Value::Null;
        if let Some(record) = verdict {
            let by = record.by.clone().unwrap_or_default();
            let mut routed = GlossaryTerm::new(
                term.term(),
                term.definition(),
                term.scope().clone(),
                term.tier(),
                &by,
                expiry,
            )
            .context("route a term to its verdict owner")?;
            if term.state() == TermState::Contested {
                routed = apply_transition(&routed, Transition::Contest)
                    .context("preserve a contested verdict")?;
            }
            match record.verdict.decision.as_str() {
                "accept" => match apply_transition(
                    &routed,
                    Transition::Verify {
                        verifier: by.clone(),
                        author: record.verdict.author.clone(),
                        new_expiry: expiry,
                    },
                ) {
                    Ok(verified) => {
                        stored_state = verified.state();
                        verdict_outcome = json!("accepted");
                    }
                    Err(error) => {
                        verdict_outcome = json!("refused");
                        verdict_reason = json!(error.to_string());
                    }
                },
                "decline" => match apply_transition(&routed, Transition::Deprecate) {
                    Ok(deprecated) => {
                        stored_state = deprecated.state();
                        verdict_outcome = json!("declined");
                    }
                    Err(error) => {
                        verdict_outcome = json!("refused");
                        verdict_reason = json!(error.to_string());
                    }
                },
                other => {
                    verdict_outcome = json!("refused");
                    verdict_reason = json!(format!("unknown verdict {other}"));
                }
            }
        }

        let demoted = stale && stored_state == TermState::Verified;
        if demoted {
            stale_demotions += 1;
        }
        let presented_state = if demoted {
            TermState::Draft.as_str()
        } else {
            stored_state.as_str()
        };
        let queued = !stale
            && matches!(stored_state, TermState::Draft | TermState::Contested)
            && term.tier().verification_queue_eligible();
        let provenance = json!({
            "entity": source.map_or(Value::Null, |source| json!(source.entity)),
            "entity_id": source.map_or(Value::Null, |source| json!(source.entity_id)),
            "author": source.and_then(|source| source.author.clone()).map_or(Value::Null, Value::String),
            "agent": source.and_then(|source| source.agent.clone()).map_or(Value::Null, Value::String),
            "source": source.and_then(|source| source.source.clone()).map_or(Value::Null, Value::String),
            "file": source.and_then(|source| source.file.clone()).map_or(Value::Null, Value::String),
            "line": source.and_then(|source| source.line).map_or(Value::Null, Value::from),
            "recorded_at_ms": source.and_then(|source| source.recorded_at).map_or(Value::Null, Value::from),
            "valid_from_ms": source.map_or(Value::Null, |source| json!(source.valid_from)),
            "evidence_ref": source.map_or(Value::Null, |source| json!(source.evidence_ref)),
            "kind": source.map_or(Value::Null, |source| json!(source.kind)),
            "unknown": source.map_or_else(Vec::new, |source| source.unknown.clone()),
            "note": source.and_then(|source| source.note.clone()).map_or(Value::Null, Value::String),
        });
        let row = json!({
            "term": term.term(),
            "definition": term.definition(),
            "scope": term.scope().key(),
            "tier": term.tier().as_str(),
            "state": stored_state.as_str(),
            "presented_state": presented_state,
            "demoted": demoted,
            "demoted_from": if demoted { json!("verified") } else { Value::Null },
            "stale": stale,
            "queue_eligible": term.tier().verification_queue_eligible(),
            "queued": queued,
            "queue_age_days": age_days.map_or(Value::Null, Value::from),
            "expiry_ms": expiry.map(|at| at * 1000).map_or(Value::Null, Value::from),
            "precision": precision,
            "provenance": provenance,
            "verdict_outcome": verdict_outcome,
            "verdict_reason": verdict_reason,
        });
        if queued {
            queue.push(row.clone());
        }
        terms.push(row);
    }

    let measured = precision_counts["measured"];
    let lexical = precision_counts["lexical"];
    let unmeasured = precision_counts["unmeasured"];
    let label = match (measured, lexical, unmeasured) {
        (0, 0, 0) => "unmeasured",
        (_, 0, 0) => "measured",
        (0, _, 0) => "lexical",
        _ => "mixed",
    };
    let queue_len = queue.len();
    Ok(json!({
        "schema": SCHEMA,
        "action": match snap.args.action {
            GlossaryAction::Sync => "sync",
            GlossaryAction::Accept { .. } => "accept",
            GlossaryAction::Decline { .. } => "decline",
        },
        "at_ms": snap.now,
        "review_after_days": review,
        "source": if snap.args.vault.is_some() { "vault" } else { "in_memory" },
        "scope": snap.scope.key(),
        "facts_scanned": snap.facts_scanned,
        "precision": {
            "label": label,
            "basis": "recorded observation provenance",
            "measured": measured,
            "lexical": lexical,
            "unmeasured": unmeasured,
        },
        "queue": {
            "review_after_days": review,
            "pending": queue_len,
            "oldest_age_days": oldest_age_days.map_or(Value::Null, Value::from),
        },
        "stale_demotions": stale_demotions,
        "verdicts_ignored": verdicts_ignored,
        "terms": terms,
        "pending": queue,
        "collisions": derived.collisions.iter().map(|collision| json!({
            "term": collision.normalized_term(),
            "scopes": collision.scopes().iter().map(|scope| scope.key()).collect::<Vec<_>>(),
            "definitions": collision.definitions(),
            "contested": collision.contested(),
        })).collect::<Vec<_>>(),
    }))
}
