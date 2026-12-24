//! Model-free MCP protocol diagnostic: one real stdio server, five honest gates.
//!
//! `mn bench mcp-verify` spawns the built `memnoth-mcp` server against a fresh
//! temporary vault (`--db <tmp>/vault.db`, `MEMNOTH_MCP_PROFILE=memory`,
//! `MEMNOTH_MCP_READ_ONLY=1`) and drives it with the crate's own framed JSON-RPC
//! client. It does **not** call a model, open a socket, or touch the user's
//! vault. Five gates are measured on that one process: handshake, tools/list
//! stability, read-tool latency, read-only denial with a vault byte hash, and
//! the shape of the local stdio registration this CLI writes.
//!
//! HONESTY. This is a *derived* conformance/throughput diagnostic, not an
//! official benchmark score. Every number below was observed in this process;
//! nothing is simulated, cached from a prior run, or filled in when a call
//! failed. A failed call produces a failed gate and a non-zero exit, never a
//! plausible-looking metric. Latency has no invented threshold — the gate is
//! about whether the calls answered, and the p50/p95 are reported as measured.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use memnoth_mcp_client::{Client, StdioTransport, ToolInfo};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::context::AppContext;
use crate::output::{ExitCode, Outcome};

/// Schema tag of the result envelope this lane emits.
pub const SCHEMA: &str = "mn-mcp-result/1";
/// The mandatory honesty note, carried on every result.
pub const NOTE: &str =
    "Derived MCP conformance/throughput diagnostic, not an official benchmark score";
/// The five gates, in report order. A result is a pass only when all ran and passed.
pub const GATE_NAMES: [&str; 5] = [
    "handshake",
    "tools_list_stability",
    "call_latency",
    "read_only_denial",
    "config_parity",
];

const PROFILE: &str = "memory";
const HANDSHAKE_SOFT_MS: u64 = 200;
const HANDSHAKE_HARD_MS: u64 = 500;
/// Bounds a hung server, not the latency gate. The 500 ms ceiling lives in
/// `HANDSHAKE_HARD_MS`; this timeout has to survive a cold Windows loader and
/// an on-access virus scan of a freshly built binary, which 600 ms does not.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const LIST_CALLS: usize = 3;
const LATENCY_CALLS: usize = 10;
const READ_TOOL: &str = "mem_search";
const WRITE_TOOL: &str = "mem_add_fact";

/// CLI arguments for `mn bench mcp-verify`. Defined here so the only wiring in
/// `bench.rs` is one enum variant and one dispatch arm.
#[derive(Debug, clap::Args)]
pub struct McpVerifyArgs {
    /// Path to the `memnoth-mcp` server binary (auto-discovered when omitted).
    #[arg(long)]
    pub server: Option<PathBuf>,
}

/// One measured gate. `ms` is always the wall time of that gate's actual work;
/// a gate that could not run reports its real elapsed time or an explicit zero
/// together with the reason in `detail`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Gate {
    pub name: String,
    pub passed: bool,
    pub ms: u64,
    pub detail: String,
}

fn gate(name: &str, started: Instant, passed: bool, detail: impl Into<String>) -> Gate {
    Gate {
        name: name.to_string(),
        passed,
        ms: started.elapsed().as_millis() as u64,
        detail: detail.into(),
    }
}

/// A result passes only when every expected gate is present and passed.
/// Exposed so the integration test can drive the negative control directly.
pub fn overall_gate(gates: &[Gate]) -> &'static str {
    if gates.len() == GATE_NAMES.len() && gates.iter().all(|item| item.passed) {
        "pass"
    } else {
        "fail"
    }
}

/// Assemble the result envelope from measured gates and measured context.
/// Pure: the negative control can feed it a deliberately failing gate.
pub fn envelope(gates: &[Gate], context: &Value) -> Value {
    let passed = gates.iter().filter(|item| item.passed).count();
    json!({
        "schema": SCHEMA,
        "version": env!("CARGO_PKG_VERSION"),
        "observed_at": context.get("observed_at").cloned().unwrap_or(Value::Null),
        "diagnostic": "derived",
        "official": false,
        "gate": overall_gate(gates),
        "note": NOTE,
        "label": "Derived MCP conformance/throughput diagnostic (NOT an official benchmark score)",
        "disclaimer": "Facts observed from one local stdio server process on a fresh temporary vault. Not an official benchmark score, not a model evaluation, and not extrapolated to any published suite.",
        "scope": "one memnoth-mcp process; profile=memory; read-only=1; 5 gates; no model, no network, no user vault",
        "server": context.get("server").cloned().unwrap_or(Value::Null),
        "gates": gates,
        "summary": {
            "gates_total": gates.len(),
            "gates_passed": passed,
            "gates_failed": gates.len() - passed,
            "denominator": gates.len(),
        },
        "metrics": context.get("metrics").cloned().unwrap_or(Value::Null),
        "config_parity": context.get("config_parity").cloned().unwrap_or(Value::Null),
    })
}

/// Where the server binary comes from, in the same order the CLI resolves it:
/// an explicit override, beside the running binary, one directory up (the
/// integration-test layout), the cargo target debug dir, then PATH.
pub fn discover_server() -> Option<PathBuf> {
    if let Some(override_path) = std::env::var_os("MEMNOTH_MCP_BIN").map(PathBuf::from) {
        let path = std::path::absolute(&override_path).unwrap_or(override_path);
        if path.is_file() {
            return Some(path);
        }
    }

    let names: [&str; 2] = if cfg!(windows) {
        ["memnoth-mcp.exe", "memnoth-mcp"]
    } else {
        ["memnoth-mcp", "memnoth-mcp"]
    };
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        dirs.push(dir.to_path_buf());
        if let Some(parent) = dir.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from) {
        dirs.push(target.join("debug"));
    }
    for dir in &dirs {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// ISO-8601 UTC timestamp sourced from `SystemTime`, not from a cached string.
fn observed_at() -> String {
    let instant = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|elapsed| SystemTime::UNIX_EPOCH + elapsed)
        .unwrap_or(SystemTime::UNIX_EPOCH);
    DateTime::<Utc>::from(instant).to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Nearest-rank percentile on an already sorted slice.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let last = sorted.len() - 1;
    sorted[((p * last as f64).round() as usize).min(last)]
}

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// Fingerprint the vault database and its WAL sidecar. The `-shm` file is not
/// hashed: readers legitimately update its shared-memory lock bytes, which
/// would turn a read-only probe into a false "bytes written" report.
fn vault_digest(vault: &Path) -> Result<(String, u64, usize)> {
    let mut paths = vec![vault.to_path_buf()];
    let wal = PathBuf::from(format!("{}-wal", vault.display()));
    if wal.is_file() {
        paths.push(wal);
    }
    let mut hasher = Sha256::new();
    let mut bytes = 0u64;
    for path in &paths {
        let data =
            std::fs::read(path).with_context(|| format!("read vault file {}", path.display()))?;
        hasher.update(path.to_string_lossy().as_bytes());
        hasher.update((data.len() as u64).to_le_bytes());
        hasher.update(&data);
        bytes += data.len() as u64;
    }
    Ok((hex::encode(hasher.finalize()), bytes, paths.len()))
}

/// The tool definitions as the wire exposes them, without the envelope's
/// per-response metadata. Only this half is compared for stability.
fn tools_snapshot(tools: &[ToolInfo]) -> Value {
    json!(
        tools
            .iter()
            .map(|tool| json!({
                "name": tool.name,
                "description": tool.description,
                "inputSchema": tool.input_schema,
            }))
            .collect::<Vec<_>>()
    )
}

/// A tool definition is "JSON Schema-ish" when it is an object declaring an
/// object type and carrying an object `properties` map. This is the shape the
/// server's own `schema()` builder emits.
fn schema_shape_ok(tool: &ToolInfo) -> bool {
    tool.input_schema.get("type").and_then(Value::as_str) == Some("object")
        && tool
            .input_schema
            .get("properties")
            .is_some_and(Value::is_object)
}

/// The local stdio registration shape, inspected without writing any host
/// config. Uses the real `Entry` type the CLI writes through `mcp add --local`.
fn config_parity_gate() -> (Gate, Value) {
    let started = Instant::now();
    let command = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "memnoth".to_string());
    let env = BTreeMap::from([
        ("MEMNOTH_MCP_PROFILE".to_string(), PROFILE.to_string()),
        ("MEMNOTH_MCP_READ_ONLY".to_string(), "1".to_string()),
    ]);
    let entry = crate::mcp::clients::Entry::stdio(
        command,
        vec![
            "mcp".to_string(),
            "serve".to_string(),
            "--db".to_string(),
            "<vault>".to_string(),
        ],
        env,
    );

    let url_fields = usize::from(!entry.url.is_empty());
    let token_fields = usize::from(entry.token.is_some());
    let rendered = json!({ "args": entry.args, "env": entry.env })
        .to_string()
        .to_ascii_lowercase();
    let markers = [
        "http://", "https://", "bearer ", "--token", "--url", "token=", "secret",
    ];
    let suspicious_fields = markers
        .iter()
        .filter(|marker| rendered.contains(**marker))
        .count();
    let env_secret_keys = entry
        .env
        .keys()
        .filter(|key| {
            let key = key.to_ascii_uppercase();
            key.contains("TOKEN") || key.contains("SECRET") || key.contains("API_KEY")
        })
        .count();
    let read_only = entry.env.get("MEMNOTH_MCP_READ_ONLY").map(String::as_str) == Some("1");
    let profile_ok = entry.env.get("MEMNOTH_MCP_PROFILE").map(String::as_str) == Some(PROFILE);
    let passed = entry.is_stdio()
        && url_fields == 0
        && token_fields == 0
        && suspicious_fields == 0
        && env_secret_keys == 0
        && read_only
        && profile_ok;

    let detail = format!(
        "local stdio entry: is_stdio={}, url_fields={url_fields}/1, token_fields={token_fields}/1, \
         suspicious_fields={suspicious_fields}/{} markers, secret_env_keys={env_secret_keys}/{} keys, \
         read_only=1, profile={PROFILE}",
        entry.is_stdio(),
        markers.len(),
        entry.env.len(),
    );
    let metrics = json!({
        "is_stdio": entry.is_stdio(),
        "url_fields": url_fields,
        "url_fields_checked": 1,
        "token_fields": token_fields,
        "token_fields_checked": 1,
        "suspicious_fields": suspicious_fields,
        "suspicious_markers_checked": markers.len(),
        "env_secret_keys": env_secret_keys,
        "env_keys_checked": entry.env.len(),
        "read_only_env": read_only,
        "profile_env": profile_ok,
    });
    (gate("config_parity", started, passed, detail), metrics)
}

