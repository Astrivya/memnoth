//! Wave-6 HA-26 — Model-routing stamp core.
//!
//! A routing decision stamps the pair it priced: the exact `model` and its
//! `input_micros` / `output_micros` pair at decision time. Later, [`check`]
//! compares that stamp against the model and prices now in effect. The stamp
//! survives a model switch only when the switch is restamped at the new
//! model's own prices; carrying the old stamp across a switch is refused
//! loudly, because the old pair prices a model that is no longer running.
//!
//! Matching is exact on every field. Any drift — `model`, `input_micros`, or
//! `output_micros` — is named in the receipt's `drifted_fields` and `reason`,
//! with `blocked` / `refused` set, so a caller stops instead of silently
//! accepting a substituted model or a drifted price. No price is known to
//! this module: both stamps are inputs, and a missing field is an error
//! rather than a default. [`stamp_of`] renders one stamp deterministically
//! as `model:input_micros:output_micros` for logs and receipts.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-model-stamp/1";

/// The price pair stamped at routing time, alongside the model it prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    /// Exact model id the stamped prices belong to.
    pub model: String,
    /// Input price in micros that was stamped for `model`.
    pub input_micros: u64,
    /// Output price in micros that was stamped for `model`.
    pub output_micros: u64,
}

/// Render `s` deterministically as `model:input_micros:output_micros`.
///
/// The same stamp always renders the same string, and any change to the
/// model or to either micro value changes the rendering, so the string is
/// safe to log, store, and compare as the identity of one stamped pair.
pub fn stamp_of(s: &Stamp) -> String {
    format!("{}:{}:{}", s.model, s.input_micros, s.output_micros)
}

/// Compare a stamped pair (`a`) against the model and prices now in effect
/// (`b`).
///
/// `Ok` requires an exact match on `model`, `input_micros`, and
/// `output_micros` alike — a switch to another model carrying the same
/// numbers still drifts on `model`, and a one-micro change to either price
/// drifts on that field. Every drifted field is named in `drifted_fields`
/// and in `reason` with both values; nothing is accepted silently and no
/// other stamp is substituted.
pub fn check(a: &Stamp, b: &Stamp) -> Value {
    let mut drifted_fields: Vec<&str> = Vec::new();
    let mut segments: Vec<String> = Vec::new();
    if a.model != b.model {
        drifted_fields.push("model");
        segments.push(format!(
            "model stamped '{}' != current '{}'",
            a.model, b.model
        ));
    }
    if a.input_micros != b.input_micros {
        drifted_fields.push("input_micros");
        segments.push(format!(
            "input_micros stamped {} != current {}",
            a.input_micros, b.input_micros
        ));
    }
    if a.output_micros != b.output_micros {
        drifted_fields.push("output_micros");
        segments.push(format!(
            "output_micros stamped {} != current {}",
            a.output_micros, b.output_micros
        ));
    }

    let clean = drifted_fields.is_empty();
    let mut receipt = json!({
        "schema": SCHEMA,
        "status": if clean { "Ok" } else { "Drift" },
        "ok": clean,
        "drift": !clean,
        "blocked": !clean,
        "refused": !clean,
        "restamp_required": !clean,
        "drifted_fields": drifted_fields,
        "stamped": stamp_value(a),
        "current": stamp_value(b),
        "stamped_stamp": stamp_of(a),
        "current_stamp": stamp_of(b),
    });
    if !clean {
        receipt["reason"] = json!(format!(
            "drift: {}; refusing to continue on an unstamped change — \
             restamp the current model and prices first",
            segments.join("; ")
        ));
    }
    receipt
}

/// One stamp as a receipt object, carrying its deterministic rendering.
fn stamp_value(s: &Stamp) -> Value {
    json!({
        "model": s.model,
        "input_micros": s.input_micros,
        "output_micros": s.output_micros,
        "stamp": stamp_of(s),
    })
}

/// Read one stamp object. Every field is required: no model and no price
/// is assumed when one is absent.
fn stamp_field(raw: &Value, label: &str) -> Result<Stamp> {
    let model = raw
        .get("model")
        .and_then(Value::as_str)
        .filter(|model| !model.trim().is_empty())
        .ok_or_else(|| anyhow!("model-stamp: '{label}' needs a non-empty 'model' string"))?;
    Ok(Stamp {
        model: model.to_owned(),
        input_micros: micros_field(raw, label, "input_micros")?,
        output_micros: micros_field(raw, label, "output_micros")?,
    })
}

fn micros_field(raw: &Value, label: &str, field: &str) -> Result<u64> {
    raw.get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("model-stamp: '{label}' needs a non-negative integer '{field}'"))
}

/// CLI-shaped entry point: gate the stamp now in effect against the stamp
/// taken at routing time.
///
/// Input is an object with two stamp objects, `stamped` and `current`, each
/// `{"model", "input_micros", "output_micros"}`. The receipt is the
/// [`check`] verdict over them: `Ok` only on an exact match, otherwise
/// `Drift` with `refused` set and every drifted field named. Malformed
/// input — a missing stamp, model, or price — is an error; drift between
/// two well-formed stamps is a receipt, because the receipt is the evidence
/// a caller blocks on.
pub fn run(args: &Value) -> Result<Value> {
    let stamped_raw = args
        .get("stamped")
        .ok_or_else(|| anyhow!("model-stamp: missing 'stamped' stamp object"))?;
    let current_raw = args
        .get("current")
        .ok_or_else(|| anyhow!("model-stamp: missing 'current' stamp object"))?;
    let stamped = stamp_field(stamped_raw, "stamped")?;
    let current = stamp_field(current_raw, "current")?;
    Ok(check(&stamped, &current))
}
