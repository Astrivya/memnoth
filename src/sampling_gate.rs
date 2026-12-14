//! Wave-6 MC-25 sampling-elicitation-roots deny-unless-grant core.
//!
//! Sampling, roots and elicitation requests ask the host to do work on the
//! caller's behalf, so they are refused explicitly unless both conditions
//! hold: the request was granted and the host elicits. A refusal is a named
//! receipt (`admitted: false` with a `reason`), never a silent empty
//! success upstream that could be mistaken for a completed request.
//!
//! Ordinary requests such as `tools/call` are unaffected: they pass through
//! by name regardless of `granted` and `elicits`.
//!
//! This module is self-contained (`anyhow`/`serde_json` only) so it can be
//! included by path from `tests/sampling_gate.rs` before any CLI wiring
//! lands. The parent owns the `pub mod sampling_gate;` line in `src/lib.rs`.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-sampling-gate/1";

/// The gated family a `kind` belongs to, if any.
///
/// `sampling/createMessage` is `sampling`, `roots/list` is `roots`, and
/// `elicitation/create` is `elicitation`. Matching is case-insensitive on
/// the trimmed name; everything else, including `tools/call`, is ordinary.
fn gated_family(kind: &str) -> Option<&'static str> {
    let normalized = kind.trim().to_ascii_lowercase();
    for family in ["sampling", "roots", "elicitation"] {
        if normalized == family || normalized.starts_with(&format!("{family}/")) {
            return Some(match family {
                "sampling" => "sampling",
                "roots" => "roots",
                _ => "elicitation",
            });
        }
    }
    None
}

/// Decide whether one request is admitted, as an auditable receipt.
///
/// Sampling, roots and elicitation requests are admitted only when
/// `granted && elicits`; any other combination is refused by name, with
/// `admitted: false` and a `reason` naming the missing condition. Ordinary
/// requests such as `tools/call` pass through by name, unaffected by either
/// flag. A blank `kind` is refused explicitly rather than passed through.
pub fn decide(kind: &str, granted: bool, elicits: bool) -> Value {
    let kind = kind.trim();
    let family = gated_family(kind);
    let (admitted, reason) = match family {
        None if kind.is_empty() => (false, "empty_kind_refused".to_string()),
        None => (true, "ordinary_request_pass_through".to_string()),
        Some(family) if granted && elicits => {
            (true, format!("{family}_admitted_granted_and_elicited"))
        }
        Some(family) if !granted && !elicits => {
            (false, format!("{family}_refused_not_granted_or_elicited"))
        }
        Some(family) if !granted => (false, format!("{family}_refused_not_granted")),
        Some(family) => (false, format!("{family}_refused_not_elicited")),
    };

    json!({
        "schema": SCHEMA,
        "kind": kind,
        "gated": family.is_some(),
        "admitted": admitted,
        "granted": granted,
        "elicits": elicits,
        "reason": reason,
    })
}

/// An optional boolean field under any of `keys`; absent means denied.
///
/// The first key present wins, and a present non-boolean is an error rather
/// than a silent default, so malformed input can never be read as a grant.
fn bool_field(input: &Value, keys: &[&str], name: &str) -> Result<bool> {
    for key in keys {
        if let Some(value) = input.get(*key) {
            return value
                .as_bool()
                .ok_or_else(|| anyhow::anyhow!("`{name}` must be a boolean"));
        }
    }
    Ok(false)
}

/// CLI-shaped entry point: read `kind`, `granted` and `elicits` from a JSON
/// object and return the [`decide`] receipt.
///
/// `kind` may also be spelled `method`, `request` or `type`. Missing or
/// blank `kind` is an error rather than a silent pass-through; absent
/// `granted`/`elicits` read as `false`, so an ungranted gated request is
/// refused by name.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a sampling-gate call needs a JSON object");
    }
    let kind = ["kind", "method", "request", "type"]
        .iter()
        .find_map(|key| input.get(*key))
        .ok_or_else(|| anyhow::anyhow!("missing `kind`"))?
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("`kind` must be a string"))?;
    if kind.trim().is_empty() {
        bail!("`kind` must not be blank");
    }
    let granted = bool_field(input, &["granted", "grant", "allowed", "allow"], "granted")?;
    let elicits = bool_field(
        input,
        &["elicits", "eliciting", "can_elicit", "elicit"],
        "elicits",
    )?;
    Ok(decide(kind, granted, elicits))
}
