//! Wave-6 F56 — sponsored verified packs gate.
//!
//! A sponsored pack lane is live only when at least one cohort is both
//! prepaid and settled. A prepaid cohort that has not settled does not
//! count, and neither does a settled cohort that was not prepaid.
//! [`verdict`] is the single pure source of truth for that rule; [`run`]
//! turns a JSON cohort list into the same auditable receipt.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-sponsored-packs/1";

/// One sponsored pack cohort and how it was paid for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cohort {
    /// Name of the sponsored pack this cohort belongs to.
    pub pack: String,
    /// Whether the cohort was prepaid.
    pub prepaid: bool,
    /// Whether the cohort has settled.
    pub settled: bool,
}

/// Gate for sponsored verified packs from a cohort slice.
///
/// Live only with at least one cohort that is both prepaid and settled.
/// Otherwise kill, naming the gap: `prepaid_not_settled` when a prepaid
/// cohort exists but none has settled, else `no_prepaid_cohort`.
pub fn verdict(cohorts: &[Cohort]) -> Value {
    let prepaid = cohorts.iter().filter(|c| c.prepaid).count();
    let prepaid_settled = cohorts.iter().filter(|c| c.prepaid && c.settled).count();
    let prepaid_unsettled = cohorts.iter().filter(|c| c.prepaid && !c.settled).count();
    let settled_prepaid_packs: Vec<&str> = cohorts
        .iter()
        .filter(|c| c.prepaid && c.settled)
        .map(|c| c.pack.as_str())
        .collect();

    let (verdict, gap, reason) = if prepaid_settled >= 1 {
        (
            "Live",
            Value::Null,
            "at least one prepaid and settled cohort exists",
        )
    } else if prepaid_unsettled >= 1 {
        (
            "Kill",
            json!("prepaid_not_settled"),
            "a prepaid cohort exists but none is settled; prepaid-not-settled does not count",
        )
    } else {
        (
            "Kill",
            json!("no_prepaid_cohort"),
            "no prepaid cohort exists; at least one prepaid and settled cohort is required",
        )
    };

    json!({
        "schema": SCHEMA,
        "verdict": verdict,
        "live": verdict == "Live",
        "gap": gap,
        "reason": reason,
        "cohorts": cohorts.len(),
        "prepaid": prepaid,
        "prepaid_settled": prepaid_settled,
        "prepaid_unsettled": prepaid_unsettled,
        "settled_prepaid_packs": settled_prepaid_packs,
    })
}

/// CLI-shaped entry point: read a `cohorts` array (or pass the array
/// directly) and return the [`verdict`] receipt. A missing array is an
/// empty cohort set, which kills; a malformed row is an error rather
/// than a silently skipped one.
pub fn run(args: &Value) -> Result<Value> {
    let raw = if args.is_array() {
        args
    } else {
        args.get("cohorts").unwrap_or(&Value::Null)
    };
    let cohorts = match raw {
        Value::Null => Vec::new(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, item)| parse_cohort(item, index))
            .collect::<Result<Vec<_>>>()?,
        _ => bail!("`cohorts` must be an array"),
    };
    Ok(verdict(&cohorts))
}

/// Decode one cohort from `{pack, prepaid, settled}`.
fn parse_cohort(value: &Value, index: usize) -> Result<Cohort> {
    let pack = value
        .get("pack")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("cohorts[{index}].pack must be a string"))?
        .to_owned();
    let prepaid = value
        .get("prepaid")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("cohorts[{index}].prepaid must be a boolean"))?;
    let settled = value
        .get("settled")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow!("cohorts[{index}].settled must be a boolean"))?;
    Ok(Cohort {
        pack,
        prepaid,
        settled,
    })
}
