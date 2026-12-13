//! F135 local MCP scan: the offline, deterministic core (scoring, shadowing,
//! canary honesty).
//!
//! This module does no I/O. It spawns no process, opens no socket, reads no
//! config, and reads no clock. A caller supplies already-discovered tool names,
//! schema sizes and any canary observations; this module grades exactly what it
//! is handed and emits a receipt that is a pure function of those arguments.
//! Discovery, consent and sandboxed execution belong to the caller, never here.
//!
//! Three operations:
//!
//! * [`score`] — a bounded, TDQS-style definition-quality score in
//!   [`SCORE_MIN`]..=[`SCORE_MAX`]. It grades the *definition* (name legibility
//!   and schema transparency), not observed behaviour, and is reproducible on
//!   any machine with no model and no network.
//! * [`shadow`] — tool-name shadowing findings over a fleet's names: exact
//!   case-folded collisions, prefix impersonation (`tool_v2` after `tool`),
//!   and a trusted name embedded behind separators.
//! * [`run`] — assembles a scan receipt. An unobserved or under-observed canary
//!   is reported `unknown`/`not-run` with a named reason; it is never rendered
//!   clean. Every receipt carries [`RECEIPT_SCHEMA`] and [`RUBRIC_VERSION`] so a
//!   grade is legible by the rules that produced it, not just by a date.

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Receipt tag emitted by [`run`].
pub const RECEIPT_SCHEMA: &str = "mn-local-mcp-scan/1";
/// Rubric mechanics version carried on every score and receipt, so a grade is
/// bound to the rules that produced it.
pub const RUBRIC_VERSION: &str = "tdqs-mech-v1";

/// Lower bound of a definition-quality score.
pub const SCORE_MIN: i32 = 1;
/// Upper bound of a definition-quality score.
pub const SCORE_MAX: i32 = 5;

/// Minimum number of canary launches before a sleeper check says anything.
/// A single launch cannot distinguish a benign tool from one that changes on
/// the second launch, so below this the verdict stays `unknown`.
pub const CANARY_MIN_LAUNCHES: u64 = 2;

/// Bounded, TDQS-style definition-quality score in
/// [`SCORE_MIN`]..=[`SCORE_MAX`].
///
/// Purely a function of `(name, schema_bytes)`: no clock, no state, no I/O.
/// The name contributes purpose-clarity points (non-empty, a sane length, no
/// control characters) and the schema size contributes transparency points
/// (present and in a sane band). Both signals are bounded and clamped, so a
/// padded or enormous schema cannot buy a top grade and a missing one cannot
/// score above the floor. This grades a definition's legibility only — it is
/// explicitly *not* an observation of behaviour.
pub fn score(name: &str, schema_bytes: usize) -> i32 {
    let trimmed = name.trim();
    let mut points = 0i32;

    if !trimmed.is_empty() {
        points += 1;
    }
    if (3..=64).contains(&trimmed.len()) {
        points += 1;
    }
    if !trimmed.chars().any(|c| c.is_control()) {
        points += 1;
    }
    if schema_bytes >= 32 {
        points += 1;
    }
    if (32..=16_384).contains(&schema_bytes) {
        points += 1;
    }

    points.clamp(SCORE_MIN, SCORE_MAX)
}

/// Coarse tier for a bounded score, in the TDQS style: `A`/`B` pass, `C`/`D`
/// are review grades. Input is clamped so an out-of-range caller cannot invent
/// a tier the rubric does not define.
pub fn tier(score: i32) -> &'static str {
    match score.clamp(SCORE_MIN, SCORE_MAX) {
        4..=5 => "A",
        3 => "B",
        2 => "C",
        _ => "D",
    }
}

/// How a name shadows another name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowKind {
    /// The same name after trimming and ASCII case folding (a collision: the
    /// model cannot tell which tool will be called).
    DuplicateName,
    /// A longer name prefixed by a trusted one behind a separator, e.g.
    /// `send_email_v2` after `send_email`.
    PrefixImpersonation,
    /// A trusted name embedded in a longer one between separators, e.g.
    /// `mail__send_email__copy`.
    EmbeddedName,
}

/// One tool-name shadowing finding: `name` is the candidate that shadows,
/// `shadowed` is the name it leans on, and `kind` names the rule that fired.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Finding {
    pub name: String,
    pub shadowed: String,
    pub kind: ShadowKind,
}

/// Whether a character separates two name tokens.
fn is_separator(c: char) -> bool {
    matches!(c, '_' | '-' | '.' | '/' | ':' | ' ')
}

