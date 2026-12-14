//! Wave-6 F131 — contradiction-live: surfacing and human resolution (F131). | Wave-6 HA-35 — contradiction-live: surfacing and human resolution.
//!
//!
//! Two claims can disagree about the same thing. This module names such a
//! pair instead of deciding it: [`surface`] returns both sides verbatim, and
//! nothing here ever merges them into a single claim, picks a winner by
//! order or recency, or rewrites a text to make the disagreement vanish.
//!
//! Detection is deliberately narrow and stated plainly. A pair contradicts
//! when the two texts have the same core tokens and differ only in negation
//! parity — one side negated, the other not (`is complete` against
//! `is not complete`, `is up` against `is never up`). Rewordings, antonyms
//! and any other difference are out of scope: an empty result means "no
//! pair contradicts by negation", not "these claims are mutually
//! consistent in every respect".
//!
//! Resolution is a human act recorded in the claim list itself. [`resolve`]
//! keeps both original claims verbatim and appends a resolution record
//! naming the kept and dropped ids. The dropped claim stays in the list as
//! history; it is simply no longer surfaced against the claim it lost to.
//! A pair can be resolved at most once, and [`surface`] never treats a
//! resolution record as a claim about the world.

use std::collections::HashSet;

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-contradictions/1";

/// Id prefix reserved for resolution records appended by [`resolve`].
pub const RESOLUTION_PREFIX: &str = "resolution:";

/// Negation words recognised by [`surface`]. Contractions ending in `n't`
/// are expanded to `not` before tokenising, so `isn't` counts here too.
const NEGATIONS: &[&str] = &["not", "never", "no", "none", "cannot", "cant"];

/// One named assertion. The `id` is how a conflict or a resolution refers
/// to it; both sides of a conflict keep their ids and texts verbatim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// Stable identity of the claim.
    pub id: String,
    /// The asserted text, kept exactly as given.
    pub text: String,
}

impl Claim {
    /// Build a claim from an id and a text.
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }

    /// Read a [`Claim`] from a JSON object with `id` and `text` fields.
    /// Missing, wrongly typed or blank fields are an error, not a default:
    /// an unnamed or empty claim cannot take part in a named conflict.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("claim.id must be a string"))?;
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("claim.text must be a string"))?;
        if id.trim().is_empty() {
            bail!("claim.id must not be blank");
        }
        if text.trim().is_empty() {
            bail!("claim '{id}' text must not be blank");
        }
        Ok(Self::new(id, text))
    }

    /// This claim as a JSON object with `id` and `text`, verbatim.
    pub fn to_value(&self) -> Value {
        json!({ "id": self.id, "text": self.text })
    }

    /// True for a resolution record rather than a world claim.
    fn is_resolution(&self) -> bool {
        self.id.starts_with(RESOLUTION_PREFIX)
    }
}

/// The id of the resolution record [`resolve`] appends for a pair.
fn resolution_id(keep_id: &str, drop_id: &str) -> String {
    format!("{RESOLUTION_PREFIX}{keep_id}:{drop_id}")
}

/// Split `text` into its core tokens and its negation parity.
///
/// Tokens are alphanumeric words, lowercased, with `n't` expanded to `not`
/// first. Negation words are removed from the core and toggle the parity,
/// so a double negation reads as positive. Core tokens are sorted, making
/// the result a token multiset: word order and repetition both matter.
fn normalize(text: &str) -> (Vec<String>, bool) {
    let lowered = text
        .to_lowercase()
        .replace("n’t", " not")
        .replace("n't", " not");
    let mut core = Vec::new();
    let mut negated = false;
    for token in lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
    {
        if NEGATIONS.contains(&token) {
            negated = !negated;
        } else {
            core.push(token.to_string());
        }
    }
    core.sort();
    (core, negated)
}

/// True when both claims say the same thing with opposite negation.
fn contradicts(a: &Claim, b: &Claim) -> bool {
    if a.id == b.id {
        return false;
    }
    let (core_a, negated_a) = normalize(&a.text);
    let (core_b, negated_b) = normalize(&b.text);
    !core_a.is_empty() && core_a == core_b && negated_a != negated_b
}

