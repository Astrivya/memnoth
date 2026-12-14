//! Wave-6 F76 — registry listing presence.
//!
//! A registry *shelf* is a namespace: a listing name of the form
//! `shelf/listing`. [`verify`] counts the *live* listings on each shelf — a
//! listing is live exactly when its `verified` flag is true — and returns an
//! honest receipt: a listing is either counted or not counted, never both,
//! and a shelf's counts are the exact sum of the listings grouped under it.
//!
//! This module is self-contained (only `anyhow`/`serde_json`) so it can be
//! included directly from `tests/registry_listings.rs` via `#[path]` without
//! any crate wiring.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

/// Receipt schema tag.
pub const SCHEMA: &str = "mn-registry-listings/1";
/// Shelf assigned to a listing whose name has no `shelf/listing` separator.
pub const UNSHELVED: &str = "unshelved";

/// One listing as it appears on a registry shelf.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub name: String,
    pub version: String,
    pub verified: bool,
}

impl Listing {
    pub fn new(name: impl Into<String>, version: impl Into<String>, verified: bool) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            verified,
        }
    }

    /// The shelf this listing sits on: the part of `name` before the first
    /// `/`, or [`UNSHELVED`] when there is no non-empty prefix.
    pub fn shelf(&self) -> &str {
        match self.name.split_once('/') {
            Some((shelf, _)) if !shelf.is_empty() => shelf,
            _ => UNSHELVED,
        }
    }
}

/// Count live (verified) listings per shelf and return the receipt.
///
/// Pure: no network, no state, no clock. `listed` is every row seen;
/// `verified` is only the rows whose flag is true; each shelf carries its own
/// `total`/`verified` pair and the per-listing `counted` flag mirrors the
/// decision, so the receipt can be checked for honesty rather than trusted.
pub fn verify(listings: &[Listing]) -> Value {
    // (total seen, live/verified) per shelf.
    let mut by_shelf: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut detail = Vec::new();

    for listing in listings {
        let shelf = listing.shelf();
        let entry = by_shelf.entry(shelf.to_owned()).or_insert((0, 0));
        entry.0 += 1;
        if listing.verified {
            entry.1 += 1;
        }
        detail.push(json!({
            "name": listing.name,
            "version": listing.version,
            "shelf": shelf,
            "verified": listing.verified,
            "counted": listing.verified,
        }));
    }

    let mut shelves = Map::new();
    let mut listed_total = 0usize;
    let mut verified_total = 0usize;
    for (shelf, (total, live)) in &by_shelf {
        listed_total += *total;
        verified_total += *live;
        shelves.insert(shelf.clone(), json!({ "total": *total, "verified": *live }));
    }

    json!({
        "schema": SCHEMA,
        "listed": listed_total,
        "verified": verified_total,
        "shelves": shelves,
        "listings": detail,
    })
}

/// CLI-facing entry point: a JSON object with a `listings` array, returning
/// the same receipt as [`verify`]. Missing or null `listings` is an empty
/// batch; a malformed row is an error rather than a silently skipped one.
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

/// Decode one `{name, version, verified}` row from the input JSON.
fn parse_listing(value: &Value) -> Result<Listing> {
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .context("listing.name must be a string")?
        .to_owned();
    let version = value
        .get("version")
        .and_then(Value::as_str)
        .context("listing.version must be a string")?
        .to_owned();
    let verified = value
        .get("verified")
        .and_then(Value::as_bool)
        .context("listing.verified must be a boolean")?;
    Ok(Listing {
        name,
        version,
        verified,
    })
}