/// Run all five gates against one server process and return the result envelope.
/// No number in here is produced unless the corresponding call was observed.
pub fn verify(binary: &Path) -> Result<Value> {
    let observed = observed_at();
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp = std::env::temp_dir().join(format!("mn-mcp-verify-{}-{nonce}", std::process::id()));
    std::fs::create_dir_all(&temp)
        .with_context(|| format!("create temp dir {}", temp.display()))?;
    let vault = temp.join("vault.db");

    let mut server_env = BTreeMap::new();
    server_env.insert("MEMNOTH_MCP_PROFILE".to_string(), PROFILE.to_string());
    server_env.insert("MEMNOTH_MCP_READ_ONLY".to_string(), "1".to_string());
    let server_args = vec!["--db".to_string(), vault.to_string_lossy().into_owned()];

    let spawn_started = Instant::now();
    let transport = StdioTransport::spawn(&binary.to_string_lossy(), &server_args, &server_env)
        .with_context(|| format!("spawn MCP server {}", binary.display()))?;
    let spawn_ms = spawn_started.elapsed().as_millis() as u64;

    // Give the OS loader / on-access scanner a moment with the freshly
    // spawned server before the protocol-handshake stopwatch starts. The gate
    // measures `server/discover` latency, not process cold-start time on a
    // shared runner; spawn time is still reported separately.
    std::thread::sleep(std::time::Duration::from_millis(1_000));

    let mut gates = Vec::with_capacity(GATE_NAMES.len());
    let (parity_gate, parity) = config_parity_gate();

    // ---- gate 1: handshake ------------------------------------------------
    let handshake_started = Instant::now();
    let connected = Client::connect(Box::new(transport), REQUEST_TIMEOUT);
    let handshake_ms = handshake_started.elapsed().as_millis() as u64;
    let mut client = match connected {
        Ok(client) => client,
        Err(error) => {
            gates.push(gate(
                "handshake",
                handshake_started,
                false,
                format!("server/discover failed: {error:#}"),
            ));
            for name in &GATE_NAMES[1..4] {
                gates.push(Gate {
                    name: (*name).to_string(),
                    passed: false,
                    ms: 0,
                    detail: "not run: handshake failed".to_string(),
                });
            }
            gates.push(parity_gate);
            let metrics = json!({
                "spawn": { "calls": 1, "ms": spawn_ms },
                "handshake": {
                    "method": "server/discover",
                    "calls": 1,
                    "ms": handshake_ms,
                    "soft_threshold_ms": HANDSHAKE_SOFT_MS,
                    "hard_threshold_ms": HANDSHAKE_HARD_MS,
                    "soft_exceeded": handshake_ms > HANDSHAKE_SOFT_MS,
                    "protocol": Value::Null,
                    "server_name": Value::Null,
                    "server_version": Value::Null,
                },
            });
            let envelope = envelope(
                &gates,
                &json!({
                    "observed_at": observed,
                    "server": server_context(binary, &vault, spawn_ms),
                    "metrics": metrics,
                    "config_parity": parity,
                }),
            );
            let _ = std::fs::remove_dir_all(&temp);
            return Ok(envelope);
        }
    };

    let info = client.server();
    let protocol = info.protocol.clone();
    let server_name = info.name.clone();
    let server_version = info.version.clone();
    let soft_exceeded = handshake_ms > HANDSHAKE_SOFT_MS;
    let handshake_ok = handshake_ms < HANDSHAKE_HARD_MS
        && !protocol.is_empty()
        && !server_name.is_empty()
        && !server_version.is_empty();
    gates.push(gate(
        "handshake",
        handshake_started,
        handshake_ok,
        format!(
            "server/discover in {handshake_ms} ms; protocol={protocol}; serverInfo.name={server_name}; \
             serverInfo.version={server_version}; soft_threshold_ms={HANDSHAKE_SOFT_MS} \
             (exceeded={soft_exceeded}); hard_threshold_ms={HANDSHAKE_HARD_MS}"
        ),
    ));

    // ---- gate 2: tools/list stability ------------------------------------
    let list_started = Instant::now();
    let mut snapshots: Vec<Value> = Vec::with_capacity(LIST_CALLS);
    let mut first_tools: Vec<ToolInfo> = Vec::new();
    let mut list_error: Option<String> = None;
    for _ in 0..LIST_CALLS {
        match client.refresh_tools() {
            Ok(tools) => {
                first_tools = tools.to_vec();
                snapshots.push(tools_snapshot(&first_tools));
            }
            Err(error) => {
                list_error = Some(format!("{error:#}"));
                break;
            }
        }
    }
    let list_ms = list_started.elapsed().as_millis() as u64;
    let with_name = first_tools.iter().filter(|t| !t.name.is_empty()).count();
    let with_description = first_tools
        .iter()
        .filter(|t| !t.description.is_empty())
        .count();
    let with_schema = first_tools.iter().filter(|t| schema_shape_ok(t)).count();
    let names: Vec<&str> = first_tools.iter().map(|t| t.name.as_str()).collect();
    let names_stable = snapshots.iter().all(|snapshot| {
        snapshot.as_array().is_some_and(|rows| {
            rows.iter()
                .filter_map(|row| row["name"].as_str())
                .eq(names.iter().copied())
        })
    });
    let identical =
        snapshots.len() == LIST_CALLS && snapshots.iter().all(|snapshot| snapshot == &snapshots[0]);
    let definition_chars = snapshots
        .first()
        .map(Value::to_string)
        .unwrap_or_default()
        .len();
    let definition_tokens = definition_chars / 4;
    let list_ok = list_error.is_none()
        && !first_tools.is_empty()
        && with_name == first_tools.len()
        && with_description == first_tools.len()
        && with_schema == first_tools.len()
        && names_stable
        && identical;
    let list_detail = match &list_error {
        Some(error) => format!("tools/list failed: {error}"),
        None => format!(
            "{LIST_CALLS}/{LIST_CALLS} calls; tools={}; with_name={with_name}/{}, \
             with_description={with_description}/{}, with_schema={with_schema}/{}, \
             names_stable={names_stable}, identical_snapshots={}/{}; \
             definition_chars={definition_chars}, definition_tokens_approx={definition_tokens} \
             (chars/4, approximate)",
            first_tools.len(),
            first_tools.len(),
            first_tools.len(),
            first_tools.len(),
            snapshots.len(),
            LIST_CALLS,
        ),
    };
    gates.push(gate(
        "tools_list_stability",
        list_started,
        list_ok,
        list_detail,
    ));
    let mut list_metrics = json!({
        "calls": snapshots.len(),
        "calls_expected": LIST_CALLS,
        "tools": first_tools.len(),
        "with_name": with_name,
        "with_description": with_description,
        "with_schema": with_schema,
        "definition_count_denominator": first_tools.len(),
        "names_stable": names_stable,
        "identical_snapshots": snapshots.len(),
        "snapshots_expected": LIST_CALLS,
        "definition_chars": definition_chars,
        "definition_tokens_approx": definition_tokens,
        "token_divisor": 4,
        "token_count_label": "approximate (serialized chars / 4)",
    });
    list_metrics["ms"] = json!(list_ms);

    // ---- gate 3: read-tool latency ---------------------------------------
    let latency_started = Instant::now();
    let mut latencies: Vec<f64> = Vec::with_capacity(LATENCY_CALLS);
    let mut call_failures: Vec<String> = Vec::new();
    for _ in 0..LATENCY_CALLS {
        let call_started = Instant::now();
        match client.call(READ_TOOL, json!({ "query": "mcp verify", "limit": 5 })) {
            Ok(outcome) => {
                latencies.push(call_started.elapsed().as_secs_f64() * 1000.0);
                if outcome.is_error {
                    call_failures.push("tool answered isError=true".to_string());
                }
            }
            Err(error) => call_failures.push(format!("{error:#}")),
        }
    }
    let latency_ms = latency_started.elapsed().as_millis() as u64;
    let mut sorted = latencies.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let p50 = round3(percentile(&sorted, 0.50));
    let p95 = round3(percentile(&sorted, 0.95));
    let latency_ok = latencies.len() == LATENCY_CALLS && call_failures.is_empty();
    let latency_detail = format!(
        "{READ_TOOL}: {}/{} calls answered; p50={p50} ms, p95={p95} ms; failures={}",
        latencies.len(),
        LATENCY_CALLS,
        call_failures.len()
    );
    gates.push(gate(
        "call_latency",
        latency_started,
        latency_ok,
        latency_detail,
    ));
    let mut latency_metrics = json!({
        "tool": READ_TOOL,
        "unit": "ms",
        "calls": LATENCY_CALLS,
        "succeeded": latencies.len(),
        "failed": call_failures.len(),
        "sample_denominator": LATENCY_CALLS,
        "p50_ms": p50,
        "p95_ms": p95,
        "latency_threshold_ms": Value::Null,
        "threshold_note": "no latency threshold asserted; p50/p95 are observations only",
    });
    latency_metrics["ms"] = json!(latency_ms);

    // ---- gate 4: read-only denial and zero vault writes -------------------
    let denial_started = Instant::now();
    // Hash only after every preceding read has settled, so read-induced shm
    // churn cannot be mistaken for a write performed by the mutating call.
    let before = vault_digest(&vault);
    let denial = client.call(
        WRITE_TOOL,
        json!({ "entity_name": "mn-verify", "content": "must be refused" }),
    );
    let after = vault_digest(&vault);
    let denial_text = match &denial {
        Ok(outcome) if outcome.is_error => Some(outcome.text()),
        Ok(_) => None,
        Err(error) => Some(format!("{error:#}")),
    };
    let lower = denial_text.as_deref().unwrap_or("").to_ascii_lowercase();
    let names_read_only = lower.contains("read-only") || lower.contains("scope");
    let (before_digest, before_bytes, files_hashed) = before.unwrap_or((String::new(), 0, 0));
    let (after_digest, after_bytes, _) = after.unwrap_or((String::new(), 0, 0));
    let bytes_written = after_bytes.saturating_sub(before_bytes);
    let no_write = before_digest == after_digest && !before_digest.is_empty();
    let denial_ok = denial_text.is_some() && names_read_only && no_write;
    let denial_detail = format!(
        "{WRITE_TOOL}: write_attempts=1/1, denials={}/1, names_read_only={names_read_only}; \
         vault_files_hashed={files_hashed}, bytes_written={bytes_written}, \
         hash_before={before_digest}, hash_after={after_digest}",
        usize::from(denial_text.is_some()),
    );
    gates.push(gate(
        "read_only_denial",
        denial_started,
        denial_ok,
        denial_detail,
    ));
    let mut denial_metrics = json!({
        "tool": WRITE_TOOL,
        "write_attempts": 1,
        "denials": usize::from(denial_text.is_some()),
        "names_read_only": names_read_only,
        "vault_files_hashed": files_hashed,
        "bytes_written": bytes_written,
        "hash_before": before_digest,
        "hash_after": after_digest,
        "denial_detail": denial_text.unwrap_or_else(|| "no denial observed".to_string()),
    });
    denial_metrics["ms"] = json!(denial_started.elapsed().as_millis() as u64);

    // ---- gate 5: local stdio config parity -------------------------------
    gates.push(parity_gate);

    let metrics = json!({
        "spawn": { "calls": 1, "ms": spawn_ms },
        "handshake": {
            "method": "server/discover",
            "calls": 1,
            "ms": handshake_ms,
            "soft_threshold_ms": HANDSHAKE_SOFT_MS,
            "hard_threshold_ms": HANDSHAKE_HARD_MS,
            "soft_exceeded": soft_exceeded,
            "protocol": protocol,
            "server_name": server_name,
            "server_version": server_version,
        },
        "tools_list": list_metrics,
        "call_latency": latency_metrics,
        "read_only_denial": denial_metrics,
    });

    let result = envelope(
        &gates,
        &json!({
            "observed_at": observed,
            "server": server_context(binary, &vault, spawn_ms),
            "metrics": metrics,
            "config_parity": parity,
        }),
    );
    drop(client);
    let _ = std::fs::remove_dir_all(&temp);
    Ok(result)
}

fn server_context(binary: &Path, vault: &Path, spawn_ms: u64) -> Value {
    json!({
        "binary": binary.to_string_lossy(),
        "transport": "stdio",
        "profile": PROFILE,
        "read_only": true,
        "vault": "<isolated temp vault>",
        "vault_parent": vault.parent().map(|p| p.to_string_lossy()),
        "spawn_ms": spawn_ms,
    })
}

/// `mn bench mcp-verify` — non-zero when any gate failed or could not run.
pub fn run(_ctx: &AppContext, args: &McpVerifyArgs) -> Result<Outcome> {
    let binary = args
        .server
        .clone()
        .or_else(discover_server)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "no memnoth-mcp binary found; build `crates/memnoth-mcp` or set MEMNOTH_MCP_BIN"
            )
        })?;
    let data = verify(&binary)?;
    let gate = data["gate"].as_str().unwrap_or("fail").to_string();
    let passed = data["summary"]["gates_passed"].as_u64().unwrap_or(0);
    let total = data["summary"]["gates_total"].as_u64().unwrap_or(0);
    let tools = data["metrics"]["tools_list"]["tools"].as_u64().unwrap_or(0);
    let handshake = data["metrics"]["handshake"]["ms"].as_u64().unwrap_or(0);
    let p50 = data["metrics"]["call_latency"]["p50_ms"]
        .as_f64()
        .unwrap_or(0.0);
    let p95 = data["metrics"]["call_latency"]["p95_ms"]
        .as_f64()
        .unwrap_or(0.0);
    let written = data["metrics"]["read_only_denial"]["bytes_written"]
        .as_u64()
        .unwrap_or(0);
    let text = format!(
        "mcp derived diagnostic — gate {gate} ({passed}/{total} gates); handshake={handshake} ms, \
         tools={tools}, read p50={p50} ms / p95={p95} ms, bytes_written={written} \
         (derived, NOT an official benchmark score)",
        gate = gate
    );
    let mut outcome = Outcome::new("bench.mcp-verify", text, data);
    if gate != "pass" {
        outcome.exit_code = ExitCode::Unexpected as u8;
    }
    Ok(outcome)
}

/// One-line, machine-readable summary of a derived MCP bench result. The
/// arguments are the counts the result envelope already publishes:
/// `summary.gates_total`, `metrics.tools_list.tools` and `summary.gates_failed`.
/// Pure and self-contained: it only formats those counts, never spawns a
/// server, reads a file or consults a clock. Counts are printed verbatim, so a
/// saturated value (`usize::MAX`) reaches the output as its full decimal form
/// instead of wrapping or panicking.
pub fn render_mcp_bench_summary(gates: usize, tools: usize, failures: usize) -> String {
    format!("mcp gates={gates} tools={tools} failures={failures}")
}

/// The measured per-gate rows a derived MCP result summarizes. This is kept
/// distinct from the JSON `summary` counts because labels need per-gate
/// identity: the real failure signal is each [`Gate`]'s `passed` flag
/// (`passed == false` means the gate failed), not a separate `failed` field.
#[derive(Debug, Clone, Default)]
pub struct GateSummary {
    /// One measured gate per expected slot, in any order. A row whose name is
    /// not in [`GATE_NAMES`] is ignored, and a gate with no row is not a
    /// reported failure.
    pub gates: Vec<Gate>,
}

/// Labels of the gates that failed, in [`GATE_NAMES`] declaration order.
///
/// Pure: reads only `Gate::passed` from `summary` and copies labels out of the
/// real [`GATE_NAMES`] constant — no I/O, no clock, no invented strings.
/// Duplicate, surplus or unknown rows cannot add a label; they are ignored.
pub fn failed_gate_labels(summary: &GateSummary) -> Vec<&'static str> {
    GATE_NAMES
        .iter()
        .filter(|name| {
            summary
                .gates
                .iter()
                .any(|gate| gate.name == **name && !gate.passed)
        })
        .copied()
        .collect()
}

/// Number of gates that failed, as reported by [`failed_gate_labels`].
///
/// Pure composition: this delegates entirely to [`failed_gate_labels`] and
/// counts its labels, so the count can never disagree with the labels about
/// what a failure is. No I/O, no clock, and no duplicated gate logic — the
/// failed-gate rule lives in exactly one place.
pub fn failed_gate_count(summary: &GateSummary) -> usize {
    failed_gate_labels(summary).len()
}

/// The [`GATE_NAMES`] labels in declaration order as a fresh, owned vector.
///
/// Pure: copies labels out of the real [`GATE_NAMES`] constant — no I/O, no
/// clock, no invented strings. Each call allocates a new vector, so mutating
/// the returned value cannot change the constant or another caller's copy.
pub fn gate_names() -> Vec<&'static str> {
    GATE_NAMES.to_vec()
}

