//! Wave-6 MC-24 prompts/resources profile gating: no instruction-bearing surface
//! is exposed unless its profile matches the requested profile.
//!
//! Prompts, resources and resource templates carry instructions, so they
//! are gated exactly like tools rather than handed to a host because
//! they were present in a list. [`exposed`] is the gate a caller consults
//! before showing any surface, and it is fail-closed: a blank requested
//! profile matches nothing, and a surface with a blank profile matches
//! nothing either. [`run`] turns a set of surfaces into a receipt that
//! states how many were exposed and how many were withheld; a withheld
//! surface contributes its count only, never its body or its kind.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag for the receipt this module writes.
pub const SCHEMA: &str = "mn-prompt-gating/1";

/// One instruction-bearing surface: a prompt, a resource or a resource
/// template, and the profile it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Surface {
    /// What kind of surface this is, reported for exposed surfaces only.
    pub kind: String,
    /// The profile that must be requested before this surface is exposed.
    /// A blank profile is exposed to nobody.
    pub profile: String,
    /// The instruction-bearing body. Only ever returned when the profile
    /// matches; a withheld surface's body never leaves through a receipt.
    pub body: String,
}

/// Whether a surface carrying `surface_profile` may be shown to a caller
/// that asked for `profile`. Exact match on the trimmed names, and never
/// a blank one: an unnamed profile is not a wildcard.
fn matches(surface_profile: &str, profile: &str) -> bool {
    let wanted = profile.trim();
    let theirs = surface_profile.trim();
    !wanted.is_empty() && !theirs.is_empty() && wanted == theirs
}

/// The bodies of the surfaces `profile` may see, in input order.
///
/// Only surfaces whose profile matches the requested profile are exposed;
/// every other surface is withheld. A blank requested profile exposes
/// nothing, so no surface is ever shown ungated.
pub fn exposed(surfaces: &[Surface], profile: &str) -> Vec<String> {
    surfaces
        .iter()
        .filter(|surface| matches(&surface.profile, profile))
        .map(|surface| surface.body.clone())
        .collect()
}

/// How many surfaces `profile` may not see. Together with [`exposed`]
/// this accounts for every supplied surface: exposed plus withheld is
/// always the total, never a silent drop.
pub fn withheld_count(surfaces: &[Surface], profile: &str) -> usize {
    surfaces
        .iter()
        .filter(|surface| !matches(&surface.profile, profile))
        .count()
}

/// What one call asks for, as a JSON object:
///
/// - `profile`: the requested profile. Absent, null or blank withholds
///   every surface.
/// - `surfaces`: array of `{kind, profile, body}`. Absent or null means
///   no surfaces were supplied.
///
/// Any other field is ignored. The receipt counts every surface, lists
/// only the exposed bodies and their kinds, and never carries a withheld
/// body.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("a prompt-gating call needs a JSON object");
    }

    let profile = optional_str(input, "profile")?.unwrap_or("").trim();
    let surfaces = parse_surfaces(input)?;

    let shown: Vec<&Surface> = surfaces
        .iter()
        .filter(|surface| matches(&surface.profile, profile))
        .collect();
    let withheld = surfaces.len() - shown.len();

    Ok(json!({
        "schema": SCHEMA,
        "profile": profile,
        "total_count": surfaces.len(),
        "exposed_count": shown.len(),
        "withheld_count": withheld,
        "exposed": shown.iter().map(|surface| surface.body.clone()).collect::<Vec<String>>(),
        "exposed_kinds": shown.iter().map(|surface| surface.kind.clone()).collect::<Vec<String>>(),
        "reason": if surfaces.is_empty() {
            "no surfaces supplied: nothing exposed and nothing withheld"
        } else {
            "only surfaces whose profile matches the requested profile are exposed; \
             every other surface is withheld and counted"
        },
    }))
}

/// An optional string field; null and absent both mean "not supplied".
fn optional_str<'a>(obj: &'a Value, key: &str) -> Result<Option<&'a str>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.as_str())),
        Some(_) => bail!("`{key}` must be a string"),
    }
}

/// Read the caller's surfaces. A malformed entry fails the call; an absent
/// array means no surfaces. A missing profile reads as blank, which the
/// gate then withholds rather than exposes.
fn parse_surfaces(input: &Value) -> Result<Vec<Surface>> {
    let entries = match input.get("surfaces") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries,
        Some(_) => bail!("`surfaces` must be an array"),
    };
    entries
        .iter()
        .map(|entry| {
            Ok(Surface {
                kind: optional_str(entry, "kind")?.unwrap_or("").to_string(),
                profile: optional_str(entry, "profile")?.unwrap_or("").to_string(),
                body: optional_str(entry, "body")?.unwrap_or("").to_string(),
            })
        })
        .collect()
}
