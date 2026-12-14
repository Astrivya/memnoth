//! Wave-6 HA-58 — the wired report over `harness_compat_matrix`'s pure manifest core.
//!
//! The core validates a hand-authored manifest and refuses to claim a live
//! client run. This module turns that manifest into a checkable host × feature
//! report without inventing observations:
//!
//! * `partial` is used only where the manifest records positive documentation,
//! * `unknown` is used where the underlying field is JSON `null`, and the cell
//!   carries both the `unknowns` reason and the exact null path,
//! * `version-skew` is used when a recorded handshake revision is outside the
//!   server's supported set, or disagrees with an explicitly requested revision,
//! * `fail` is reserved for a positively unsupported cell; an unknown is never
//!   folded into it.
//!
//! The module is self-contained (only `anyhow`/`serde_json`) and includes the
//! core by path, so it can be pulled into a test with `#[path]` and compiled
//! standalone. No host is contacted; `last_seen` stays explicitly not a live
//! health probe.

use anyhow::{Context, Result};
use clap::Args;
use serde_json::{Value, json};

use crate::harness_compat_matrix as matrix;

/// Report schema emitted by [`run`].
pub const SCHEMA: &str = "mn-harness-compat-report/1";

/// Features evaluated for every host, in stable order.
pub const FEATURES: [&str; 5] = [
    "registration",
    "handshake",
    "tool-discovery",
    "safe-retrieval",
    "expected-denial",
];

/// Cell state literals. The first three are byte-identical to the core's
/// `compat_counts` literals so the report is countable by the shared
/// validator; `unknown` and `version-skew` are deliberately outside that
/// vocabulary and are never counted as unsupported.
pub const STATE_OK: &str = matrix::STATUS_SUPPORTED;
pub const STATE_PARTIAL: &str = matrix::STATUS_PARTIAL;
pub const STATE_FAIL: &str = matrix::STATUS_UNSUPPORTED;
pub const STATE_UNKNOWN: &str = "unknown";
pub const STATE_SKEW: &str = "version-skew";

/// Arguments for the compatibility report.
#[derive(Debug, Clone, Default, Args)]
pub struct CompatArgs {
    /// Protocol revision to evaluate host handshakes against. When `None` the
    /// manifest's modern default is shown but a documented legacy expectation
    /// is not treated as skew, because no explicit request was made.
    #[arg(long = "protocol-version", value_name = "VERSION")]
    pub protocol_version: Option<String>,
    /// Restrict the matrix to the required first-wave hosts only. The default
    /// covers every host in the manifest, sorted by name.
    #[arg(long = "required-only")]
    pub required_only: bool,
}

fn non_empty(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

fn cloned(client: &Value, key: &str) -> Value {
    client.get(key).cloned().unwrap_or(Value::Null)
}

/// Find a reason in the manifest's `unknowns` object. Keys there are literal
/// dotted strings, so try the full key first and then walk up to a parent
/// group reason — the same rule the core's validator uses.
fn unknown_reason(manifest: &Value, key: &str) -> Option<String> {
    let unknowns = manifest.get("unknowns")?;
    let mut candidate = key;
    loop {
        if let Some(text) = unknowns
            .get(candidate)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty())
        {
            return Some(text.to_owned());
        }
        let index = candidate.rfind('.')?;
        candidate = &candidate[..index];
    }
}

fn cell(host: &str, feature: &str, state: &str, reason: &str, evidence: Value) -> Value {
    json!({
        "host": host,
        "feature": feature,
        "state": state,
        "reason": reason,
        "evidence": evidence,
    })
}

fn unknown_cell(
    manifest: &Value,
    host: &str,
    feature: &str,
    null_path: &str,
    reason_key: &str,
    fallback: &str,
    evidence: Value,
) -> Value {
    let reason = unknown_reason(manifest, reason_key).unwrap_or_else(|| fallback.to_owned());
    let mut row = cell(host, feature, STATE_UNKNOWN, &reason, evidence);
    let map = row.as_object_mut().expect("cell is an object");
    map.insert("null_path".into(), json!(null_path));
    map.insert("reason_key".into(), json!(reason_key));
    row
}

