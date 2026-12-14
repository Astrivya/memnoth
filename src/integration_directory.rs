//! Wave-6 F78 — integration directory presence.
//!
//! A directory listing carries an `origin` tag naming where it came from.
//! [`report`] counts *origin-tagged* activations against the denominator of
//! all activations seen: a listing is tagged exactly when its origin is
//! non-empty after trimming, and only tagged activations enter the tagged
//! total. Untagged listings are flagged in the receipt and are never counted
//! as tagged — not in the tagged entry count, not in the tagged activation
//! total, and not under any origin.
//!
//! This module is self-contained (only `anyhow`/`serde_json`) so it can be
//! included directly from `tests/integration_directory.rs` via `#[path]`
//! without any crate wiring.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-integration-directory/1";

/// One directory listing as supplied by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub name: String,
    pub origin: String,
    pub activations: u64,
}

impl Listing {
    pub fn new(name: impl Into<String>, origin: impl Into<String>, activations: u64) -> Self {
        Self {
            name: name.into(),
            origin: origin.into(),
            activations,
        }
    }

    /// Whether this listing carries an origin tag: a non-empty origin once
    /// surrounding whitespace is trimmed.
    pub fn is_tagged(&self) -> bool {
        !self.origin.trim().is_empty()
    }
}

/// Count origin-tagged activations and return the receipt.
///
/// Pure: no network, no state, no clock. `total_activations` is the
/// denominator — every activation seen, tagged or not. `tagged_activations`
/// is only the activations of listings with a non-empty origin, so
/// `tagged_activations + untagged_activations == total_activations` and the
/// per-origin activation sums equal `tagged_activations` exactly. Each
/// listing row mirrors the decision with its `tagged`/`counted` flags, and
/// untagged rows are also named under `untagged_listings`.
pub fn report(listings: &[Listing]) -> Value {
    // (listings seen, activations) per trimmed origin; tagged rows only.
    let mut by_origin: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let mut detail = Vec::new();
    let mut untagged_listings = Vec::new();

    let mut listed = 0usize;
    let mut tagged = 0usize;
    let mut untagged = 0usize;
    let mut total_activations = 0u64;
    let mut tagged_activations = 0u64;
    let mut untagged_activations = 0u64;

    for listing in listings {
        let origin = listing.origin.trim();
        let is_tagged = listing.is_tagged();

        listed += 1;
        total_activations = total_activations.saturating_add(listing.activations);
        if is_tagged {
            tagged += 1;
            tagged_activations = tagged_activations.saturating_add(listing.activations);
            let entry = by_origin.entry(origin.to_owned()).or_insert((0, 0));
            entry.0 += 1;
            entry.1 = entry.1.saturating_add(listing.activations);
        } else {
            untagged += 1;
            untagged_activations = untagged_activations.saturating_add(listing.activations);
            untagged_listings.push(Value::String(listing.name.clone()));
        }
        detail.push(json!({
            "name": listing.name,
            "origin": origin,
            "activations": listing.activations,
            "tagged": is_tagged,
            "counted": is_tagged,
        }));
    }

    let mut origins = Map::new();
    for (origin, (total, activations)) in &by_origin {
        origins.insert(
            origin.clone(),
            json!({ "listings": *total, "activations": *activations }),
        );
    }

    json!({
        "schema": SCHEMA,
        "listed": listed,
        "tagged": tagged,
        "untagged": untagged,
        "total_activations": total_activations,
        "tagged_activations": tagged_activations,
        "untagged_activations": untagged_activations,
        "origins": origins,
        "untagged_listings": untagged_listings,
        "listings": detail,
    })
}

/// CLI-facing entry point: a JSON object with a `listings` array, returning
/// the same receipt as [`report`]. Missing or null `listings` is an empty
/// directory; a missing or null `origin` decodes as untagged rather than
/// being silently dropped, and a malformed row is an error.
pub fn run(args: &Value) -> Result<Value> {
    let listings = match args.get("listings") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(parse_listing)
            .collect::<Result<Vec<_>>>()?,
        Some(_) => bail!("`listings` must be an array"),
    };
    Ok(report(&listings))
}

/// Decode one `{name, origin, activations}` row from the input JSON.
fn parse_listing(value: &Value) -> Result<Listing> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .context("listing.name must be a string")?
        .to_owned();
    let origin = match value.get("origin") {
        None | Some(Value::Null) => String::new(),
        Some(other) => other
            .as_str()
            .context("listing.origin must be a string")?
            .to_owned(),
    };
    let activations = match value.get("activations") {
        None | Some(Value::Null) => 0,
        Some(other) => other
            .as_u64()
            .context("listing.activations must be a non-negative integer")?,
    };
    Ok(Listing {
        name,
        origin,
        activations,
    })
}
