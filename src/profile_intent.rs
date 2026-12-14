//! Wave-6 MC-19 mcps profile intent precedence: the core that decides whether a
//! profile is enabled from what each layer said.
//!
//! Intent for one profile can arrive from four layers, ordered here from
//! least to most specific:
//!
//! 1. `default` — the shipped default.
//! 2. `project` — the project's own choice.
//! 3. `host` — the host pairing this project.
//! 4. `host-project` — the pairing of one host with one project.
//!
//! Two rules decide the outcome, in this order:
//!
//! * **Deny wins.** Any explicit deny — an [`Layer`] with `enabled == false`
//!   at any level — disables the profile, however specific a narrower
//!   allow is. A wider deny vetoes a narrower allow; specificity never
//!   rescues an allow from a deny somewhere in the stack.
//! * **Most-specific present decides.** With no deny anywhere, the most
//!   specific layer that is present carries the decision. Absent layers
//!   say nothing and are never invented.
//!
//! Silence is not consent: with no (recognized) layers at all,
//! [`effective`] is `false`. Absence of intent fails closed, disabled.
//!
//! This module does no I/O. It spawns no process, opens no socket, reads
//! no config, and reads no clock. Callers supply the layers they found;
//! this module only combines them.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt tag emitted by [`run`].
pub const RECEIPT_SCHEMA: &str = "mn-profile-intent/1";

/// The recognized layer scopes, least to most specific.
pub const SCOPES: [&str; 4] = ["default", "project", "host", "host-project"];

/// One layer's intent for a profile: which scope spoke, and whether it
/// allowed (`true`) or denied (`false`) the profile.
///
/// Only the scopes in [`SCOPES`] are recognized. [`effective`] ignores a
/// layer whose scope is not recognized — counting it as absent, so a
/// stack of nothing but unknown scopes still fails closed — while [`run`]
/// rejects one by name rather than silently dropping stated intent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    pub scope: String,
    pub enabled: bool,
}

/// Specificity rank of a recognized scope: higher is more specific.
fn specificity(scope: &str) -> Option<u8> {
    match scope.trim() {
        "default" => Some(0),
        "project" => Some(1),
        "host" => Some(2),
        "host-project" => Some(3),
        _ => None,
    }
}

/// The most specific recognized layer present, if any.
fn most_specific<'a>(layers: &'a [Layer]) -> Option<&'a Layer> {
    layers
        .iter()
        .filter(|layer| specificity(&layer.scope).is_some())
        .max_by_key(|layer| specificity(&layer.scope))
}

/// Scopes carrying an explicit deny, least to most specific, each once.
fn denying_scopes(layers: &[Layer]) -> Vec<String> {
    SCOPES
        .iter()
        .filter(|scope| {
            layers
                .iter()
                .any(|layer| layer.scope.trim() == **scope && !layer.enabled)
        })
        .map(|scope| scope.to_string())
        .collect()
}

/// Whether any recognized layer explicitly denies the profile.
fn any_deny(layers: &[Layer]) -> bool {
    layers
        .iter()
        .any(|layer| specificity(&layer.scope).is_some() && !layer.enabled)
}

/// The effective intent: deny wins over every allow, the most-specific
/// present layer decides when nothing denies, and no recognized layers
/// at all fail closed to `false`.
pub fn effective(layers: &[Layer]) -> bool {
    if any_deny(layers) {
        return false;
    }
    most_specific(layers)
        .map(|layer| layer.enabled)
        .unwrap_or(false)
}

/// Parse caller-supplied layers from a JSON object.
///
/// `enabled` defaults to `false` — a missing flag is never read as an
/// allow. A layer with a missing, blank, or unrecognized `scope`, a
/// non-boolean `enabled`, or a non-object entry is a named error rather
/// than a silently dropped intent: in a deny-wins stack, dropping a deny
/// would flip the answer to enabled.
fn layers_from(args: &Value) -> Result<Vec<Layer>> {
    if !args.is_object() {
        bail!("profile intent args must be a JSON object");
    }
    let Some(raw) = args.get("layers") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let Some(array) = raw.as_array() else {
        bail!("profile intent layers must be an array");
    };
    let mut layers = Vec::with_capacity(array.len());
    for item in array {
        if !item.is_object() {
            bail!("profile intent layer must be an object");
        }
        let scope = item
            .get("scope")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|scope| !scope.is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!("profile intent layer scope must be a non-empty string")
            })?;
        if specificity(scope).is_none() {
            bail!("unknown profile intent layer scope {scope:?}");
        }
        let enabled = match item.get("enabled") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => bail!("profile intent layer enabled must be a boolean"),
        };
        layers.push(Layer {
            scope: scope.to_string(),
            enabled,
        });
    }
    Ok(layers)
}

/// Assemble a precedence receipt from caller-supplied layers. Pure and
/// offline.
///
/// `args` is a JSON object with one optional key:
///
/// * `layers` — array of `{scope, enabled}` objects (default empty),
///   where `scope` is one of [`SCOPES`].
///
/// The receipt carries the effective intent, the most-specific scope
/// present, and every denying scope. It contains no clock field: two
/// calls with the same args are identical.
pub fn run(args: &Value) -> Result<Value> {
    let layers = layers_from(args)?;
    let enabled = effective(&layers);
    let denying = denying_scopes(&layers);
    let empty = layers.is_empty();
    let note = if empty {
        "No layers supplied: fail-closed disabled — absence of intent is never an allow."
    } else if !denying.is_empty() {
        "An explicit deny at some level vetoes every allow: deny wins regardless of specificity."
    } else {
        "No deny present: the most-specific supplied layer decides, and it allows."
    };

    Ok(json!({
        "schema": RECEIPT_SCHEMA,
        "offline": true,
        "deterministic": true,
        "status": if enabled { "enabled" } else { "disabled" },
        "enabled": enabled,
        "empty": empty,
        "layer_count": layers.len(),
        "layers": layers
            .iter()
            .map(|layer| json!({ "scope": layer.scope, "enabled": layer.enabled }))
            .collect::<Vec<_>>(),
        "most_specific_scope": most_specific(&layers).map(|layer| layer.scope.as_str()),
        "deny_wins": !denying.is_empty(),
        "denying_scopes": denying,
        "note": note,
    }))
}