fn skew_entry(
    host: Option<&str>,
    version: &str,
    supported: &[&str],
    expected: &str,
    kind: &str,
) -> Value {
    json!({
        "host": host,
        "version": version,
        "expected": expected,
        "kind": kind,
        "supported": supported,
    })
}

/// Build the host × feature compatibility report.
///
/// The manifest is validated first: an invalid or stale manifest is an error,
/// never a report with invented rows. Every cell state is derived from a real
/// manifest field, and every null becomes an `unknown` cell with its reason.
pub fn run(args: &CompatArgs) -> Result<Value> {
    let manifest = matrix::load()?;
    matrix::validate(&manifest)?;

    let protocol = matrix::get(&manifest, "server.protocol")
        .and_then(Value::as_object)
        .context("server.protocol must be an object")?;
    let supported: Vec<&str> = protocol
        .get("supported")
        .and_then(Value::as_array)
        .context("server.protocol.supported must be an array")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let modern = protocol
        .get("modern_default")
        .and_then(Value::as_str)
        .context("server.protocol.modern_default must be a string")?;
    let requested = args.protocol_version.as_deref();

    let mut skews = Vec::new();
    if let Some(version) = requested
        && !supported.contains(&version)
    {
        skews.push(skew_entry(
            None,
            version,
            &supported,
            modern,
            "server-request",
        ));
    }

    let clients = matrix::get(&manifest, "clients")
        .and_then(Value::as_object)
        .context("clients must be an object")?;
    let mut hosts: Vec<&str> = clients.keys().map(String::as_str).collect();
    if args.required_only {
        hosts.retain(|name| matrix::REQUIRED_CLIENTS.contains(name));
    }
    hosts.sort_unstable();

    let mut rows = Vec::new();
    for host in &hosts {
        let client = &clients[*host];

        // Host-native registration. A documented command is partial evidence;
        // a null command is an unknown, with the managed path kept as evidence.
        if non_empty(client.get("registration_command")) {
            rows.push(cell(
                host,
                "registration",
                STATE_PARTIAL,
                "host-native registration command is documented, not live-verified",
                json!({
                    "command": cloned(client, "registration_command"),
                    "cli_managed_command": cloned(client, "cli_managed_command"),
                }),
            ));
        } else {
            let path = format!("clients.{host}.registration_command");
            rows.push(unknown_cell(
                &manifest,
                host,
                "registration",
                &path,
                &path,
                "no host-native registration command recorded",
                json!({"cli_managed_command": cloned(client, "cli_managed_command")}),
            ));
        }

        // Handshake. A recorded revision is checked against both the server's
        // supported set and an explicit request; skew is reported, never fixed.
        let handshake_path = format!("clients.{host}.handshake_protocol_version");
        match client
            .get("handshake_protocol_version")
            .and_then(Value::as_str)
        {
            Some(version) if !supported.contains(&version) => {
                skews.push(skew_entry(
                    Some(host),
                    version,
                    &supported,
                    modern,
                    "host-unsupported-revision",
                ));
                rows.push(cell(
                    host,
                    "handshake",
                    STATE_SKEW,
                    "recorded handshake revision is outside the server's supported set",
                    json!({"version": version, "supported": supported}),
                ));
            }
            Some(version) if requested.is_some_and(|expected| expected != version) => {
                skews.push(skew_entry(
                    Some(host),
                    version,
                    &supported,
                    requested.expect("guarded by is_some_and"),
                    "host-vs-request",
                ));
                rows.push(cell(
                    host,
                    "handshake",
                    STATE_SKEW,
                    "recorded handshake revision disagrees with the requested revision",
                    json!({"version": version, "requested": requested}),
                ));
            }
            Some(version) => rows.push(cell(
                host,
                "handshake",
                STATE_PARTIAL,
                "handshake revision is documented but not live-observed",
                json!({
                    "version": version,
                    "basis": cloned(client, "handshake_basis"),
                }),
            )),
            None => rows.push(unknown_cell(
                &manifest,
                host,
                "handshake",
                &handshake_path,
                &handshake_path,
                "no host-specific handshake transcript recorded",
                json!({
                    "basis": cloned(client, "handshake_basis"),
                    "source": cloned(client, "handshake_source"),
                }),
            )),
        }

        // Observed probes. Documentation about what a probe *should* do is
        // kept as evidence only; the cell stays unknown until a result exists.
        for (feature, leaf) in [
            ("tool-discovery", "discovered_tools.observed"),
            ("safe-retrieval", "safe_retrieval.observed"),
            ("expected-denial", "expected_denial.observed"),
        ] {
            let path = format!("clients.{host}.{leaf}");
            let evidence = match feature {
                "tool-discovery" => json!({
                    "profile": cloned(client, "profile"),
                    "expected_tool_count": cloned(
                        client.get("discovered_tools").expect("validated above"),
                        "expected_tool_count",
                    ),
                }),
                "safe-retrieval" => json!({
                    "tool": cloned(
                        client.get("safe_retrieval").expect("validated above"),
                        "tool",
                    ),
                }),
                _ => json!({
                    "tool": cloned(
                        client.get("expected_denial").expect("validated above"),
                        "tool",
                    ),
                    "precondition": cloned(
                        client.get("expected_denial").expect("validated above"),
                        "precondition",
                    ),
                }),
            };
            if matrix::get(&manifest, &path).is_none_or(Value::is_null) {
                rows.push(unknown_cell(
                    &manifest,
                    host,
                    feature,
                    &path,
                    &format!("clients.{host}"),
                    "probe result was not observed",
                    evidence,
                ));
            } else {
                rows.push(cell(
                    host,
                    feature,
                    STATE_PARTIAL,
                    "observation recorded but not re-verified by this report",
                    evidence,
                ));
            }
        }
    }

    let states: Vec<String> = rows
        .iter()
        .map(|row| row["state"].as_str().unwrap_or(STATE_UNKNOWN).to_owned())
        .collect();
    let counted = matrix::compat_counts(&states);
    let unknown = states
        .iter()
        .filter(|state| *state == STATE_UNKNOWN)
        .count();
    let skewed = states.iter().filter(|state| *state == STATE_SKEW).count();
    let version_skew_detected = !skews.is_empty() || skewed > 0;

    Ok(json!({
        "schema": SCHEMA,
        "manifest_schema": matrix::SCHEMA,
        "generated": false,
        "server": {
            "name": matrix::get(&manifest, "server.name")
                .cloned()
                .unwrap_or(Value::Null),
            "supported": supported,
            "modern_default": modern,
            "requested": requested,
        },
        "features": FEATURES,
        "hosts": hosts,
        "states": {
            "supported": STATE_OK,
            "partial": STATE_PARTIAL,
            "unknown": STATE_UNKNOWN,
            "unsupported": STATE_FAIL,
            "version_skew": STATE_SKEW,
        },
        "matrix": rows,
        "counts": {
            "supported": counted.supported,
            "partial": counted.partial,
            "unsupported": counted.unsupported,
            "unknown": unknown,
            "version_skew": skewed,
            "total": rows.len(),
        },
        "version_skew": skews,
        "version_skew_detected": version_skew_detected,
        "fully_verified": false,
        "ok": counted.unsupported == 0 && !version_skew_detected,
        "health_semantics": {
            "last_seen_is_live_health": false,
            "note": matrix::get(&manifest, "health_semantics.assertion")
                .cloned()
                .unwrap_or(Value::Null),
        },
        "claim_fence": [
            "no client run is performed or claimed",
            "a null in the manifest stays unknown and is never counted as unsupported",
            "documentation is partial evidence, never live verification",
            "version skew is reported, not repaired or assumed supported",
        ],
    }))
}
