//! Wave-6 MC-49 — registry presence verify core.
//!
//! Presence is proved by search plus detail: a search that returns this
//! server is not enough on its own. [`verify`] is verified only when a
//! listing named `memnoth` — bare, or as the server segment of a slash-form
//! name — is present *and* its detail page is live. A missing listing and a
//! listing whose detail is dead are named in the receipt (`missing` /
//! `dead_detail`), never quietly counted as present.
//!
//! [`slash_form`] is the separate `mcpName` shape check: exactly one `/`
//! joining a non-empty namespace to a non-empty server segment. The
//! namespace may itself contain dots; joining namespace and server with a
//! dot instead of the slash — including the `.mcp` dot-prefix form — is
//! flagged here rather than at publish time.
//!
//! This module is pure: no network, no state, no clock. The caller fetches
//! the search results and the detail liveness and hands them over as
//! [`Listing`] rows. It is self-contained (only `anyhow`/`serde_json`) so it
//! can be included directly from `tests/presence_verify.rs` via `#[path]`
//! without any crate wiring.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-presence-verify/1";
/// Server segment whose presence this module verifies.
pub const TARGET: &str = "memnoth";

/// Status code: a target listing exists and its detail page is live.
pub const STATUS_VERIFIED: &str = "verified";
/// Status code: no target listing was returned at all.
pub const STATUS_MISSING: &str = "missing";
/// Status code: a target listing was returned but its detail page is dead.
pub const STATUS_DEAD_DETAIL: &str = "dead_detail";

/// One registry listing returned by a search, with its detail liveness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub name: String,
    pub detail_live: bool,
}

impl Listing {
    pub fn new(name: impl Into<String>, detail_live: bool) -> Self {
        Self {
            name: name.into(),
            detail_live,
        }
    }
}

/// True when `name` is in slash form: exactly one `/` joining a non-empty
/// namespace to a non-empty server segment, with no whitespace or backslash.
///
/// The namespace may itself contain dots (`ai.astrivya/memnoth` passes). The
/// flagged forms are a dot where the slash belongs — no slash at all,
/// several slashes, an empty side — and the `.mcp` dot-prefix form: a
/// `.mcp` segment at the very start of the name or right after the slash
/// (`.mcp/memnoth`), or a trailing `.mcp` (`memnoth.mcp`).
pub fn slash_form(name: &str) -> bool {
    if name.is_empty() || name.chars().any(|c| c.is_whitespace() || c == '\\') {
        return false;
    }
    if name.starts_with(".mcp") || name.contains("/.mcp") || name.ends_with(".mcp") {
        return false;
    }
    let Some((namespace, server)) = name.split_once('/') else {
        return false;
    };
    !namespace.is_empty() && !server.is_empty() && !server.contains('/')
}

/// True when `listing` is the target: named exactly [`TARGET`], or named
/// [`TARGET`] as the server segment of a slash-form name.
fn is_target(listing: &Listing) -> bool {
    listing.name == TARGET
        || (slash_form(&listing.name)
            && listing
                .name
                .split_once('/')
                .is_some_and(|(_, segment)| segment == TARGET))
}

/// Verify registry presence from search rows and return the receipt.
///
/// Verified only when a target listing (see [`is_target`]) has a live
/// detail page. Otherwise the receipt names the failure: `dead_detail`
/// when a target listing came back with a dead detail, `missing` when no
/// target listing came back at all. Every row also carries its own
/// `slash_form` verdict, and every non-slash-form name is repeated in the
/// top-level `flagged` list, so a bad name form cannot hide inside an
/// otherwise verified receipt.
pub fn verify(listings: &[Listing]) -> Value {
    let mut detail = Vec::with_capacity(listings.len());
    let mut flagged = Vec::new();
    let mut matched: Option<&Listing> = None;
    let mut live_matched: Option<&Listing> = None;

    for listing in listings {
        let form_ok = slash_form(&listing.name);
        if !form_ok {
            flagged.push(listing.name.clone());
        }
        let target = is_target(listing);
        if target {
            if matched.is_none() {
                matched = Some(listing);
            }
            if listing.detail_live && live_matched.is_none() {
                live_matched = Some(listing);
            }
        }
        detail.push(json!({
            "name": listing.name,
            "detail_live": listing.detail_live,
            "slash_form": form_ok,
            "matched": target,
            "flagged": !form_ok,
        }));
    }

    let (status, reason, chosen, detail_live) = match live_matched {
        Some(listing) => (
            STATUS_VERIFIED,
            format!(
                "listing '{}' named '{}' has a live detail page",
                listing.name, TARGET
            ),
            Some(listing),
            true,
        ),
        None => match matched {
            Some(listing) => (
                STATUS_DEAD_DETAIL,
                format!(
                    "listing '{}' named '{}' was returned but its detail page is not live",
                    listing.name, TARGET
                ),
                Some(listing),
                false,
            ),
            None => (
                STATUS_MISSING,
                format!("no listing named '{TARGET}' was returned"),
                None,
                false,
            ),
        },
    };

    let matched_name = chosen.map(|listing| listing.name.clone());
    let matched_slash_form = chosen.is_some_and(|listing| slash_form(&listing.name));

    json!({
        "schema": SCHEMA,
        "target": TARGET,
        "verified": status == STATUS_VERIFIED,
        "status": status,
        "reason_code": status,
        "reason": reason,
        "detail_live": detail_live,
        "matched_name": matched_name,
        "name": matched_name,
        "slash_form": matched_slash_form,
        "flagged": flagged,
        "total": listings.len(),
        "listings": detail,
    })
}

/// CLI-facing entry point: a JSON object with a `listings` array of
/// `{name, detail_live}` rows, returning the same receipt as [`verify`].
/// Missing or null `listings` is an empty batch; a malformed row is an
/// error rather than a silently skipped one.
pub fn run(args: &Value) -> Result<Value> {
    let listings = match args.get("listings") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(parse_listing)
            .collect::<Result<Vec<_>>>()?,
        Some(_) => bail!("`listings` must be an array"),
    };
    Ok(verify(&listings))
}

/// Decode one `{name, detail_live}` row from the input JSON.
fn parse_listing(value: &Value) -> Result<Listing> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .context("listing.name must be a string")?
        .to_owned();
    let detail_live = value
        .get("detail_live")
        .and_then(Value::as_bool)
        .context("listing.detail_live must be a boolean")?;
    Ok(Listing { name, detail_live })
}
