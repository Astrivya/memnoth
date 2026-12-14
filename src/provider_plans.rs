//! Wave-6 HA-25 — provider-abstraction plans consumer core.
//!
//! Callers supply the plans already obtained for every provider they know
//! about; this module is the consumer over that list. It does not fetch,
//! invent, or substitute a provider: [`plans_for`] keeps only the plans
//! whose `provider` is exactly the requested id, and [`usage_endpoint`]
//! returns an endpoint only from a plan for that exact provider. An unknown
//! provider therefore yields an empty list and `None` — never another
//! provider's plan or endpoint dressed up as its own.
//!
//! [`run`] is the JSON entry point. It reads
//! `{"provider": …, "plans": [{"provider": …, "endpoint": …,
//! "allowance_calls": …}, …]}` and returns a receipt naming the provider, the
//! exact-match plans, their count, and the usage endpoint (`null` when the
//! provider is unknown).
//!
//! Pure over its arguments: no files, network, clock or model, and no
//! provider-facing API of any kind. The module is deliberately
//! self-contained (only `anyhow` and `serde_json`) so it can be included
//! straight from a test with `#[path]`, before it is wired into `lib.rs`.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-provider-plans/1";

/// One provider's plan, as supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Provider id this plan belongs to, matched exactly.
    pub provider: String,
    /// Usage endpoint carried by this plan.
    pub endpoint: String,
    /// Call allowance granted by this plan.
    pub allowance_calls: u64,
}

/// The plans for exactly `provider`, in input order.
///
/// Matching is exact — no trimming, case folding, or prefix rules — so a
/// near-miss id matches nothing. An unknown provider yields an empty vec;
/// another provider's plans are never substituted for it.
#[must_use]
pub fn plans_for(plans: &[Plan], provider: &str) -> Vec<Plan> {
    plans
        .iter()
        .filter(|plan| plan.provider == provider)
        .cloned()
        .collect()
}

/// The usage endpoint for exactly `provider`, taken from its first plan.
///
/// `None` when no plan names that provider: an unknown provider has no
/// endpoint here, and no other provider's endpoint is offered in its place.
#[must_use]
pub fn usage_endpoint(plans: &[Plan], provider: &str) -> Option<String> {
    plans
        .iter()
        .find(|plan| plan.provider == provider)
        .map(|plan| plan.endpoint.clone())
}

/// One plan as a receipt row.
fn plan_value(plan: &Plan) -> Value {
    json!({
        "provider": plan.provider,
        "endpoint": plan.endpoint,
        "allowance_calls": plan.allowance_calls,
    })
}

/// One `Plan` read from its JSON object, tagged with its index on error.
fn parse_plan(entry: &Value, index: usize) -> Result<Plan> {
    let malformed =
        || anyhow!("plans[{index}] must be an object with provider, endpoint and allowance_calls");
    let object = entry.as_object().ok_or_else(malformed)?;
    let provider = object
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(malformed)?;
    if provider.trim().is_empty() {
        bail!("plans[{index}] has a blank provider");
    }
    let endpoint = object
        .get("endpoint")
        .and_then(Value::as_str)
        .ok_or_else(malformed)?;
    let allowance_calls = object
        .get("allowance_calls")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?;
    Ok(Plan {
        provider: provider.to_string(),
        endpoint: endpoint.to_string(),
        allowance_calls,
    })
}

/// CLI-shaped entry point: filter `plans` to one provider and return the
/// receipt.
///
/// Accepted shape: `{"provider": …, "plans": [{…}, …]}` (see the module
/// docs). An unknown provider is not an error — it yields an empty plan
/// list, a count of `0`, and a `null` usage endpoint.
///
/// # Errors
///
/// Returns an error when `provider` is missing or blank, when `plans` is
/// missing or not an array, or when any plan entry is malformed.
pub fn run(args: &Value) -> Result<Value> {
    let provider = args
        .get("provider")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'provider' string"))?;
    if provider.trim().is_empty() {
        bail!("provider must not be blank");
    }
    let raw_plans = args
        .get("plans")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'plans' array"))?;
    let mut plans: Vec<Plan> = Vec::with_capacity(raw_plans.len());
    for (index, entry) in raw_plans.iter().enumerate() {
        plans.push(parse_plan(entry, index)?);
    }
    let matched = plans_for(&plans, provider);
    let count = matched.len();
    let rows: Vec<Value> = matched.iter().map(plan_value).collect();
    Ok(json!({
        "schema": SCHEMA,
        "provider": provider,
        "plans": rows,
        "count": count,
        "usage_endpoint": usage_endpoint(&plans, provider),
    }))
}
