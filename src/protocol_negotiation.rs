//! Wave-6 MC-21 — Protocol version negotiation for the MC-21 tranche.
//!
//! A client discovers what this server speaks, then offers the versions it
//! can speak. This module is the single, pure source of truth for that
//! exchange: no files, no network, no clock.
//!
//! Three rules hold the negotiation together:
//!
//! * [`discover`] dual-emits the version list under both spellings a peer
//!   may read — `supportedVersions` (the spec spelling) and
//!   `protocolVersions` (the alias older parsers read) — with the identical
//!   list under each, plus the required `ttlMs` / `cacheScope` caching
//!   hints, so a strict parser that requires those hints accepts the
//!   discover result instead of rejecting it for missing fields.
//! * [`negotiate`] picks the newest mutual version: the first entry of
//!   [`SUPPORTED`] (newest first) that the client also offered. Client
//!   ordering never outranks server recency.
//! * No mutual version is [`None`] — fail-closed, never guessing. An
//!   unknown, malformed, or near-miss client string is not coerced,
//!   defaulted, or upgraded to a supported version.
//!
//! [`run`] turns a client offer into an auditable receipt carrying the
//! discover fields beside the outcome, so a caller that cannot agree can
//! still read exactly what was supported.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-protocol-negotiation/1";

/// Protocol versions this server speaks, newest first.
///
/// The order is the negotiation order: [`negotiate`] returns the first
/// entry here that the client also offered.
pub const SUPPORTED: &[&str] = &["2026-07-28", "2025-11-25"];

/// Caching lifetime advertised on the discover result, in milliseconds.
///
/// Matches the definition-cache lifetime the server advertises on its
/// list results: the supported-version list is compiled into the binary
/// and can only change on restart.
pub const TTL_MS: u64 = 300_000;

/// Scope advertised on the discover result.
///
/// The list is this installation's own surface, so it is never reusable
/// across installations or authorization contexts.
pub const CACHE_SCOPE: &str = "private";

/// The discover result a client reads before offering its versions.
///
/// Dual-emits `supportedVersions` and its `protocolVersions` alias with
/// the identical [`SUPPORTED`] list, plus `ttlMs` and `cacheScope`, so
/// strict parsers that require the caching hints accept the result.
pub fn discover() -> Value {
    json!({
        "supportedVersions": SUPPORTED,
        "protocolVersions": SUPPORTED,
        "ttlMs": TTL_MS,
        "cacheScope": CACHE_SCOPE,
    })
}

/// Pick the newest version both sides speak, or `None`.
///
/// Matching is exact: a client version is accepted only when it is
/// byte-identical to an entry of [`SUPPORTED`]. With no exact mutual
/// entry the answer is `None` — fail-closed, never a guess, a default,
/// or a silent upgrade/downgrade to a version the client did not offer.
pub fn negotiate(client_versions: &[&str]) -> Option<String> {
    SUPPORTED
        .iter()
        .find(|supported| client_versions.contains(supported))
        .map(ToString::to_string)
}

/// Read the client's offered versions from a JSON argument.
///
/// Accepts a bare array of strings, or an object carrying the offer
/// under `clientVersions`, `client_versions`, `supportedVersions`, or
/// `protocolVersions` (array), or `clientVersion` / `protocolVersion`
/// (single string). Returns `Ok(None)` when no offer field is present
/// (a discover-only request) and an error when a present field is
/// malformed, so a garbled offer is never read as an empty one.
fn read_client_versions(args: &Value) -> Result<Option<Vec<String>>> {
    if let Some(items) = args.as_array() {
        return items_to_strings(items, "client versions").map(Some);
    }
    let object = args
        .as_object()
        .ok_or_else(|| anyhow!("protocol negotiation arguments must be an object or array"))?;
    for key in [
        "clientVersions",
        "client_versions",
        "supportedVersions",
        "protocolVersions",
    ] {
        if let Some(raw) = object.get(key) {
            let items = raw
                .as_array()
                .ok_or_else(|| anyhow!("'{key}' must be an array of strings"))?;
            return items_to_strings(items, key).map(Some);
        }
    }
    for key in ["clientVersion", "protocolVersion"] {
        if let Some(raw) = object.get(key) {
            let version = raw
                .as_str()
                .ok_or_else(|| anyhow!("'{key}' must be a string"))?;
            return Ok(Some(vec![version.to_string()]));
        }
    }
    Ok(None)
}

/// Convert a JSON array to owned strings, refusing any non-string entry.
fn items_to_strings(items: &[Value], key: &str) -> Result<Vec<String>> {
    let mut versions = Vec::with_capacity(items.len());
    for item in items {
        let version = item
            .as_str()
            .ok_or_else(|| anyhow!("'{key}' must contain only strings"))?;
        versions.push(version.to_string());
    }
    Ok(versions)
}

/// CLI-shaped entry point: negotiate a client's offered versions and
/// return the receipt.
///
/// The receipt always carries the [`discover`] fields (`supportedVersions`,
/// `protocolVersions`, `ttlMs`, `cacheScope`) beside the outcome, so a
/// refused caller can read what was supported and retry honestly:
///
/// * no offer field — `decision` is `"discover"`, `negotiated` is `null`;
/// * a mutual version — `decision` is `"agree"`, `negotiated` names it;
/// * an offer with no mutual version — `decision` is
///   `"no_mutual_version"`, `negotiated` is `null` (fail-closed).
///
/// Errors only when the offered versions are present but malformed.
pub fn run(args: &Value) -> Result<Value> {
    let offered = read_client_versions(args)?;
    let mut receipt = discover();
    receipt["schema"] = json!(SCHEMA);
    match &offered {
        None => {
            receipt["clientVersions"] = json!([]);
            receipt["negotiated"] = Value::Null;
            receipt["decision"] = json!("discover");
            receipt["reason"] =
                json!("no client versions supplied; discover only, nothing negotiated");
        }
        Some(client_versions) => {
            let refs: Vec<&str> = client_versions.iter().map(String::as_str).collect();
            receipt["clientVersions"] = json!(client_versions);
            match negotiate(&refs) {
                Some(version) => {
                    receipt["negotiated"] = json!(version);
                    receipt["decision"] = json!("agree");
                    receipt["reason"] =
                        json!("newest mutual version selected; fail-closed exact match");
                }
                None => {
                    receipt["negotiated"] = Value::Null;
                    receipt["decision"] = json!("no_mutual_version");
                    receipt["reason"] = json!("no mutual version; fail-closed, never guessing");
                }
            }
        }
    }
    Ok(receipt)
}