/// Find every contradictory pair in `claims`, by negation.
///
/// Each pair is returned as `(first, second)` in input order, both sides
/// cloned verbatim: surfacing names the conflict, it never merges, rewrites
/// or drops either claim. Resolution records are not claims and never
/// appear as a side; a pair already covered by a resolution record is not
/// surfaced again. Pairs with the same core tokens and negation on both
/// sides agree, and texts differing in any other word are out of scope.
pub fn surface(claims: &[Claim]) -> Vec<(Claim, Claim)> {
    let markers: HashSet<&str> = claims
        .iter()
        .filter(|claim| claim.is_resolution())
        .map(|claim| claim.id.as_str())
        .collect();
    let mut pairs = Vec::new();
    for (i, a) in claims.iter().enumerate() {
        if a.is_resolution() {
            continue;
        }
        for b in &claims[i + 1..] {
            if b.is_resolution() {
                continue;
            }
            let forward = resolution_id(&a.id, &b.id);
            let reverse = resolution_id(&b.id, &a.id);
            if markers.contains(forward.as_str()) || markers.contains(reverse.as_str()) {
                continue;
            }
            if contradicts(a, b) {
                pairs.push((a.clone(), b.clone()));
            }
        }
    }
    pairs
}

/// Record a human resolution: keep `keep_id`, drop `drop_id`.
///
/// Returns `true` when the resolution was recorded. Both claims must exist
/// as ordinary claims, must differ, and the pair must not already be
/// resolved in either direction; in every refusal case the list is left
/// untouched and `false` is returned.
///
/// On success the kept and dropped claims stay in `claims` byte-for-byte —
/// that retained list is the history — and one resolution record is
/// appended naming both ids. Nothing is merged and no text is rewritten.
pub fn resolve(claims: &mut Vec<Claim>, keep_id: &str, drop_id: &str) -> bool {
    if keep_id.trim().is_empty() || drop_id.trim().is_empty() || keep_id == drop_id {
        return false;
    }
    let present = |id: &str| {
        claims
            .iter()
            .any(|claim| !claim.is_resolution() && claim.id == id)
    };
    if !present(keep_id) || !present(drop_id) {
        return false;
    }
    let already = claims.iter().any(|claim| {
        claim.is_resolution()
            && (claim.id == resolution_id(keep_id, drop_id)
                || claim.id == resolution_id(drop_id, keep_id))
    });
    if already {
        return false;
    }
    claims.push(Claim::new(
        resolution_id(keep_id, drop_id),
        format!("kept {keep_id}; dropped {drop_id}"),
    ));
    true
}

/// Resolution records present in `claims`, as receipt objects. Each names
/// the record id and, when both claims are still in the list, the kept and
/// dropped ids it was generated from. An orphan record whose claims have
/// left the list is still listed, with null ids, rather than omitted.
fn resolutions(claims: &[Claim]) -> Vec<Value> {
    let ordinary: Vec<&Claim> = claims.iter().filter(|c| !c.is_resolution()).collect();
    let mut out = Vec::new();
    for marker in claims.iter().filter(|c| c.is_resolution()) {
        let mut matched = None;
        for keep in &ordinary {
            for drop in &ordinary {
                if marker.id == resolution_id(&keep.id, &drop.id) {
                    matched = Some((keep.id.clone(), drop.id.clone()));
                    break;
                }
            }
            if matched.is_some() {
                break;
            }
        }
        let (keep_id, drop_id) = match matched {
            Some((keep, drop)) => (json!(keep), json!(drop)),
            None => (Value::Null, Value::Null),
        };
        out.push(json!({
            "id": marker.id,
            "keep_id": keep_id,
            "drop_id": drop_id,
            "text": marker.text,
        }));
    }
    out
}

