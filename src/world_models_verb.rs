//! `mn world-models` — wiring for the pure [`crate::world_models`] core.
//!
//! The core owns its own JSON-shaped value so it can be tested standalone;
//! this module is the only place that value is converted to and from
//! `serde_json`, parses the `--observed` JSON argument, and returns the
//! backtest receipt as an [`Outcome`]. Nothing is written anywhere.

use anyhow::{Context, Result, bail};

use crate::cli::WorldModelsArgs;
use crate::output::Outcome;
use crate::world_models::Value as CoreValue;

/// Run the rolling-origin backtest over `--observed` against `--baseline`.
pub fn run(args: &WorldModelsArgs) -> Result<Outcome> {
    let observed_json: serde_json::Value = serde_json::from_str(&args.observed)
        .context("--observed must be JSON: an array of [origin, outcome] pairs")?;
    let input = CoreValue::Obj(vec![
        ("baseline".to_owned(), CoreValue::Num(args.baseline)),
        (
            "observed".to_owned(),
            to_core(observed_json).context("--observed must be JSON values")?,
        ),
    ]);
    let receipt = crate::world_models::run(&input)
        .map_err(|error| anyhow::anyhow!(error.to_string()))
        .context("world-models")?;
    let text = receipt.to_json_string();
    let data: serde_json::Value =
        serde_json::from_str(&text).context("encode world-models receipt")?;
    Ok(Outcome::new("world-models", text, data))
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
                .collect::<Result<Vec<_>>>()?,
        ),
    })
}