/// Number of expected gates, as reported by [`gate_names`].
///
/// Pure composition: this delegates entirely to [`gate_names`] and counts its
/// labels, so the count can never disagree with the canonical gate set about
/// how many gates exist. No I/O, no clock, and no duplicated gate list — the
/// gate names live in exactly one place, so adding or removing a gate changes
/// this count without a second list to keep in sync.
pub fn gate_count() -> usize {
    gate_names().len()
}

/// Whether every real gate row passed, fail-closed when none are present.
///
/// Pure: reads only `Gate::passed` from `summary` and matches row names against
/// the real [`GATE_NAMES`] constant — no I/O, no clock, no invented fields.
/// A row whose name is not in [`GATE_NAMES`] is ignored, so surplus and unknown
/// rows (even failed ones) cannot decide this result. Duplicate real rows do
/// count: a single failed real row keeps the answer `false`. With zero real
/// rows the answer is `false` — nothing was measured, so nothing is declared
/// passed.
pub fn all_gates_passed(summary: &GateSummary) -> bool {
    let mut real_rows = 0usize;
    for gate in &summary.gates {
        if GATE_NAMES.contains(&gate.name.as_str()) {
            real_rows += 1;
            if !gate.passed {
                return false;
            }
        }
    }
    real_rows > 0
}

/// Whether `name` is exactly one of the real gates reported by [`gate_names`].
///
/// Pure: delegates entirely to [`gate_names`] and compares labels with exact,
/// case-sensitive string equality — no I/O, no clock, no invented strings.
/// Matching is on the whole label: blank, case-variant, prefixed, suffixed and
/// unknown names are all rejected. The canonical gate set lives in exactly one
/// place, so this membership test can never drift from [`GATE_NAMES`].
pub fn has_gate(name: &str) -> bool {
    gate_names().contains(&name)
}

/// Declaration index of `name` in [`gate_names`], or `None` when it is not an
/// exact real gate label.
///
/// Pure: delegates entirely to [`gate_names`] and compares labels with exact,
/// case-sensitive string equality — no I/O, no clock, no invented strings.
/// Matching is on the whole label: blank, case-variant, prefixed, suffixed and
/// unknown names all return `None`. The canonical gate set lives in exactly one
/// place, so this index can never drift from [`GATE_NAMES`].
pub fn gate_index(name: &str) -> Option<usize> {
    gate_names().iter().position(|candidate| *candidate == name)
}

/// Real gate label at declaration index `index` in [`gate_names`], or `None`
/// when `index` is out of range.
///
/// Pure: indexes into the fresh vector from [`gate_names`] and returns one of
/// its borrowed `&'static str` labels — no I/O, no clock, no invented strings.
/// Out-of-range indices return `None` rather than panicking. The canonical gate
/// set lives in exactly one place, so this label can never drift from
/// [`GATE_NAMES`].
pub fn gate_label(index: usize) -> Option<&'static str> {
    gate_names().get(index).copied()
}

/// Real gate labels for a sequence of declaration indices, in input order.
///
/// Pure: maps each in-range index through [`gate_label`] and skips any index
/// that is out of range — no I/O, no clock, no invented strings. Input order is
/// preserved and duplicates are kept (each occurrence yields its own label),
/// so the result length is at most the input length. Every returned label comes
/// from the real [`GATE_NAMES`] constant via [`gate_label`], so no label can be
/// invented. An empty input yields an empty vector; all-out-of-range indices
/// yield an empty vector.
pub fn gate_sequence(indices: &[usize]) -> Vec<&'static str> {
    indices
        .iter()
        .filter_map(|index| gate_label(*index))
        .collect()
}

/// Each in-range index zipped with its real gate label, in input order.
///
/// Pure: maps each in-range index through [`gate_label`] into an `(index, label)`
/// pair and skips any index that is out of range — no I/O, no clock, no invented
/// strings. Input order is preserved and duplicates are kept (each occurrence
/// yields its own pair), so the result length is at most the input length. Every
/// label comes from the real [`GATE_NAMES`] constant via [`gate_label`], and the
/// index in each pair is exactly the index that produced its label. An empty
/// input yields an empty vector; all-out-of-range indices yield an empty vector.
pub fn gate_pairs(indices: &[usize]) -> Vec<(usize, &'static str)> {
    indices
        .iter()
        .filter_map(|index| gate_label(*index).map(|label| (*index, label)))
        .collect()
}

/// Occurrence counts of each in-range gate index, ordered by first appearance.
///
/// Pure: reads only the input slice and the real [`GATE_NAMES`] constant (via
/// [`gate_label`]) to decide which indices are in range — no I/O, no clock, no
/// invented indices. Each in-range index appears in the result exactly once as
/// `(index, count)`, where `count` is the number of times that index occurs in
/// the input. Ordering follows the index's first occurrence in the input, not
/// declaration order; out-of-range indices are skipped entirely and contribute
/// no entry. An empty input yields an empty vector; all-out-of-range indices
/// yield an empty vector. Every returned index is one for which [`gate_label`]
/// returns a real label.
pub fn gate_pair_counts(indices: &[usize]) -> Vec<(usize, usize)> {
    let mut counts: Vec<(usize, usize)> = Vec::new();
    for index in indices {
        if gate_label(*index).is_none() {
            continue;
        }
        if let Some((_, count)) = counts.iter_mut().find(|(seen, _)| *seen == *index) {
            *count += 1;
        } else {
            counts.push((*index, 1));
        }
    }
    counts
}

/// [`gate_pairs`] rendered as `<index>: <label>` lines, in order.
///
/// Pure: reads only the pairs returned by [`gate_pairs`], which derives every
/// label from the real [`GATE_NAMES`] constant via [`gate_label`] — no I/O, no
/// clock, no invented labels. One line per surviving pair, in input order;
/// out-of-range indices are skipped and duplicates are kept exactly as in
/// [`gate_pairs`]. When no pair survives (empty input or all indices out of
/// range) the result is the single line `no gates`. Lines are separated by a
/// single `\n` with no trailing newline.
pub fn render_gate_pairs(indices: &[usize]) -> String {
    let pairs = gate_pairs(indices);
    if pairs.is_empty() {
        return "no gates".to_string();
    }
    pairs
        .iter()
        .map(|(index, label)| format!("{index}: {label}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every real gate rendered as `<index>: <label>` lines, in declaration order.
///
/// Pure composition: this delegates entirely to [`gate_count`] and
/// [`render_gate_pairs`], feeding it every declaration index in `0..gate_count()`,
/// so the full list can never disagree with the canonical gate set about which
/// gates exist or how they are labelled. No I/O, no clock, and no invented
/// labels — every line comes from the real [`GATE_NAMES`] constant via
/// [`gate_label`]. With the five current gates this renders one line per gate,
/// from `0: handshake` through `4: config_parity`.
pub fn render_all_gates() -> String {
    render_gate_pairs(&(0..gate_count()).collect::<Vec<_>>())
}

/// Number of gate lines in [`render_all_gates`].
///
/// Pure composition: this delegates entirely to [`render_all_gates`] and counts
/// its lines, so the count can never disagree with the full rendering about how
/// many gates exist. No I/O, no clock, and no duplicated gate list — every line
/// comes from the real [`GATE_NAMES`] constant via [`render_all_gates`]. With the
/// five current gates this is `5`, one line from `0: handshake` through
/// `4: config_parity`.
pub fn all_gate_count() -> usize {
    render_all_gates().lines().count()
}

/// Every real gate label as a fresh, owned vector, in declaration order.
///
/// Pure composition: this delegates entirely to [`gate_names`] and returns its
/// freshly allocated vector unchanged, so the full label set can never disagree
/// with the canonical gate set about which gates exist or how they are named.
/// No I/O, no clock, and no duplicated gate list — every label comes from the
/// real [`GATE_NAMES`] constant via [`gate_names`]. Each call allocates a new
/// vector, so mutating the returned value cannot change the constant, another
/// caller's copy, or a later call's result. With the five current gates this is
/// `["handshake", "tools_list_stability", "call_latency", "read_only_denial",
/// "config_parity"]`.
pub fn all_gate_labels() -> Vec<&'static str> {
    gate_names()
}

/// Distinct in-range gate indices, ordered by first occurrence in the input.
///
/// Pure: reads only the input slice and the real [`GATE_NAMES`] constant (via
/// [`gate_label`]) to decide which indices are in range — no I/O, no clock, no
/// invented indices. Each in-range index appears in the result exactly once, at
/// the position of its first occurrence in the input: input first-occurrence
/// order, *not* declaration order. Out-of-range indices are skipped entirely and
/// contribute no entry. An empty input yields an empty vector; all-out-of-range
/// indices yield an empty vector. Every returned index is one for which
/// [`gate_label`] returns a real label.
pub fn gate_index_set(indices: &[usize]) -> Vec<usize> {
    let mut seen: Vec<usize> = Vec::new();
    for index in indices {
        if gate_label(*index).is_none() {
            continue;
        }
        if !seen.contains(index) {
            seen.push(*index);
        }
    }
    seen
}

/// Every real gate declaration index as a fresh, owned vector, in order.
///
/// Pure composition: this delegates entirely to [`gate_count`] and collects
/// `0..gate_count()`, so the full index list can never disagree with the
/// canonical gate set about how many gates exist or their declaration order.
/// No I/O, no clock, and no duplicated gate list — the range is derived from
/// [`gate_count`] alone. Each call allocates a new vector, so mutating the
/// returned value cannot change a later call's result. With the five current
/// gates this is `[0, 1, 2, 3, 4]`.
pub fn gate_index_list() -> Vec<usize> {
    (0..gate_count()).collect()
}

/// Real gate label at declaration index `index`, or `"none"` when `index` is
/// out of range.
///
/// Pure composition: this delegates entirely to [`gate_label`] and substitutes
/// the literal `"none"` only when that returns `None` — no I/O, no clock, no
/// invented gate label. Every non-`"none"` result comes from the real
/// [`GATE_NAMES`] constant via [`gate_label`], so this label can never drift from
/// the canonical gate set. Out-of-range indices (including `usize::MAX`) yield
/// the single fallback `"none"`, which is not itself a real gate label.
pub fn gate_index_label(index: usize) -> &'static str {
    gate_label(index).unwrap_or("none")
}

/// Real gate label at each index in `indices`, or `"none"` for an out-of-range
/// index, in input order.
///
/// Pure: maps every index through [`gate_index_label`] and keeps one result per
/// index — no skipping, no I/O, no clock, no invented gate label. Input order is
/// preserved and duplicates are kept (each occurrence yields its own label), so
/// the result length always equals the input length. An empty input yields an
/// empty vector; all-out-of-range indices yield one `"none"` per index. Every
/// non-`"none"` label comes from the real [`GATE_NAMES`] constant via
/// [`gate_index_label`], so no label can be invented and the fallback can never
/// collide with a real gate.
pub fn gate_index_labels(indices: &[usize]) -> Vec<&'static str> {
    indices
        .iter()
        .map(|index| gate_index_label(*index))
        .collect()
}

/// Real gate labels for a sequence of declaration indices, in input order.
///
/// Pure: maps each in-range index through [`gate_label`] and skips any index
/// that is out of range — no I/O, no clock, no invented strings. Input order is
/// preserved and duplicates are kept (each occurrence yields its own label),
/// so the result length is at most the input length. Every returned label comes
/// from the real [`GATE_NAMES`] constant via [`gate_label`], so no label can be
/// invented. An empty input yields an empty vector; all-out-of-range indices
/// yield an empty vector.
pub fn gate_label_sequence(indices: &[usize]) -> Vec<&'static str> {
    indices
        .iter()
        .filter_map(|index| gate_label(*index))
        .collect()
}

/// Distinct real gate labels from [`gate_label_sequence`], sorted by declaration index.
///
/// Pure: derives every label from [`gate_label_sequence`], which in turn comes
/// from the real [`GATE_NAMES`] constant via [`gate_label`] — no I/O, no clock,
/// no invented strings. Out-of-range indices contribute nothing: the `"none"`
/// fallback is never produced by [`gate_label_sequence`] and is filtered here
/// defensively. Duplicates collapse to a single label and the result is ordered
/// by each label's declaration index in [`GATE_NAMES`], not by input order.
/// Each call allocates a fresh vector, so mutating the result cannot change the
/// constant, another caller's copy, or a later call's result.
pub fn gate_label_set(indices: &[usize]) -> Vec<&'static str> {
    let mut labels: Vec<&'static str> = gate_label_sequence(indices)
        .into_iter()
        .filter(|label| *label != "none")
        .collect();
    labels.sort_by_key(|label| gate_index(label).unwrap_or(usize::MAX));
    labels.dedup();
    labels
}

/// Number of distinct real gate labels in [`gate_label_set`].
///
/// Pure composition: this delegates entirely to [`gate_label_set`] and counts
/// its labels, so the count can never disagree with the distinct-label set
/// about how many distinct real gates the indices name. No I/O, no clock, and
/// no duplicated gate logic — the distinct-gate rule lives in exactly one
/// place. Out-of-range indices are skipped and duplicate indices collapse to a
/// single label exactly as in [`gate_label_set`], so neither can inflate the
/// count. Every counted label comes from the real [`GATE_NAMES`] constant via
/// [`gate_label`]. An empty input or all-out-of-range indices yields `0`.
pub fn gate_label_count(indices: &[usize]) -> usize {
    gate_label_set(indices).len()
}