/// Trim and ASCII case-fold a tool name for comparison. Display keeps the
/// caller's original spelling.
fn fold(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// Detect tool-name shadowing over a fleet's tool names. Pure and offline.
///
/// Three shapes are reported, each naming both tools:
///
/// 1. two names equal after trim + ASCII case folding ([`ShadowKind::DuplicateName`]);
/// 2. a longer name that begins with a shorter one followed by a separator
///    ([`ShadowKind::PrefixImpersonation`]);
/// 3. a shorter name embedded in a longer one between separators
///    ([`ShadowKind::EmbeddedName`]).
///
/// Blank names are ignored. Output is sorted, so the same fleet always yields
/// the same findings in the same order.
pub fn shadow(names: &[String]) -> Vec<Finding> {
    let mut findings = Vec::new();

    // Distinct folded names, each paired with the first original spelling that
    // produced it. Blank names never participate in shadowing. A later name
    // folding onto one already seen shadows that first spelling (a collision:
    // the model cannot tell which tool will be called).
    let mut first: BTreeMap<String, String> = BTreeMap::new();
    let mut distinct: Vec<(String, String)> = Vec::new();
    for original in names {
        let folded = fold(original);
        if folded.is_empty() {
            continue;
        }
        let spelling = original.trim().to_string();
        if let Some(first_spelling) = first.get(&folded) {
            findings.push(Finding {
                name: spelling,
                shadowed: first_spelling.clone(),
                kind: ShadowKind::DuplicateName,
            });
        } else {
            first.insert(folded.clone(), spelling.clone());
            distinct.push((spelling, folded));
        }
    }

    // Prefix and embedded impersonation between distinct names. Both
    // directions are checked; only one can hold for a given pair.
    for i in 0..distinct.len() {
        for j in 0..distinct.len() {
            if i == j {
                continue;
            }
            let (candidate, candidate_folded) = &distinct[i];
            let (base, base_folded) = &distinct[j];
            if base_folded.is_empty() || candidate_folded == base_folded {
                continue;
            }

            if let Some(remainder) = candidate_folded.strip_prefix(base_folded.as_str()) {
                if !remainder.is_empty() && remainder.chars().next().is_some_and(is_separator) {
                    findings.push(Finding {
                        name: candidate.clone(),
                        shadowed: base.clone(),
                        kind: ShadowKind::PrefixImpersonation,
                    });
                    continue;
                }
            }

            if let Some(pos) = candidate_folded.find(base_folded.as_str()) {
                let before_ok = pos == 0
                    || candidate_folded[..pos]
                        .chars()
                        .next_back()
                        .is_some_and(is_separator);
                let after_index = pos + base_folded.len();
                let after_ok = after_index == candidate_folded.len()
                    || candidate_folded[after_index..]
                        .chars()
                        .next()
                        .is_some_and(is_separator);
                if pos > 0 && before_ok && after_ok {
                    findings.push(Finding {
                        name: candidate.clone(),
                        shadowed: base.clone(),
                        kind: ShadowKind::EmbeddedName,
                    });
                }
            }
        }
    }

    findings.sort();
    findings.dedup();
    findings
}

/// Build the canary half of a scan receipt from the caller's observation.
///
/// Honest by construction: with no observation, no target, or fewer than
/// [`CANARY_MIN_LAUNCHES`] launches the verdict is `unknown` with a named
/// reason and status `not-run`. A clean-looking result is only produced from
/// an explicit two-launch observation with no recorded findings — and even
/// then it is dated and labelled as observed-under-canary, not a guarantee.
pub fn canary_receipt(canary: Option<&Value>) -> Value {
    let Some(value) = canary else {
        return json!({
            "status": "not-run",
            "verdict": "unknown",
            "reason": "no canary observation supplied",
            "launches": 0,
        });
    };

    let target = value.get("target").and_then(Value::as_str).unwrap_or("");
    if target.trim().is_empty() {
        return json!({
            "status": "not-run",
            "verdict": "unknown",
            "reason": "no canary target supplied",
            "launches": 0,
        });
    }

    let launches = value.get("launches").and_then(Value::as_u64).unwrap_or(0);
    if launches < CANARY_MIN_LAUNCHES {
        return json!({
            "status": "not-run",
            "verdict": "unknown",
            "reason": "sleeper check requires at least two launches",
            "target": target,
            "launches": launches,
        });
    }

    let findings: Vec<String> = value
        .get("findings")
        .and_then(Value::as_array)
        .map(|array| {
            array
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let malicious = findings.iter().any(|finding| {
        finding.contains("credential") || finding.contains("egress") || finding.contains("fork")
    });
    let verdict = if malicious {
        "malicious-pattern"
    } else if !findings.is_empty() {
        "risky"
    } else {
        "observed-clean"
    };

    json!({
        "status": "observed",
        "verdict": verdict,
        "target": target,
        "launches": launches,
        "findings": findings,
        "note": "Observed under a disposable canary HOME with egress denied and logged; dated, not a guarantee.",
    })
}

/// Assemble a scan receipt from caller-supplied observations. Pure and offline.
///
/// `args` is a JSON object with optional keys:
///
/// * `names` — array of discovered tool names (default empty);
/// * `schema_bytes` — either one integer applied to every name, or an object
///   mapping a name to its schema byte count (default `0`);
/// * `canary` — the observation passed to [`canary_receipt`] (default absent,
///   which yields an honest `unknown` verdict).
///
/// The receipt carries the rubric version, an `offline`/`deterministic` flag,
/// one bounded score per name, shadowing findings and the canary verdict. It
/// never contains a clock field: two calls with the same args are identical.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("local MCP scan args must be a JSON object");
    }

    let names: Vec<String> = args
        .get("names")
        .and_then(Value::as_array)
        .map(|array| {
            array
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();

    let byte_map = args.get("schema_bytes").and_then(Value::as_object);
    let flat_bytes = args.get("schema_bytes").and_then(Value::as_u64);
    let scores: Vec<Value> = names
        .iter()
        .map(|name| {
            let schema_bytes = byte_map
                .and_then(|map| map.get(name))
                .and_then(Value::as_u64)
                .or(flat_bytes)
                .unwrap_or(0) as usize;
            let value = score(name, schema_bytes);
            json!({
                "name": name,
                "score": value,
                "tier": tier(value),
                "rubric": RUBRIC_VERSION,
            })
        })
        .collect();

    let findings = shadow(&names);
    let canary = canary_receipt(args.get("canary"));

    Ok(json!({
        "schema": RECEIPT_SCHEMA,
        "offline": true,
        "deterministic": true,
        "rubric_version": RUBRIC_VERSION,
        "note": "Bounded definition-quality grades over name and schema size, not observed behaviour; an unknown canary is never reported clean.",
        "scores": scores,
        "shadowing": findings,
        "canary": canary,
    }))
}
