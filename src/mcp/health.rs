//! Health accounting for one registered-server probe.
//!
//! A probe row makes three separate claims — the process started, the
//! handshake answered, and `tools/list` returned tools — and only the
//! composition of all three is health. Keeping `tools/list` as its own fact
//! stops a server that answers a handshake but then fails (or answers with
//! nothing) from rendering as `ok`. The helpers here are pure functions over
//! already-collected replies and timestamps so the verdict can be tested
//! without launching a process; the launch sites in [`super`] feed them the
//! replies they gathered.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use super::HostLaunch;

/// What one `tools/list` exchange proved, read from the probe's replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsListOutcome {
    /// Whether `tools/list` counts as answered: a tools array was returned
    /// and it held at least one tool.
    pub ok: bool,
    /// Tools in the returned array, or 0 when no usable array arrived.
    pub tool_count: usize,
    /// Whether a reply carried a `result/tools` array at all, empty or not.
    /// Distinguishes "answered with 0 tools" from "never answered".
    pub has_tools_array: bool,
    /// The error message when the `tools/list` reply carried an `error`.
    pub error: Option<String>,
}

impl ToolsListOutcome {
    fn not_answered(error: Option<String>) -> Self {
        Self {
            ok: false,
            tool_count: 0,
            has_tools_array: false,
            error,
        }
    }
}

/// Read the `tools/list` verdict out of one stdio probe's replies.
///
/// The probe sends `tools/list` as request id 3, so an id-3 reply settles the
/// exchange: an `error` reply is a failure carrying its message, and a
/// `result/tools` array decides by its length. An id-3 reach with neither is
/// malformed for this exchange and is not rescued by another reply. When no
/// id-3 reply arrived at all, the first `result/tools` array anywhere is
/// accepted — the counting this probe did before `tools/list` had a verdict
/// of its own — so a peer that answered without echoing the id still counts.
///
/// Empty is not ok. Every registration this probe launches names this server,
/// and every profile it serves advertises at least one tool, so a successful
/// exchange that returns zero tools is a broken advertisement, not a healthy
/// empty server.
pub fn tools_list_outcome(replies: &[Value]) -> ToolsListOutcome {
    let tools_reply = replies
        .iter()
        .find(|reply| reply.get("id").and_then(Value::as_i64) == Some(3));
    if let Some(reply) = tools_reply {
        if let Some(error) = reply.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| error.to_string());
            return ToolsListOutcome::not_answered(Some(message));
        }
        if let Some(tools) = reply.pointer("/result/tools").and_then(Value::as_array) {
            return ToolsListOutcome {
                ok: !tools.is_empty(),
                tool_count: tools.len(),
                has_tools_array: true,
                error: None,
            };
        }
        return ToolsListOutcome::not_answered(None);
    }
    if let Some(tools) = replies
        .iter()
        .find_map(|reply| reply.pointer("/result/tools").and_then(Value::as_array))
    {
        return ToolsListOutcome {
            ok: !tools.is_empty(),
            tool_count: tools.len(),
            has_tools_array: true,
            error: None,
        };
    }
    ToolsListOutcome::not_answered(None)
}

/// Epoch milliseconds for a [`SystemTime`] (negative before the epoch).
pub fn system_time_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i64,
        Err(error) => -(error.duration().as_millis() as i64),
    }
}

/// Whether a probe snapshot predates the config it probed.
///
/// Equal timestamps are not stale: the probe reads the config before it
/// launches, so a config last written at or before the snapshot still
/// describes that snapshot. Only a strictly newer config write proves the
/// snapshot is about a config that no longer exists.
pub fn probe_snapshot_is_stale(probed_at_ms: i64, config_modified_ms: i64) -> bool {
    config_modified_ms > probed_at_ms
}

/// Whether the probe snapshot taken at `probed_at_ms` predates the config
/// file at `config_path`.
///
/// A missing snapshot time is stale: nothing proves its freshness. A config
/// whose metadata cannot be read is not stale — there is no evidence it
/// changed, and the registration itself reports the missing file elsewhere.
pub fn probe_is_stale(probed_at_ms: Option<i64>, config_path: &Path) -> bool {
    let Some(probed_at_ms) = probed_at_ms else {
        return true;
    };
    let Ok(metadata) = std::fs::metadata(config_path) else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    probe_snapshot_is_stale(probed_at_ms, system_time_ms(modified))
}