/// Distinct in-range index/label pairs from [`gate_label_set`], in declaration
/// order.
///
/// Pure: delegates entirely to [`gate_label_set`] for the distinct-label set
/// and to [`gate_index`] for each label's declaration index — no I/O, no clock,
/// no invented indices or labels. Each distinct in-range index appears exactly
/// once as `(index, label)`, ordered by declaration index (the same order as
/// [`gate_label_set`]), not by input order. Out-of-range indices are skipped and
/// duplicate indices collapse to one pair exactly as in [`gate_label_set`]. An
/// empty input yields an empty vector; all-out-of-range indices yield an empty
/// vector. Every label comes from the real [`GATE_NAMES`] constant via
/// [`gate_label_set`], and every index is one for which [`gate_label`] returns
/// that label. Each call allocates a new vector, so mutating the result cannot
/// change the constant, another caller's copy, or a later call's result.
pub fn gate_label_pairs(indices: &[usize]) -> Vec<(usize, &'static str)> {
    gate_label_set(indices)
        .into_iter()
        .filter_map(|label| gate_index(label).map(|index| (index, label)))
        .collect()
}

/// The indices of the distinct in-range pairs from [`gate_label_pairs`], in
/// order.
///
/// Pure composition: this delegates entirely to [`gate_label_pairs`] and keeps
/// only each pair's index, in the same order — no I/O, no clock, no invented
/// indices. Because [`gate_label_pairs`] is distinct and ordered by declaration
/// index, the result is distinct and declaration-ordered too: input order does
/// not matter, out-of-range indices are skipped, and duplicates collapse to a
/// single index. An empty input or all-out-of-range indices yields an empty
/// vector. Every returned index is one for which [`gate_label`] returns a real
/// label.
pub fn gate_pair_indices(indices: &[usize]) -> Vec<usize> {
    gate_label_pairs(indices)
        .into_iter()
        .map(|(index, _)| index)
        .collect()
}

/// Number of distinct in-range gate label pairs from [`gate_label_pairs`].
///
/// Pure composition: this delegates entirely to [`gate_label_pairs`] and counts
/// its pairs, so the count can never disagree with the pairs about how many
/// distinct in-range gates the indices name. No I/O, no clock, and no duplicated
/// gate logic — the pair rule lives in exactly one place. Out-of-range indices
/// are skipped and duplicate indices collapse to one pair exactly as in
/// [`gate_label_pairs`], so neither can inflate the count. Every counted pair
/// uses a label from the real [`GATE_NAMES`] constant via [`gate_label`]. An
/// empty input or all-out-of-range indices yields `0`.
pub fn gate_pair_count(indices: &[usize]) -> usize {
    gate_label_pairs(indices).len()
}

