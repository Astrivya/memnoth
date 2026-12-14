//! Wave-6 MC-41 — Cliff identity probe: the same repo must resolve to the same vault
//! before the cliff deadline.
//!
//! An export runs in waves against a cliff deadline. Before a wave can be
//! trusted, the repo it carries has to keep resolving to the same vault:
//! one probe proves only that a resolution happened once, so identity is
//! proved only when at least two probes share the identical `(repo, vault)`
//! pair at different times — a re-resolution proof. Probes after the cliff
//! deadline are named as late and cannot complete that proof: a resolution
//! that lands after the cliff is not evidence an export wave met it.
//!
//! This module is pure — no files, no network, no clock reads of its own.
//! The caller supplies the probes and `deadline_ms` and gets back a receipt.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-cliff-identity-probe/1";

/// Per-probe status: probed at or before the cliff deadline.
pub const STATUS_ON_TIME: &str = "on_time";
/// Per-probe status: probed after the cliff deadline.
pub const STATUS_LATE: &str = "late";

/// Overall verdict: a re-resolution proof exists before the cliff deadline.
pub const VERDICT_IDENTITY_OK: &str = "identity_ok";
/// Overall verdict: no re-resolution proof exists before the cliff deadline.
pub const VERDICT_IDENTITY_NOT_PROVED: &str = "identity_not_proved";

/// One identity probe: `repo` resolved to `vault` at `at_ms`.
/// Times are milliseconds since epoch; `0` is a valid value, not a sentinel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    /// The repo that was resolved. Echoed into every receipt so a late or
    /// mismatched probe is attributable by name.
    pub repo: String,
    /// The vault the repo resolved to at `at_ms`.
    pub vault: String,
    /// When the resolution was observed, in milliseconds since epoch.
    pub at_ms: u64,
}

impl Probe {
    /// Read a [`Probe`] from a JSON object with `repo`, `vault`, and
    /// `at_ms`. A missing or mistyped field is an error, not a default a
    /// caller could mistake for a real resolution.
    pub fn from_value(value: &Value) -> Result<Self> {
        let repo = value
            .get("repo")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("probe.repo must be a string"))?
            .to_string();
        let vault = value
            .get("vault")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("probe '{repo}'.vault must be a string"))?
            .to_string();
        let at_ms = value
            .get("at_ms")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("probe '{repo}'.at_ms must be a non-negative integer"))?;
        Ok(Self { repo, vault, at_ms })
    }
}

/// Running tally for one `(repo, vault)` identity while probes are folded.
#[derive(Default)]
struct IdentityTally {
    probe_count: usize,
    on_time: usize,
    late: usize,
    distinct_at_ms: BTreeSet<u64>,
    distinct_on_time_at_ms: BTreeSet<u64>,
}

impl IdentityTally {
    fn identity_ok(&self) -> bool {
        self.distinct_on_time_at_ms.len() >= 2
    }
}

