//! `mn branch-tournaments` — wiring for the pure
//! [`crate::branch_tournaments`] core.
//!
//! The core owns its own JSON-shaped value so it can be tested standalone;
//! this module is the only place that value is converted to and from
//! `serde_json`, parses the `--branches` JSON argument, and returns the
//! election receipt as an [`Outcome`]. Nothing is written anywhere.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};

use crate::branch_tournaments::Value as CoreValue;
use crate::cli::BranchTournamentsArgs;
use crate::output::Outcome;

/// Elect the best branch by quality per token from `--branches` scorecards.
pub fn run(args: &BranchTournamentsArgs) -> Result<Outcome> {
    let branches_json: serde_json::Value = serde_json::from_str(&args.branches)
        .context("--branches must be JSON: an array of [name, quality, tokens] scorecards")?;
    let input = to_core(branches_json).context("--branches must be JSON values")?;
    let receipt = crate::branch_tournaments::run(&input)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("branch-tournaments")?;
    let text = receipt.to_json();
    let data: serde_json::Value =
        serde_json::from_str(&text).context("encode branch-tournaments receipt")?;
    Ok(Outcome::new("branch-tournaments", text, data))
}

/// Convert a `serde_json` value into the core value type. Numbers the core
/// cannot hold (negative, fractional, or past `u64`) are refused by name
/// rather than truncated.
fn to_core(value: serde_json::Value) -> Result<CoreValue> {
    Ok(match value {
        serde_json::Value::Null => CoreValue::Null,
        serde_json::Value::Bool(flag) => CoreValue::Bool(flag),
        serde_json::Value::Number(number) => match number.as_u64() {
            Some(unsigned) => CoreValue::Num(unsigned),
            None => bail!("expected an unsigned integer, got {number}"),
        },
        serde_json::Value::String(text) => CoreValue::Str(text),
        serde_json::Value::Array(items) => {
            let mut converted = Vec::with_capacity(items.len());
            for item in items {
                converted.push(to_core(item)?);
            }
            CoreValue::Arr(converted)
        }
        serde_json::Value::Object(map) => CoreValue::Obj(
            map.into_iter()
                .map(|(key, value)| to_core(value).map(|value| (key, value)))
                .collect::<Result<BTreeMap<_, _>>>()?,
        ),
    })
}
