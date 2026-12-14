//! Wave-6 F13 — the CLI receipt for the offline retrieval experiments.
//!
//! [`crate::retrieval_experiments`] is a pure core: it replays four arms over a
//! committed fixture, but nothing dispatches to it. This file is the thin verb
//! that turns one of those arms into a JSON receipt a person or a script can
//! check, without adding a file, a model, a network call or a clock read.
//!
//! The receipt is deliberately measurable rather than impressive:
//!
//! * Coverage is `present / declared` arms, with the missing arm labels named
//!   from the core's own declaration. A single arm is `1/4`, never `100%`.
//! * Precision is `recall@k`, always written with its denominators: how many
//!   runs, how many queries, how many hits out of how many hand-written
//!   `relevant` documents. The mean is taken only over queries that actually
//!   carry ground truth.
//! * A field with no evidence is JSON `null` and is explained in `unknowns`.
//!   An unknown arm, an empty fixture or a query with no ground truth never
//!   turns into a plausible-looking `0.0` score.
//! * A tuning-only best arm is named but never upgraded to a win; the decision
//!   row carries the core's own verdict and `claims_win` flag verbatim.
//!
//! The core is included by relative path so this file compiles on its own
//! (only `anyhow`, `serde` and `serde_json`) before `lib.rs` declares it.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

#[allow(dead_code)]
use crate::retrieval_experiments as core;

/// The receipt schema this verb emits.
pub const SCHEMA: &str = "mn-retrieval-experiment/1";
/// Arm selector that replays every declared arm.
pub const ALL_ARMS: &str = "all";
/// The committed fixture, tuning and held-out queries included.
pub const FIXTURE_COMMITTED: &str = "committed";
/// The committed fixture with held-out queries removed.
pub const FIXTURE_NO_HELD_OUT: &str = "no-held-out";
/// The committed seed with no queries at all: a no-evidence control.
pub const FIXTURE_EMPTY: &str = "empty";

/// Arguments of one retrieval-experiment replay.
///
/// Kept separate from the clap struct so this file has no `crate::` dependency
/// and can be compiled or tested on its own. The dispatcher maps the four
/// fields across verbatim; nothing is inferred here.
#[derive(Debug, Clone)]
pub struct RetrievalArgs {
    /// An arm name from the core, or [`ALL_ARMS`].
    pub arm: String,
    /// One of [`FIXTURE_COMMITTED`], [`FIXTURE_NO_HELD_OUT`], [`FIXTURE_EMPTY`].
    pub fixture: String,
    /// Override the core's equal candidate budget.
    pub candidates: Option<usize>,
    /// Override the core's equal context-token budget.
    pub tokens: Option<usize>,
}

impl Default for RetrievalArgs {
    fn default() -> Self {
        Self {
            arm: ALL_ARMS.to_string(),
            fixture: FIXTURE_COMMITTED.to_string(),
            candidates: None,
            tokens: None,
        }
    }
}

fn fixture_for(name: &str) -> Result<core::Fixture> {
    match name.trim() {
        "" | FIXTURE_COMMITTED => Ok(core::fixture()),
        FIXTURE_NO_HELD_OUT => Ok(core::fixture_no_held_out()),
        FIXTURE_EMPTY => Ok(core::Fixture {
            queries: Vec::new(),
            ..core::fixture()
        }),
        other => bail!(
            "unknown fixture '{other}'; expected {FIXTURE_COMMITTED}, \
             {FIXTURE_NO_HELD_OUT} or {FIXTURE_EMPTY}"
        ),
    }
}

fn budget_for(args: &RetrievalArgs) -> Result<core::Budget> {
    let budget = core::Budget {
        candidates: args.candidates.unwrap_or(core::DEFAULT_CANDIDATE_BUDGET),
        tokens: args.tokens.unwrap_or(core::DEFAULT_TOKEN_BUDGET),
    };
    if budget.candidates == 0 {
        bail!("candidate budget must be at least 1");
    }
    if budget.tokens == 0 {
        bail!("token budget must be at least 1");
    }
    Ok(budget)
}