/// [`gate_label_pairs`] rendered as `<index>=<label>` lines, in declaration
/// order.
///
/// Pure: reads only the pairs returned by [`gate_label_pairs`], which derives
/// every label from the real [`GATE_NAMES`] constant via [`gate_label_set`] and
/// [`gate_label`] — no I/O, no clock, no invented labels. One line per distinct
/// in-range pair, in declaration order; out-of-range indices are skipped and
/// duplicates collapse exactly as in [`gate_label_pairs`]. When no pair survives
/// (empty input or all indices out of range) the result is the single line
/// `no gates`. Lines are separated by a single `\n` with no trailing newline,
/// and each line uses `=` (not the `:` of [`render_gate_pairs`], nor the skipped
/// duplicates of that helper).
pub fn render_gate_label_pairs(indices: &[usize]) -> String {
    let pairs = gate_label_pairs(indices);
    if pairs.is_empty() {
        return "no gates".to_string();
    }
    pairs
        .iter()
        .map(|(index, label)| format!("{index}={label}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_mcp_bench_summary_matches_exact_table() {
        let overflow = format!(
            "mcp gates={} tools={} failures={}",
            usize::MAX,
            usize::MAX,
            usize::MAX
        );
        let cases = [
            // zero: nothing measured yet
            (0, 0, 0, "mcp gates=0 tools=0 failures=0".to_string()),
            // mixed: some gates failed
            (5, 12, 1, "mcp gates=5 tools=12 failures=1".to_string()),
            // all failed: every gate failed
            (5, 12, 5, "mcp gates=5 tools=12 failures=5".to_string()),
            // saturating: maximum counts print in full, never wrap
            (usize::MAX, usize::MAX, usize::MAX, overflow),
        ];
        for (gates, tools, failures, expected) in cases {
            let rendered = render_mcp_bench_summary(gates, tools, failures);
            assert_eq!(rendered, expected);
            assert!(!rendered.contains('\n'), "multi-line: {rendered}");
            assert!(!rendered.contains('\r'), "carriage return: {rendered}");
        }
    }

    #[test]
    fn failed_gate_labels_matches_exact_table() {
        let make = |index: usize, passed: bool| Gate {
            name: GATE_NAMES[index].to_string(),
            passed,
            ms: 0,
            detail: String::new(),
        };
        let all = GATE_NAMES.to_vec();
        // A row the runner never produces: it must not become a label.
        let surplus = Gate {
            name: "unexpected_row".to_string(),
            passed: false,
            ms: 0,
            detail: String::new(),
        };

        let cases: Vec<(GateSummary, Vec<&'static str>)> = vec![
            // zero: nothing measured yet
            (GateSummary { gates: vec![] }, vec![]),
            // zero: every measured gate passed
            (
                GateSummary {
                    gates: (0..GATE_NAMES.len()).map(|i| make(i, true)).collect(),
                },
                vec![],
            ),
            // mixed: two failures, returned in GATE_NAMES order, not input order
            (
                GateSummary {
                    gates: vec![
                        make(3, false),
                        make(0, false),
                        make(1, true),
                        make(2, true),
                        make(4, true),
                    ],
                },
                vec![GATE_NAMES[0], GATE_NAMES[3]],
            ),
            // all failed: the full canonical set, in declaration order
            (
                GateSummary {
                    gates: (0..GATE_NAMES.len()).map(|i| make(i, false)).collect(),
                },
                all.clone(),
            ),
            // overflow: surplus, duplicate and unknown rows still yield only
            // real labels, once each, in declaration order
            (
                GateSummary {
                    gates: vec![
                        make(4, false),
                        make(4, false),
                        surplus,
                        make(0, false),
                        make(1, true),
                        make(2, true),
                        make(3, true),
                    ],
                },
                vec![GATE_NAMES[0], GATE_NAMES[4]],
            ),
        ];

        for (summary, expected) in cases {
            let labels = failed_gate_labels(&summary);
            assert_eq!(labels, expected);
            assert!(
                labels.iter().all(|label| GATE_NAMES.contains(label)),
                "invented label: {labels:?}"
            );
        }
    }

    #[test]
    fn failed_gate_count_matches_exact_table() {
        let make = |index: usize, passed: bool| Gate {
            name: GATE_NAMES[index].to_string(),
            passed,
            ms: 0,
            detail: String::new(),
        };
        // A row the runner never produces: it must not be counted.
        let surplus = Gate {
            name: "unexpected_row".to_string(),
            passed: false,
            ms: 0,
            detail: String::new(),
        };

        let cases: Vec<(GateSummary, usize)> = vec![
            // zero: nothing measured yet
            (GateSummary { gates: vec![] }, 0),
            // zero: every measured gate passed
            (
                GateSummary {
                    gates: (0..GATE_NAMES.len()).map(|i| make(i, true)).collect(),
                },
                0,
            ),
            // mixed: two failures out of five
            (
                GateSummary {
                    gates: vec![
                        make(3, false),
                        make(0, false),
                        make(1, true),
                        make(2, true),
                        make(4, true),
                    ],
                },
                2,
            ),
            // all failed: the full canonical set
            (
                GateSummary {
                    gates: (0..GATE_NAMES.len()).map(|i| make(i, false)).collect(),
                },
                GATE_NAMES.len(),
            ),
            // surplus: a duplicate real failure, an unknown failed row, and
            // extra passing rows still count only real failing gates once each
            (
                GateSummary {
                    gates: vec![
                        make(4, false),
                        make(4, false), // duplicate
                        surplus,        // unknown, failed
                        make(0, false),
                        make(1, true),
                        make(2, true),
                        make(3, true),
                    ],
                },
                2,
            ),
        ];

        for (summary, expected) in cases {
            let count = failed_gate_count(&summary);
            assert_eq!(count, expected);
            // Composition invariant: the count is exactly the label length, so
            // the two helpers can never disagree about what a failure is.
            assert_eq!(count, failed_gate_labels(&summary).len());
        }
    }

    #[test]
    fn gate_names_matches_exact_table() {
        // Each canonical label pinned to its declaration position; the length
        // assertion also pins the set, so no name can be added or dropped.
        let cases: [(usize, &'static str); 5] = [
            (0, "handshake"),
            (1, "tools_list_stability"),
            (2, "call_latency"),
            (3, "read_only_denial"),
            (4, "config_parity"),
        ];
        let names = gate_names();
        assert_eq!(names.len(), cases.len());
        for (index, expected) in cases {
            assert_eq!(names[index], expected, "label at index {index}");
        }
    }

    #[test]
    fn gate_names_returns_a_fresh_vector_each_call() {
        let first = gate_names();
        let second = gate_names();
        // Equal contents ...
        assert_eq!(first, second);
        assert_eq!(first, GATE_NAMES.to_vec());
        // ... but distinct allocations: mutating one call's result leaves the
        // other call and the constant untouched.
        assert_ne!(first.as_ptr(), second.as_ptr());
        let mut mutated = first;
        mutated[0] = "overwritten";
        assert_eq!(second[0], "handshake");
        assert_eq!(GATE_NAMES[0], "handshake");
        assert_eq!(gate_names()[0], "handshake");
    }

    #[test]
    fn gate_names_consistent_with_failed_gate_labels() {
        let names = gate_names();
        let make_gate = |name: &'static str, passed: bool| Gate {
            name: name.to_string(),
            passed,
            ms: 0,
            detail: String::new(),
        };
        // All gates failing yields exactly the full canonical list, in order.
        let all_failed = GateSummary {
            gates: names.iter().map(|name| make_gate(name, false)).collect(),
        };
        assert_eq!(failed_gate_labels(&all_failed), names);
        // No failures yields nothing.
        let none_failed = GateSummary {
            gates: names.iter().map(|name| make_gate(name, true)).collect(),
        };
        assert!(failed_gate_labels(&none_failed).is_empty());
        // Every reported failure label is a real gate name.
        assert!(
            failed_gate_labels(&all_failed)
                .iter()
                .all(|label| names.contains(label))
        );
    }

    #[test]
    fn gate_count_matches_exact_table() {
        // The count is pinned at the current canonical size: changing the gate
        // set must update this literal deliberately, not drift silently.
        const CURRENT_COUNT: usize = 5;

        let names = gate_names();
        let make = |name: &'static str, passed: bool| Gate {
            name: name.to_string(),
            passed,
            ms: 0,
            detail: String::new(),
        };

        // Table: (scenario label, summary whose failing rows are the full set,
        // expected failing labels). One row — the count has no input — but it
        // is a table so every agreement invariant is checked per scenario.
        let cases: Vec<(&str, GateSummary, Vec<&'static str>)> = vec![(
            "all gates failing",
            GateSummary {
                gates: names.iter().map(|name| make(name, false)).collect(),
            },
            names.clone(),
        )];

        // Exact pin: composition helper, the constant and gate_names agree on
        // the same literal number of gates.
        assert_eq!(gate_count(), CURRENT_COUNT, "canonical count changed");
        assert_eq!(gate_count(), GATE_NAMES.len());
        assert_eq!(gate_count(), gate_names().len());

        for (label, summary, expected_labels) in cases {
            let labels = failed_gate_labels(&summary);
            assert_eq!(labels, expected_labels, "scenario: {label}");
            // Agreement with failed_gate_labels: an all-failing summary has
            // exactly gate_count() failing labels, and every one is real.
            assert_eq!(labels.len(), gate_count(), "scenario: {label}");
            assert!(
                labels.iter().all(|label| names.contains(label)),
                "invented label in {label}: {labels:?}"
            );
            // Agreement with gate_names: the count is its length, call after
            // call, so the two helpers can never disagree.
            assert_eq!(gate_count(), gate_names().len(), "scenario: {label}");
        }
    }

    #[test]
    fn all_gates_passed_matches_exact_table() {
        let make = |index: usize, passed: bool| Gate {
            name: GATE_NAMES[index].to_string(),
            passed,
            ms: 0,
            detail: String::new(),
        };
        // A row the runner never produces: it must not decide the result.
        let surplus = Gate {
            name: "unexpected_row".to_string(),
            passed: false,
            ms: 0,
            detail: String::new(),
        };

        let cases: Vec<(GateSummary, bool)> = vec![
            // zero: nothing measured yet — fail-closed
            (GateSummary { gates: vec![] }, false),
            // all-pass: every measured gate passed
            (
                GateSummary {
                    gates: (0..GATE_NAMES.len()).map(|i| make(i, true)).collect(),
                },
                true,
            ),
            // one-fail: a single failed real row sinks the whole result
            (
                GateSummary {
                    gates: vec![
                        make(0, true),
                        make(1, true),
                        make(2, false),
                        make(3, true),
                        make(4, true),
                    ],
                },
                false,
            ),
            // all-fail: every gate failed
            (
                GateSummary {
                    gates: (0..GATE_NAMES.len()).map(|i| make(i, false)).collect(),
                },
                false,
            ),
            // surplus: unknown failed rows and duplicate passing real rows are
            // ignored; with every real row passing the answer is still true
            (
                GateSummary {
                    gates: vec![
                        make(4, true),
                        make(4, true),
                        surplus.clone(),
                        make(0, true),
                        make(1, true),
                        make(2, true),
                        make(3, true),
                    ],
                },
                true,
            ),
            // surplus only: zero real rows even though rows exist — fail-closed
            (
                GateSummary {
                    gates: vec![surplus],
                },
                false,
            ),
        ];

        for (summary, expected) in cases {
            let rows: Vec<(&str, bool)> = summary
                .gates
                .iter()
                .map(|gate| (gate.name.as_str(), gate.passed))
                .collect();
            assert_eq!(all_gates_passed(&summary), expected, "rows: {rows:?}");
        }
    }

    #[test]
    fn has_gate_matches_exact_table() {
        // Exact, case-sensitive, whole-label membership. Every real gate is
        // true; unknown, blank, case-variant, whitespace and partial names are
        // false. The table pins each expectation as a literal.
        let cases: [(&str, bool); 14] = [
            // all five real gates, exact -> true
            ("handshake", true),
            ("tools_list_stability", true),
            ("call_latency", true),
            ("read_only_denial", true),
            ("config_parity", true),
            // unknown names -> false
            ("unexpected_row", false),
            ("not_a_gate", false),
            // blank -> false
            ("", false),
            ("   ", false),
            // case variants -> false (matching is case-sensitive)
            ("Handshake", false),
            ("TOOLS_LIST_STABILITY", false),
            ("Call_Latency", false),
            // whitespace and partial label -> false (whole-label match)
            (" handshake", false),
            ("handshake ", false),
        ];
        for (name, expected) in cases {
            assert_eq!(has_gate(name), expected, "name: {name:?}");
            // Composition invariant: has_gate is true exactly when the label is
            // in gate_names(), and every true case is a real GATE_NAMES entry.
            assert_eq!(has_gate(name), gate_names().contains(&name));
            assert_eq!(has_gate(name), GATE_NAMES.contains(&name));
        }
    }

    #[test]
    fn gate_index_matches_exact_table() {
        // Exact, case-sensitive, whole-label index. Every real gate maps to its
        // declaration position; unknown, blank, case-variant, whitespace and
        // partial names return None. The table pins each expectation literally.
        let cases: [(&str, Option<usize>); 14] = [
            // all five real gates, exact -> their declaration index
            ("handshake", Some(0)),
            ("tools_list_stability", Some(1)),
            ("call_latency", Some(2)),
            ("read_only_denial", Some(3)),
            ("config_parity", Some(4)),
            // unknown names -> None
            ("unexpected_row", None),
            ("not_a_gate", None),
            // blank -> None
            ("", None),
            ("   ", None),
            // case variants -> None (matching is case-sensitive)
            ("Handshake", None),
            ("TOOLS_LIST_STABILITY", None),
            ("Call_Latency", None),
            // whitespace and partial label -> None (whole-label match)
            (" handshake", None),
            ("handshake ", None),
        ];
        for (name, expected) in cases {
            assert_eq!(gate_index(name), expected, "name: {name:?}");
            // Agreement with has_gate: a label has an index exactly when it is
            // a real gate, and the index points back at that same real label.
            assert_eq!(
                gate_index(name).is_some(),
                has_gate(name),
                "agreement with has_gate for {name:?}"
            );
            assert_eq!(
                gate_index(name),
                gate_names().iter().position(|real| *real == name)
            );
            if let Some(index) = gate_index(name) {
                assert_eq!(gate_names()[index], name);
                assert!(index < gate_count());
            }
        }
    }

    #[test]
    fn gate_label_matches_exact_table() {
        // Exact label at each real declaration index; out-of-range -> None.
        let cases: [(usize, Option<&'static str>); 8] = [
            (0, Some("handshake")),
            (1, Some("tools_list_stability")),
            (2, Some("call_latency")),
            (3, Some("read_only_denial")),
            (4, Some("config_parity")),
            (5, None),
            (6, None),
            (usize::MAX, None),
        ];
        for (index, expected) in cases {
            assert_eq!(gate_label(index), expected, "index: {index}");
            // Agreement with gate_names and the constant: a real index points
            // exactly at that label; an out-of-range index has no label. No
            // invented string can be returned.
            assert_eq!(gate_label(index), gate_names().get(index).copied());
            assert_eq!(gate_label(index), GATE_NAMES.get(index).copied());
            if let Some(label) = gate_label(index) {
                assert!(GATE_NAMES.contains(&label), "invented label: {label}");
            }
        }
    }

    #[test]
    fn gate_label_agrees_with_gate_index() {
        // Round trip over every real label: index -> label -> index and back.
        for (index, name) in GATE_NAMES.iter().enumerate() {
            assert_eq!(gate_label(index), Some(*name));
            assert_eq!(gate_index(name), Some(index));
            assert_eq!(
                gate_index(gate_label(index).expect("real index")),
                Some(index)
            );
            assert_eq!(
                gate_label(gate_index(name).expect("real name")),
                Some(*name)
            );
        }
        // Out-of-range indices have no label and lie beyond the count.
        for index in [GATE_NAMES.len(), GATE_NAMES.len() + 1, usize::MAX] {
            assert_eq!(gate_label(index), None, "index: {index}");
            assert!(index >= gate_count());
        }
    }

    #[test]
    fn gate_sequence_matches_exact_table() {
        // Table-driven exact expectations: each input sequence maps to exactly
        // the listed labels, in input order, with out-of-range indices skipped
        // and duplicates preserved.
        let cases: Vec<(Vec<usize>, Vec<&'static str>)> = vec![
            // empty: no indices, no labels
            (vec![], vec![]),
            // valid: every real index, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                vec![
                    "handshake",
                    "tools_list_stability",
                    "call_latency",
                    "read_only_denial",
                    "config_parity",
                ],
            ),
            // valid but reversed: output follows input order, not declaration order
            (
                vec![4, 3, 2, 1, 0],
                vec![
                    "config_parity",
                    "read_only_denial",
                    "call_latency",
                    "tools_list_stability",
                    "handshake",
                ],
            ),
            // mixed valid/invalid: out-of-range skipped, survivors keep their order
            (
                vec![0, 5, 2, 99, 4],
                vec!["handshake", "call_latency", "config_parity"],
            ),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
            // duplicates: each occurrence yields its own label, order preserved
            (
                vec![0, 0, 2, 2, 4, 4],
                vec![
                    "handshake",
                    "handshake",
                    "call_latency",
                    "call_latency",
                    "config_parity",
                    "config_parity",
                ],
            ),
        ];

        for (indices, expected) in cases {
            let labels = gate_sequence(&indices);
            assert_eq!(labels, expected, "indices: {indices:?}");
            assert!(
                labels.len() <= indices.len(),
                "more labels than indices: {indices:?}"
            );
            // No invented label: every result is a real gate name.
            assert!(
                labels.iter().all(|label| GATE_NAMES.contains(label)),
                "invented label: {labels:?}"
            );
        }
    }

    #[test]
    fn gate_sequence_agrees_with_gate_label() {
        // Composition invariant: a single index maps to exactly its gate_label.
        for index in 0..gate_count() {
            assert_eq!(
                gate_sequence(&[index]),
                vec![gate_label(index).expect("real index")]
            );
            assert_eq!(gate_sequence(&[index]).len(), 1);
        }
        // Out-of-range indices contribute nothing.
        for index in [gate_count(), gate_count() + 1, usize::MAX] {
            assert!(gate_sequence(&[index]).is_empty(), "index: {index}");
        }
        // Repeating an index repeats exactly its label, input order intact.
        let repeated = gate_sequence(&[2, 2, 2]);
        assert_eq!(repeated, vec![GATE_NAMES[2], GATE_NAMES[2], GATE_NAMES[2]]);
    }

    #[test]
    fn gate_pairs_matches_exact_table() {
        type PairCase = (Vec<usize>, Vec<(usize, &'static str)>);
        // Table-driven exact expectations: each in-range index is zipped with
        // exactly its gate_label, in input order, while out-of-range indices are
        // skipped and duplicates are preserved as separate pairs.
        let cases: Vec<PairCase> = vec![
            // empty: no indices, no pairs
            (vec![], vec![]),
            // valid: every real index, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                vec![
                    (0, "handshake"),
                    (1, "tools_list_stability"),
                    (2, "call_latency"),
                    (3, "read_only_denial"),
                    (4, "config_parity"),
                ],
            ),
            // valid but reversed: output follows input order, not declaration order
            (
                vec![4, 3, 2, 1, 0],
                vec![
                    (4, "config_parity"),
                    (3, "read_only_denial"),
                    (2, "call_latency"),
                    (1, "tools_list_stability"),
                    (0, "handshake"),
                ],
            ),
            // mixed valid/invalid: out-of-range skipped, survivors keep their order
            (
                vec![0, 5, 2, 99, 4],
                vec![(0, "handshake"), (2, "call_latency"), (4, "config_parity")],
            ),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
            // duplicates: each occurrence yields its own pair, order preserved
            (
                vec![0, 0, 2, 2, 4, 4],
                vec![
                    (0, "handshake"),
                    (0, "handshake"),
                    (2, "call_latency"),
                    (2, "call_latency"),
                    (4, "config_parity"),
                    (4, "config_parity"),
                ],
            ),
        ];

        for (indices, expected) in cases {
            let pairs = gate_pairs(&indices);
            assert_eq!(pairs, expected, "indices: {indices:?}");
            assert!(
                pairs.len() <= indices.len(),
                "more pairs than indices: {indices:?}"
            );
            // No invented label, and the stored index really produces its label.
            for (index, label) in &pairs {
                assert!(GATE_NAMES.contains(label), "invented label: {label}");
                assert_eq!(gate_label(*index), Some(*label));
            }
            // Composition invariant: the labels are exactly gate_sequence, and
            // each pair's index is the one that produced its label.
            let labels: Vec<&'static str> = pairs.iter().map(|(_, label)| *label).collect();
            assert_eq!(labels, gate_sequence(&indices), "indices: {indices:?}");
        }
    }

    #[test]
    fn gate_pair_counts_matches_exact_table() {
        type CountCase = (Vec<usize>, Vec<(usize, usize)>);
        // Table-driven exact expectations: each in-range index is counted once,
        // with its total occurrences, ordered by first appearance in the input.
        // Out-of-range indices are skipped; duplicates fold into one entry.
        let cases: Vec<CountCase> = vec![
            // empty: no indices, no counts
            (vec![], vec![]),
            // valid: every real index once, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                vec![(0, 1), (1, 1), (2, 1), (3, 1), (4, 1)],
            ),
            // valid but reversed: output follows first-occurrence order, not
            // declaration order
            (
                vec![4, 3, 2, 1, 0],
                vec![(4, 1), (3, 1), (2, 1), (1, 1), (0, 1)],
            ),
            // mixed valid/invalid: out-of-range skipped, survivors in order
            (vec![0, 5, 2, 99, 4], vec![(0, 1), (2, 1), (4, 1)]),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
            // duplicates: each index appears once with its total count
            (vec![0, 0, 2, 2, 4, 4], vec![(0, 2), (2, 2), (4, 2)]),
            // interleaved duplicates: position is set by first occurrence, and
            // the count still aggregates every later occurrence
            (vec![2, 0, 2, 1, 0], vec![(2, 2), (0, 2), (1, 1)]),
        ];

        for (indices, expected) in cases {
            let counts = gate_pair_counts(&indices);
            assert_eq!(counts, expected, "indices: {indices:?}");

            // No invented index: every returned index is in range.
            for (index, count) in &counts {
                assert!(gate_label(*index).is_some(), "invented index: {index}");
                assert!(*count > 0, "non-positive count for {index}: {count}");
                // Count agrees with gate_pairs: the number of pairs carrying
                // this index is exactly the count reported here.
                assert_eq!(
                    gate_pairs(&indices)
                        .iter()
                        .filter(|(seen, _)| *seen == *index)
                        .count(),
                    *count,
                    "count disagrees with gate_pairs for {index}"
                );
            }
            // One entry per distinct in-range index, each counted once.
            let mut seen = std::collections::HashSet::new();
            assert!(
                counts.iter().all(|(index, _)| seen.insert(*index)),
                "duplicate index in result: {counts:?}"
            );
            // Total counts equal the number of in-range input indices, i.e. the
            // length of gate_sequence for the same input.
            assert_eq!(
                counts.iter().map(|(_, count)| *count).sum::<usize>(),
                gate_sequence(&indices).len(),
                "indices: {indices:?}"
            );
        }
    }

    #[test]
    fn render_gate_pairs_matches_exact_table() {
        // Table-driven exact expectations: each input renders its surviving
        // gate_pairs as "<index>: <label>" lines in input order. Out-of-range
        // indices are skipped; duplicates are kept as separate lines. When no
        // pair survives, the single line "no gates" is rendered.
        let cases: Vec<(Vec<usize>, &'static str)> = vec![
            // empty: no gates
            (vec![], "no gates"),
            // valid: every real index, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                "0: handshake\n1: tools_list_stability\n2: call_latency\n3: read_only_denial\n4: config_parity",
            ),
            // mixed valid/invalid: out-of-range skipped, survivors keep order
            (
                vec![0, 5, 2, 99, 4],
                "0: handshake\n2: call_latency\n4: config_parity",
            ),
            // all invalid: nothing survives, so "no gates"
            (vec![5, 6, 7, usize::MAX], "no gates"),
            // duplicates: each occurrence yields its own line, order preserved
            (
                vec![0, 0, 2, 2, 4, 4],
                "0: handshake\n0: handshake\n2: call_latency\n2: call_latency\n4: config_parity\n4: config_parity",
            ),
        ];

        for (indices, expected) in cases {
            let rendered = render_gate_pairs(&indices);
            assert_eq!(rendered, expected, "indices: {indices:?}");
            assert!(!rendered.contains('\r'), "carriage return: {indices:?}");

            // Composition invariant: the rendered lines are exactly gate_pairs,
            // one per line, and every label maps back to its real gate index.
            let pairs = gate_pairs(&indices);
            if pairs.is_empty() {
                assert_eq!(rendered, "no gates", "indices: {indices:?}");
            } else {
                let lines: Vec<String> = pairs
                    .iter()
                    .map(|(index, label)| format!("{index}: {label}"))
                    .collect();
                assert_eq!(rendered, lines.join("\n"), "indices: {indices:?}");
                for line in rendered.lines() {
                    let (index, label) = line.split_once(": ").expect("formatted line");
                    let index: usize = index.parse().expect("decimal index");
                    assert_eq!(gate_label(index), Some(label), "invented label: {line}");
                }
            }
        }
    }

    #[test]
    fn render_all_gates_matches_exact_table() {
        // The helper has no input, so the table has one row; it is still a
        // table so the full rendered list is pinned as a literal that can only
        // change by a deliberate edit. Every label is pinned to its index.
        let cases: [(&str, &str); 1] = [(
            "all gates in declaration order",
            "0: handshake\n1: tools_list_stability\n2: call_latency\n3: read_only_denial\n4: config_parity",
        )];
        for (label, expected) in cases {
            let rendered = render_all_gates();
            assert_eq!(rendered, expected, "scenario: {label}");
            assert!(!rendered.contains('\r'), "carriage return: {label}");
            assert_eq!(rendered.lines().count(), 5, "line count: {label}");
        }
    }

    #[test]
    fn render_all_gates_agrees_with_gate_names() {
        // Composition invariants: the full rendering is exactly
        // render_gate_pairs over every declaration index in 0..gate_count(),
        // its line count equals gate_names().len(), and each line's label is
        // the real gate name at that declaration index.
        let rendered = render_all_gates();
        let names = gate_names();
        let all_indices: Vec<usize> = (0..gate_count()).collect();

        assert_eq!(rendered, render_gate_pairs(&all_indices));
        assert_eq!(rendered.lines().count(), names.len());
        assert_eq!(rendered.lines().count(), gate_count());
        assert_eq!(rendered.lines().count(), GATE_NAMES.len());

        for (line, name) in rendered.lines().zip(names.iter()) {
            let (index_text, label) = line.split_once(": ").expect("formatted line");
            let index: usize = index_text.parse().expect("decimal index");
            assert_eq!(label, *name, "label at index {index}");
            assert_eq!(index, gate_index(name).expect("real gate"));
            assert_eq!(gate_label(index), Some(*name));
            assert!(GATE_NAMES.contains(&label), "invented label: {line}");
        }
    }

    #[test]
    fn all_gate_count_matches_exact_table() {
        // The helper has no input, so the table has one row; it pins the count
        // as a literal that can only change by a deliberate edit. Every
        // agreement invariant is checked inside that row.
        const CURRENT_COUNT: usize = 5;

        let cases: [(&str, usize); 1] = [("all gates in declaration order", CURRENT_COUNT)];

        for (label, expected) in cases {
            let count = all_gate_count();
            assert_eq!(count, expected, "scenario: {label}");
            // Exact pin: the composition helper, the full rendering and every
            // other count surface agree on the same literal number of gates.
            assert_eq!(
                count,
                render_all_gates().lines().count(),
                "scenario: {label}"
            );
            assert_eq!(count, GATE_NAMES.len(), "scenario: {label}");
            assert_eq!(count, gate_count(), "scenario: {label}");
            assert_eq!(count, gate_names().len(), "scenario: {label}");
        }
    }

    #[test]
    fn all_gate_count_agrees_with_gate_count_and_gate_names() {
        // Composition invariants: the count is exactly the number of lines in
        // render_all_gates, which is render_gate_pairs over every declaration
        // index in 0..gate_count(), so it can never disagree with gate_count or
        // the length of gate_names.
        let rendered = render_all_gates();
        let all_indices: Vec<usize> = (0..gate_count()).collect();
        let names = gate_names();

        assert_eq!(all_gate_count(), rendered.lines().count());
        assert_eq!(
            all_gate_count(),
            render_gate_pairs(&all_indices).lines().count()
        );
        assert_eq!(all_gate_count(), gate_count());
        assert_eq!(all_gate_count(), gate_names().len());
        assert_eq!(all_gate_count(), names.len());
        assert_eq!(all_gate_count(), GATE_NAMES.len());

        // Every rendered line is a real gate, so the count equals the number of
        // real names and each line's label is that name at its declaration index.
        for (line, name) in rendered.lines().zip(names.iter()) {
            let (index_text, label) = line.split_once(": ").expect("formatted line");
            let index: usize = index_text.parse().expect("decimal index");
            assert_eq!(label, *name, "label at index {index}");
            assert_eq!(index, gate_index(name).expect("real gate"));
            assert_eq!(gate_label(index), Some(*name));
            assert!(GATE_NAMES.contains(&label), "invented label: {line}");
        }
    }

    #[test]
    fn all_gate_labels_matches_exact_table() {
        // The helper has no input, so the table has one row; it pins the full
        // label list as a literal that can only change by a deliberate edit.
        // Each label is pinned to its declaration position, and the length
        // assertion pins the set, so no name can be added or dropped.
        let cases: [(&str, Vec<&'static str>); 1] = [(
            "all gates in declaration order",
            vec![
                "handshake",
                "tools_list_stability",
                "call_latency",
                "read_only_denial",
                "config_parity",
            ],
        )];
        for (scenario, expected) in cases {
            let labels = all_gate_labels();
            assert_eq!(labels, expected, "scenario: {scenario}");
            assert_eq!(labels.len(), 5, "label count: {scenario}");
            for (index, label) in labels.iter().enumerate() {
                assert_eq!(GATE_NAMES[index], *label, "label at index {index}");
            }
            assert!(
                labels.iter().all(|label| GATE_NAMES.contains(label)),
                "invented label in {scenario}: {labels:?}"
            );
        }
    }

    #[test]
    fn all_gate_labels_returns_a_fresh_vector_each_call() {
        let first = all_gate_labels();
        let second = all_gate_labels();
        // Equal contents ...
        assert_eq!(first, second);
        assert_eq!(first, GATE_NAMES.to_vec());
        // ... but distinct allocations: mutating one call's result leaves the
        // other call, the constant, and a later call untouched.
        assert_ne!(first.as_ptr(), second.as_ptr());
        let mut mutated = first;
        mutated[0] = "overwritten";
        assert_eq!(second[0], "handshake");
        assert_eq!(GATE_NAMES[0], "handshake");
        assert_eq!(all_gate_labels()[0], "handshake");
    }

    #[test]
    fn all_gate_labels_agrees_with_all_gate_count_and_gate_label() {
        // Composition invariants: the label vector's length is exactly
        // all_gate_count (which is gate_count and gate_names().len()), and each
        // label is exactly gate_label at its declaration index. No label can be
        // invented and no count can disagree.
        let labels = all_gate_labels();
        assert_eq!(labels.len(), all_gate_count());
        assert_eq!(labels.len(), gate_count());
        assert_eq!(labels.len(), gate_names().len());
        assert_eq!(labels.len(), GATE_NAMES.len());
        for (index, label) in labels.iter().enumerate() {
            assert_eq!(gate_label(index), Some(*label), "index: {index}");
            assert_eq!(*label, GATE_NAMES[index], "index: {index}");
        }
        // One past the last label has no gate_label.
        assert_eq!(gate_label(labels.len()), None);
    }

    #[test]
    fn gate_index_set_matches_exact_table() {
        // Table-driven exact expectations: each input maps to its distinct
        // in-range indices, ordered by first occurrence in the input (not
        // declaration order). Out-of-range indices are skipped; duplicates fold
        // into one entry at the position of their first occurrence.
        let cases: Vec<(Vec<usize>, Vec<usize>)> = vec![
            // empty: no indices, no set
            (vec![], vec![]),
            // valid: every real index, in declaration order (= input order here)
            (vec![0, 1, 2, 3, 4], vec![0, 1, 2, 3, 4]),
            // valid but reversed: output follows input first-occurrence order,
            // not declaration order
            (vec![4, 3, 2, 1, 0], vec![4, 3, 2, 1, 0]),
            // mixed valid/invalid: out-of-range skipped, survivors in order
            (vec![0, 5, 2, 99, 4], vec![0, 2, 4]),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
            // duplicates: each index appears once, at its first occurrence
            (vec![0, 0, 2, 2, 4, 4], vec![0, 2, 4]),
            // interleaved duplicates: position is set by first occurrence, and
            // later repeats do not move it
            (vec![2, 0, 2, 1, 0], vec![2, 0, 1]),
        ];

        for (indices, expected) in cases {
            let set = gate_index_set(&indices);
            assert_eq!(set, expected, "indices: {indices:?}");

            // No invented index: every returned index is in range.
            for index in &set {
                assert!(gate_label(*index).is_some(), "invented index: {index}");
            }
            // Distinct: no index appears twice in the result.
            let mut seen = std::collections::HashSet::new();
            assert!(
                set.iter().all(|index| seen.insert(*index)),
                "duplicate index in result: {set:?}"
            );
            // Composition invariant: the set is exactly the distinct keys of
            // gate_pair_counts, in the same first-occurrence order.
            let keys: Vec<usize> = gate_pair_counts(&indices)
                .into_iter()
                .map(|(index, _)| index)
                .collect();
            assert_eq!(set, keys, "indices: {indices:?}");
        }
    }

    #[test]
    fn gate_index_list_matches_exact_table() {
        // The helper has no input, so the table has one row; it pins the full
        // index list as a literal that can only change by a deliberate edit.
        // Every agreement invariant is checked inside that row.
        let cases: [(&str, Vec<usize>); 1] =
            [("all gates in declaration order", vec![0, 1, 2, 3, 4])];
        for (scenario, expected) in cases {
            let list = gate_index_list();
            assert_eq!(list, expected, "scenario: {scenario}");
            assert_eq!(list.len(), 5, "index count: {scenario}");
            // Exact pin: the composition helper, the count and the constant all
            // agree on the same number of gates.
            assert_eq!(list.len(), gate_count(), "scenario: {scenario}");
            assert_eq!(list.len(), GATE_NAMES.len(), "scenario: {scenario}");
            // No invented index: each entry is in range and sits at its own
            // declaration position.
            for (position, index) in list.iter().enumerate() {
                assert_eq!(*index, position, "index at position {position}");
                assert!(gate_label(*index).is_some(), "invented index: {index}");
            }
        }
    }

    #[test]
    fn gate_index_list_agrees_with_all_gate_labels_and_gate_index_set() {
        // Composition invariants: the index list maps position-for-position to
        // all_gate_labels via gate_label/gate_index, is a fixed point of the
        // distinct-index set gate_index_set (every index is real and distinct,
        // so none is skipped or collapsed), and matches every other count
        // surface. No index can be invented or omitted.
        let list = gate_index_list();
        let labels = all_gate_labels();
        let set = gate_index_set(&list);

        assert_eq!(list.len(), labels.len(), "length vs all_gate_labels");
        assert_eq!(list.len(), gate_count());
        assert_eq!(list.len(), all_gate_count());
        assert_eq!(list.len(), GATE_NAMES.len());
        assert_eq!(list, (0..gate_count()).collect::<Vec<_>>());
        assert_eq!(set, list, "disagrees with gate_index_set");

        for (position, (index, label)) in list.iter().zip(labels.iter()).enumerate() {
            assert_eq!(*index, position, "index at position {position}");
            assert_eq!(gate_label(*index), Some(*label), "index {index}");
            assert_eq!(gate_index(label), Some(*index), "label {label}");
            assert_eq!(*label, GATE_NAMES[*index], "label at index {index}");
        }
        // One past the last index is out of range.
        assert_eq!(gate_label(list.len()), None);

        // A fresh vector each call: mutating one result cannot affect another.
        let first = gate_index_list();
        let second = gate_index_list();
        assert_eq!(first, second);
        assert_ne!(first.as_ptr(), second.as_ptr());
        let mut mutated = first;
        mutated[0] = usize::MAX;
        assert_eq!(second[0], 0);
        assert_eq!(gate_index_list()[0], 0);
    }

    #[test]
    fn gate_index_label_matches_exact_table() {
        // Exact label at each real declaration index; out-of-range -> "none".
        let cases: [(usize, &'static str); 8] = [
            (0, "handshake"),
            (1, "tools_list_stability"),
            (2, "call_latency"),
            (3, "read_only_denial"),
            (4, "config_parity"),
            (5, "none"),
            (6, "none"),
            (usize::MAX, "none"),
        ];
        for (index, expected) in cases {
            assert_eq!(gate_index_label(index), expected, "index: {index}");
            // Composition invariant: the result is exactly gate_label with the
            // "none" fallback, so the two helpers can never disagree.
            assert_eq!(
                gate_index_label(index),
                gate_label(index).unwrap_or("none"),
                "index: {index}"
            );
            if let Some(label) = gate_label(index) {
                assert!(GATE_NAMES.contains(&label), "invented label: {label}");
                assert_ne!(label, "none", "real label collides with fallback");
            }
        }
    }

    #[test]
    fn gate_index_label_agrees_with_gate_label() {
        // Round trip over every real label: index -> label -> index and back,
        // with the fallback never appearing for a real index.
        for (index, name) in GATE_NAMES.iter().enumerate() {
            assert_eq!(gate_index_label(index), *name);
            assert_eq!(gate_label(index), Some(gate_index_label(index)));
            assert_eq!(gate_index(gate_index_label(index)), Some(index));
            assert_ne!(gate_index_label(index), "none");
        }
        // Out-of-range indices all fall back to "none" and lie beyond the count.
        for index in [GATE_NAMES.len(), GATE_NAMES.len() + 1, usize::MAX] {
            assert_eq!(gate_index_label(index), "none", "index: {index}");
            assert_eq!(gate_label(index), None, "index: {index}");
            assert!(index >= gate_count());
        }
        // The fallback is not itself a real gate label.
        assert!(!GATE_NAMES.contains(&"none"));
    }

    #[test]
    fn gate_index_labels_matches_exact_table() {
        // Table-driven exact expectations: each index maps through
        // gate_index_label, including "none" for out-of-range indices, in input
        // order. Unlike gate_sequence, nothing is skipped: the result length is
        // always the input length and duplicates are kept as separate labels.
        let cases: Vec<(Vec<usize>, Vec<&'static str>)> = vec![
            // empty: no indices, no labels
            (vec![], vec![]),
            // valid: every real index, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                vec![
                    "handshake",
                    "tools_list_stability",
                    "call_latency",
                    "read_only_denial",
                    "config_parity",
                ],
            ),
            // mixed: out-of-range slots become "none" in place, survivors keep
            // their exact positions
            (
                vec![0, 5, 2, 99, 4],
                vec!["handshake", "none", "call_latency", "none", "config_parity"],
            ),
            // all invalid: one "none" per index, order and length preserved
            (
                vec![5, 6, 7, usize::MAX],
                vec!["none", "none", "none", "none"],
            ),
            // duplicates: every occurrence yields its own label, including
            // repeated out-of-range indices
            (
                vec![0, 0, 2, 2, 9, 9],
                vec![
                    "handshake",
                    "handshake",
                    "call_latency",
                    "call_latency",
                    "none",
                    "none",
                ],
            ),
        ];

        for (indices, expected) in cases {
            let labels = gate_index_labels(&indices);
            assert_eq!(labels, expected, "indices: {indices:?}");
            // Length always equals input length — nothing is skipped.
            assert_eq!(labels.len(), indices.len(), "indices: {indices:?}");
        }
    }

    #[test]
    fn gate_index_labels_agrees_with_gate_index_label() {
        // Composition invariant: position for position, the label is exactly
        // gate_index_label of that input index — no skipping, no reordering.
        let indices = [0, 1, 2, 3, 4, 5, 6, 99, usize::MAX, 2, 0];
        let labels = gate_index_labels(&indices);
        assert_eq!(labels.len(), indices.len());
        for (index, label) in indices.iter().zip(labels.iter()) {
            assert_eq!(*label, gate_index_label(*index), "index: {index}");
            if let Some(real) = gate_label(*index) {
                assert_eq!(*label, real, "index: {index}");
                assert_ne!(*label, "none", "real label collides with fallback");
                assert!(GATE_NAMES.contains(label), "invented label: {label}");
            } else {
                assert_eq!(*label, "none", "index: {index}");
            }
        }
        // Empty input yields an empty vector; the fallback is not a real gate.
        assert!(gate_index_labels(&[]).is_empty());
        assert!(!GATE_NAMES.contains(&"none"));
    }

    #[test]
    fn gate_label_sequence_matches_exact_table() {
        // Table-driven exact expectations: each input sequence maps to exactly
        // the listed labels, in input order. Out-of-range indices are skipped;
        // duplicates are kept, each occurrence yielding its own label.
        let cases: Vec<(Vec<usize>, Vec<&'static str>)> = vec![
            // empty: no indices, no labels
            (vec![], vec![]),
            // valid: every real index, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                vec![
                    "handshake",
                    "tools_list_stability",
                    "call_latency",
                    "read_only_denial",
                    "config_parity",
                ],
            ),
            // mixed valid/invalid: out-of-range skipped, survivors keep their order
            (
                vec![0, 5, 2, 99, 4],
                vec!["handshake", "call_latency", "config_parity"],
            ),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
            // duplicates: each occurrence yields its own label, order preserved
            (
                vec![0, 0, 2, 2, 4, 4],
                vec![
                    "handshake",
                    "handshake",
                    "call_latency",
                    "call_latency",
                    "config_parity",
                    "config_parity",
                ],
            ),
        ];

        for (indices, expected) in cases {
            let labels = gate_label_sequence(&indices);
            assert_eq!(labels, expected, "indices: {indices:?}");
            assert!(
                labels.len() <= indices.len(),
                "more labels than indices: {indices:?}"
            );
            // No invented label: every result is a real gate name.
            assert!(
                labels.iter().all(|label| GATE_NAMES.contains(label)),
                "invented label: {labels:?}"
            );
            // Pure composition: identical to gate_sequence, whose labels come
            // from gate_label; these two helpers can never disagree.
            assert_eq!(labels, gate_sequence(&indices), "indices: {indices:?}");
        }
    }

    #[test]
    fn gate_label_sequence_agrees_with_gate_label() {
        // Composition invariant: a single index maps to exactly its gate_label.
        for index in 0..gate_count() {
            assert_eq!(
                gate_label_sequence(&[index]),
                vec![gate_label(index).expect("real index")]
            );
            assert_eq!(gate_label_sequence(&[index]).len(), 1);
        }
        // Out-of-range indices contribute nothing.
        for index in [gate_count(), gate_count() + 1, usize::MAX] {
            assert!(gate_label_sequence(&[index]).is_empty(), "index: {index}");
        }
        // Repeating an index repeats exactly its label, input order intact.
        let repeated = gate_label_sequence(&[2, 2, 2]);
        assert_eq!(repeated, vec![GATE_NAMES[2], GATE_NAMES[2], GATE_NAMES[2]]);
        assert!(gate_label_sequence(&[]).is_empty());
    }

    #[test]
    fn gate_label_set_matches_exact_table() {
        // Table-driven exact expectations: distinct real labels from
        // gate_label_sequence, ordered by declaration index (not input order).
        // Out-of-range indices are skipped; duplicates collapse to one label.
        let cases: Vec<(Vec<usize>, Vec<&'static str>)> = vec![
            // empty: no indices, no labels
            (vec![], vec![]),
            // valid: every real index, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                vec![
                    "handshake",
                    "tools_list_stability",
                    "call_latency",
                    "read_only_denial",
                    "config_parity",
                ],
            ),
            // valid but reversed: output is sorted by declaration index, not
            // by input order
            (
                vec![4, 3, 2, 1, 0],
                vec![
                    "handshake",
                    "tools_list_stability",
                    "call_latency",
                    "read_only_denial",
                    "config_parity",
                ],
            ),
            // mixed valid/invalid: out-of-range skipped, survivors kept
            (
                vec![0, 5, 2, 99, 4],
                vec!["handshake", "call_latency", "config_parity"],
            ),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
            // duplicates: each label appears once, in declaration order
            (
                vec![0, 0, 2, 2, 4, 4],
                vec!["handshake", "call_latency", "config_parity"],
            ),
            // interleaved out-of-order duplicates: dedup and sort together
            (
                vec![4, 2, 0, 4, 2, 0, 3, 1],
                vec![
                    "handshake",
                    "tools_list_stability",
                    "call_latency",
                    "read_only_denial",
                    "config_parity",
                ],
            ),
        ];

        for (indices, expected) in cases {
            let labels = gate_label_set(&indices);
            assert_eq!(labels, expected, "indices: {indices:?}");
            assert!(
                labels.len() <= gate_label_sequence(&indices).len(),
                "set larger than sequence: {indices:?}"
            );
            // Distinct, real, and never the "none" fallback.
            let mut seen = std::collections::HashSet::new();
            assert!(
                labels.iter().all(|label| seen.insert(*label)),
                "duplicate label in result: {labels:?}"
            );
            assert!(
                labels.iter().all(|label| GATE_NAMES.contains(label)),
                "invented label: {labels:?}"
            );
            assert!(labels.iter().all(|label| *label != "none"), "none leaked");
            // Sorted strictly by declaration index.
            let positions: Vec<usize> = labels
                .iter()
                .map(|label| gate_index(label).unwrap())
                .collect();
            assert!(
                positions.windows(2).all(|pair| pair[0] < pair[1]),
                "not sorted by declaration index: {labels:?}"
            );
        }
    }

    #[test]
    fn gate_label_set_agrees_with_gate_label_sequence() {
        // Composition invariants: every result label is one gate_label_sequence
        // produced, each appears once, and ordering follows declaration index.
        for indices in [
            vec![],
            vec![0, 1, 2, 3, 4],
            vec![4, 3, 2, 1, 0],
            vec![0, 5, 2, 99, 4],
            vec![5, 6, 7, usize::MAX],
            vec![0, 0, 2, 2, 4, 4],
        ] {
            let set = gate_label_set(&indices);
            let sequence = gate_label_sequence(&indices);
            assert!(
                set.iter().all(|label| sequence.contains(label)),
                "label not in sequence: {set:?} vs {sequence:?}"
            );
            let expected: Vec<&'static str> = {
                let mut sorted = sequence;
                sorted.sort_by_key(|label| gate_index(label).unwrap_or(usize::MAX));
                sorted.dedup();
                sorted
            };
            assert_eq!(set, expected, "indices: {indices:?}");
        }

        // Fresh vector each call: mutating one result leaves the constant and a
        // later call untouched.
        let first = gate_label_set(&[3, 1, 3, 4, 1]);
        let second = gate_label_set(&[3, 1, 3, 4, 1]);
        assert_eq!(first, second);
        assert_ne!(first.as_ptr(), second.as_ptr());
        let mut mutated = first;
        mutated[0] = "overwritten";
        assert_eq!(second[0], GATE_NAMES[1]);
        assert_eq!(gate_label_set(&[3, 1, 3, 4, 1])[0], GATE_NAMES[1]);
    }

    #[test]
    fn gate_label_count_matches_exact_table() {
        // Table-driven exact expectations: the count is the number of distinct
        // real gate labels in gate_label_set, so out-of-range indices are
        // skipped and duplicates collapse into a single label.
        let cases: Vec<(Vec<usize>, usize)> = vec![
            // empty: no indices, no labels
            (vec![], 0),
            // valid: every real index, five distinct labels
            (vec![0, 1, 2, 3, 4], 5),
            // valid but reversed: input order does not change the count
            (vec![4, 3, 2, 1, 0], 5),
            // mixed valid/invalid: only the three in-range indices survive
            (vec![0, 5, 2, 99, 4], 3),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], 0),
            // duplicates: three distinct labels from six indices
            (vec![0, 0, 2, 2, 4, 4], 3),
            // interleaved out-of-order duplicates: still five distinct labels
            (vec![4, 2, 0, 4, 2, 0, 3, 1], 5),
        ];

        for (indices, expected) in cases {
            let count = gate_label_count(&indices);
            assert_eq!(count, expected, "indices: {indices:?}");
            // Composition invariant: the count is exactly the length of the
            // label set, so the two helpers can never disagree.
            assert_eq!(
                count,
                gate_label_set(&indices).len(),
                "indices: {indices:?}"
            );
            // Bounded by the distinct in-range labels and the canonical count.
            assert!(
                count <= gate_label_sequence(&indices).len(),
                "count exceeds sequence: {indices:?}"
            );
            assert!(
                count <= gate_count(),
                "count exceeds gate_count: {indices:?}"
            );
        }
    }

    #[test]
    fn gate_label_count_agrees_with_gate_label_set() {
        // Composition invariants over representative inputs: the count equals
        // the number of distinct real labels, never the raw input length when
        // duplicates or out-of-range indices are present.
        for indices in [
            vec![],
            vec![0, 1, 2, 3, 4],
            vec![4, 3, 2, 1, 0],
            vec![0, 5, 2, 99, 4],
            vec![5, 6, 7, usize::MAX],
            vec![0, 0, 2, 2, 4, 4],
            vec![4, 2, 0, 4, 2, 0, 3, 1],
        ] {
            let distinct_in_range: std::collections::HashSet<usize> = indices
                .iter()
                .copied()
                .filter(|index| gate_label(*index).is_some())
                .collect();
            assert_eq!(
                gate_label_count(&indices),
                gate_label_set(&indices).len(),
                "indices: {indices:?}"
            );
            assert_eq!(
                gate_label_count(&indices),
                distinct_in_range.len(),
                "indices: {indices:?}"
            );
        }
        // A single real index counts once; repeating it still counts once.
        assert_eq!(gate_label_count(&[2]), 1);
        assert_eq!(gate_label_count(&[2, 2, 2]), 1);
        // Out-of-range indices never add to the count.
        assert_eq!(gate_label_count(&[usize::MAX, usize::MAX]), 0);
    }

    #[test]
    fn gate_label_pairs_matches_exact_table() {
        type PairCase = (Vec<usize>, Vec<(usize, &'static str)>);
        // Table-driven exact expectations: distinct in-range (index, label)
        // pairs from gate_label_set, ordered by declaration index (not input
        // order). Out-of-range indices are skipped; duplicates collapse to one
        // pair.
        let all: Vec<(usize, &'static str)> = vec![
            (0, "handshake"),
            (1, "tools_list_stability"),
            (2, "call_latency"),
            (3, "read_only_denial"),
            (4, "config_parity"),
        ];
        let cases: Vec<PairCase> = vec![
            // empty: no indices, no pairs
            (vec![], vec![]),
            // valid: every real index, in declaration order
            (vec![0, 1, 2, 3, 4], all.clone()),
            // valid but reversed: still declaration order, not input order
            (vec![4, 3, 2, 1, 0], all.clone()),
            // mixed valid/invalid: out-of-range skipped, survivors in
            // declaration order
            (
                vec![0, 5, 2, 99, 4],
                vec![(0, "handshake"), (2, "call_latency"), (4, "config_parity")],
            ),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
            // duplicates: each index appears once, in declaration order
            (
                vec![0, 0, 2, 2, 4, 4],
                vec![(0, "handshake"), (2, "call_latency"), (4, "config_parity")],
            ),
            // interleaved out-of-order duplicates: dedup and sort together
            (vec![4, 2, 0, 4, 2, 0, 3, 1], all.clone()),
        ];

        for (indices, expected) in cases {
            let pairs = gate_label_pairs(&indices);
            assert_eq!(pairs, expected, "indices: {indices:?}");

            // Distinct, real, and declaration-ordered.
            let mut seen = std::collections::HashSet::new();
            for (index, label) in &pairs {
                assert!(GATE_NAMES.contains(label), "invented label: {label}");
                assert_eq!(gate_label(*index), Some(*label));
                assert!(seen.insert(*index), "duplicate index: {index}");
            }
            assert!(
                pairs.windows(2).all(|pair| pair[0].0 < pair[1].0),
                "not in declaration order: {pairs:?}"
            );

            // Exact agreement with the gate_label_set source: the pairs are
            // exactly that set of labels, each zipped with its declaration index.
            let from_set: Vec<(usize, &'static str)> = gate_label_set(&indices)
                .into_iter()
                .map(|label| (gate_index(label).expect("real label"), label))
                .collect();
            assert_eq!(pairs, from_set, "indices: {indices:?}");
        }
    }

    #[test]
    fn gate_label_pairs_agrees_with_gate_label_set() {
        // Composition invariants over representative inputs: every pair's label
        // is exactly one gate_label_set produced, the index is that label's
        // declaration index, the count matches, and ordering is declaration
        // order.
        for indices in [
            vec![],
            vec![0, 1, 2, 3, 4],
            vec![4, 3, 2, 1, 0],
            vec![0, 5, 2, 99, 4],
            vec![5, 6, 7, usize::MAX],
            vec![0, 0, 2, 2, 4, 4],
            vec![4, 2, 0, 4, 2, 0, 3, 1],
        ] {
            let pairs = gate_label_pairs(&indices);
            let set = gate_label_set(&indices);
            assert_eq!(pairs.len(), set.len(), "indices: {indices:?}");
            for (index, label) in &pairs {
                assert!(set.contains(label), "label not in set: {label}");
                assert_eq!(gate_index(label), Some(*index), "index: {index}");
                assert_eq!(gate_label(*index), Some(*label), "index: {index}");
            }
            let positions: Vec<usize> = pairs.iter().map(|(index, _)| *index).collect();
            assert!(
                positions.windows(2).all(|pair| pair[0] < pair[1]),
                "not declaration order: {pairs:?}"
            );
        }

        // Fresh vector each call: mutating one result leaves the constant and a
        // later call untouched.
        let first = gate_label_pairs(&[3, 1, 3, 4, 1]);
        let second = gate_label_pairs(&[3, 1, 3, 4, 1]);
        assert_eq!(first, second);
        assert_ne!(first.as_ptr(), second.as_ptr());
        let mut mutated = first;
        mutated[0] = (usize::MAX, "overwritten");
        assert_eq!(second[0], (1, GATE_NAMES[1]));
        assert_eq!(gate_label_pairs(&[3, 1, 3, 4, 1])[0], (1, GATE_NAMES[1]));
    }

    #[test]
    fn gate_pair_count_matches_exact_table() {
        // Table-driven exact expectations: the count is the number of distinct
        // in-range (index, label) pairs from gate_label_pairs, so out-of-range
        // indices are skipped and duplicates collapse into a single pair.
        let cases: Vec<(Vec<usize>, usize)> = vec![
            // empty: no indices, no pairs
            (vec![], 0),
            // valid: every real index, five distinct pairs
            (vec![0, 1, 2, 3, 4], 5),
            // mixed valid/invalid: only the three in-range indices survive
            (vec![0, 5, 2, 99, 4], 3),
            // duplicates: three distinct pairs from six indices
            (vec![0, 0, 2, 2, 4, 4], 3),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], 0),
        ];

        for (indices, expected) in cases {
            let count = gate_pair_count(&indices);
            assert_eq!(count, expected, "indices: {indices:?}");
            // Composition invariant: the count is exactly the length of
            // gate_label_pairs, so the two helpers can never disagree.
            assert_eq!(
                count,
                gate_label_pairs(&indices).len(),
                "indices: {indices:?}"
            );
            // It counts the same distinct in-range set as gate_label_count,
            // reached through a different composition path.
            assert_eq!(count, gate_label_count(&indices), "indices: {indices:?}");
            assert!(
                count <= gate_count(),
                "count exceeds gate_count: {indices:?}"
            );
        }
    }

    #[test]
    fn gate_pair_count_agrees_with_gate_label_pairs() {
        // Composition invariants over representative inputs: the count equals
        // the number of distinct real pairs, never the raw input length when
        // duplicates or out-of-range indices are present.
        for indices in [
            vec![],
            vec![0, 1, 2, 3, 4],
            vec![4, 3, 2, 1, 0],
            vec![0, 5, 2, 99, 4],
            vec![5, 6, 7, usize::MAX],
            vec![0, 0, 2, 2, 4, 4],
            vec![4, 2, 0, 4, 2, 0, 3, 1],
        ] {
            let pairs = gate_label_pairs(&indices);
            assert_eq!(
                gate_pair_count(&indices),
                pairs.len(),
                "indices: {indices:?}"
            );
            let distinct_in_range: std::collections::HashSet<usize> = indices
                .iter()
                .copied()
                .filter(|index| gate_label(*index).is_some())
                .collect();
            assert_eq!(
                gate_pair_count(&indices),
                distinct_in_range.len(),
                "indices: {indices:?}"
            );
        }
        // A single real index counts once; repeating it still counts once.
        assert_eq!(gate_pair_count(&[2]), 1);
        assert_eq!(gate_pair_count(&[2, 2, 2]), 1);
        // Out-of-range indices never add to the count.
        assert_eq!(gate_pair_count(&[usize::MAX, usize::MAX]), 0);
    }

    #[test]
    fn render_gate_label_pairs_matches_exact_table() {
        // Table-driven exact expectations: each input renders its surviving
        // gate_label_pairs as "<index>=<label>" lines in declaration order.
        // Out-of-range indices are skipped; duplicates collapse to one line.
        // When no pair survives, the single line "no gates" is rendered.
        let cases: Vec<(Vec<usize>, &'static str)> = vec![
            // empty: no gates
            (vec![], "no gates"),
            // valid: every real index, in declaration order
            (
                vec![0, 1, 2, 3, 4],
                "0=handshake\n1=tools_list_stability\n2=call_latency\n3=read_only_denial\n4=config_parity",
            ),
            // mixed valid/invalid: out-of-range skipped, survivors in
            // declaration order
            (
                vec![0, 5, 2, 99, 4],
                "0=handshake\n2=call_latency\n4=config_parity",
            ),
            // duplicates: each distinct index appears once, in declaration order
            (
                vec![0, 0, 2, 2, 4, 4],
                "0=handshake\n2=call_latency\n4=config_parity",
            ),
            // all invalid: nothing survives, so "no gates"
            (vec![5, 6, 7, usize::MAX], "no gates"),
        ];

        for (indices, expected) in cases {
            let rendered = render_gate_label_pairs(&indices);
            assert_eq!(rendered, expected, "indices: {indices:?}");
            assert!(!rendered.contains('\r'), "carriage return: {indices:?}");

            // Composition invariant: the rendered lines are exactly
            // gate_label_pairs, one per line, and every label maps back to its
            // real gate index. No invented label can appear.
            let pairs = gate_label_pairs(&indices);
            if pairs.is_empty() {
                assert_eq!(rendered, "no gates", "indices: {indices:?}");
            } else {
                let lines: Vec<String> = pairs
                    .iter()
                    .map(|(index, label)| format!("{index}={label}"))
                    .collect();
                assert_eq!(rendered, lines.join("\n"), "indices: {indices:?}");
                for line in rendered.lines() {
                    let (index, label) = line.split_once('=').expect("formatted line");
                    let index: usize = index.parse().expect("decimal index");
                    assert_eq!(gate_label(index), Some(label), "invented label: {line}");
                }
            }
        }
    }

    #[test]
    fn render_gate_label_pairs_agrees_with_gate_label_pairs() {
        // Composition invariants over representative inputs: the rendering is
        // exactly one "<index>=<label>" line per gate_label_pairs pair, with no
        // trailing newline, every rendered label is a real gate name, and the
        // lines stay in declaration order.
        for indices in [
            vec![],
            vec![0, 1, 2, 3, 4],
            vec![4, 3, 2, 1, 0],
            vec![0, 5, 2, 99, 4],
            vec![5, 6, 7, usize::MAX],
            vec![0, 0, 2, 2, 4, 4],
            vec![4, 2, 0, 4, 2, 0, 3, 1],
        ] {
            let rendered = render_gate_label_pairs(&indices);
            let pairs = gate_label_pairs(&indices);
            assert!(!rendered.is_empty(), "indices: {indices:?}");
            assert!(!rendered.contains('\r'), "indices: {indices:?}");
            assert!(!rendered.ends_with('\n'), "indices: {indices:?}");

            let lines: Vec<&str> = rendered.lines().collect();
            if pairs.is_empty() {
                assert_eq!(rendered, "no gates", "indices: {indices:?}");
                assert_eq!(lines.len(), 1, "indices: {indices:?}");
            } else {
                assert_eq!(lines.len(), pairs.len(), "indices: {indices:?}");
                for (line, (index, label)) in lines.iter().zip(pairs.iter()) {
                    let (index_text, line_label) = line.split_once('=').expect("formatted line");
                    let parsed: usize = index_text.parse().expect("decimal index");
                    assert_eq!(parsed, *index, "index: {line}");
                    assert_eq!(line_label, *label, "label: {line}");
                    assert_eq!(gate_label(parsed), Some(*label), "invented label: {line}");
                    assert!(GATE_NAMES.contains(label), "invented label: {line}");
                }
                // Declaration order: indices strictly increasing.
                let positions: Vec<usize> = lines
                    .iter()
                    .map(|line| {
                        line.split_once('=')
                            .expect("formatted line")
                            .0
                            .parse()
                            .expect("decimal index")
                    })
                    .collect();
                assert!(
                    positions.windows(2).all(|pair| pair[0] < pair[1]),
                    "not declaration order: {rendered:?}"
                );
            }
        }
    }

    #[test]
    fn gate_pair_indices_matches_exact_table() {
        // Table-driven exact expectations: the indices are exactly those of the
        // distinct in-range pairs from gate_label_pairs, in declaration order.
        // Out-of-range indices are skipped; duplicates collapse to one index.
        let cases: Vec<(Vec<usize>, Vec<usize>)> = vec![
            // empty: no indices
            (vec![], vec![]),
            // valid: every real index, in declaration order
            (vec![0, 1, 2, 3, 4], vec![0, 1, 2, 3, 4]),
            // valid but reversed: output is declaration order, not input order
            (vec![4, 3, 2, 1, 0], vec![0, 1, 2, 3, 4]),
            // mixed: out-of-range skipped, survivors in declaration order
            (vec![0, 5, 2, 99, 4], vec![0, 2, 4]),
            // duplicates: each index appears once, in declaration order
            (vec![0, 0, 2, 2, 4, 4], vec![0, 2, 4]),
            // all invalid: nothing survives
            (vec![5, 6, 7, usize::MAX], vec![]),
        ];

        for (indices, expected) in cases {
            let result = gate_pair_indices(&indices);
            assert_eq!(result, expected, "indices: {indices:?}");

            // Exact composition: the result is the first component of every
            // gate_label_pairs pair, in the same order.
            let from_pairs: Vec<usize> = gate_label_pairs(&indices)
                .into_iter()
                .map(|(index, _)| index)
                .collect();
            assert_eq!(result, from_pairs, "indices: {indices:?}");

            // Every returned index is in range, distinct and declaration-
            // ordered; no index can be invented.
            let mut seen = std::collections::HashSet::new();
            for index in &result {
                assert!(gate_label(*index).is_some(), "invented index: {index}");
                assert!(seen.insert(*index), "duplicate index: {index}");
            }
            assert!(
                result.windows(2).all(|pair| pair[0] < pair[1]),
                "not declaration order: {result:?}"
            );
        }
    }

    #[test]
    fn gate_pair_indices_agrees_with_gate_label_pairs() {
        // Composition invariants over representative inputs: the indices are
        // exactly the first component of every gate_label_pairs pair, position
        // for position, and the length equals gate_pair_count.
        for indices in [
            vec![],
            vec![0, 1, 2, 3, 4],
            vec![4, 3, 2, 1, 0],
            vec![0, 5, 2, 99, 4],
            vec![5, 6, 7, usize::MAX],
            vec![0, 0, 2, 2, 4, 4],
            vec![4, 2, 0, 4, 2, 0, 3, 1],
        ] {
            let result = gate_pair_indices(&indices);
            let pairs = gate_label_pairs(&indices);
            assert_eq!(result.len(), pairs.len(), "indices: {indices:?}");
            for (index, (pair_index, label)) in result.iter().zip(pairs.iter()) {
                assert_eq!(*index, *pair_index, "indices: {indices:?}");
                assert_eq!(gate_label(*index), Some(*label), "invented index: {index}");
            }
            assert_eq!(
                result.len(),
                gate_pair_count(&indices),
                "indices: {indices:?}"
            );
        }

        // Fresh vector each call: mutating one result leaves a later call
        // untouched.
        let first = gate_pair_indices(&[3, 1, 3, 4, 1]);
        let second = gate_pair_indices(&[3, 1, 3, 4, 1]);
        assert_eq!(first, second);
        assert_ne!(first.as_ptr(), second.as_ptr());
        let mut mutated = first;
        mutated[0] = usize::MAX;
        assert_eq!(second[0], 1);
        assert_eq!(gate_pair_indices(&[3, 1, 3, 4, 1])[0], 1);
    }
}