/// Probe whether any repo re-resolved to the same vault before the cliff.
///
/// `identity_ok` is true only when at least two probes share the identical
/// `(repo, vault)` pair with different `at_ms` values at or before
/// `deadline_ms` — repeated resolution to the same vault, in time. Two
/// probes at the same instant are one resolution observed twice in the
/// data, not a re-resolution. Probes after the deadline are reported with
/// status `late`, named in `late_probes`, and never count toward the proof.
pub fn probe(probes: &[Probe], deadline_ms: u64) -> Value {
    let mut rows = Vec::with_capacity(probes.len());
    let mut late_probes: Vec<Value> = Vec::new();
    let mut tallies: BTreeMap<(&str, &str), IdentityTally> = BTreeMap::new();
    let (mut on_time, mut late) = (0u64, 0u64);

    for probe in probes {
        let is_late = probe.at_ms > deadline_ms;
        let (status, reason) = if is_late {
            late += 1;
            late_probes.push(json!({
                "repo": probe.repo,
                "vault": probe.vault,
                "at_ms": probe.at_ms,
            }));
            (
                STATUS_LATE,
                format!(
                    "probe for repo '{}' resolved to vault '{}' at {} after the cliff \
                     deadline {} (late by {} ms)",
                    probe.repo,
                    probe.vault,
                    probe.at_ms,
                    deadline_ms,
                    probe.at_ms - deadline_ms
                ),
            )
        } else {
            on_time += 1;
            (
                STATUS_ON_TIME,
                format!(
                    "probe for repo '{}' resolved to vault '{}' at {} by the cliff \
                     deadline {}",
                    probe.repo, probe.vault, probe.at_ms, deadline_ms
                ),
            )
        };

        let tally = tallies
            .entry((probe.repo.as_str(), probe.vault.as_str()))
            .or_default();
        tally.probe_count += 1;
        tally.distinct_at_ms.insert(probe.at_ms);
        if is_late {
            tally.late += 1;
        } else {
            tally.on_time += 1;
            tally.distinct_on_time_at_ms.insert(probe.at_ms);
        }

        rows.push(json!({
            "repo": probe.repo,
            "vault": probe.vault,
            "at_ms": probe.at_ms,
            "status": status,
            "on_time": !is_late,
            "late": is_late,
            "late_by_ms": probe.at_ms.saturating_sub(deadline_ms),
            "reason": reason,
        }));
    }

    let mut identities = Vec::with_capacity(tallies.len());
    let mut matched: Option<(&str, &str, &IdentityTally)> = None;
    for ((repo, vault), tally) in &tallies {
        let proved = tally.identity_ok();
        if proved && matched.is_none() {
            matched = Some((repo, vault, tally));
        }
        identities.push(json!({
            "repo": repo,
            "vault": vault,
            "probe_count": tally.probe_count,
            "on_time_probe_count": tally.on_time,
            "late_probe_count": tally.late,
            "distinct_at_ms": tally.distinct_at_ms.iter().collect::<Vec<_>>(),
            "distinct_on_time_at_ms": tally.distinct_on_time_at_ms.iter().collect::<Vec<_>>(),
            "identity_ok": proved,
        }));
    }

    let identity_ok = matched.is_some();
    let matched_identity = matched.map(|(repo, vault, tally)| {
        json!({
            "repo": repo,
            "vault": vault,
            "on_time_probe_count": tally.on_time,
            "distinct_on_time_at_ms": tally.distinct_on_time_at_ms.iter().collect::<Vec<_>>(),
        })
    });
    let late_count = late_probes.len() as u64;
    let (verdict, reason) = if let Some((repo, vault, tally)) = matched {
        (
            VERDICT_IDENTITY_OK,
            format!(
                "repo '{repo}' resolved to vault '{vault}' at {} distinct times before \
                 the cliff deadline {deadline_ms}",
                tally.distinct_on_time_at_ms.len()
            ),
        )
    } else if let Some(first_late) = late_probes.first() {
        (
            VERDICT_IDENTITY_NOT_PROVED,
            format!(
                "no repo re-resolved to the same vault before the cliff deadline \
                 {deadline_ms}; probe for repo '{}' resolved to vault '{}' at {} was late",
                first_late["repo"].as_str().unwrap_or_default(),
                first_late["vault"].as_str().unwrap_or_default(),
                first_late["at_ms"].as_u64().unwrap_or_default(),
            ),
        )
    } else {
        (
            VERDICT_IDENTITY_NOT_PROVED,
            format!(
                "no repo resolved to the same vault at two distinct times before the \
                 cliff deadline {deadline_ms} from {} probe(s)",
                probes.len()
            ),
        )
    };

    json!({
        "schema": SCHEMA,
        "deadline_ms": deadline_ms,
        "probes": rows,
        "probe_count": probes.len(),
        "counts": {
            "total": probes.len(),
            "on_time": on_time,
            "late": late,
        },
        "identities": identities,
        "identity_ok": identity_ok,
        "matched_identity": matched_identity,
        "late_probe_count": late_count,
        "late_probes": late_probes,
        "verdict": verdict,
        "reason": reason,
    })
}

/// CLI-shaped entry point: read a `probes` array and `deadline_ms` from a
/// JSON object and return the cliff identity receipt produced by [`probe`].
///
/// Errors when `deadline_ms` is missing or not a non-negative integer, when
/// `probes` is missing or not an array, or when any probe is malformed: a
/// run whose shape is unknown must never be mistaken for an identity proof.
pub fn run(args: &Value) -> Result<Value> {
    let deadline_ms = args
        .get("deadline_ms")
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'deadline_ms' non-negative integer"))?;
    let probe_values = args
        .get("probes")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing 'probes' array"))?;
    let mut probes = Vec::with_capacity(probe_values.len());
    for probe_value in probe_values {
        probes.push(Probe::from_value(probe_value)?);
    }
    Ok(probe(&probes, deadline_ms))
}
