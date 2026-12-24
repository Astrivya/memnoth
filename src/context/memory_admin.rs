//! Wave-6 F104 — memory admin: fact scope promotion, subscriptions, quality score.
//!
//! A [`Fact`] carries a lifecycle `scope` and a `subscribers` count. The scope
//! ladder is `draft -> reviewed -> promoted`, and [`transition`] moves a fact
//! exactly one rung at a time, in either direction: promotion climbs, demotion
//! steps back, and a jump over a rung is refused without mutating the fact.
//!
//! [`quality`] reports the promoted fraction over every fact handed to it: the
//! denominator is the full slice, so a slice with two promoted facts among
//! four reads `0.5`, never a flattering `1.0` over promoted facts alone.
//! Subscription counts ride along in the same receipt so an operator can see
//! how much of the subscribed surface is actually promoted.
//!
//! Self-contained (only `anyhow` and `serde_json`); include by path in tests
//! before wiring into `lib.rs`, exactly like the other tranche modules.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-memory-admin/1";

/// The scope ladder, lowest rung first. Promotion and demotion both move one
/// rung along this list; anything else is refused.
pub const SCOPES: [&str; 3] = ["draft", "reviewed", "promoted"];

/// Index of a scope on the ladder, or `None` for an unrecognised scope.
fn scope_index(scope: &str) -> Option<usize> {
    SCOPES.iter().position(|known| *known == scope)
}

/// One administered fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    /// Identifies the fact.
    pub id: String,
    /// Lifecycle scope: one of [`SCOPES`].
    pub scope: String,
    /// How many consumers subscribe to this fact.
    pub subscribers: usize,
}

impl Fact {
    /// Build a fact from its id, scope and subscriber count.
    pub fn new(id: impl Into<String>, scope: impl Into<String>, subscribers: usize) -> Self {
        Self {
            id: id.into(),
            scope: scope.into(),
            subscribers,
        }
    }

    /// Read a [`Fact`] from a JSON object with `id`, `scope` and `subscribers`
    /// fields. Missing or wrongly typed fields are an error, not a default:
    /// `subscribers` may be omitted only when it is genuinely zero, so it
    /// defaults to `0` when absent but must be an unsigned integer when given.
    pub fn from_value(value: &Value) -> Result<Self> {
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("fact.id must be a string"))?
            .to_string();
        let scope = value
            .get("scope")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("fact.scope must be a string"))?
            .to_string();
        let subscribers = match value.get("subscribers") {
            None => 0,
            Some(raw) => raw
                .as_u64()
                .ok_or_else(|| anyhow!("fact.subscribers must be an unsigned integer"))?
                as usize,
        };
        Ok(Self {
            id,
            scope,
            subscribers,
        })
    }

    /// Serialize this fact for a receipt.
    pub fn to_value(&self) -> Value {
        json!({
            "id": self.id,
            "scope": self.scope,
            "subscribers": self.subscribers,
        })
    }
}

/// Move `f` to scope `to` when that is exactly one rung away on the ladder:
/// `draft -> reviewed -> promoted` going up, the same steps in reverse coming
/// down.
///
/// Returns `true` and updates `f.scope` on an allowed step. Returns `false`
/// and leaves `f` untouched for a jump over a rung, a self-transition, or an
/// unrecognised current or target scope — a refused move is reported, never
/// half-applied.
pub fn transition(f: &mut Fact, to: &str) -> bool {
    let (Some(from), Some(target)) = (scope_index(&f.scope), scope_index(to)) else {
        return false;
    };
    if from.abs_diff(target) != 1 {
        return false;
    }
    f.scope = to.to_string();
    true
}

/// Promoted-fraction quality receipt over `facts`.
///
/// The denominator is every fact in the slice. An empty slice reports
/// `total: 0` and `fraction: 0.0` — no facts is no evidence of quality, and
/// the receipt says so instead of dividing by zero or claiming `1.0`.
pub fn quality(facts: &[Fact]) -> Value {
    let total = facts.len();
    let promoted = facts.iter().filter(|f| f.scope == "promoted").count();
    let fraction = if total == 0 {
        0.0
    } else {
        promoted as f64 / total as f64
    };
    let subscribers: usize = facts.iter().map(|f| f.subscribers).sum();
    let promoted_subscribers: usize = facts
        .iter()
        .filter(|f| f.scope == "promoted")
        .map(|f| f.subscribers)
        .sum();
    json!({
        "schema": SCHEMA,
        "total": total,
        "promoted": promoted,
        "fraction": fraction,
        "subscribers": subscribers,
        "promoted_subscribers": promoted_subscribers,
    })
}

/// Read the `facts` array from an arguments object.
fn facts_from(args: &Value) -> Result<Vec<Fact>> {
    let raw = args
        .get("facts")
        .ok_or_else(|| anyhow!("missing 'facts' array"))?;
    let items = raw
        .as_array()
        .ok_or_else(|| anyhow!("'facts' must be an array"))?;
    items.iter().map(Fact::from_value).collect()
}

/// CLI-shaped entry point: administer facts from a JSON object and return the
/// receipt.
///
/// Accepted shapes:
///
/// * `{"facts": [...]}` — quality over the facts as given.
/// * `{"facts": [...], "transitions": [{"id": …, "to": …}, …]}` — apply each
///   one-rung transition by id first (each result is reported in
///   `transitions`, applied or refused), then score the resulting facts.
/// * `{"fact": {...}, "to": "reviewed"}` — a single transition; the receipt
///   carries `applied` and the fact before and after.
///
/// A refused transition is data in the receipt, not an error. Malformed input
/// (a missing `facts` array, a fact without an id, a transition naming no
/// known fact id) is an error.
pub fn run(args: &Value) -> Result<Value> {
    if let Some(to) = args.get("to").and_then(Value::as_str) {
        let fact_value = args.get("fact").unwrap_or(args);
        let mut fact = Fact::from_value(fact_value)?;
        let from = fact.scope.clone();
        let applied = transition(&mut fact, to);
        return Ok(json!({
            "schema": SCHEMA,
            "applied": applied,
            "from": from,
            "to": to,
            "fact": fact.to_value(),
        }));
    }

    let mut facts = facts_from(args)?;
    let mut results = Vec::new();
    if let Some(raw) = args.get("transitions") {
        let items = raw
            .as_array()
            .ok_or_else(|| anyhow!("'transitions' must be an array"))?;
        for item in items {
            let id = item
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("transition.id must be a string"))?;
            let to = item
                .get("to")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("transition.to must be a string"))?;
            let fact = facts
                .iter_mut()
                .find(|f| f.id == id)
                .ok_or_else(|| anyhow!("transition names unknown fact id '{id}'"))?;
            let from = fact.scope.clone();
            let applied = transition(fact, to);
            results.push(json!({
                "id": fact.id,
                "from": from,
                "to": to,
                "applied": applied,
                "scope": fact.scope,
            }));
        }
    }

    let mut receipt = quality(&facts);
    receipt["facts"] = json!(facts.iter().map(Fact::to_value).collect::<Vec<_>>());
    receipt["transitions"] = json!(results);
    Ok(receipt)
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid memory-admin arguments: {err}"))?;
    run(&args)
}