fn round6(value: f64) -> f64 {
    (value * 1_000_000.0).round() / 1_000_000.0
}

/// The core's split labels, spelled here because `Split` has no `as_str`.
fn split_str(split: core::Split) -> &'static str {
    match split {
        core::Split::Tuning => "tuning",
        core::Split::HeldOut => "held-out",
    }
}

/// Resolve the requested selector against the core's declared arm labels.
/// An unknown name resolves to nothing; it is never coerced to a default arm.
fn resolve_arms(requested: &str, labels: &[&'static str]) -> Vec<&'static str> {
    let requested = requested.trim();
    if requested == ALL_ARMS {
        return labels.to_vec();
    }
    match core::arm_index(requested) {
        Some(index) => labels.get(index).copied().into_iter().collect(),
        None => Vec::new(),
    }
}

/// One arm's measured scores. Every denominator is a stored count: `runs` is
/// the number of replayed queries for that arm, `queries` the fixture total,
/// `hits` the intersection of the packed candidates with hand-written
/// `relevant`, and `relevant` the size of that ground-truth set.
fn arm_receipt(
    fixture: &core::Fixture,
    experiment: &core::Experiment,
    label: &str,
    unknowns: &mut BTreeMap<String, String>,
) -> Value {
    let runs: Vec<&core::QueryRun> = experiment
        .runs
        .iter()
        .filter(|run| run.arm.as_str() == label)
        .collect();
    if runs.is_empty() {
        unknowns.insert(
            format!("arms.{label}"),
            format!("the fixture has no stored runs for arm '{label}'; no score is reported"),
        );
        return Value::Null;
    }

    let mut per_query = Vec::new();
    let (mut hits_total, mut relevant_total, mut scored) = (0usize, 0usize, 0usize);
    let (mut recall_sum, mut rr_sum) = (0.0_f64, 0.0_f64);
    let (mut tuning_runs, mut held_out_runs) = (0usize, 0usize);

    for query in &fixture.queries {
        let Some(run) = runs.iter().find(|item| item.query_id == query.id) else {
            continue;
        };
        let relevant = query.relevant.len();
        let hits = query
            .relevant
            .iter()
            .filter(|id| run.ranked.iter().any(|candidate| candidate == *id))
            .count();
        hits_total += hits;
        relevant_total += relevant;
        match run.split {
            core::Split::Tuning => tuning_runs += 1,
            core::Split::HeldOut => held_out_runs += 1,
        }

        let recall = if relevant == 0 {
            unknowns.insert(
                format!("arms.{label}.per_query.{}.recall_at_k", query.id),
                "this query has no hand-written relevant documents; recall has no denominator"
                    .to_string(),
            );
            Value::Null
        } else {
            scored += 1;
            let value = hits as f64 / relevant as f64;
            recall_sum += value;
            rr_sum += run.reciprocal_rank;
            json!(round6(value))
        };
        per_query.push(json!({
            "query_id": query.id,
            "split": split_str(run.split),
            "hits": hits,
            "relevant": relevant,
            "recall_at_k": recall,
            "reciprocal_rank": round6(run.reciprocal_rank),
            "context_tokens": run.context_tokens,
            "final_candidates": run.final_candidates,
        }));
    }

    let mean_recall = if scored == 0 {
        unknowns.insert(
            format!("arms.{label}.mean_recall_at_k"),
            "no query in this fixture has ground truth; no mean is invented".to_string(),
        );
        Value::Null
    } else {
        json!(round6(recall_sum / scored as f64))
    };
    let mean_rr = if scored == 0 {
        Value::Null
    } else {
        json!(round6(rr_sum / scored as f64))
    };

    json!({
        "metric": "recall_at_k",
        "runs": runs.len(),
        "queries": fixture.queries.len(),
        "scored_queries": scored,
        "hits": hits_total,
        "relevant": relevant_total,
        "mean_recall_at_k": mean_recall,
        "mean_reciprocal_rank": mean_rr,
        "tuning_runs": tuning_runs,
        "held_out_runs": held_out_runs,
        "per_query": per_query,
    })
}

/// Replay one named arm (or all arms) and return a checkable JSON receipt.
///
/// The fixture, the budget, the ranks and every score come from the pure core;
/// this function only counts and renders them. No file, network, model or clock
/// is read. A requested arm with no evidence yields `null` plus a reason, never
/// a fabricated zero.
pub fn run(args: &RetrievalArgs) -> Result<Value> {
    let fixture_name = args.fixture.trim();
    let fixture = fixture_for(fixture_name)?;
    let budget = budget_for(args)?;

    let labels = core::precision_labels();
    let requested = args.arm.trim();
    let resolved = resolve_arms(requested, &labels);
    let indices: Vec<usize> = resolved
        .iter()
        .filter_map(|label| core::arm_index(label))
        .collect();
    let present = core::arm_unique_count(&indices);
    let declared = labels.len();
    let missing = core::missing_arms(&indices);
    let percent = core::arm_coverage(&indices);
    let state = core::coverage_label(&indices);
    let coverage_line = core::coverage_summary(&indices);

    // One equal-budget replay, reused by every arm selector. Calibration stays
    // inside the core and sees tuning queries only.
    let experiment = core::run_experiment(&fixture, &budget);
    let decision = core::decide(&experiment);

    let mut unknowns: BTreeMap<String, String> = BTreeMap::new();
    let mut arm_rows = Map::new();
    for label in &resolved {
        let row = arm_receipt(&fixture, &experiment, label, &mut unknowns);
        if !row.is_null() {
            arm_rows.insert((*label).to_string(), row);
        }
    }

    // A single mean is only meaningful for a single arm. For `all`, the
    // per-arm rows are the answer and the aggregate is explicitly unknown.
    let precision = if resolved.len() == 1 {
        arm_rows.get(resolved[0]).cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    if precision.is_null() {
        let reason = if resolved.is_empty() {
            format!(
                "requested arm '{requested}' is not one of the declared arms; no score is invented"
            )
        } else if arm_rows.is_empty() {
            format!(
                "none of the {} requested arms has stored runs",
                resolved.len()
            )
        } else {
            format!(
                "{} arms requested; per-arm scores are in `arms`, no aggregate is invented",
                resolved.len()
            )
        };
        unknowns.insert("precision".to_string(), reason);
    }

    let tuning_runs = experiment
        .runs
        .iter()
        .filter(|run| run.split == core::Split::Tuning)
        .count();
    let held_out_runs = experiment
        .runs
        .iter()
        .filter(|run| run.split == core::Split::HeldOut)
        .count();
    let verdict = match decision.verdict {
        core::DecisionVerdict::RefusedNoHeldOut { .. } => "refused_no_held_out",
        core::DecisionVerdict::Win { .. } => "win",
        core::DecisionVerdict::NoWin { .. } => "no_win",
    };
    if decision.held_out_best.is_none() {
        unknowns.insert(
            "decision.held_out_best".to_string(),
            "the fixture has no held-out split; a tuning-only best arm is a hypothesis, not evidence"
                .to_string(),
        );
    }
    let decision_row = json!({
        "tuning_best": decision.tuning_best.as_str(),
        "tuning_runs": tuning_runs,
        "held_out_runs": held_out_runs,
        "held_out_best": decision.held_out_best.map(|arm| arm.as_str()),
        "verdict": verdict,
        "claims_win": decision.verdict.claims_win(),
        "summary": decision.summary,
    });

    let summary = format!(
        "{} · coverage {} · {}",
        experiment.summary_line(),
        coverage_line,
        decision.summary
    );

    Ok(json!({
        "schema": SCHEMA,
        "fixture": fixture_name,
        "fixture_id": experiment.fixture_id,
        "fixture_hash": experiment.fixture_hash,
        "budget": { "candidates": budget.candidates, "tokens": budget.tokens },
        "requested_arm": args.arm,
        "resolved_arms": resolved,
        "coverage": {
            "present": present,
            "declared": declared,
            "percent": percent,
            "state": state,
            "missing": missing,
            "line": coverage_line,
        },
        "precision": precision,
        "arms": Value::Object(arm_rows),
        "decision": decision_row,
        "unknowns": unknowns,
        "summary": summary,
    }))
}
