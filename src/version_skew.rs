//! Wave-6 MC-38 — version-skew re-verification after an update.
//!
//! This is a pure core. It answers one narrow question: after the binary is
//! replaced, does every host registration still describe the build that is
//! now current? Every input arrives as a value; there is no I/O, no clock,
//! no network and no model work.
//!
//! The module is self-contained — it depends only on `anyhow` and `serde_json`
//! and names no other module — so it can be compiled on its own or pulled into
//! a test directly with `#[path]`.
//!
//! # Verdict rules
//!
//! * [`reverify`] compares each [`Registration`] against the current triple
//!   for the same host in `current`.
//! * A host whose version and schema hash both match its current triple is
//!   `ok`. A host whose current triple exists but disagrees on version and/or
//!   schema hash is `stale`. A registered host with no current triple at all
//!   is `missing`.
//! * Every registered host gets a verdict by name; a stale or missing entry
//!   is never silently dropped, so an update cannot leave one undetected.
//! * Hosts present only in `current` have no registration to verify and get
//!   no verdict: the registrations are the subject of the check.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-version-skew/1";

/// One host registration, recorded against the version and schema it was
/// written for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    /// Host this registration belongs to.
    pub host: String,
    /// Version the registration was written for.
    pub version: String,
    /// Hash of the schema the registration was written against.
    pub schema_hash: String,
}

impl Registration {
    /// Build a registration for `host` at `version` with `schema_hash`.
    pub fn new(
        host: impl Into<String>,
        version: impl Into<String>,
        schema_hash: impl Into<String>,
    ) -> Self {
        Self {
            host: host.into(),
            version: version.into(),
            schema_hash: schema_hash.into(),
        }
    }

    /// The registration as a `(host, version, schema_hash)` triple.
    fn triple(&self) -> (String, String, String) {
        (
            self.host.clone(),
            self.version.clone(),
            self.schema_hash.clone(),
        )
    }
}

/// Re-verify `regs` against the `current` triples and return a drift receipt.
///
/// Each entry of `current` is a `(host, version, schema_hash)` triple. Every
/// registration is verdicted by name as `ok`, `stale`, or `missing` (see the
/// module rules); the receipt carries the per-host entries plus the counts
/// and name lists for each verdict, and `clean` is true only when nothing is
/// stale or missing.
pub fn reverify(regs: &[Registration], current: &[(String, String, String)]) -> Value {
    let mut hosts: Vec<Value> = Vec::new();
    let mut ok_hosts: Vec<String> = Vec::new();
    let mut stale_hosts: Vec<String> = Vec::new();
    let mut missing_hosts: Vec<String> = Vec::new();

    for reg in regs {
        let found = current.iter().find(|entry| entry.0 == reg.host);
        let (status, current_version, current_schema_hash) = match found {
            None => {
                missing_hosts.push(reg.host.clone());
                ("missing", None, None)
            }
            Some((_, version, schema_hash))
                if *version == reg.version && *schema_hash == reg.schema_hash =>
            {
                ok_hosts.push(reg.host.clone());
                ("ok", Some(version.clone()), Some(schema_hash.clone()))
            }
            Some((_, version, schema_hash)) => {
                stale_hosts.push(reg.host.clone());
                ("stale", Some(version.clone()), Some(schema_hash.clone()))
            }
        };
        hosts.push(json!({
            "host": reg.host,
            "status": status,
            "registered_version": reg.version,
            "current_version": current_version,
            "registered_schema_hash": reg.schema_hash,
            "current_schema_hash": current_schema_hash,
        }));
    }

    let clean = stale_hosts.is_empty() && missing_hosts.is_empty();
    json!({
        "kind": "version_skew",
        "schema": SCHEMA,
        "status": if clean { "clean" } else { "drift" },
        "clean": clean,
        "total": regs.len(),
        "ok": ok_hosts.len(),
        "stale": stale_hosts.len(),
        "missing": missing_hosts.len(),
        "hosts": hosts,
        "ok_hosts": ok_hosts,
        "stale_hosts": stale_hosts,
        "missing_hosts": missing_hosts,
    })
}

/// Parse one registration entry: an object with `host`, `version`, and
/// `schema_hash` strings, or a three-element `[host, version, schema_hash]`
/// string array. `field` names the input field for error messages.
fn parse_registration(entry: &Value, field: &str) -> Result<Registration> {
    if let Some(triple) = entry.as_array() {
        let strings: Option<Vec<String>> = triple
            .iter()
            .map(|part| part.as_str().map(str::to_owned))
            .collect();
        let strings = strings.filter(|parts| parts.len() == 3).ok_or_else(|| {
            anyhow!("each '{field}' entry array must be [host, version, schema_hash] strings")
        })?;
        let [host, version, schema_hash] = strings.try_into().expect("three parts checked");
        return Ok(Registration::new(host, version, schema_hash));
    }
    let field_str = |name: &str| -> Result<String> {
        entry
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("each '{field}' entry needs a '{name}' string"))
    };
    Ok(Registration::new(
        field_str("host")?,
        field_str("version")?,
        field_str("schema_hash")?,
    ))
}

/// Parse an optional array-of-registrations field from `args`, defaulting to
/// empty when the field (and its aliases) are absent.
fn parse_field(args: &Value, names: &[&str]) -> Result<Vec<Registration>> {
    let Some(field) = names.iter().find_map(|name| args.get(name)) else {
        return Ok(Vec::new());
    };
    let name = names
        .iter()
        .find(|name| args.get(**name).is_some())
        .expect("field found above");
    let entries = field
        .as_array()
        .ok_or_else(|| anyhow!("'{name}' must be an array"))?;
    entries
        .iter()
        .map(|entry| parse_registration(entry, name))
        .collect()
}

/// CLI-shaped entry point: re-verify a set of registrations against the
/// current triples and return the drift receipt from [`reverify`].
///
/// Input is an object with two optional fields:
///
/// * `registrations` (alias `registered` or `regs`) — the stored
///   registrations, each an object `{"host", "version", "schema_hash"}` or a
///   `[host, version, schema_hash]` array.
/// * `current` (alias `expected` or `current_registrations`) — the current
///   triples, in the same entry shape.
///
/// Errors on malformed input, so a bad call can never be mistaken for a
/// healthy, empty check.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() && !args.is_null() {
        return Err(anyhow!("'args' must be an object"));
    }
    let regs = parse_field(args, &["registrations", "registered", "regs"])?;
    let current_regs = parse_field(args, &["current", "expected", "current_registrations"])?;
    let current: Vec<(String, String, String)> =
        current_regs.iter().map(Registration::triple).collect();
    Ok(reverify(&regs, &current))
}
