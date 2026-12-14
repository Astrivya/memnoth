//! Wave-6 F89 — memory compiler receipt: pilots retarget/verify, else collapse to diet.
//!
//! The compiler core takes measured counts, not text: `tokens` is the count a
//! caller measured for the named `model`, and `budget` is the ceiling that
//! count must fit. Token counts are only meaningful for the model they were
//! measured against, so [`run`] refuses an empty model or a model that does
//! not match the requested target model — a mismatch is never silently
//! recompiled under another model's counts.
//!
//! Two pilot decisions are tried first, in order:
//!
//! 1. **Retarget** — the measured tokens are carried to the target as-is.
//! 2. **Verify** — the retargeted count is checked against the budget.
//!
//! When the pilots pass (`tokens <= budget`), compilation is exact:
//! `output_tokens == input_tokens` and `saved_tokens` is the measured
//! difference, zero. When they do not pass, the compiler collapses to the
//! diet instead of inventing a smarter compression: output is trimmed to
//! exactly the budget, and `saved_tokens` is exactly the excess removed
//! (`input_tokens - output_tokens`). No percentage, ratio, or estimated
//! saving is ever reported — every number on the receipt is either a
//! supplied measurement or arithmetic on supplied measurements.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Declared schema of the receipt document.
pub const SCHEMA: &str = "mn-memory-compiler/1";

/// One compilation request: a measured token count, its budget ceiling, and
/// the model the count was measured for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CompileInput {
    /// Measured token count for `model`. Supplied, never estimated here.
    pub tokens: u64,
    /// Token ceiling the compiled output must fit.
    pub budget: u64,
    /// Model the token count was measured for. Empty names no target.
    pub model: String,
}

/// Compile `input` into a receipt.
///
/// Under budget, the retarget and verify pilots pass and the receipt reports
/// an exact compile with zero saved tokens. Over budget, the pilots collapse
/// and the receipt reports a diet trim to exactly `budget`, with
/// `saved_tokens` equal to the measured excess. An unnamed model is refused
/// in the receipt itself: nothing is trimmed, nothing is claimed saved, and
/// the decision is `refused`.
pub fn compile(input: &CompileInput) -> Value {
    if input.model.trim().is_empty() {
        return json!({
            "schema": SCHEMA,
            "model": input.model,
            "input_tokens": input.tokens,
            "budget": input.budget,
            "output_tokens": input.tokens,
            "saved_tokens": 0,
            "trimmed_tokens": 0,
            "excess_tokens": input.tokens.saturating_sub(input.budget),
            "over_budget": input.tokens > input.budget,
            "decision": "refused",
            "retarget": "refused",
            "verify": "refused",
            "pilots": { "retarget": "refused", "verify": "refused" },
            "diet": false,
        });
    }

    let over_budget = input.tokens > input.budget;
    let output_tokens = if over_budget {
        input.budget
    } else {
        input.tokens
    };
    // Measured arithmetic only: tokens removed to reach the budget.
    let saved_tokens = input.tokens - output_tokens;
    let (decision, retarget, verify, diet) = if over_budget {
        ("diet", "collapsed-to-diet", "collapsed-to-diet", true)
    } else {
        ("retarget-verify", "exact", "passed", false)
    };

    json!({
        "schema": SCHEMA,
        "model": input.model,
        "input_tokens": input.tokens,
        "budget": input.budget,
        "output_tokens": output_tokens,
        "saved_tokens": saved_tokens,
        "trimmed_tokens": saved_tokens,
        "excess_tokens": input.tokens.saturating_sub(input.budget),
        "over_budget": over_budget,
        "decision": decision,
        "retarget": retarget,
        "verify": verify,
        "pilots": { "retarget": retarget, "verify": verify },
        "diet": diet,
    })
}

/// CLI-shaped entry point: read a [`CompileInput`] from a JSON object,
/// compile it and return the receipt.
///
/// The input may be nested under `input` or flat at the top level. `tokens`,
/// `budget` and `model` are required — no zero or empty model is assumed.
/// An optional `target_model` (or `expected_model`) names the model the
/// caller is compiling for; when present it must equal `model`, and a
/// mismatch is refused with both names in the error.
pub fn run(args: &Value) -> Result<Value> {
    let input_value = args.get("input").unwrap_or(args);
    let tokens = count(input_value, "tokens")?;
    let budget = count(input_value, "budget")?;
    let model = input_value
        .get("model")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'model' string"))?
        .to_string();
    if model.trim().is_empty() {
        bail!("memory compiler requires a named model, got an empty 'model'");
    }
    for key in ["target_model", "expected_model"] {
        if let Some(target) = input_value.get(key) {
            let target = target
                .as_str()
                .ok_or_else(|| anyhow!("'{key}' must be a string"))?;
            if target != model {
                bail!(
                    "memory compiler model mismatch: '{key}' is {target:?} but 'model' is {model:?}"
                );
            }
        }
    }
    let input = CompileInput {
        tokens,
        budget,
        model,
    };
    Ok(compile(&input))
}

fn count(v: &Value, key: &str) -> Result<u64> {
    v.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing '{key}' non-negative integer count"))
}
