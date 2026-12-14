//! Wave-6 MC-35 — Host sandbox permission translation.
//!
//! There is one T0-T3 table, [`PERMISSION_TABLE`], and [`translate`] is the
//! only function that reads it for a decision. Every known host kind is
//! translated through that same table, so two hosts can never disagree about
//! what a tier means because each kept its own copy of the mapping.
//!
//! Translation is fail-closed. A known kind maps tiers 0, 1, 2, and 3 to
//! `"deny"`, `"allow"`, `"ask"`, and `"prompt-each-time"` respectively. An
//! unknown kind, and an out-of-range tier for a known kind, both yield
//! `"deny"` — never `"allow"`, `"ask"`, or `"prompt-each-time"`. Treating a
//! new host as known is an explicit edit to [`KNOWN_KINDS`], never a default.
//!
//! Tier 3 is the only tier that prompts on each use, and [`single_prompt`]
//! is the single predicate for that: it is true only for tier 3.
//!
//! This module is pure: no files, no network, no clock, no state. [`run`] is
//! the JSON-shaped entry point a caller wires to a transport.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-sandbox-perms/1";

/// Permission for tier 0, and for anything unknown.
pub const DENY: &str = "deny";
/// Permission for tier 1.
pub const ALLOW: &str = "allow";
/// Permission for tier 2.
pub const ASK: &str = "ask";
/// Permission for tier 3: prompt on each use.
pub const PROMPT_EACH_TIME: &str = "prompt-each-time";

/// The one T0-T3 permission table: `(tier, permission)` pairs.
///
/// [`translate`] reads this table and nothing else for a known kind, so the
/// mapping lives in exactly one place.
pub const PERMISSION_TABLE: &[(u8, &str)] =
    &[(0, DENY), (1, ALLOW), (2, ASK), (3, PROMPT_EACH_TIME)];

/// Host-kind identifiers this module can translate for.
///
/// These strings are functional identifiers matched by [`translate`] after
/// trimming and lowercasing. A kind absent from this list fails closed to
/// [`DENY`]; adding a kind here is the explicit step that makes it known.
pub const KNOWN_KINDS: &[&str] = &[
    "claude", "cursor", "codex", "zed", "opencode", "vscode", "gemini",
];

/// Normalise a host-kind identifier for lookup: trim and lowercase.
fn normalise_kind(kind: &str) -> String {
    kind.trim().to_ascii_lowercase()
}

/// Whether `kind` names a host in [`KNOWN_KINDS`].
fn known_kind(kind: &str) -> bool {
    let normalised = normalise_kind(kind);
    KNOWN_KINDS.contains(&normalised.as_str())
}

/// Look `tier` up in [`PERMISSION_TABLE`], failing closed to [`DENY`] for a
/// tier the table does not name.
fn permission_for_tier(tier: u8) -> &'static str {
    PERMISSION_TABLE
        .iter()
        .find(|(entry, _)| *entry == tier)
        .map(|(_, permission)| *permission)
        .unwrap_or(DENY)
}

/// Translate `tier` for host `kind` through [`PERMISSION_TABLE`].
///
/// A known kind maps tier 0 to `"deny"`, tier 1 to `"allow"`, tier 2 to
/// `"ask"`, and tier 3 to `"prompt-each-time"`. An unknown kind fails closed
/// to `"deny"` at every tier, and an out-of-range tier for a known kind also
/// yields `"deny"`. The fallback is the security property: nothing this
/// module does not recognise can come out as anything but a denial.
pub fn translate(kind: &str, tier: u8) -> String {
    if !known_kind(kind) {
        return DENY.to_string();
    }
    permission_for_tier(tier).to_string()
}

/// Whether `tier` gets a single prompt, on each use.
///
/// True only for tier 3. Tiers 0, 1, and 2 never prompt through this path,
/// and neither does any out-of-range tier.
pub fn single_prompt(tier: u8) -> bool {
    tier == 3
}

/// JSON-shaped entry point: translate one `(kind, tier)` pair and return the
/// receipt.
///
/// `args` is a JSON object holding a `kind` string (also accepted as `host`)
/// and an unsigned-integer `tier`. The receipt names the kind as supplied,
/// whether it is a known kind, the tier, the translated permission (under
/// both `permission` and `translated`), and `single_prompt`.
///
/// An unknown kind is a receipt with `"permission": "deny"` and
/// `"known_kind": false`, not an error: the denial must be visible to the
/// caller. An out-of-range tier likewise denies. A missing or mistyped
/// `kind` or `tier`, or a non-object `args`, is an error, never a receipt:
/// the fail-closed default applies to unknown *names* and *tiers*, not to
/// shapeless input.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("sandbox permission args must be a JSON object");
    }
    let kind = args
        .get("kind")
        .or_else(|| args.get("host"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'kind' string"))?;
    let tier = args
        .get("tier")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'tier' unsigned integer"))?;
    let permission = if tier <= u64::from(u8::MAX) {
        translate(kind, tier as u8)
    } else {
        DENY.to_string()
    };
    let prompts = tier == 3;
    Ok(json!({
        "schema": SCHEMA,
        "kind": kind,
        "known_kind": known_kind(kind),
        "known": known_kind(kind),
        "tier": tier,
        "permission": permission,
        "translated": permission,
        "single_prompt": prompts,
    }))
}