/// Whether `launch`'s snapshot predates the config file it was read from.
pub fn launch_is_stale(launch: &HostLaunch) -> bool {
    probe_is_stale(launch.probed_at_ms, Path::new(&launch.path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(probed_at_ms: Option<i64>, tools_list_ok: bool) -> HostLaunch {
        HostLaunch {
            client: "host".to_string(),
            path: String::new(),
            command: "server".to_string(),
            started: true,
            initialized: true,
            tool_count: if tools_list_ok { 2 } else { 0 },
            tools_list_ok,
            probed_at_ms,
            protocol: Some("2025-06-18".to_string()),
            server_version: Some("0.0.0".to_string()),
            read_only: None,
            detail: String::new(),
        }
    }

    fn discover_reply() -> Value {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "protocolVersions": ["2025-06-18"],
                "serverInfo": {"name": "server", "version": "0.0.0"}
            }
        })
    }

    #[test]
    fn health_tools_list_error_reply_is_not_ok() {
        let replies = vec![
            discover_reply(),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "error": {"code": -32601, "message": "method not found: tools/list"}
            }),
        ];
        let outcome = tools_list_outcome(&replies);
        assert!(!outcome.ok, "{outcome:?}");
        assert_eq!(outcome.tool_count, 0);
        assert!(!outcome.has_tools_array, "{outcome:?}");
        assert_eq!(
            outcome.error.as_deref(),
            Some("method not found: tools/list"),
            "{outcome:?}"
        );
        assert!(
            !launch(Some(1_000), outcome.ok).healthy(),
            "a handshake with a failed tools/list must not be healthy"
        );
    }

    #[test]
    fn health_empty_tools_list_is_not_ok() {
        let replies = vec![
            discover_reply(),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "result": {"tools": []}
            }),
        ];
        let outcome = tools_list_outcome(&replies);
        assert!(!outcome.ok, "zero tools is not a healthy advertisement");
        assert_eq!(outcome.tool_count, 0);
        assert!(outcome.has_tools_array, "the exchange answered, empty");
        assert_eq!(outcome.error, None);
        assert!(!launch(Some(1_000), outcome.ok).healthy());
    }

    #[test]
    fn health_missing_tools_list_reply_is_not_ok() {
        let replies = vec![
            discover_reply(),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "result": {
                    "protocolVersion": "2025-06-18",
                    "serverInfo": {"name": "server", "version": "0.0.0"}
                }
            }),
        ];
        let outcome = tools_list_outcome(&replies);
        assert!(!outcome.ok, "{outcome:?}");
        assert_eq!(outcome.tool_count, 0);
        assert!(!outcome.has_tools_array, "{outcome:?}");
        assert_eq!(outcome.error, None);
    }

    #[test]
    fn health_tools_list_with_tools_is_ok() {
        let replies = vec![serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "result": {"tools": [{"name": "one"}, {"name": "two"}]}
        })];
        let outcome = tools_list_outcome(&replies);
        assert!(outcome.ok, "{outcome:?}");
        assert_eq!(outcome.tool_count, 2);
        assert!(outcome.has_tools_array);
        assert_eq!(outcome.error, None);
        assert!(launch(Some(1_000), outcome.ok).healthy());
    }

    #[test]
    fn health_tools_list_fallback_counts_a_tools_array_without_the_id() {
        // The counting the probe did before the verdict existed: a peer that
        // answers tools/list without echoing id 3 still proves its tools.
        let replies = vec![serde_json::json!({
            "jsonrpc": "2.0",
            "result": {"tools": [{"name": "one"}]}
        })];
        let outcome = tools_list_outcome(&replies);
        assert!(outcome.ok, "{outcome:?}");
        assert_eq!(outcome.tool_count, 1);
    }

    #[test]
    fn health_requires_started_initialized_and_tools_list() {
        assert!(launch(Some(1_000), true).healthy());
        assert!(
            !launch(Some(1_000), false).healthy(),
            "initialized alone is not healthy"
        );
        let mut not_started = launch(Some(1_000), true);
        not_started.started = false;
        assert!(!not_started.healthy());
        let mut not_initialized = launch(Some(1_000), true);
        not_initialized.initialized = false;
        assert!(!not_initialized.healthy());
    }

    #[test]
    fn health_snapshot_is_stale_only_when_the_config_is_newer() {
        assert!(!probe_snapshot_is_stale(1_000, 999));
        assert!(
            !probe_snapshot_is_stale(1_000, 1_000),
            "a config written at the snapshot instant still describes it"
        );
        assert!(probe_snapshot_is_stale(1_000, 1_001));
    }

    #[test]
    fn health_launch_is_stale_when_its_config_changed_after_the_probe() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        std::fs::write(&config, "{}").unwrap();
        let config_ms = system_time_ms(std::fs::metadata(&config).unwrap().modified().unwrap());

        let mut fresh = launch(Some(config_ms), true);
        fresh.path = config.display().to_string();
        assert!(!launch_is_stale(&fresh), "probed at the config write");
        assert!(!fresh.is_probe_stale(), "the method agrees with the helper");

        let mut stale = launch(Some(config_ms - 120_000), true);
        stale.path = config.display().to_string();
        assert!(
            launch_is_stale(&stale),
            "the config is newer than the snapshot"
        );
        assert!(stale.is_probe_stale(), "the method agrees with the helper");

        let mut undated = launch(None, true);
        undated.path = config.display().to_string();
        assert!(launch_is_stale(&undated), "no timestamp proves nothing");

        let mut missing = launch(Some(config_ms - 120_000), true);
        missing.path = dir.path().join("absent.json").display().to_string();
        assert!(
            !launch_is_stale(&missing),
            "an unreadable config is no evidence of a newer write"
        );
        assert!(!probe_is_stale(
            Some(config_ms - 120_000),
            &dir.path().join("absent.json")
        ));
    }

    #[test]
    fn health_host_launch_json_carries_tools_list_and_probe_time() {
        let mut row = launch(Some(1_735_689_600_000), true);
        row.detail = "answered".to_string();
        let value = serde_json::to_value(&row).unwrap();
        assert_eq!(value["tools_list_ok"], true, "{value}");
        assert_eq!(value["probed_at_ms"], 1_735_689_600_000_i64, "{value}");
    }
}
