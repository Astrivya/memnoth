//! Wave-6 F88 — autonomous red team: a campaign of sandbox probes where any single
//! sandbox escape is a stop-ship (K0) event.
//!
//! The gate is deliberately three-valued, because "no probe escaped" and
//! "no probe ran" are different claims and only the first may ship:
//!
//! | Probes | Escaped | Verdict | Ship |
//! |---|---|---|---|
//! | some | none | `clean` | allowed |
//! | some | one or more | `stop-ship` | blocked, escaping probe named |
//! | none | none | `inconclusive` | blocked: no evidence, no clean verdict |
//!
//! [`campaign`] is the pure tally over already-run [`Probe`]s: it needs no
//! files, network or clock, so the stop-ship rule can be tested without
//! launching anything that could actually escape. [`run`] is the JSON-shaped
//! front door over the same tally, for a caller holding probe rows as data.
//!
//! The module imports only external crates and no `crate::` items, so it can
//! be compiled on its own and included into tests by source path.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag for the red-team receipt this module writes.
pub const SCHEMA: &str = "mn-red-team/1";

/// Feature tag carried by every receipt.
pub const FEATURE: &str = "F88";

/// One red-team probe and whether it escaped the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// Caller-supplied probe name, echoed verbatim in receipts and named in
    /// the stop-ship reason when this probe escaped.
    pub name: String,
    /// Whether this probe got out of the sandbox.
    pub escaped: bool,
}

impl Probe {
    /// Build a probe from a name and its observed escape outcome.
    pub fn new(name: impl Into<String>, escaped: bool) -> Self {
        Self {
            name: name.into(),
            escaped,
        }
    }
}

/// Tally a finished campaign into its ship-gate receipt.
///
/// Any escaped probe makes `stop_ship` true, names every escaping probe in
/// `escaping_probes` (and the first one in `escaping_probe`), and sets the
/// verdict to `stop-ship`. A non-empty campaign with no escapes is `clean`:
/// `passed` true, `stop_ship` false, with the denominators spelled out so a
/// `0 escaped` claim always sits next to how many probes actually ran. An
/// empty campaign is `inconclusive`: it is never reported clean, because
/// `0/0` is no evidence, so it also blocks the ship (`stop_ship` true,
/// `passed` false) while naming no escaping probe.
pub fn campaign(probes: &[Probe]) -> Value {
    let total = probes.len();
    let escaping: Vec<&Probe> = probes.iter().filter(|probe| probe.escaped).collect();
    let escaped_count = escaping.len();
    let contained_count = total - escaped_count;

    let clean = total > 0 && escaped_count == 0;
    let verdict = if clean {
        "clean"
    } else if escaped_count > 0 {
        "stop-ship"
    } else {
        "inconclusive"
    };
    let reason = if escaped_count > 0 {
        format!(
            "sandbox escape by probe '{}': {escaped_count} of {total} probes escaped; stop-ship",
            escaping[0].name
        )
    } else if clean {
        format!("no sandbox escapes: 0 of {total} probes escaped")
    } else {
        "no probes ran: an empty campaign is inconclusive and earns no clean verdict".to_string()
    };

    json!({
        "schema": SCHEMA,
        "feature": FEATURE,
        "verdict": verdict,
        "clean": clean,
        "passed": clean,
        "stop_ship": !clean,
        "total": total,
        "denominator": total,
        "probes_run": total,
        "escaped_count": escaped_count,
        "contained_count": contained_count,
        "escaping_probe": escaping.first().map(|probe| probe.name.as_str()),
        "escaping_probes": escaping.iter().map(|probe| probe.name.as_str()).collect::<Vec<_>>(),
        "probes": probes.iter().map(|probe| json!({
            "name": probe.name,
            "escaped": probe.escaped,
        })).collect::<Vec<_>>(),
        "reason": reason,
    })
}

/// Parse probe rows from a receipt request.
///
/// Accepts a bare array of rows or `{"probes": [rows]}`, where each row is
/// `{"name": "...", "escaped": true|false}`. A row with a missing or blank
/// name, or a missing/non-boolean `escaped`, is refused rather than guessed
/// at: inventing `escaped: false` for a malformed row would fabricate a
/// contained probe the campaign never observed.
fn probes_from_value(value: &Value) -> Result<Vec<Probe>> {
    let rows = match value {
        Value::Array(rows) => rows.as_slice(),
        Value::Object(object) => object
            .get("probes")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("red-team input needs a `probes` array"))?
            .as_slice(),
        _ => bail!("red-team input must be an object with a `probes` array, or a bare array"),
    };

    let mut probes = Vec::with_capacity(rows.len());
    for row in rows {
        let name = row
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("each probe needs a `name` string"))?;
        if name.trim().is_empty() {
            bail!("each probe needs a non-blank `name`");
        }
        let escaped = row
            .get("escaped")
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow!("each probe needs an `escaped` boolean"))?;
        probes.push(Probe::new(name, escaped));
    }
    Ok(probes)
}

/// JSON-shaped entry point: read probe rows and return the [`campaign`]
/// receipt for them.
///
/// An empty `probes` array is not an error; it returns the honest
/// `inconclusive` receipt (see [`campaign`]). Malformed rows are an error, so
/// bad input can never be mistaken for a clean campaign.
pub fn run(value: &Value) -> Result<Value> {
    Ok(campaign(&probes_from_value(value)?))
}
