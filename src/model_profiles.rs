//! Wave-6 F116 — model profiles: a requested model resolves to its exact profile,
//! or not at all.
//!
//! A turn names the model it wants. [`check`] resolves that name against the
//! configured profiles by exact string match and returns the matching profile
//! with its caps. There is no fallback path: an unknown name, an empty name,
//! a duplicated profile, or a matched profile with a zero cap is refused
//! loudly, naming the request and the known models. The nearest profile, the
//! first profile and any default profile are never substituted silently — a
//! caller that proceeds anyway has been told, in the error, exactly which
//! models do exist.
//!
//! [`caps_intersect`] is the matching bound: the most tokens a profile will
//! honour for a request offering `offered` tokens is the smallest of the
//! offer, the profile's context window and its output cap. An offer above a
//! cap is clamped down to the cap; a cap is never raised by an offer.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the receipt document.
pub const SCHEMA: &str = "mn-model-profiles/1";

/// The caps declared for one model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Exact model id this profile is caps for.
    pub model: String,
    /// Total context window, in tokens.
    pub context_window: u64,
    /// Maximum output, in tokens.
    pub output_cap: u64,
}

/// Resolve `requested` to its profile, or refuse.
///
/// Matching is exact: `requested` must equal a profile's `model` byte for
/// byte. An unknown, empty or whitespace-only request is an error naming the
/// request and every known model; a request matching more than one profile
/// is ambiguous and also refused rather than resolved by position; a matched
/// profile with a zero cap is invalid and is refused rather than returned as
/// a silent zero budget. No other profile is ever substituted.
pub fn check(requested: &str, profiles: &[Profile]) -> Result<Profile> {
    if requested.trim().is_empty() {
        bail!("model-profiles: requested model is empty; refusing to guess a profile");
    }
    if profiles.is_empty() {
        bail!(
            "model-profiles: no profiles configured; cannot resolve requested model '{requested}'"
        );
    }
    let matches: Vec<&Profile> = profiles
        .iter()
        .filter(|profile| profile.model == requested)
        .collect();
    match matches.len() {
        0 => {
            let known: Vec<&str> = profiles
                .iter()
                .map(|profile| profile.model.as_str())
                .collect();
            bail!(
                "model-profiles: unknown model '{requested}' (known: {}); refusing to substitute another profile",
                known.join(", ")
            );
        }
        1 => {
            let profile = matches[0];
            if profile.context_window == 0 || profile.output_cap == 0 {
                bail!(
                    "model-profiles: profile '{requested}' has invalid caps \
                     (context_window {}, output_cap {}); caps must be positive",
                    profile.context_window,
                    profile.output_cap
                );
            }
            Ok(profile.clone())
        }
        count => bail!(
            "model-profiles: model '{requested}' has {count} profiles; ambiguous, refusing to pick one"
        ),
    }
}

/// Bound `offered` tokens by a profile's caps.
///
/// Returns the smallest of `offered`, `context_window` and `output_cap`, so
/// an offer can lower the budget but can never raise it past either cap. A
/// zero cap bounds the result to zero. Caps wider than this platform's
/// `usize` saturate to `usize::MAX` instead of wrapping.
pub fn caps_intersect(p: &Profile, offered: usize) -> usize {
    let context_window = usize::try_from(p.context_window).unwrap_or(usize::MAX);
    let output_cap = usize::try_from(p.output_cap).unwrap_or(usize::MAX);
    offered.min(context_window).min(output_cap)
}

/// CLI-shaped entry point: resolve a requested model against JSON profiles
/// and return the receipt with the profile's caps and the intersected budget.
///
/// Input is an object:
///
/// * `model` (or `requested`) — the exact model id requested.
/// * `profiles` — an array of `{"model", "context_window", "output_cap"}`
///   objects. A missing or non-integer field is an error; no cap is assumed.
/// * `offered` — optional non-negative integer token offer, bounded by
///   [`caps_intersect`]. Absent means unbounded, so the effective budget is
///   the smaller cap.
///
/// An unknown model fails through [`check`] with the same loud refusal; the
/// receipt records `"substituted": false` so a substitution can never hide
/// inside a successful result.
pub fn run(args: &Value) -> Result<Value> {
    let requested = args
        .get("model")
        .or_else(|| args.get("requested"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("model-profiles: missing 'model' string"))?;

    let raw_profiles = args
        .get("profiles")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("model-profiles: missing 'profiles' array"))?;
    let mut profiles = Vec::with_capacity(raw_profiles.len());
    for (index, raw) in raw_profiles.iter().enumerate() {
        let model = raw
            .get("model")
            .and_then(Value::as_str)
            .filter(|model| !model.trim().is_empty())
            .ok_or_else(|| {
                anyhow!("model-profiles: profiles[{index}] needs a non-empty 'model' string")
            })?;
        profiles.push(Profile {
            model: model.to_owned(),
            context_window: cap(raw, index, "context_window")?,
            output_cap: cap(raw, index, "output_cap")?,
        });
    }

    let profile = check(requested, &profiles)?;

    let offered =
        match args.get("offered") {
            None => None,
            Some(raw) => {
                let value = raw.as_u64().ok_or_else(|| {
                    anyhow!("model-profiles: 'offered' must be a non-negative integer")
                })?;
                Some(usize::try_from(value).map_err(|_| {
                    anyhow!("model-profiles: 'offered' exceeds this platform's usize")
                })?)
            }
        };
    let effective = caps_intersect(&profile, offered.unwrap_or(usize::MAX));

    Ok(json!({
        "schema": SCHEMA,
        "model": profile.model,
        "requested": requested,
        "context_window": profile.context_window,
        "output_cap": profile.output_cap,
        "offered": offered,
        "effective": effective,
        "substituted": false,
    }))
}

fn cap(raw: &Value, index: usize, key: &str) -> Result<u64> {
    raw.get(key).and_then(Value::as_u64).ok_or_else(|| {
        anyhow!("model-profiles: profiles[{index}] needs a non-negative integer '{key}'")
    })
}
