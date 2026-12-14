//! Skill evolution (F84): measured precision per skill, with clean rollback.
//!
//! A skill that is used but rarely correct should not quietly stay in
//! rotation. This module is the single, pure source of truth for that rule:
//! no files, no network, no clock, no model. Given a list of [`SkillUse`]
//! records it groups them by skill and reports honest precision — correct
//! uses over total uses — for each skill, with the denominator shown
//! alongside, never a bare percentage.
//!
//! A skill whose precision falls below [`PRECISION_BAR`] (30%) is flagged
//! for evolution: it is named in the receipt's `flagged` list and marked
//! `below_bar` per skill, so a caller cannot miss it by reading only the
//! aggregate.
//!
//! Evolution also needs an exit. [`rollback`] takes the version history in
//! order (oldest first, current last) and returns the prior version — the
//! one a rollback restores. Fewer than two versions means there is nothing
//! prior to restore, and the answer is `None`, not a fabricated version.
//!
//! A CLI caller passes uses under `"uses"` and, for a rollback drill, the
//! version history under `"history"`, and reads an auditable receipt with
//! [`run`].

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-skill-evolution/1";

/// Minimum acceptable per-skill precision. A skill below this bar is flagged.
pub const PRECISION_BAR: f64 = 0.30;

/// One recorded use of a skill: which skill ran, and whether it was correct.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillUse {
    pub skill: String,
    pub correct: bool,
}

/// Per-skill precision with its denominator.
///
/// Uses are grouped by skill in name order (a `BTreeMap` keeps the receipt
/// deterministic without a separate sort). Each skill row carries `correct`
/// (the numerator), `total` and `denominator` (the same count, named both
/// ways a reader reaches for it), and `precision` as `correct / total`.
/// A row at or above [`PRECISION_BAR`] has `below_bar: false`; a row under
/// the bar has `below_bar: true` and its skill is also listed in the
/// top-level `flagged` array.
///
/// The returned value always carries `schema`, `precision_bar`, `observed`,
/// `skills`, `flagged`, `below_bar_count` and `skill_count`, so a caller can
/// reconcile the receipt: `observed` is the total number of uses offered,
/// and the per-skill denominators sum to it.
pub fn precision(uses: &[SkillUse]) -> Value {
    let mut counts: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for skill_use in uses {
        let entry = counts.entry(skill_use.skill.as_str()).or_insert((0, 0));
        entry.1 += 1;
        if skill_use.correct {
            entry.0 += 1;
        }
    }

    let mut skills = Vec::with_capacity(counts.len());
    let mut flagged = Vec::new();
    for (skill, (correct, total)) in counts {
        let value = if total == 0 {
            0.0
        } else {
            correct as f64 / total as f64
        };
        let below_bar = value < PRECISION_BAR;
        if below_bar {
            flagged.push(skill.to_string());
        }
        skills.push(json!({
            "skill": skill,
            "correct": correct,
            "total": total,
            "denominator": total,
            "precision": value,
            "below_bar": below_bar,
        }));
    }

    let below_bar_count = flagged.len();
    let skill_count = skills.len();
    json!({
        "schema": SCHEMA,
        "precision_bar": PRECISION_BAR,
        "observed": uses.len(),
        "skills": skills,
        "flagged": flagged,
        "below_bar_count": below_bar_count,
        "skill_count": skill_count,
    })
}

/// The prior version a rollback restores from `history`.
///
/// `history` is ordered oldest first, current last, so the prior version is
/// the second-to-last entry. With fewer than two versions there is nothing
/// to roll back to and the result is `None`.
pub fn rollback(history: &[String]) -> Option<String> {
    if history.len() < 2 {
        return None;
    }
    history.get(history.len() - 2).cloned()
}

/// CLI-shaped entry point: read `"uses"` and optional `"history"` from a JSON
/// object and return the evolution receipt.
///
/// Each use must be an object `{"skill": string, "correct": bool}`. The
/// history, when present, must be an array of version strings. Missing
/// `"uses"` and `"history"` together is an error rather than a silent empty
/// receipt: an empty receipt would read as "no uses were recorded" when the
/// caller in fact sent nothing that could be understood. Malformed entries
/// are likewise an error.
///
/// The receipt is the [`precision`] receipt plus the rollback drill:
/// `history` echoes the versions offered, `current` is the last version,
/// `rolled_back_to` (also `rollback`) is [`rollback`]'s answer or `null`,
/// and `rollback_clean` is true exactly when a prior version exists.
pub fn run(args: &Value) -> Result<Value> {
    let raw_uses = args.get("uses");
    let raw_history = args.get("history");
    if raw_uses.is_none() && raw_history.is_none() {
        return Err(anyhow!("missing 'uses' array"));
    }

    let mut uses: Vec<SkillUse> = Vec::new();
    if let Some(raw) = raw_uses {
        let raw = raw
            .as_array()
            .ok_or_else(|| anyhow!("'uses' must be an array"))?;
        uses.reserve(raw.len());
        for (i, item) in raw.iter().enumerate() {
            let skill = item
                .get("skill")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("uses[{i}].skill must be a string"))?
                .to_string();
            let correct = item
                .get("correct")
                .and_then(Value::as_bool)
                .ok_or_else(|| anyhow!("uses[{i}].correct must be a boolean"))?;
            uses.push(SkillUse { skill, correct });
        }
    }

    let mut history: Vec<String> = Vec::new();
    if let Some(raw) = raw_history {
        let raw = raw
            .as_array()
            .ok_or_else(|| anyhow!("'history' must be an array"))?;
        history.reserve(raw.len());
        for (i, item) in raw.iter().enumerate() {
            let version = item
                .as_str()
                .ok_or_else(|| anyhow!("history[{i}] must be a string"))?;
            history.push(version.to_string());
        }
    }

    let rolled_back_to = rollback(&history);
    let current = history.last().cloned();

    let mut receipt = precision(&uses);
    receipt["history"] = json!(history);
    receipt["current"] = json!(current);
    receipt["rolled_back_to"] = json!(rolled_back_to);
    receipt["rollback"] = json!(rolled_back_to);
    receipt["rollback_clean"] = json!(rolled_back_to.is_some());
    Ok(receipt)
}
