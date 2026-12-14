//! Wave-6 F141 — the team rules gate.
//!
//! One effect vocabulary and one combination rule for every local source that
//! can say something about an action: rules, skills, memory and projects. A
//! source contributes an [`Effect`]; [`decide`] folds the contributions into
//! the one effect the gate enforces.
//!
//! Precedence is `deny > ask > allow`, independent of declaration order. A tie
//! keeps the first declared source as the explainer, so a receipt always names
//! a stable rule. With no contributions the gate fails closed to `ask`: a
//! human question, never a silent allow.
//!
//! This module is self-contained (only `anyhow` and `serde_json`) so it can be
//! included directly from a test with `#[path]` before it is wired into
//! `lib.rs`.

use std::fmt;

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-team-rules/1";

/// The explainer when no source contributed an effect.
pub const DEFAULT_RULE: &str = "<default>";

/// What one source contributes to the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Allow,
    Ask,
    Deny,
}

impl Effect {
    /// Stable wire label. Never upper-cased: receipts compare against this.
    pub fn as_str(self) -> &'static str {
        match self {
            Effect::Allow => "allow",
            Effect::Ask => "ask",
            Effect::Deny => "deny",
        }
    }

    /// Higher wins. Deny outranks ask, ask outranks allow.
    fn precedence(self) -> u8 {
        match self {
            Effect::Allow => 1,
            Effect::Ask => 2,
            Effect::Deny => 3,
        }
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Fold every source contribution into one verdict.
///
/// Returns the name of the rule that decided the verdict plus that verdict.
/// Equal-precedence contributions keep the first one declared, so adding a
/// later same-effect rule cannot change the explanation.
///
/// The name keeps the caller's lifetime rather than `'static`: call sites pass
/// string literals, so the returned name is `'static` there, while a caller
/// that parsed names from JSON can still use its borrowed names.
pub fn decide<'a>(effects: &[(&'a str, Effect)]) -> (&'a str, Effect) {
    let mut winner: Option<(&'a str, Effect)> = None;
    for (name, effect) in effects {
        match winner {
            None => winner = Some((name, *effect)),
            Some((_, held)) if effect.precedence() > held.precedence() => {
                winner = Some((name, *effect));
            }
            Some(_) => {}
        }
    }
    winner.unwrap_or((DEFAULT_RULE, Effect::Ask))
}

/// Parse the wire label of one effect.
fn effect_from(value: &Value) -> Result<Effect> {
    let label = value
        .as_str()
        .ok_or_else(|| anyhow!("effect must be a string (allow, ask or deny)"))?;
    match label {
        "allow" => Ok(Effect::Allow),
        "ask" => Ok(Effect::Ask),
        "deny" => Ok(Effect::Deny),
        other => bail!("unknown effect '{other}' (expected allow, ask or deny)"),
    }
}

/// Read one `{name, effect}` object or one `[name, effect]` pair.
fn contribution(rule: &Value, index: usize) -> Result<(&str, Effect)> {
    match rule {
        Value::Object(_) => {
            let name = rule
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("rule {index} is missing a string 'name'"))?;
            let effect = effect_from(
                rule.get("effect")
                    .ok_or_else(|| anyhow!("rule {index} is missing an 'effect'"))?,
            )?;
            Ok((name, effect))
        }
        Value::Array(pair) if pair.len() == 2 => {
            let name = pair[0]
                .as_str()
                .ok_or_else(|| anyhow!("rule {index} has a non-string name"))?;
            Ok((name, effect_from(&pair[1])?))
        }
        _ => bail!("rule {index} must be an object with name/effect or a [name, effect] pair"),
    }
}

/// Decide a gate and return a self-describing receipt.
///
/// `args` is either an array of contributions or an object with a `rules`
/// array. The receipt records the winning effect, the explaining rule, a
/// human-readable explanation, and every contribution in input order so the
/// decision can be replayed without re-reading the sources.
pub fn run(args: &Value) -> Result<Value> {
    let rules = args
        .get("rules")
        .unwrap_or(args)
        .as_array()
        .ok_or_else(|| anyhow!("expected an array of contributions, or an object with 'rules'"))?;

    let mut effects: Vec<(&str, Effect)> = Vec::with_capacity(rules.len());
    for (index, rule) in rules.iter().enumerate() {
        effects.push(contribution(rule, index)?);
    }

    let (rule, effect) = decide(&effects);
    let considered: Vec<Value> = effects
        .iter()
        .map(|(name, effect)| json!({"rule": name, "effect": effect.as_str()}))
        .collect();

    Ok(json!({
        "schema": SCHEMA,
        "effect": effect.as_str(),
        "rule": rule,
        "explanation": format!("{effect} wins by rule '{rule}'"),
        "considered": considered,
    }))
}
