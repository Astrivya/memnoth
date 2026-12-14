//! Reference architecture maintenance (F156).
//!
//! A reference architecture document makes claims about which lanes ship. This
//! module checks a claim matrix against the lanes that actually ship, so the
//! document cannot drift from the shipped surface unnoticed. It is pure: no
//! files, no network, no clock.
//!
//! Drift is reported by name in either direction:
//!
//! * a claim says a lane ships (`shipped: true`) but the lane does not ship;
//! * a claim says a lane does not ship (`shipped: false`) but the lane ships;
//! * a claim names a lane that is not in the shipped lane list at all
//!   (`unknown_lane`);
//! * a shipped lane has no claim in the matrix at all (`unclaimed_lane`).
//!
//! A caller supplies the matrix as JSON and receives the same receipt from
//! [`run`] that [`check`] returns, so a clean matrix is stated explicitly
//! rather than implied by silence.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-reference-architecture/1";

/// One lane of the reference architecture and whether it ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    /// Stable lane name, as used in the claim matrix.
    pub name: String,
    /// Whether this lane is shipped.
    pub shipped: bool,
}

impl Lane {
    pub fn new(name: impl Into<String>, shipped: bool) -> Self {
        Self {
            name: name.into(),
            shipped,
        }
    }
}

/// Check documentation claims against the shipped lanes.
///
/// `claims` is the claim matrix as `(lane name, claimed shipped)` pairs, as
/// read from the reference architecture document. `lanes` is the shipped
/// surface. The returned receipt names every lane where the two disagree, in
/// either direction, plus unknown and unclaimed lanes; `clean` is true only
/// when the drift list is empty.
pub fn check(claims: &[(String, bool)], lanes: &[Lane]) -> Value {
    let lane_by_name: BTreeMap<&str, bool> = lanes
        .iter()
        .map(|lane| (lane.name.as_str(), lane.shipped))
        .collect();
    let claimed_names: BTreeSet<&str> = claims.iter().map(|(name, _)| name.as_str()).collect();

    let mut drift: Vec<Value> = Vec::new();
    for (name, claimed) in claims {
        match lane_by_name.get(name.as_str()) {
            None => drift.push(json!({
                "name": name,
                "kind": "unknown_lane",
                "claimed": claimed,
                "shipped": null,
                "reason": format!(
                    "claim for '{name}' names a lane that is not in the shipped lane list"
                ),
            })),
            Some(&shipped) if shipped != *claimed => {
                let (kind, reason) = if *claimed {
                    (
                        "claimed_shipped_but_lane_not_shipped",
                        format!("'{name}' is claimed as shipped but the lane is not shipped"),
                    )
                } else {
                    (
                        "claimed_not_shipped_but_lane_shipped",
                        format!("'{name}' is claimed as not shipped but the lane ships"),
                    )
                };
                drift.push(json!({
                    "name": name,
                    "kind": kind,
                    "claimed": claimed,
                    "shipped": shipped,
                    "reason": reason,
                }));
            }
            Some(_) => {}
        }
    }
    for lane in lanes {
        if !claimed_names.contains(lane.name.as_str()) {
            drift.push(json!({
                "name": lane.name,
                "kind": "unclaimed_lane",
                "claimed": null,
                "shipped": lane.shipped,
                "reason": format!("lane '{}' has no claim in the claim matrix", lane.name),
            }));
        }
    }
    drift.sort_by(|a, b| {
        let name_a = a.get("name").and_then(Value::as_str).unwrap_or_default();
        let name_b = b.get("name").and_then(Value::as_str).unwrap_or_default();
        let kind_a = a.get("kind").and_then(Value::as_str).unwrap_or_default();
        let kind_b = b.get("kind").and_then(Value::as_str).unwrap_or_default();
        name_a.cmp(name_b).then_with(|| kind_a.cmp(kind_b))
    });

    json!({
        "schema": SCHEMA,
        "clean": drift.is_empty(),
        "drift": drift,
        "drift_count": drift.len(),
        "claim_count": claims.len(),
        "lane_count": lanes.len(),
    })
}

/// Read one `(name, shipped)` matrix from an array of entries or from an
/// object mapping lane names to booleans. Array entries may be objects with a
/// `name` and a `shipped`/`claimed` boolean, or `[name, boolean]` pairs.
fn parse_matrix(value: &Value, field: &str) -> Result<Vec<(String, bool)>> {
    let mut pairs = Vec::new();
    match value {
        Value::Object(map) => {
            for (name, entry) in map {
                let flag = entry
                    .as_bool()
                    .ok_or_else(|| anyhow!("{field} entry '{name}' must be a boolean"))?;
                check_name(name, field)?;
                pairs.push((name.clone(), flag));
            }
        }
        Value::Array(entries) => {
            for entry in entries {
                pairs.push(parse_entry(entry, field)?);
            }
        }
        _ => {
            return Err(anyhow!(
                "'{field}' must be an array or an object mapping lane names to booleans"
            ));
        }
    }
    Ok(pairs)
}

fn check_name(name: &str, field: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(anyhow!("{field} entry name must not be empty"));
    }
    Ok(())
}

fn parse_entry(entry: &Value, field: &str) -> Result<(String, bool)> {
    match entry {
        Value::Object(map) => {
            let name = map
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("{field} entry is missing a 'name' string"))?;
            check_name(name, field)?;
            let flag = ["shipped", "claimed", "claimed_shipped", "is_shipped"]
                .iter()
                .find_map(|key| map.get(*key))
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    anyhow!("{field} entry '{name}' is missing a boolean shipped flag")
                })?;
            Ok((name.to_string(), flag))
        }
        Value::Array(pair) if pair.len() == 2 => {
            let name = pair[0]
                .as_str()
                .ok_or_else(|| anyhow!("{field} entry is missing a lane name string"))?;
            check_name(name, field)?;
            let flag = pair[1]
                .as_bool()
                .ok_or_else(|| anyhow!("{field} entry '{name}' must carry a boolean flag"))?;
            Ok((name.to_string(), flag))
        }
        _ => Err(anyhow!(
            "{field} entries must be objects with name and shipped, or [name, boolean] pairs"
        )),
    }
}

fn field<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| args.get(*key))
}

/// CLI-shaped entry point: read a `claims` matrix and a `lanes` matrix from a
/// JSON object and return the drift receipt from [`check`].
///
/// Each matrix may be an array of `{"name": ..., "shipped": ...}` entries (or
/// `[name, boolean]` pairs) or an object mapping lane names to booleans.
/// Missing or malformed matrices are an error, never a clean receipt: an
/// unread matrix must not be mistaken for a matrix with no drift.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!(
            "reference architecture input must be a JSON object with 'claims' and 'lanes'"
        ));
    }
    let claims_value = field(
        args,
        &[
            "claims",
            "doc_claims",
            "claim_matrix",
            "documentation_claims",
        ],
    )
    .ok_or_else(|| anyhow!("missing 'claims' matrix"))?;
    let lanes_value = field(
        args,
        &[
            "lanes",
            "shipped_lanes",
            "architecture_lanes",
            "reference_lanes",
        ],
    )
    .ok_or_else(|| anyhow!("missing 'lanes' matrix"))?;
    let claims = parse_matrix(claims_value, "claims")?;
    let lane_pairs = parse_matrix(lanes_value, "lanes")?;
    let lanes: Vec<Lane> = lane_pairs
        .into_iter()
        .map(|(name, shipped)| Lane::new(name, shipped))
        .collect();
    Ok(check(&claims, &lanes))
}