/// Parse and validate the claim list from `args`.
///
/// Accepted shapes are a top-level JSON array of claims or an object with a
/// `claims` array. Every entry must be a well-formed [`Claim`] and ids must
/// be unique: a duplicated id would make a keep/drop resolution ambiguous,
/// so it is an error rather than a first-wins guess. An empty list is
/// valid and yields an honest empty result downstream.
fn parse_claims(args: &Value) -> Result<Vec<Claim>> {
    let entries = if let Some(array) = args.as_array() {
        array
    } else {
        args.get("claims")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("missing 'claims' array"))?
    };
    let mut claims = Vec::with_capacity(entries.len());
    let mut seen: HashSet<String> = HashSet::new();
    for entry in entries {
        let claim = Claim::from_value(entry)?;
        if !seen.insert(claim.id.clone()) {
            bail!("duplicate claim id '{}'", claim.id);
        }
        claims.push(claim);
    }
    Ok(claims)
}

/// The human resolution requested in `args`, if any.
///
/// Read from a `resolve` object when present, otherwise from top-level
/// `keep_id` / `drop_id` fields. Giving exactly one of the pair, or a
/// blank or non-string id, is an error: a half-named resolution must fail
/// loudly instead of being guessed at.
fn requested_resolution(args: &Value) -> Result<Option<(String, String)>> {
    let source = args.get("resolve").unwrap_or(args);
    let keep = source.get("keep_id");
    let drop = source.get("drop_id");
    match (keep, drop) {
        (None, None) => Ok(None),
        (Some(keep), Some(drop)) => {
            let keep = keep
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| anyhow!("'keep_id' must be a non-blank string"))?;
            let drop = drop
                .as_str()
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| anyhow!("'drop_id' must be a non-blank string"))?;
            Ok(Some((keep.to_string(), drop.to_string())))
        }
        _ => bail!("'keep_id' and 'drop_id' must be given together"),
    }
}

/// CLI-shaped entry point: read claims from a JSON value, surface their
/// contradictory pairs by negation, optionally record one human resolution,
/// and return the receipt.
///
/// The receipt always carries the full claim list verbatim (history is
/// never rewritten), an explicit `conflicts` array — empty when there is
/// no contradictory pair, never omitted — each conflict naming both sides,
/// and `merged: false`. A requested resolution that cannot be recorded is
/// an error, so a human decision is never silently dropped.
pub fn run(args: &Value) -> Result<Value> {
    let mut claims = parse_claims(args)?;
    let requested = requested_resolution(args)?;
    let resolution = match &requested {
        Some((keep_id, drop_id)) => {
            if !resolve(&mut claims, keep_id, drop_id) {
                bail!(
                    "cannot resolve '{keep_id}' against '{drop_id}': both claims must exist, \
                     differ, and not already be resolved"
                );
            }
            json!({
                "id": resolution_id(keep_id, drop_id),
                "keep_id": keep_id,
                "drop_id": drop_id,
            })
        }
        None => Value::Null,
    };

    let conflicts = surface(&claims);
    let status = if conflicts.is_empty() {
        if requested.is_some() {
            "resolved"
        } else {
            "no_conflicts"
        }
    } else {
        "conflicts_found"
    };
    let reason = match status {
        "resolved" => {
            "human resolution recorded; both original claims are retained in the claim list"
        }
        "conflicts_found" => {
            "contradictory claims are named in 'conflicts' and left unmerged until a human resolves them"
        }
        _ => "no pair of claims contradicts by negation",
    };

    Ok(json!({
        "schema": SCHEMA,
        "status": status,
        "merged": false,
        "claims": claims.iter().map(Claim::to_value).collect::<Vec<_>>(),
        "conflicts": conflicts
            .iter()
            .map(|(a, b)| json!({
                "a": a.to_value(),
                "b": b.to_value(),
                "left_id": a.id,
                "right_id": b.id,
                "reason": format!(
                    "claims '{}' and '{}' have the same core tokens but opposite negation",
                    a.id, b.id
                ),
            }))
            .collect::<Vec<_>>(),
        "conflict_count": conflicts.len(),
        "resolutions": resolutions(&claims),
        "resolution": resolution,
        "history_count": claims.len(),
        "reason": reason,
    }))
}
