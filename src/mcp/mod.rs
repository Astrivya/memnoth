//! The MCP surface: serve the graph, register clients, prove the wire.
//!
//! The server is `memnoth-mcp`, and in this build it is a separate process
//! because its crate is not published in this repository (see the workspace
//! manifest). The CLI therefore does three things rather than one:
//!
//! * [`serve`] hands its stdio to the server, so a host that registered
//!   `memnoth mcp serve` gets the real server, not a shim.
//! * [`doctor`] reports what is registered, runs the server's own
//!   `--selftest`, and launches each stored client argv the way its host
//!   would, so "the config looks right", "the server answers" and "the
//!   host's own command starts" are never confused.
//! * [`add`] writes each client's own shape, preserving every entry it did not
//!   put there — and prefers `claude mcp add` when Claude Code owns its config.
//!
//! [`call`] is the escape hatch: every tool the server advertises is reachable
//! from a shell, which is what keeps the CLI from needing a second, smaller
//! implementation of the same questions.
//! ## Release note — local, read-only memory add-on
//!
//! The CLI ships a local, read-only memory add-on: the MCP server runs in
//! `MEMNOTH_MCP_READ_ONLY=1` mode, so hosts can query the graph and memory
//! without any tool being able to write to it. `memnoth mcp add` registers
//! clients with that flag set, and `memnoth mcp doctor` reports whether the
//! registered server is in read-only mode. The add-on is local only — it talks
//! to the on-disk graph and never reaches the cloud control plane.

pub mod apps;
pub(crate) mod clients;
pub(crate) mod health;
mod render;

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::{Map, Value, json};

use memnoth_capability::Profile;
use memnoth_mcp_client::{Client, StdioTransport};

use crate::context::AppContext;

pub use clients::{ClientKind, ClientStatus};
use clients::{Entry, Registration, SERVER_NAME};
pub use render::{
    render_add, render_call, render_doctor, render_exposes, render_host_test, render_list,
    render_logs, render_profile_set, render_profile_show, render_refresh, render_remove,
    render_restart, render_selftest, render_test, render_token,
};

/// MCP Apps declarations owned by [`apps`]. The live tool catalogue belongs to
/// `crates/memnoth-mcp`; these rows are the CLI-side registration point and
/// carry no authority to write anything.
pub const MCP_APPS_TOOLS: &[&str] = &[apps::TOOL_NAME];
/// UI resources served by [`apps`].
pub const MCP_APPS_RESOURCES: &[&str] = &[apps::SETUP_RESOURCE_URI];

/// How long `mcp call` waits for one reply from the server.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);

/// What `mcp doctor` found.
#[derive(Debug, Clone, Serialize)]
pub struct DoctorReport {
    /// Endpoint clients are registered against.
    pub url: String,
    /// Profile name this build would serve.
    pub profile: String,
    /// Where that profile came from. Registered host env wins; a CLI default
    /// is labelled so the known context.rs/server-default mismatch is visible.
    pub profile_source: String,
    /// How many tools that profile advertises.
    pub profile_tools: usize,
    /// Path to the server binary, when one was found.
    pub server: Option<String>,
    /// The server's own `--selftest` verdict. `None` when it could not be run.
    pub server_ok: Option<bool>,
    /// One line explaining the verdict, or why there is none.
    pub server_detail: String,
    /// Whether `MEMNOTH_MCP_TOKEN` is set. Never the value.
    pub token_present: bool,
    /// Token expiry (epoch milliseconds), when known without a network call.
    ///
    /// `None` on hosts that do not read the hosted token's claims: `mcp
    /// doctor` is a diagnostic and never mints a token to discover one.
    pub token_expires_at_ms: Option<i64>,
    /// Every client config that could be read.
    pub clients: Vec<ClientStatus>,
    /// Each registered stdio entry, launched exactly as its host would.
    pub host_launches: Vec<HostLaunch>,
    /// The published per-profile tool counts.
    pub tool_counts: Vec<Value>,
    /// Whether every folded check passed: server selftest, every readable
    /// client config, and every probed host launch (stdio and HTTP).
    /// `commands` turns a `false` here into a non-zero exit, so a red doctor
    /// line cannot hide behind exit 0.
    pub ok: bool,
}

/// One client registration, started from its own stored argv.
#[derive(Debug, Clone, Serialize)]
pub struct HostLaunch {
    /// Client name.
    pub client: String,
    /// The config file the argv was read from.
    pub path: String,
    /// Program and arguments, as written in that file.
    pub command: String,
    /// Whether the process started at all.
    pub started: bool,
    /// Whether `server/discover` or `initialize` answered with a version.
    pub initialized: bool,
    /// Tools the server advertised after the handshake.
    pub tool_count: usize,
    /// Whether `tools/list` answered with at least one tool. A handshake
    /// that answers but whose `tools/list` fails, never arrives, or returns
    /// zero tools is not ok: every registration this probe launches serves
    /// at least one tool, so zero is a broken advertisement, not health.
    pub tools_list_ok: bool,
    /// Epoch milliseconds when this probe snapshot was taken, when the probe
    /// ran. Compared against the config file's mtime to tell a snapshot of
    /// the current config from one a later edit superseded.
    pub probed_at_ms: Option<i64>,
    /// Protocol the initialize reply named, when it answered.
    pub protocol: Option<String>,
    /// Version the server reported in `serverInfo`, when it answered.
    pub server_version: Option<String>,
    /// Whether the stored argv starts the server read-only.
    pub read_only: Option<bool>,
    /// The verdict, or the first failure line.
    pub detail: String,
}

impl HostLaunch {
    /// Whether this probe proves a working launch: the process started, the
    /// handshake answered, and `tools/list` returned at least one tool.
    pub fn healthy(&self) -> bool {
        self.started && self.initialized && self.tools_list_ok
    }

    /// Whether this snapshot predates the config file it was read from, so
    /// it describes a config that may no longer exist. A snapshot with no
    /// timestamp is stale; an unreadable config is not evidence of a newer
    /// write and is not stale on this evidence alone.
    pub fn is_probe_stale(&self) -> bool {
        health::launch_is_stale(self)
    }
}

/// What `mcp add` wrote.
#[derive(Debug, Clone, Serialize)]
pub struct AddReport {
    /// Endpoint written. Empty for a local stdio registration.
    pub url: String,
    /// Profile the registration asks for.
    pub profile: String,
    /// Whether this registration launches a local process instead of dialing
    /// the cloud endpoint.
    pub local: bool,
    /// The command a local registration launches.
    pub command: Option<String>,
    /// The vault a local registration serves.
    pub vault: Option<String>,
    /// Whether anything was actually written.
    pub dry_run: bool,
    /// Whether the local registration is read-only. False for a cloud
    /// registration, where the flag has no meaning.
    pub read_only: bool,
    /// Whether a token was available.
    pub token_used: bool,
    /// One row per client acted on.
    pub results: Vec<ClientStatus>,
    /// Manual registrations for clients this build does not write.
    pub snippets: Vec<String>,
    /// Read-back and server/discover proof for what was written. `None` on a dry run.
    pub verification: Option<VerificationReport>,
}

/// One written client config, read back after `mcp add`.
#[derive(Debug, Clone, Serialize)]
pub struct ClientVerification {
    /// Client name.
    pub client: String,
    /// The config file that was read.
    pub path: String,
    /// Whether the `memnoth` entry is present and points at the requested URL.
    pub config_ok: bool,
    /// Whether the server answered `server/discover` for this run.
    pub initialized: bool,
    /// The status detail from the read-back.
    pub detail: String,
}

/// Proof that `mcp add` wrote something a server actually answers.
#[derive(Debug, Clone, Serialize)]
pub struct VerificationReport {
    /// Config read-back and server/discover both succeeded.
    pub ok: bool,
    /// Whether any per-client probe actually ran (a stored stdio argv spawn
    /// or an HTTP discover round trip). `false` means verification could not
    /// be attempted at all — reported, but not folded into the exit code the
    /// way an attempted-and-failed probe is.
    pub attempted: bool,
    /// Whether every probed client answered. Never inherited from one
    /// client's probe to the others.
    pub initialized: bool,
    /// The server binary used, when one was found.
    pub server: Option<String>,
    /// One line explaining the verdict.
    pub detail: String,
    /// One row per client written.
    pub clients: Vec<ClientVerification>,
}

/// What `mcp remove` wrote.
#[derive(Debug, Clone, Serialize)]
pub struct RemoveReport {
    /// One row per client acted on.
    pub results: Vec<ClientStatus>,
    /// Manual removals for clients this build does not write.
    pub snippets: Vec<String>,
}

/// What `mcp list` found.
#[derive(Debug, Clone, Serialize)]
pub struct ListReport {
    /// Endpoint clients are registered against.
    pub url: String,
    /// Whether `MEMNOTH_MCP_TOKEN` is set.
    pub token_present: bool,
    /// Every client config that could be read.
    pub clients: Vec<ClientStatus>,
    /// Typed wiring per client name, for a reader that should not parse
    /// [`ClientStatus::detail`].
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub registrations: std::collections::BTreeMap<String, Registration>,
}

/// The verdict of one expected-denial probe: a mutating tool called against
/// a read-only registration, where policy is supposed to refuse it.
#[derive(Debug, Clone, Serialize)]
pub struct DenialReport {
    /// The mutating tool the probe attempted.
    pub tool: String,
    /// True when the server refused the call as expected.
    pub denied: bool,
    /// The rule that refused it, or why the expectation did not hold.
    pub reason: String,
}

/// What `mcp test` found.
#[derive(Debug, Clone, Serialize)]
pub struct TestReport {
    /// Whether tools/list succeeded.
    pub tools_list_ok: bool,
    /// Number of tools advertised.
    pub tool_count: usize,
    /// The advertised tool names, when tools/list succeeded. Names only: no
    /// schema, argument, or result is ever uploaded with a receipt.
    pub tools: Vec<String>,
    /// What the MCP server called itself during `server/discover`.
    pub server_name: String,
    /// The MCP server's own version, which is not the CLI's version.
    pub server_version: String,
    /// The MCP revision the server actually negotiated.
    pub protocol_version: String,
    /// Whether the real tool call succeeded.
    pub call_ok: bool,
    /// The tool that was called; empty when the test never got far enough to
    /// choose one (no binary, failed server/discover, failed `tools/list`).
    pub tool_called: String,
    /// The call result or error.
    pub call_result: Value,
    /// The configured hosted endpoint. Kept for scripts that read it, but it
    /// is NOT what this test reached: see `server`.
    pub url: String,
    /// What the test actually talked to: the local `memnoth-mcp` binary over
    /// stdio. Printed instead of `url`, which named the cloud endpoint while
    /// the probe never left the machine.
    pub server: String,
    /// Profile used.
    pub profile: String,
    /// Expected-denial probe under a read-only registration, when one was run.
    pub expected_denial: Option<DenialReport>,
}

/// Verification of one client's actually registered local MCP entry.
///
/// The CLI launches the argv, env and cwd stored in that client's own config,
/// not a reconstructed default, and labels the receipt with that harness.
#[derive(Debug, Clone, Serialize)]
pub struct HostTestReport {
    /// Canonical client name (`claude`, `codex`, ...).
    pub client: String,
    /// Receipt harness label (`claude-code`, `codex`, ...).
    pub harness: String,
    /// Config file that holds the registered entry.
    pub config_path: String,
    /// Registered command and arguments (env values are not printed).
    pub command: String,
    /// Host state observed when the check started.
    pub host_state: String,
    /// Whether the host's own switch had the entry enabled.
    pub enabled: Option<bool>,
    /// Whether the entry was parked by Memnoth rather than native-disabled.
    pub parked: bool,
    /// Scope the entry lives at.
    pub scope: Option<String>,
    /// The probe report from launching that stored configuration.
    pub report: TestReport,
}

/// What `mcp selftest` found.
#[derive(Debug, Clone, Serialize)]
pub struct SelftestReport {
    /// The binary that was run.
    pub server: String,
    /// Whether it exited zero.
    pub ok: bool,
    /// Its exit code, when it had one.
    pub exit_code: Option<i32>,
    /// Captured stdout.
    pub stdout: String,
    /// Captured stderr.
    pub stderr: String,
}

/// What `mcp token` returned.
#[derive(Debug, Clone, Serialize)]
pub struct TokenReport {
    /// The MCP access token.
    pub token: String,
    /// Token type.
    pub token_type: String,
    /// Lifetime in seconds.
    pub expires_in: u64,
    /// MCP server URL.
    pub mcp_url: String,
    /// Project context bound into the token claims, when requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Team context bound into the token claims, when requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// Expiry timestamp (epoch milliseconds).
    pub expires_at_ms: i64,
}

/// One host's outcome from `mcp refresh`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct HostTokenRefresh {
    /// Canonical client name.
    pub client: String,
    /// Config file inspected or rewritten.
    pub path: String,
    /// `updated`, `skipped` or `failed`.
    pub status: String,
    /// What happened, without the bearer value.
    pub detail: String,
}

/// What `mcp refresh` did across host configs. Never carries the token.
#[derive(Debug, Clone, Serialize)]
pub struct McpRefreshReport {
    /// Hosted MCP endpoint the refreshed token is for.
    pub endpoint: String,
    /// Project context bound into the refreshed token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Team context bound into the refreshed token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_id: Option<String>,
    /// When the refreshed token expires (epoch milliseconds).
    pub expires_at_ms: i64,
    /// Number of configs whose stored bearer was updated.
    pub updated: usize,
    /// Number of configs skipped without writing (local, unregistered, env-backed...).
    pub skipped: usize,
    /// Number of configs that failed to update.
    pub failed: usize,
    /// Per-client outcomes.
    pub clients: Vec<HostTokenRefresh>,
}

/// What `mcp logs` returned.
#[derive(Debug, Clone, Serialize)]
pub struct LogsReport {
    pub sessions: Vec<SessionLogEntry>,
    pub profile: String,
    pub url: String,
}

/// A single session's log entry.
#[derive(Debug, Clone, Serialize)]
pub struct SessionLogEntry {
    pub session: String,
    pub status: String,
    pub events: Vec<LogEvent>,
}

/// One event in the session log.
#[derive(Debug, Clone, Serialize)]
pub struct LogEvent {
    /// Age at probe time, in milliseconds. The server does not send a wall
    /// clock timestamp; printing one would be invented precision.
    pub age_ms: u64,
    /// Event kind (`prompt`, `tool`, `notice`, …) from the server.
    pub kind: String,
    /// Bounded diagnostic detail, when the event carried one.
    pub detail: Option<String>,
}

/// What `mcp profile show` returned.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileShowReport {
    pub profile: String,
    pub source: String,
}

/// What `mcp profile set` returned.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileSetReport {
    pub profile: String,
    pub updated: bool,
}

/// What `mcp exposes` returned.
#[derive(Debug, Clone, Serialize)]
pub struct ExposesReport {
    pub profiles: Vec<ProfileExposure>,
}

/// One profile's exposure.
#[derive(Debug, Clone, Serialize)]
pub struct ProfileExposure {
    pub profile: String,
    pub tool_count: usize,
    /// Bytes of the advertised *name* list — honestly named. The wire
    /// `tools/list` payload carries full schemas and is an order of
    /// magnitude larger; only a live server can measure that, and this
    /// report is computed without spawning one.
    #[serde(rename = "name_list_bytes", alias = "tools_list_bytes")]
    pub name_list_bytes: usize,
    pub tools: Vec<String>,
}

/// What `mcp restart` returned.
#[derive(Debug, Clone, Serialize)]
pub struct RestartReport {
    pub success: bool,
    pub message: String,
    pub server: Option<String>,
}
/// `memnoth mcp serve`.
/// `memnoth mcp serve`.
///
/// Inherits this process's stdio, which is the whole point: the host that
/// spawned the CLI is the host that talks to the server, and a proxy in between
/// would add a second framing implementation to a protocol whose framing is the
/// thing that breaks.
/// A spawned server killed when its wrapper goes away for any reason other
/// than the server exiting on its own. Killing an already-exited child is a
/// harmless error, so the normal path (wait, then drop) needs no special case.
struct KillOnDrop(std::process::Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn serve(
    ctx: &AppContext,
    http: bool,
    db: Option<PathBuf>,
    profile: Option<Profile>,
) -> Result<()> {
    let binary = require_server(ctx)?;
    let profile = resolve_profile(ctx, profile)?;
    if profile == Profile::Agent && !http {
        bail!("the agent profile needs the HTTP transport; use `memnoth mcp serve --http`");
    }
    // One vault, named here, resolved to an absolute path once. The child is
    // started in `ctx.root`, so a relative `--db` would otherwise name a
    // different file than the same `--db` meant in this shell. There is no
    // fallback to a home-wide store: `ctx.vault_path` is this invocation's
    // resolved vault, which is already the explicit `--vault`, `MEMNOTH_VAULT`,
    // or the configured path.
    let db = absolute_vault(db.unwrap_or_else(|| ctx.vault_path.clone()))?;

    let mut command = std::process::Command::new(&binary);
    // std::process::Command inherits the parent environment by default. This
    // preserves the host registration's MEMNOTH_MCP_READ_ONLY value; do not
    // call env_clear here or override it, since mcp add owns that setting.
    command.arg("--db").arg(&db);
    if http {
        command.arg("--http");
    }
    // `--root` names the workspace. Without these two, the server answered from
    // whatever directory the person's shell happened to be in, which is how a
    // `kg_*` call came back pointing at `CLI/.memnoth` while it was asked about
    // `web/`.
    command.current_dir(&ctx.root);
    command.env("MEMNOTH_MCP_WORKSPACE", ctx.root.display().to_string());
    // The child resolves state under the same home this invocation did, even
    // when the host launched us with a bare environment.
    command.env("MEMNOTH_HOME", ctx.home.display().to_string());
    command.env("MEMNOTH_MCP_PROFILE", profile.name());
    let child = command
        .spawn()
        .with_context(|| format!("cannot start the MCP server at {}", binary.display()))?;
    // Sync any local MCP ledger activity accumulated since the last CLI run.
    // Off-thread so a host launching the server never waits on the network;
    // the child exit below syncs the calls made during this server's life.
    {
        let sync_ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("memnoth-mcp-sync".to_string())
            .spawn(move || {
                let _ = crate::report::sync_local_mcp(&sync_ctx);
            });
    }
    // Orphan guard: if this wrapper exits early (error return, panic unwind)
    // the server child must not outlive it holding the host's stdio pipes.
    // There is no Windows job-object pattern in this tree to inherit, so the
    // kill is explicit in `Drop`. SIGKILL of the wrapper itself cannot be
    // caught by any in-process guard; hosts reap the pipe group in that case.
    let mut child = KillOnDrop(child);
    // Record this exact child so `mcp restart` can stop *this* server instead
    // of every process whose command line happens to mention memnoth-mcp.
    let pid_file = pid_path(ctx, SERVER_NAME);
    let pid = child.0.id();
    let _ = record_pid(&pid_file, pid);
    let status = child
        .0
        .wait()
        .with_context(|| format!("cannot wait for {}", binary.display()))?;
    clear_pid(&pid_file, pid);
    let _ = crate::report::sync_local_mcp(ctx);
    if !status.success() {
        match status.code() {
            Some(code) => bail!("the MCP server exited with code {code}"),
            None => bail!("the MCP server was terminated by a signal"),
        }
    }
    Ok(())
}

/// One vault path, absolute and named, or a refusal.
///
/// The server is scoped to a single explicit vault (W3-11). Both the path a
/// registration writes and the path a spawned server is handed go through here,
/// so a relative path cannot resolve against two different working directories,
/// and a directory cannot be registered as if it were a vault file.
fn absolute_vault(path: PathBuf) -> Result<PathBuf> {
    if path.as_os_str().to_string_lossy().trim().is_empty() {
        bail!("no vault named; pass `--db <vault>` or let the CLI resolve one");
    }
    let absolute = std::path::absolute(&path)
        .with_context(|| format!("cannot resolve the vault path {}", path.display()))?;
    if absolute.is_dir() {
        bail!(
            "the vault path {} is a directory; name the vault file itself (for example {})",
            absolute.display(),
            absolute.join("vault.db").display()
        );
    }
    Ok(absolute)
}

/// `memnoth mcp doctor`.
/// Read `MEMNOTH_MCP_PROFILE` from one host's stored env. Pure so a typo in
/// a registration cannot silently widen the profile `doctor` reports.
fn profile_from_registered_env(env: &BTreeMap<String, String>) -> Option<Profile> {
    env.get("MEMNOTH_MCP_PROFILE")
        .and_then(|name| Profile::from_name(name))
}

/// The profile a registered host will actually start, read from the stored
/// env rather than assumed from the CLI default. `mcp add` writes
/// `MEMNOTH_MCP_PROFILE` into each host entry; that is the profile a client
/// sees, so `doctor` must report and selftest the same one.
fn doctor_profile(ctx: &AppContext) -> Result<(Profile, String)> {
    if let Some(home) = clients::home_dir() {
        for kind in ClientKind::ALL {
            let Some(launch) = clients::registered_launch(kind, &home, Some(&ctx.root)) else {
                continue;
            };
            if let Some(profile) = profile_from_registered_env(&launch.env) {
                let name = launch.env["MEMNOTH_MCP_PROFILE"].clone();
                return Ok((
                    profile,
                    format!(
                        "{} registration env (MEMNOTH_MCP_PROFILE={name})",
                        kind.name()
                    ),
                ));
            }
        }
    }
    // No registration named a profile: the CLI context default is the answer,
    // and a typo there is an error to report, not a silent widening to Full.
    let name = ctx.profile();
    let profile = Profile::from_name(&name).with_context(|| {
        format!(
            "unknown tool profile `{name}` (from MEMNOTH_MCP_PROFILE or config); valid: micro, memory, coord, code, full, agent"
        )
    })?;
    Ok((profile, format!("CLI default `{name}`")))
}

/// The profile an explicit flag or the CLI context names, or an error.
///
/// No silent `Full` fallback: a typo'd profile that quietly widens a probe
/// to every tool is worse than a refused probe.
pub(crate) fn resolve_profile(ctx: &AppContext, explicit: Option<Profile>) -> Result<Profile> {
    if let Some(profile) = explicit {
        return Ok(profile);
    }
    let name = ctx.profile();
    Profile::from_name(&name).with_context(|| {
        format!(
            "unknown tool profile `{name}` (from MEMNOTH_MCP_PROFILE or config); valid: micro, memory, coord, code, full, agent"
        )
    })
}

/// The primary `kg_*` tools advertised directly; the rest of the family is
/// reached through `kg_more`. Mirrors `crates/memnoth-mcp/src/visible.rs`
/// (`KG_PRIMARY`), whose parity test pins the two lists together; this crate
/// cannot depend on the server crate, so the projection is restated here
/// from the capability table plus that one list.
const KG_PRIMARY_ADVERTISED: &[&str] = &[
    "kg_index",
    "kg_search",
    "kg_def",
    "kg_refs",
    "kg_impact",
    "kg_trace",
    "kg_explore",
    "kg_status",
    "kg_changes",
    "kg_callees",
    "kg_dead",
];

/// Tools that refuse while the server is read-only, restated from the server
/// catalogue for the same reason [`KG_PRIMARY_ADVERTISED`] is: this crate
/// cannot depend on the server crate. Only membership matters here — a host
/// with a deny list is told not to offer these names on a read-only
/// registration, so it never prompts for a call the server would refuse.
/// Tools that still serve while read-only are deliberately absent, including
/// the search tools whose access counters make their wire annotations say
/// otherwise.
const READ_ONLY_REFUSED_TOOLS: &[&str] = &[
    "mem_add_fact",
    "mem_forget",
    "mem_ingest",
    "mem_merge",
    "mem_supersede",
    "coord_claim",
    "coord_heartbeat",
    "coord_join",
    "coord_leave",
    "coord_release",
    "coord_send",
    "coord_task_claim",
    "coord_task_create",
];

/// Writes the server deliberately allows while read-only (its own
/// `READ_ONLY_EXEMPT_TOOLS`): `kg_index` only rebuilds the disposable code
/// graph cache. A host deny list must not hide it and a test probe may call it.
const READ_ONLY_ALLOWED_WRITES: &[&str] = &["kg_index"];

/// The refused-while-read-only tools one profile advertises, in the sorted
/// order [`advertised_names`] already returns.
fn read_only_disabled_tools(profile: Profile) -> Vec<String> {
    advertised_names(profile, web_research_enabled())
        .into_iter()
        .filter(|name| READ_ONLY_REFUSED_TOOLS.contains(&name.as_str()))
        .collect()
}

/// Whether web-research tools are opted into, mirroring
/// `crates/memnoth-mcp/src/web.rs::enabled`.
fn web_research_enabled() -> bool {
    matches!(
        std::env::var("MEMNOTH_WEB_RESEARCH").as_deref(),
        Ok("1" | "true" | "yes" | "on")
    )
}

/// The tools one profile *advertises*, as names: capability membership with
/// the server's two projections applied — the KG collapse to its primary
/// eleven plus `kg_more` when the family overflows twelve, and the
/// web-research opt-out. Pure in `web_enabled` so tests need no env mutation.
fn advertised_names(profile: Profile, web_enabled: bool) -> Vec<String> {
    let mut names: Vec<String> = profile
        .tool_names()
        .into_iter()
        .map(String::from)
        .filter(|name| web_enabled || !matches!(name.as_str(), "web_search" | "web_fetch"))
        .collect();
    let permitted_kg = names.iter().filter(|name| name.starts_with("kg_")).count();
    if permitted_kg > 12 {
        let hidden: Vec<String> = names
            .iter()
            .filter(|name| {
                name.starts_with("kg_") && !KG_PRIMARY_ADVERTISED.contains(&name.as_str())
            })
            .cloned()
            .collect();
        if !hidden.is_empty() {
            names.retain(|name| {
                !name.starts_with("kg_") || KG_PRIMARY_ADVERTISED.contains(&name.as_str())
            });
            names.push("kg_more".to_string());
        }
    }
    names.sort();
    names.dedup();
    names
}

const ADVERTISED_PROFILES: [Profile; 5] = [
    Profile::Micro,
    Profile::Memory,
    Profile::Coord,
    Profile::Code,
    Profile::Full,
];

fn advertised_profile_names() -> Vec<(String, Vec<String>)> {
    let web_enabled = web_research_enabled();
    ADVERTISED_PROFILES
        .into_iter()
        .map(|profile| {
            (
                profile.name().to_string(),
                advertised_names(profile, web_enabled),
            )
        })
        .collect()
}

/// The tool count reported for one profile. It uses the same advertised-name
/// projection as the per-profile table, so the `profile:` line agrees with
/// `tools/list` after the KG collapse and web-research opt-out.
fn advertised_tool_count(profile: Profile) -> usize {
    advertised_names(profile, web_research_enabled()).len()
}

pub fn doctor(ctx: &AppContext) -> Result<DoctorReport> {
    let (profile, profile_source) = doctor_profile(ctx)?;
    let server = ctx.mcp_binary();

    let (server_ok, server_detail) = match &server {
        None => (
            None,
            "no memnoth-mcp binary: build `crates/memnoth-mcp` or set MEMNOTH_MCP_BIN".to_string(),
        ),
        Some(path) => match run_selftest(path, ctx, profile) {
            Ok(report) => (Some(report.ok), summarize(&report)),
            Err(error) => (Some(false), format!("cannot run the server: {error:#}")),
        },
    };

    // Advertised counts, not table counts: the KG collapse (`kg_more`) and
    // the web-research opt-out shape what a host actually sees.
    let tool_counts = advertised_profile_names()
        .into_iter()
        .map(|(name, tools)| json!({ "profile": name, "tools": tools.len() }))
        .collect();

    let clients = match clients::home_dir() {
        Some(home) => ClientKind::ALL
            .into_iter()
            .map(|kind| clients::status_for_workspace(kind, &home, Some(&ctx.root), &ctx.mcp_url()))
            .collect(),
        None => Vec::new(),
    };
    let host_launches = probe_host_launches(ctx);

    // `mcp doctor` is a diagnostic, not a token purchase: minting here would
    // reserve hosted call budget (and consume wallet capacity) just to read an
    // expiry. The expiry is shown by `mcp token`, the command that actually
    // mints the bearer.
    let token_expires_at_ms = None;

    let ok = server_ok != Some(false)
        && clients.iter().all(|client| client.ok)
        && host_launches.iter().all(HostLaunch::healthy);

    Ok(DoctorReport {
        url: ctx.mcp_url(),
        profile: profile.name().to_string(),
        profile_source,
        profile_tools: advertised_tool_count(profile),
        server: server.map(|path| path.display().to_string()),
        server_ok,
        server_detail,
        token_present: ctx.mcp_token().is_some(),
        token_expires_at_ms,
        clients,
        host_launches,
        tool_counts,
        ok,
    })
}

/// How long one client gets to answer a handshake before it is stopped.
const HOST_LAUNCH_TIMEOUT: Duration = Duration::from_secs(8);

/// Launch every registered stdio entry the way its host does, with no TTY.
///
/// Remote registrations have no argv to launch and are left to the clients
/// section. One dead config must not hide the others, so each result is a row.
fn probe_host_launches_impl(ctx: &AppContext) -> Vec<HostLaunch> {
    let Some(home) = clients::home_dir() else {
        return Vec::new();
    };
    // Parallel: six sequential 8s handshakes made `doctor` and the `/mcps`
    // `d` probe take most of a minute on a machine with one dead entry.
    // Each probe keeps its own timeout, so the wall clock is one timeout,
    // not six. Results are collected per kind and restored to ALL order.
    let mut slots: Vec<Option<HostLaunch>> = vec![None; ClientKind::ALL.len()];
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for (index, kind) in ClientKind::ALL.into_iter().enumerate() {
            let launch = clients::registered_launch(kind, &home, Some(&ctx.root));
            let http = clients::registered_http(kind, &home, Some(&ctx.root));
            if launch.is_none() && http.is_none() {
                continue;
            }
            let path = kind
                .config_path_for(&home, Some(&ctx.root))
                .display()
                .to_string();
            handles.push((
                index,
                scope.spawn(move || {
                    if let Some(launch) = launch {
                        run_host_launch(kind.name(), path.clone(), launch, ctx)
                    } else {
                        run_http_launch(kind.name(), path, http.expect("checked above"))
                    }
                }),
            ));
        }
        for (index, handle) in handles {
            if let Ok(launch) = handle.join() {
                slots[index] = Some(launch);
            }
        }
    });
    slots.into_iter().flatten().collect()
}

/// Probe one HTTP registration with a real `server/discover` round trip,
/// resolving its `token_env` (when set) from this process's environment.
fn run_http_launch(client: &str, path: String, http: clients::RegisteredHttp) -> HostLaunch {
    let mut base = HostLaunch {
        client: client.to_string(),
        path: path.clone(),
        command: http.url.clone(),
        started: false,
        initialized: false,
        tool_count: 0,
        tools_list_ok: false,
        probed_at_ms: Some(crate::session::now_ms()),
        protocol: None,
        server_version: None,
        read_only: None,
        detail: String::new(),
    };
    let mut headers = resolve_probe_headers(&http.headers);
    if client == ClientKind::Codex.name() {
        for (name, value) in codex_env_http_header_values(Path::new(&path)) {
            headers.entry(name).or_insert(value);
        }
    }
    let transport = match memnoth_mcp_client::HttpTransport::new(
        http.url.clone(),
        headers,
        http.token_env.clone(),
    ) {
        Ok(transport) => transport,
        Err(error) => {
            base.detail = format!("cannot build HTTP probe: {error:#}");
            return base;
        }
    };
    // `started` here means the connection was attempted, not that a process
    // was spawned — there is no local process to start. The stdio probe
    // reserves the flag for a successful spawn; both keep `healthy()` honest
    // because it also requires `initialized` and `tools_list_ok`.
    base.started = true;
    match Client::connect(Box::new(transport), HOST_LAUNCH_TIMEOUT) {
        Ok(mut connected) => {
            base.initialized = true;
            base.protocol = Some(connected.server().protocol.clone());
            base.server_version = Some(connected.server().version.clone());
            match connected.refresh_tools() {
                Ok(tools) => {
                    base.tool_count = tools.len();
                    base.tools_list_ok = !tools.is_empty();
                    base.detail = if base.tools_list_ok {
                        format!("{} answered · {} tools", "server/discover", base.tool_count)
                    } else {
                        format!(
                            "{} answered · 0 tools (tools/list returned no tools)",
                            "server/discover"
                        )
                    };
                }
                Err(error) => {
                    base.tool_count = 0;
                    base.tools_list_ok = false;
                    base.detail = format!(
                        "{} answered · tools/list failed: {error:#}",
                        "server/discover"
                    );
                }
            }
            base.probed_at_ms = Some(crate::session::now_ms());
            base
        }
        Err(error) => {
            base.probed_at_ms = Some(crate::session::now_ms());
            base.detail = format!("HTTP probe failed: {error:#}");
            base
        }
    }
}

/// The host's own read-only switch, read from the stored env rather than
/// assumed from the CLI's defaults. `None` means the host did not set it.
fn read_only_flag(launch: &clients::RegisteredLaunch) -> Option<bool> {
    launch
        .env
        .get("MEMNOTH_MCP_READ_ONLY")
        .map(|value| value == "1")
}

/// Run one stored argv, send the initialization handshake, and read the answer.
fn run_host_launch(
    client: &str,
    path: String,
    launch: clients::RegisteredLaunch,
    ctx: &AppContext,
) -> HostLaunch {
    let command = launch.argv.join(" ");
    // Honour the directory the host's own config names, falling back to this
    // workspace when the entry names none — exactly what `launch_cwd_for`
    // decides, so a probe never silently substitutes its own directory.
    let cwd = clients::launch_cwd_for(&launch, &ctx.root);
    if let Some(missing) = clients::missing_registered_vault(&launch, &ctx.root) {
        return HostLaunch {
            client: client.to_string(),
            path,
            command,
            started: false,
            initialized: false,
            tool_count: 0,
            tools_list_ok: false,
            probed_at_ms: Some(crate::session::now_ms()),
            protocol: None,
            server_version: None,
            read_only: read_only_flag(&launch),
            detail: format!(
                "stale registration: vault `{}` not found; refused to launch so no empty vault is created - re-run `mn mcp add --local` or restore the vault",
                missing.display()
            ),
        };
    }
    let mut process = Command::new(&launch.argv[0]);
    process
        .args(&launch.argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in &launch.env {
        process.env(key, value);
    }
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => {
            return HostLaunch {
                client: client.to_string(),
                path,
                command,
                started: false,
                initialized: false,
                tool_count: 0,
                tools_list_ok: false,
                probed_at_ms: Some(crate::session::now_ms()),
                protocol: None,
                server_version: None,
                read_only: read_only_flag(&launch),
                detail: format!("cannot start: {error}"),
            };
        }
    };

    // A full-profile `tools/list` is larger than a pipe buffer. Drain both
    // pipes while the process runs, or a healthy server blocks on write and
    // the check reports the one failure it invented.
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
    let (stderr_tx, stderr_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        let _ = stdout_tx.send(buffer);
    });
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        let _ = stderr_tx.send(buffer);
    });

    if let Some(mut stdin) = child.stdin.take() {
        for request in [
            // The stateless probe first: it is the one this server answers for
            // a modern host, and it names the revision before any tool call.
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "server/discover",
                "params": {
                    "clientInfo": {"name": "memnoth-doctor", "version": env!("CARGO_PKG_VERSION")}
                }
            }),
            // Kept for hosts on the older lifecycle: one dead config must not
            // hide a server that still answers `initialize`.
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {"name": "memnoth-doctor", "version": env!("CARGO_PKG_VERSION")}
                }
            }),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list", "params": {}}),
        ] {
            if serde_json::to_writer(&mut stdin, &request).is_err()
                || stdin.write_all(b"\n").is_err()
            {
                break;
            }
        }
        // EOF is how a host says it is done; a server that only answers while a
        // terminal stays open would look healthy here and fail in every client.
    }

    let deadline = Instant::now() + HOST_LAUNCH_TIMEOUT;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }

    let stdout = stdout_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();
    let stderr = stderr_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();
    let replies: Vec<Value> = String::from_utf8_lossy(&stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let discover = replies
        .iter()
        .find(|reply| {
            reply.get("id").and_then(Value::as_i64) == Some(1)
                && reply.pointer("/result/protocolVersions").is_some()
        })
        .and_then(|reply| reply.get("result"));
    let init = replies
        .iter()
        .find(|reply| {
            reply.get("id").and_then(Value::as_i64) == Some(2)
                && reply.pointer("/result/protocolVersion").is_some()
        })
        .and_then(|reply| reply.get("result"));
    let initialized = discover.is_some() || init.is_some();
    // The stateless revision named by server/discover wins; only a host still
    // on the lifecycle handshake needs the initialize protocolVersion.
    let protocol = discover
        .and_then(|result| result.get("protocolVersions"))
        .and_then(Value::as_array)
        .and_then(|versions| versions.first())
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            init.and_then(|result| result.get("protocolVersion"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let server_version = discover
        .or(init)
        .and_then(|result| result.get("serverInfo"))
        .and_then(|info| info.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let tools_outcome = health::tools_list_outcome(&replies);
    let tool_count = tools_outcome.tool_count;
    let tools_list_ok = tools_outcome.ok;
    let handshake = if discover.is_some() {
        "server/discover"
    } else {
        "initialize"
    };
    // Precedence: a server that answered is `initialized` even if it then
    // had to be killed at the deadline — the same rule the TUI probe uses,
    // so doctor and `/mcps` never disagree about one launch. An answered
    // handshake whose `tools/list` failed, never arrived, or came back
    // empty names that failure instead of the answered line: initialized
    // without tools is not ok.
    let detail = if initialized && tools_list_ok {
        format!("{handshake} answered · {tool_count} tools")
    } else if initialized {
        if let Some(error) = &tools_outcome.error {
            format!("{handshake} answered · tools/list failed: {error}")
        } else if tools_outcome.has_tools_array {
            format!("{handshake} answered · 0 tools")
        } else {
            format!("{handshake} answered · tools/list did not answer")
        }
    } else if timed_out {
        format!("did not answer within {}s", HOST_LAUNCH_TIMEOUT.as_secs())
    } else {
        String::from_utf8_lossy(&stderr)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "started but did not answer initialize".to_string())
    };
    HostLaunch {
        client: client.to_string(),
        path,
        command,
        started: true,
        initialized,
        tool_count,
        tools_list_ok,
        probed_at_ms: Some(crate::session::now_ms()),
        protocol,
        server_version,
        read_only: read_only_flag(&launch),
        detail,
    }
}

/// Launch every registered host server exactly as its config says. Exposed so
/// the `/mcps` surface can show connection truth, not just config presence.
pub fn probe_host_launches(ctx: &AppContext) -> Vec<HostLaunch> {
    probe_host_launches_impl(ctx)
}

/// How long one Connect-host verify handshake may take before it is a
/// failure. Shorter than the doctor probe's budget: this answers a key
/// press, and a server that needs longer is reported, not waited for.
const HOST_VERIFY_TIMEOUT: Duration = Duration::from_secs(5);

/// The outcome of one Connect-host verify: the exact written command,
/// launched and handed an `initialize` + `tools/list`.
#[derive(Debug, Clone)]
pub struct HostVerify {
    /// Client name.
    pub client: String,
    /// Whether the handshake answered and `tools/list` returned tools.
    pub ok: bool,
    /// Tools the server advertised, from the handshake itself.
    pub tool_count: usize,
    /// Wall-clock milliseconds the round trip took.
    pub elapsed_ms: u64,
    /// `serverInfo.version` from the initialize reply, when it answered.
    pub server_version: Option<String>,
    /// The verdict, or the first failure line.
    pub detail: String,
}

/// What one set of JSON-RPC reply lines proves, before any wording.
#[derive(Debug, Default)]
struct VerifyParse {
    initialized: bool,
    server_version: Option<String>,
    tool_count: usize,
    tools_ok: bool,
    first_error: Option<String>,
}

/// Read an initialize (id 1) and tools/list (id 2) out of captured reply
/// lines. Pure so the canned-line tests pin the parser without spawning.
fn parse_verify_replies(replies: &[Value]) -> VerifyParse {
    let mut parsed = VerifyParse::default();
    for reply in replies {
        let id = reply.get("id").and_then(Value::as_i64);
        if let Some(message) = reply
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            && parsed.first_error.is_none()
        {
            parsed.first_error = Some(
                message
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
            );
        }
        match id {
            Some(1) => {
                if let Some(result) = reply.get("result")
                    && result.pointer("/serverInfo/version").is_some()
                {
                    parsed.initialized = true;
                    parsed.server_version = result
                        .pointer("/serverInfo/version")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                }
            }
            Some(2) => {
                if let Some(tools) = reply.pointer("/result/tools").and_then(Value::as_array) {
                    parsed.tool_count = tools.len();
                    parsed.tools_ok = !tools.is_empty();
                }
            }
            _ => {}
        }
    }
    parsed
}

/// Verify one host's registration by launching exactly what its config
/// launches: the stored argv and env, an `initialize` naming this TUI, then
/// `tools/list`, inside [`HOST_VERIFY_TIMEOUT`]. Infallible — every failure
/// is the `detail` of a not-ok result, so a worker thread can send it
/// straight back. A remote (http) entry has no process to launch and is
/// reported as such rather than probed through a different door.
pub fn verify_host(
    ctx: &AppContext,
    kind: ClientKind,
    workspace: Option<&Path>,
    home_override: Option<PathBuf>,
) -> HostVerify {
    let started = Instant::now();
    let fail = |detail: String| HostVerify {
        client: kind.name().to_string(),
        ok: false,
        tool_count: 0,
        elapsed_ms: started.elapsed().as_millis() as u64,
        server_version: None,
        detail,
    };
    let home = match home_override {
        Some(home) => home,
        None => match clients::home_dir() {
            Some(home) => home,
            None => return fail("no home directory to locate the host config".to_string()),
        },
    };
    let Some(launch) = clients::registered_launch(kind, &home, workspace) else {
        return if clients::registered_http(kind, &home, workspace).is_some() {
            fail("registered over http; stdio verify does not apply".to_string())
        } else {
            fail("no memnoth entry in this host's config yet".to_string())
        };
    };
    if launch.argv.is_empty() {
        return fail("the registered entry names no command".to_string());
    }
    if let Some(missing) = clients::missing_registered_vault(&launch, &ctx.root) {
        return fail(format!(
            "stale registration: vault `{}` not found; refused to launch so no empty vault is created - re-run `mn mcp add --local` or restore the vault",
            missing.display()
        ));
    }
    let cwd = clients::launch_cwd_for(&launch, &ctx.root);
    let mut process = Command::new(&launch.argv[0]);
    process
        .args(&launch.argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in &launch.env {
        process.env(key, value);
    }
    let mut child = match process.spawn() {
        Ok(child) => child,
        Err(error) => return fail(format!("cannot start `{}`: {error}", launch.argv[0])),
    };
    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
    let (stderr_tx, stderr_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stdout_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        let _ = stdout_tx.send(buffer);
    });
    std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr_pipe.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        let _ = stderr_tx.send(buffer);
    });
    if let Some(mut stdin) = child.stdin.take() {
        for request in [
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {"name": "memnoth-tui", "version": env!("CARGO_PKG_VERSION")}
                }
            }),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        ] {
            if serde_json::to_writer(&mut stdin, &request).is_err()
                || stdin.write_all(b"\n").is_err()
            {
                break;
            }
        }
        // stdin drops here: EOF ends the exchange, exactly as a host
        // closing the server would.
    }
    let deadline = Instant::now() + HOST_VERIFY_TIMEOUT;
    let mut timed_out = false;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => {
                timed_out = true;
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
    }
    let stdout = stdout_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();
    let stderr = stderr_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();
    let replies: Vec<Value> = String::from_utf8_lossy(&stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    let parsed = parse_verify_replies(&replies);
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let ok = parsed.initialized && parsed.tools_ok;
    let detail = if ok {
        format!("initialize answered · {} tools", parsed.tool_count)
    } else if let Some(error) = &parsed.first_error {
        error.clone()
    } else if parsed.initialized {
        "initialize answered · tools/list did not answer".to_string()
    } else if timed_out {
        format!("did not answer within {}s", HOST_VERIFY_TIMEOUT.as_secs())
    } else {
        String::from_utf8_lossy(&stderr)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| "started but did not answer initialize".to_string())
    };
    HostVerify {
        client: kind.name().to_string(),
        ok,
        tool_count: parsed.tool_count,
        elapsed_ms,
        server_version: parsed.server_version,
        detail,
    }
}

/// The argv a host runs for a local registration.
///
/// `--trust-folder` is not optional. A host launches this process with no
/// terminal, so the first launch in a project the person has not opened in
/// memnoth would otherwise die at the trust gate with a refusal nobody can
/// see or answer. Registering the server is the trust decision; the flag
/// allows this run and writes nothing.
fn local_server_args(vault: &str) -> Vec<String> {
    vec![
        "mcp".to_string(),
        "serve".to_string(),
        "--db".to_string(),
        vault.to_string(),
        "--trust-folder".to_string(),
    ]
}

/// One upstream HTTP header whose value lives in an environment variable.
///
/// The map is header name → env-var *name*. Values are never accepted here,
/// never stored, and never written into a host config: a config carries only
/// the reference the host itself resolves (an env expansion where the host
/// documents one, or a by-name table where it does not). Where a host has no
/// documented way to resolve such a reference, registration refuses rather
/// than writing a literal secret into that host's file.
fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn is_env_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Validate an upstream header-env map before it can reach any writer.
///
/// `Authorization` is refused by name: the bearer token already has its own
/// `--token`/`--token-env` path, and two writers for one header would fight
/// over the same config key.
fn validate_header_env(header_env: &BTreeMap<String, String>) -> Result<()> {
    let mut seen: Vec<&str> = Vec::new();
    for (name, env_var) in header_env {
        if !is_header_name(name) {
            bail!(
                "invalid upstream header name {name:?}: names are HTTP tokens \
                 (letters, digits and !#$%&'*+-.^_`|~)"
            );
        }
        if name.eq_ignore_ascii_case("authorization") {
            bail!(
                "--header-env cannot name Authorization: the bearer token keeps its own \
                 --token/--token-env path"
            );
        }
        if !is_env_var_name(env_var) {
            bail!(
                "invalid environment variable name {env_var:?} for upstream header {name:?}: \
                 use letters, digits and underscores, not starting with a digit"
            );
        }
        if seen.iter().any(|prior| prior.eq_ignore_ascii_case(name)) {
            bail!("duplicate upstream header {name:?} in --header-env");
        }
        seen.push(name);
    }
    Ok(())
}

/// Parse repeated `--header-env NAME=ENVVAR` values into a header-name →
/// env-var-name map. Only names are parsed; there is no value to leak.
pub fn parse_header_env(raw: &[String]) -> Result<BTreeMap<String, String>> {
    let mut header_env = BTreeMap::new();
    for entry in raw {
        let Some((name, env_var)) = entry.split_once('=') else {
            bail!("--header-env needs NAME=ENVVAR, got {entry:?}");
        };
        let name = name.trim().to_string();
        if header_env.contains_key(&name) {
            bail!("duplicate upstream header {name:?} in --header-env");
        }
        header_env.insert(name, env_var.trim().to_string());
    }
    validate_header_env(&header_env)?;
    Ok(header_env)
}

/// The env-reference string `kind`'s config carries for one upstream header
/// value, per the host's documented expansion form.
///
/// `None` has two meanings the caller must not confuse: Codex needs no
/// string form (its `env_http_headers` table names the variable), while Zed
/// and Gemini document no expansion for server headers, so `add` refuses
/// them with header-env rather than guess one.
pub fn header_env_ref(kind: ClientKind, env_var: &str) -> Option<String> {
    match kind {
        ClientKind::Claude => Some(format!("${{{env_var}}}")),
        ClientKind::Cursor | ClientKind::VSCode => Some(format!("${{env:{env_var}}}")),
        ClientKind::OpenCode => Some(format!("{{env:{env_var}}}")),
        ClientKind::Codex | ClientKind::Zed | ClientKind::Gemini => None,
    }
}

/// Write the upstream header-env references into a config the direct writers
/// have just produced, in the shape that host resolves.
///
/// The direct writers in [`clients`] know the bearer token only, so the
/// generic headers land here as a second, named step over the file they
/// wrote: JSON hosts gain `headers` entries holding the host's env
/// reference, OpenCode additionally records static auth (`oauth: false`),
/// and Codex gains its by-name `env_http_headers` table. Every value written
/// is an env-var name inside the host's own reference syntax — never the
/// variable's value.
fn inject_header_env(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    header_env: &BTreeMap<String, String>,
) -> Result<()> {
    let path = kind.config_path_for(home, workspace);
    match kind {
        ClientKind::Codex => inject_codex_header_env(&path, header_env),
        ClientKind::OpenCode => inject_opencode_header_env(&path, header_env),
        ClientKind::Claude | ClientKind::Cursor | ClientKind::VSCode => {
            inject_json_header_env(&path, kind.container_key(), kind, header_env)
        }
        // Unreachable through `add`: the per-kind gate refuses Zed before
        // any write. Refused here too so a future caller cannot guess an
        // expansion syntax this host does not document.
        ClientKind::Zed | ClientKind::Gemini => bail!(
            "upstream header env references cannot be written for {}: no documented \
             environment expansion for its server headers",
            kind.name()
        ),
    }
}

fn inject_json_header_env(
    path: &Path,
    container: &str,
    kind: ClientKind,
    header_env: &BTreeMap<String, String>,
) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read {} to add upstream headers", path.display()))?;
    let mut root: Value = serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not valid JSON; upstream headers not written",
            path.display()
        )
    })?;
    let servers = root
        .get_mut(container)
        .and_then(Value::as_object_mut)
        .with_context(|| format!("`{container}` in {} is not an object", path.display()))?;
    let key = servers
        .keys()
        .find(|key| key.eq_ignore_ascii_case(clients::SERVER_NAME))
        .cloned()
        .with_context(|| {
            format!(
                "no `{}` entry in {} to add upstream headers to",
                clients::SERVER_NAME,
                path.display()
            )
        })?;
    let entry = servers
        .get_mut(&key)
        .and_then(Value::as_object_mut)
        .with_context(|| format!("the `{key}` entry in {} is not an object", path.display()))?;
    let headers = entry
        .entry("headers".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .with_context(|| format!("`headers` in {} is not an object", path.display()))?;
    for (name, env_var) in header_env {
        if let Some(reference) = header_env_ref(kind, env_var) {
            headers.insert(name.clone(), json!(reference));
        }
    }
    let mut text =
        serde_json::to_string_pretty(&root).context("cannot serialize the client config")?;
    text.push('\n');
    clients::atomic_write(path, &text, false)
}

fn inject_opencode_header_env(path: &Path, header_env: &BTreeMap<String, String>) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read {} to add upstream headers", path.display()))?;
    let mut root: Value = serde_json::from_str(&text).with_context(|| {
        format!(
            "{} is not valid JSON; upstream headers not written",
            path.display()
        )
    })?;
    let entry = root
        .pointer_mut("/mcp/servers")
        .and_then(Value::as_object_mut)
        .and_then(|servers| {
            servers
                .keys()
                .find(|key| key.eq_ignore_ascii_case(clients::SERVER_NAME))
                .cloned()
                .and_then(|key| servers.get_mut(&key))
        })
        .and_then(Value::as_object_mut)
        .with_context(|| {
            format!(
                "no `mcp.servers.{}` entry in {} to add upstream headers to",
                clients::SERVER_NAME,
                path.display()
            )
        })?;
    let headers = entry
        .entry("headers".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .with_context(|| {
            format!(
                "`mcp.servers.headers` in {} is not an object",
                path.display()
            )
        })?;
    for (name, env_var) in header_env {
        if let Some(reference) = header_env_ref(ClientKind::OpenCode, env_var) {
            headers.insert(name.clone(), json!(reference));
        }
    }
    // An env-resolved header is static auth: the host must not start an
    // OAuth flow for an endpoint the header already authenticates.
    entry.insert("oauth".to_string(), json!(false));
    let mut text =
        serde_json::to_string_pretty(&root).context("cannot serialize the client config")?;
    text.push('\n');
    clients::atomic_write(path, &text, false)
}

/// Add Codex's by-name `env_http_headers` table to the entry just written.
///
/// Surgical at line level, like the enabled switch: header names are
/// validated HTTP tokens and env-var names are identifiers, so neither can
/// break out of the quoted TOML strings this line is built from.
fn inject_codex_header_env(path: &Path, header_env: &BTreeMap<String, String>) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read {} to add upstream headers", path.display()))?;
    let table = format!("[mcp_servers.{}]", clients::SERVER_NAME);
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let header = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case(&table))
        .with_context(|| {
            format!(
                "no `{table}` table in {} to add upstream headers to",
                path.display()
            )
        })?;
    let end = lines
        .iter()
        .enumerate()
        .skip(header + 1)
        .find(|(_, line)| line.trim_start().starts_with('['))
        .map_or(lines.len(), |(index, _)| index);
    // Drop a stale table of our own inside this entry only; a peer server's
    // `env_http_headers` is not ours to touch.
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    for (index, line) in lines.into_iter().enumerate() {
        let trimmed = line.trim_start();
        let stale = (header + 1..end).contains(&index)
            && trimmed.starts_with("env_http_headers")
            && trimmed["env_http_headers".len()..]
                .chars()
                .next()
                .is_some_and(|ch| ch.is_whitespace() || ch == '=');
        if !stale {
            kept.push(line);
        }
    }
    let mut lines = kept;
    let header = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case(&table))
        .with_context(|| format!("the `{table}` table vanished from {}", path.display()))?;
    let end = lines
        .iter()
        .enumerate()
        .skip(header + 1)
        .find(|(_, line)| line.trim_start().starts_with('['))
        .map_or(lines.len(), |(index, _)| index);
    let entries: Vec<String> = header_env
        .iter()
        .map(|(name, env_var)| format!("\"{name}\" = \"{env_var}\""))
        .collect();
    let line = format!("env_http_headers = {{ {} }}", entries.join(", "));
    let url_at = lines[header + 1..end]
        .iter()
        .position(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("url")
                && trimmed["url".len()..]
                    .chars()
                    .next()
                    .is_some_and(|ch| ch.is_whitespace() || ch == '=')
        })
        .map_or(header + 1, |offset| header + 1 + offset + 1);
    lines.insert(url_at, line);
    let mut text = lines.join("\n");
    text.push('\n');
    clients::atomic_write(path, &text, false)
}

/// The env var one stored header value references, when the whole value is a
/// reference in a documented form (`${VAR}`, `${VAR:-default}` with the
/// default returned as fallback, `${env:VAR}`, `{env:VAR}`).
fn header_reference(value: &str) -> Option<(String, Option<String>)> {
    if let Some(inner) = value
        .strip_prefix("${env:")
        .and_then(|rest| rest.strip_suffix('}'))
    {
        return is_env_var_name(inner).then(|| (inner.to_string(), None));
    }
    if let Some(inner) = value
        .strip_prefix('{')
        .and_then(|rest| rest.strip_prefix("env:"))
        .and_then(|rest| rest.strip_suffix('}'))
    {
        return is_env_var_name(inner).then(|| (inner.to_string(), None));
    }
    if let Some(inner) = value
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
    {
        let (env_var, fallback) = match inner.split_once(":-") {
            Some((env_var, fallback)) => (env_var, Some(fallback.to_string())),
            None => (inner, None),
        };
        return is_env_var_name(env_var).then(|| (env_var.to_string(), fallback));
    }
    None
}

/// Resolve stored header references against this process's environment for
/// one probe request. The host performs the same resolution when it connects;
/// a probe that sent the reference literally would fail over a config that
/// is correct. Resolved values exist only for that request — never printed.
fn resolve_probe_headers(headers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    headers
        .iter()
        .map(|(name, value)| {
            let resolved = header_reference(value)
                .and_then(|(env_var, fallback)| std::env::var(&env_var).ok().or(fallback));
            (name.clone(), resolved.unwrap_or_else(|| value.clone()))
        })
        .collect()
}

/// The env var name Codex's `env_http_headers` binds one header to, when the
/// entry stores the indirection there instead of an inline header value.
fn codex_env_http_header_name(path: &Path, header: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let root = toml::from_str::<toml::Value>(&text).ok()?;
    let table = root
        .get("mcp_servers")
        .and_then(toml::Value::as_table)
        .and_then(|servers| {
            servers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(SERVER_NAME))
                .map(|(_, value)| value)
        })
        .and_then(|server| server.get("env_http_headers"))
        .and_then(toml::Value::as_table)?;
    table
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(header))
        .and_then(|(_, value)| value.as_str())
        .map(str::to_string)
}

/// The upstream header values a Codex entry names by env var
/// (`env_http_headers`), resolved for one probe request. A by-name table is
/// invisible to the static-header read-back, so without this the probe
/// would omit headers the host is about to send.
fn codex_env_http_header_values(path: &Path) -> BTreeMap<String, String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(root) = toml::from_str::<toml::Value>(&text) else {
        return BTreeMap::new();
    };
    let Some(table) = root
        .get("mcp_servers")
        .and_then(toml::Value::as_table)
        .and_then(|servers| {
            servers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(clients::SERVER_NAME))
                .map(|(_, value)| value)
        })
        .and_then(|server| server.get("env_http_headers"))
        .and_then(toml::Value::as_table)
    else {
        return BTreeMap::new();
    };
    table
        .iter()
        .filter_map(|(name, value)| {
            value
                .as_str()
                .filter(|env_var| is_env_var_name(env_var))
                .map(|env_var| (name.clone(), std::env::var(env_var).unwrap_or_default()))
        })
        .collect()
}

pub struct AddOptions<'a> {
    pub client_names: &'a [String],
    pub profile: Option<Profile>,
    pub url: Option<&'a str>,
    pub token: Option<&'a str>,
    /// Env-var indirection for hosts that support it (Codex today).
    pub token_env: Option<String>,
    pub db: Option<PathBuf>,
    pub team: Option<&'a str>,
    pub local: bool,
    pub allow_writes: bool,
    pub dry_run: bool,
    /// Where client configs live. `None` reads HOME/USERPROFILE, which is the
    /// only thing `memnoth mcp add` itself needs; a caller that already
    /// resolved the directory (the setup wizard, and its tests) passes it here
    /// rather than mutating the process environment to redirect a write.
    pub home: Option<PathBuf>,
}

/// `memnoth mcp add`.
pub fn add(ctx: &AppContext, options: AddOptions<'_>) -> Result<AddReport> {
    add_all(ctx, options, &BTreeMap::new())
}

/// `memnoth mcp add` with upstream HTTP headers resolved from the
/// environment: `header_env` maps each header name to the env var holding
/// its value. Only names ever reach a host config (see
/// [`inject_header_env`]); hosts with no documented way to resolve the
/// reference are refused by name instead of receiving a literal secret.
///
/// The CLI flag that feeds this map is wired separately; until it lands,
/// programmatic callers pass the map here.
pub fn add_with_header_env(
    ctx: &AppContext,
    options: AddOptions<'_>,
    header_env: &BTreeMap<String, String>,
) -> Result<AddReport> {
    add_all(ctx, options, header_env)
}

/// The executable a host should launch for a local MCP registration.
///
/// The manual registration override is `MEMNOTH_MCP_REGISTER_BIN`
/// (`MEMNOTH_MCP_BIN` stays the probe/test override, not what gets written
/// into host configs). Under the Windows dev launcher the running executable
/// is an immutable snapshot under
/// `%LOCALAPPDATA%\\memnoth\\dev-run\\<fingerprint>\\`; a fresh build prunes
/// old snapshots, which would leave a host pointing at a deleted binary.
/// The launcher exports `MEMNOTH_DEV_LAUNCHER`, so registrations from a dev
/// run point at that stable launcher instead and always pick up the latest
/// completed build.
fn resolve_mcp_binary() -> Result<PathBuf> {
    let current = std::env::current_exe()
        .context("cannot locate this `memnoth` binary; a local MCP registration needs its path")?;
    let chosen = choose_mcp_binary(
        std::env::var_os("MEMNOTH_MCP_REGISTER_BIN"),
        current.clone(),
        std::env::var_os("MEMNOTH_DEV_LAUNCHER"),
        std::env::var_os("MEMNOTH_STABLE_BIN"),
    );
    let current_text = current.to_string_lossy().replace('\\', "/");
    let is_dev_snapshot =
        current_text.contains("/memnoth/dev-run/") || current_text.contains("/dev-run/");
    if is_dev_snapshot
        && chosen == current
        && let Some(launcher) = clients::find_binary("memnoth-dev")
    {
        return Ok(launcher);
    }
    Ok(chosen)
}

/// Pure binary-selection rule for [`resolve_mcp_binary`], testable without
/// mutating process environment.
fn choose_mcp_binary(
    explicit: Option<std::ffi::OsString>,
    current: PathBuf,
    dev_launcher: Option<std::ffi::OsString>,
    stable_bin: Option<std::ffi::OsString>,
) -> PathBuf {
    if let Some(explicit) = explicit
        && !explicit.is_empty()
    {
        return PathBuf::from(explicit);
    }
    let path_text = current.to_string_lossy().replace('\\', "/");
    if path_text.contains("/memnoth/dev-run/") || path_text.contains("/dev-run/") {
        for stable in [dev_launcher, stable_bin].into_iter().flatten() {
            if !stable.is_empty() {
                return PathBuf::from(stable);
            }
        }
    }
    current
}

/// The local stdio entry `mcp add --local` writes: this binary serving this
/// vault, with the profile and read-only switch carried in its environment.
///
/// One builder for the CLI and the Connect-host tab, so a tab registration
/// cannot drift from `mn mcp add --local` in argv, vault or env — only the
/// profile the caller asks for (and the per-host adjustments in the writers)
/// may differ. Returns `(entry, command, vault)`.
pub(crate) fn build_local_entry(
    ctx: &AppContext,
    profile: Profile,
    allow_writes: bool,
    db: Option<std::path::PathBuf>,
    team: Option<&str>,
    dry_run: bool,
) -> Result<(Entry, String, String)> {
    let command = resolve_mcp_binary()
        .context("cannot locate this `memnoth` binary; a local MCP registration needs its path")?;
    // --team names a shared team vault: Claude Code, Cursor, and Codex all
    // read the same vault file under that team's namespace. Without --team
    // the registration is the personal vault.
    let vault = match team {
        Some(t) => {
            // `--team` is chat/provider input in some callers. One safe
            // component plus canonical containment keeps `../../etc` from
            // becoming a "team vault" outside `<home>/teams`.
            let safe = safe_server_component(t)
                .map_err(|error| anyhow::anyhow!("invalid team name: {error}"))?;
            let teams_root = std::path::absolute(ctx.home.join("teams"))
                .with_context(|| "cannot resolve the teams directory")?;
            let team_dir = teams_root.join(safe);
            let contained = std::path::absolute(&team_dir)
                .map(|dir| dir.starts_with(&teams_root))
                .unwrap_or(false);
            if !contained {
                bail!("team name `{safe}` escapes the teams directory");
            }
            let vault_path = team_dir.join("vault.db");
            // A dry run resolves the path but leaves the filesystem alone.
            if !dry_run {
                std::fs::create_dir_all(&team_dir).with_context(|| {
                    format!("cannot create team vault dir {}", team_dir.display())
                })?;
            }
            absolute_vault(vault_path)?
        }
        None => absolute_vault(db.unwrap_or_else(|| ctx.vault_path.clone()))?,
    };
    // A local registration promises a real vault: when the selected file does
    // not exist yet, create it now (unless this is a dry run) so the saved argv
    // passes the stale-vault preflight on the first host launch. An existing
    // file is left untouched; it may be a real vault already, or a fixture for
    // a custom server that the host is meant to read as-is.
    if !dry_run && !vault.exists() {
        if let Some(parent) = vault.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create vault directory {}", parent.display()))?;
        }
        memnoth_engine::open_vault(&vault)
            .with_context(|| format!("cannot initialize vault {}", vault.display()))?;
    }
    let command_str = command.to_string_lossy().to_string();
    let vault_str = vault.to_string_lossy().to_string();
    let mut server_env = std::collections::BTreeMap::new();
    server_env.insert(
        "MEMNOTH_MCP_PROFILE".to_string(),
        profile.name().to_string(),
    );
    server_env.insert(
        "MEMNOTH_MCP_READ_ONLY".to_string(),
        if allow_writes { "0" } else { "1" }.to_string(),
    );
    let entry = Entry::stdio(
        command_str.clone(),
        local_server_args(&vault_str),
        server_env,
    );
    Ok((entry, command_str, vault_str))
}

/// Write the local registration into exactly one host, at one scope.
///
/// The per-host dispatch mirrors `add_all` — Claude through its own CLI when
/// installed, OpenCode through its CLI at project scope, Zed through the
/// comment-preserving writer, Codex with its read-only deny list — because a
/// second, simpler writer here would write entries the host reads
/// differently from the ones `mn mcp add` writes. `workspace` is the
/// project-scope root (`Some`) or `None` for the user/global file; hosts
/// without project scope resolve their user path either way. Every writer
/// backs the existing config up once to `<path>.bak` before writing.
pub fn add_local_to_client(
    ctx: &AppContext,
    kind: ClientKind,
    profile: Profile,
    workspace: Option<&Path>,
    allow_writes: bool,
    home_override: Option<PathBuf>,
) -> Result<ClientStatus> {
    let home = match home_override {
        Some(home) => home,
        None => clients::home_dir().context(
            "cannot find a home directory (set HOME or USERPROFILE); no client config can be written",
        )?,
    };
    let (mut entry, _, _) = build_local_entry(ctx, profile, allow_writes, None, None, false)?;
    // Project-scoped hosts pin the workspace the server must serve; a
    // user-scoped entry gets no pin (see `add_all`).
    if matches!(kind, ClientKind::VSCode | ClientKind::OpenCode)
        && let Some(workspace) = workspace
    {
        entry.env.insert(
            "MEMNOTH_MCP_WORKSPACE".to_string(),
            workspace.display().to_string(),
        );
    }
    if kind == ClientKind::Codex && !allow_writes {
        entry.disabled_tools = read_only_disabled_tools(profile);
    }
    let empty_headers = BTreeMap::new();
    if kind == ClientKind::Claude
        && let Some(binary) = clients::find_binary(kind.binary())
    {
        return Ok(add_with_host_cli(&binary, &entry, &empty_headers, false));
    }
    if kind == ClientKind::OpenCode
        && let Some(root) = workspace
        && let Some(binary) = clients::find_binary(kind.binary())
    {
        return Ok(add_with_opencode_cli(
            &binary,
            root,
            &home,
            &entry,
            &empty_headers,
            false,
        ));
    }
    if kind == ClientKind::Zed {
        return add_zed_settings(&home, workspace.unwrap_or(&ctx.root), &entry, false);
    }
    clients::write_for_workspace(kind, &home, workspace, &entry, false)
}

/// Remove Memnoth's entry from exactly one host at one scope, through the
/// same doors `mcp remove` uses: Claude's own CLI when installed, Zed's
/// JSONC splice for a commented settings file, and the direct writers
/// otherwise. Only the `memnoth` entry goes; peers survive.
pub fn remove_from_client(
    ctx: &AppContext,
    kind: ClientKind,
    workspace: Option<&Path>,
    home_override: Option<PathBuf>,
) -> Result<ClientStatus> {
    let home = match home_override {
        Some(home) => home,
        None => clients::home_dir().context(
            "cannot find a home directory (set HOME or USERPROFILE); no client config can be written",
        )?,
    };
    Ok(match kind {
        ClientKind::Claude => remove_claude(&home, &ctx.root, false),
        ClientKind::Zed => remove_zed_jsonc(
            &home,
            workspace.unwrap_or(&ctx.root),
            clients::SERVER_NAME,
            false,
        )
        .unwrap_or_else(|| clients::remove_for_workspace(kind, &home, workspace, false)),
        _ => clients::remove_for_workspace(kind, &home, workspace, false),
    })
}

fn add_all(
    ctx: &AppContext,
    options: AddOptions<'_>,
    header_env: &BTreeMap<String, String>,
) -> Result<AddReport> {
    validate_header_env(header_env)?;
    let AddOptions {
        client_names,
        profile,
        url,
        token,
        token_env,
        local,
        db,
        team,
        allow_writes,
        dry_run,
        home,
    } = options;
    // Explicit flag wins; then a saved `mcp profile set` choice (or
    // MEMNOTH_MCP_PROFILE); then the registration's own default: team local is
    // coord, personal local is memory, hosted is full.
    let profile = registration_profile(ctx, profile, local, team.is_some())?;
    if local && profile == Profile::Agent {
        bail!(
            "the agent profile needs the HTTP transport; `--local --profile agent` cannot register a stdio server — use `--profile memory` locally or drop `--local` for the hosted endpoint"
        );
    }
    if local && token_env.is_some() {
        bail!(
            "--token-env names a bearer indirection for HTTP registrations; drop it with --local (local stdio needs no token)"
        );
    }
    if local && !header_env.is_empty() {
        bail!(
            "--header-env names upstream HTTP headers for a remote registration; drop it with --local (a local stdio server is launched, not dialed, so no headers are sent)"
        );
    }
    let mut token_came_from_env = false;
    let (url, token, entry, command, vault) = if local {
        if url.is_some() || token.is_some() {
            bail!("--url/--token are for the cloud endpoint; drop them with --local");
        }
        let (entry, command_str, vault_str) =
            build_local_entry(ctx, profile, allow_writes, db, team, dry_run)?;
        (
            String::new(),
            None,
            entry,
            Some(command_str),
            Some(vault_str),
        )
    } else {
        let url = match url {
            Some(url) => url.to_string(),
            None => ctx.mcp_url(),
        };
        // This string is written into another program's config and fetched by
        // it, so it gets the same policy as a provider endpoint.
        crate::net_guard::validate_configured_url(&url)
            .map_err(|error| anyhow::anyhow!("refusing to register an unsafe MCP URL: {error}"))?;
        let (token, came_from_env) = match token {
            Some(token) => (Some(token.to_string()), false),
            None => {
                let from_env = ctx.mcp_token();
                let came_from_env = from_env.is_some();
                (from_env, came_from_env)
            }
        };
        token_came_from_env = came_from_env;
        let mut entry = Entry::http(url.clone(), token.clone());
        entry.token_env = token_env;
        (url, token, entry, None, None)
    };
    let home = match home {
        Some(home) => home,
        None => clients::home_dir().context(
            "cannot find a home directory (set HOME or USERPROFILE); no client config can be written",
        )?,
    };

    // An explicitly named client is a promise; a detected one is an
    // observation. One unreadable config among detected clients (Zed's
    // settings.json is JSON-with-comments, for instance) must not turn
    // `memnoth mcp add` into a failure on a machine where that client merely
    // happens to be installed.
    let explicit = !client_names.is_empty();
    let kinds = if explicit {
        ClientKind::parse_list(client_names)?
    } else {
        clients::detect(&home)
    };

    let mut results = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    let mut zed_written = false;
    for kind in &kinds {
        if entry.token_env.is_some() && *kind != ClientKind::Codex {
            let detail = format!(
                "{} has no documented bearer-token env indirection; --token-env is supported for codex only",
                kind.name()
            );
            if explicit {
                failures.push(detail.clone());
            }
            results.push(ClientStatus {
                client: kind.name().to_string(),
                path: kind
                    .config_path_for(&home, Some(&ctx.root))
                    .display()
                    .to_string(),
                present: false,
                registered: false,
                found: false,
                ok: false,
                detail,
            });
            continue;
        }
        if !header_env.is_empty() && matches!(*kind, ClientKind::Zed | ClientKind::Gemini) {
            // No documented environment expansion exists for this host's
            // server headers, so any form written here would either send
            // the reference literally or copy the secret into the settings
            // file. Refuse by name, like `--token-env` above, and write
            // nothing for this client.
            let detail = format!(
                "{} has no documented environment expansion for server headers; --header-env is supported for claude, cursor, codex, opencode and vscode only (refusing to write a literal upstream secret)",
                kind.name()
            );
            if explicit {
                failures.push(detail.clone());
            }
            results.push(ClientStatus {
                client: kind.name().to_string(),
                path: kind
                    .config_path_for(&home, Some(&ctx.root))
                    .display()
                    .to_string(),
                present: false,
                registered: false,
                found: false,
                ok: false,
                detail,
            });
            continue;
        }
        // Project-scoped hosts (VS Code workspace `.vscode/mcp.json`, OpenCode
        // project config) pin the workspace the server must serve: the file
        // lives in the project, so `MEMNOTH_MCP_WORKSPACE` travels with it
        // instead of depending on the host's launch cwd. User-scoped entries
        // get no pin — a personal registration must not freeze one checkout.
        let pinned_entry;
        let host_entry;
        let entry_ref = if local && matches!(kind, ClientKind::VSCode | ClientKind::OpenCode) {
            pinned_entry = {
                let mut pinned = entry.clone();
                pinned.env.insert(
                    "MEMNOTH_MCP_WORKSPACE".to_string(),
                    ctx.root.display().to_string(),
                );
                pinned
            };
            &pinned_entry
        } else if *kind == ClientKind::Codex
            && ((local && !allow_writes)
                || (!entry.is_stdio() && token_came_from_env && entry.token_env.is_none()))
        {
            // A host with a deny list gets the refused-while-read-only names
            // on a read-only local entry. A host with bearer indirection gets
            // the env var's name when the token itself came from that env
            // var — never the literal token in its config. An explicitly
            // passed token keeps the inline form the caller asked for.
            host_entry = {
                let mut adjusted = entry.clone();
                if local {
                    adjusted.disabled_tools = read_only_disabled_tools(profile);
                } else {
                    adjusted.token_env = Some("MEMNOTH_MCP_TOKEN".to_string());
                }
                adjusted
            };
            &host_entry
        } else {
            &entry
        };
        if *kind == ClientKind::Claude
            && let Some(binary) = clients::find_binary(kind.binary())
        {
            // Claude Code owns its config shape; asking its CLI is the only way
            // this cannot drift from what Claude Code actually reads.
            let status = add_with_host_cli(&binary, entry_ref, header_env, dry_run);
            if explicit && !status.ok {
                failures.push(format!("{}: {}", kind.name(), status.detail));
            }
            results.push(status);
            continue;
        }
        let opencode_binary = if *kind == ClientKind::OpenCode && local {
            clients::find_binary(kind.binary())
        } else {
            None
        };
        if let Some(binary) = opencode_binary {
            let status =
                add_with_opencode_cli(&binary, &ctx.root, &home, entry_ref, header_env, dry_run);
            if explicit && !status.ok {
                failures.push(format!("{}: {}", kind.name(), status.detail));
            }
            results.push(status);
            continue;
        }
        if *kind == ClientKind::Zed {
            // Zed's settings are JSONC. The shared JSON writer reserializes the
            // whole file, so it refuses a commented file rather than deleting
            // the comments — which used to leave only the Command Palette
            // snippet. Use the comment-preserving surgical writer here. Strict
            // JSON files and fresh registrations still take the shared path.
            match add_zed_settings(&home, &ctx.root, entry_ref, dry_run) {
                Ok(status) => {
                    zed_written |= status.registered;
                    results.push(status);
                }
                Err(error) => {
                    let detail = format!("not written: {error}");
                    if explicit {
                        failures.push(format!("{}: {error}", kind.name()));
                    }
                    results.push(ClientStatus {
                        client: kind.name().to_string(),
                        path: ClientKind::Zed
                            .config_path_for(&home, Some(&ctx.root))
                            .display()
                            .to_string(),
                        present: true,
                        registered: false,
                        found: false,
                        ok: false,
                        detail,
                    });
                }
            }
            continue;
        }
        match clients::write_for_workspace(*kind, &home, Some(&ctx.root), entry_ref, dry_run) {
            Ok(mut status) => {
                if !header_env.is_empty() && !dry_run && status.registered {
                    match inject_header_env(*kind, &home, Some(&ctx.root), header_env) {
                        Ok(()) => {
                            let names: Vec<&str> = header_env.keys().map(String::as_str).collect();
                            status.detail.push_str(&format!(
                                " · upstream headers by env reference ({})",
                                names.join(", ")
                            ));
                        }
                        Err(error) => {
                            status.ok = false;
                            status.detail = format!(
                                "{} — upstream header env references were not written: {error}",
                                status.detail
                            );
                            if explicit {
                                failures.push(format!("{}: {error}", kind.name()));
                            }
                        }
                    }
                }
                results.push(status);
            }
            Err(error) => {
                let detail = format!("not written: {error}");
                if explicit {
                    failures.push(format!("{}: {error}", kind.name()));
                }
                results.push(ClientStatus {
                    client: kind.name().to_string(),
                    path: kind
                        .config_path_for(&home, Some(&ctx.root))
                        .display()
                        .to_string(),
                    present: true,
                    registered: false,
                    found: false,
                    ok: false,
                    detail,
                });
            }
        }
    }
    clients::sort_statuses(&mut results);

    // The per-invocation profile is NOT persisted: `mcp add --profile code`
    // registers that profile into the host entries, but it must not silently
    // become the CLI-wide default for the next unrelated `mcp serve`.
    // `mcp profile set` is the one explicit way to change the default.
    // The cloud endpoint, by contrast, is a durable fact of a remote
    // registration, so a non-local write still records it.
    let wrote_any = results.iter().any(|status| status.registered);
    if !dry_run && wrote_any && !local {
        let mut config = ctx.config.clone();
        config.mcp_url = Some(url.clone());
        config.save(&ctx.config_path)?;
    }

    if explicit && !failures.is_empty() && !wrote_any {
        anyhow::bail!("no client config was written:\n  {}", failures.join("\n  "));
    }

    // Writing a config is not proof that a client can use it. Read every
    // *written* entry back and probe each one the way its host would — its
    // own stored argv (vault, profile and read-only flag included, `--team`
    // vault included) or a real HTTP discover — so `add` cannot end on a
    // green line over a broken binary, and one client's failure is never
    // inherited by the others.
    let verification = if !dry_run && wrote_any {
        let written_kinds: Vec<ClientKind> = kinds
            .iter()
            .copied()
            .filter(|kind| {
                results
                    .iter()
                    .any(|row| row.client == kind.name() && row.registered)
            })
            .collect();
        Some(verify_written(ctx, &home, &written_kinds, &url))
    } else {
        None
    };

    // The documented path for Zed is its Command Palette, and a snippet is the
    // only thing that survives being copied into a chat. Every client gets one
    // when nothing was detected, so `add` is still useful on a bare machine.
    let mut snippets = Vec::new();
    if kinds.is_empty() {
        for kind in ClientKind::ALL {
            snippets.push(clients::snippet(kind, &entry));
        }
    } else if kinds.contains(&ClientKind::Zed) && !zed_written {
        // The Command Palette snippet is a fallback for a Zed file we could not
        // write, not a second "success" story after the config was written.
        snippets.push(clients::snippet(ClientKind::Zed, &entry));
    }

    Ok(AddReport {
        url,
        profile: profile.name().to_string(),
        local,
        command,
        vault,
        dry_run,
        read_only: local && !allow_writes,
        token_used: token.is_some(),
        results,
        snippets,
        verification,
    })
}

/// Register with Zed without destroying its JSONC settings.
///
/// Zed's `settings.json` is JSON-with-comments by design. The shared JSON
/// writer parses strictly and reserializes the whole file, so it refuses a
/// JSONC file rather than silently deleting the comments. Here the file is
/// masked (comments and trailing commas become spaces, byte offsets kept),
/// validated, and edited at those offsets: every byte we were not asked to
/// change survives exactly as the user typed it.
fn add_zed_settings(
    home: &Path,
    workspace: &Path,
    entry: &Entry,
    dry_run: bool,
) -> Result<ClientStatus> {
    add_zed_settings_named(home, workspace, clients::SERVER_NAME, entry, dry_run)
}

fn add_zed_settings_named(
    home: &Path,
    workspace: &Path,
    name: &str,
    entry: &Entry,
    dry_run: bool,
) -> Result<ClientStatus> {
    let path = ClientKind::Zed.config_path_for(home, Some(workspace));
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };

    // A fresh file or strict JSON keeps the existing, well-tested merge path,
    // including its handling of headers and of switching transports.
    if text.trim().is_empty() || serde_json::from_str::<Value>(&text).is_ok() {
        return clients::write_named_for_workspace(
            ClientKind::Zed,
            home,
            Some(workspace),
            name,
            entry,
            dry_run,
        );
    }

    write_zed_jsonc(&path, &text, name, entry, dry_run)?;

    if dry_run {
        return Ok(ClientStatus {
            client: ClientKind::Zed.name().to_string(),
            path: path.display().to_string(),
            present: !text.is_empty(),
            registered: true,
            found: true,
            ok: true,
            detail: format!("would write {} (JSONC comments preserved)", path.display()),
        });
    }

    // Read back through the same status path `doctor` and verification use,
    // then replace the stale note that said this writer will not rewrite JSONC.
    let mut status = clients::status_named_for_workspace(
        ClientKind::Zed,
        home,
        Some(workspace),
        &entry.url,
        name,
    );
    if status.registered {
        status.detail = format!("wrote {} (JSONC comments preserved)", path.display());
        status.ok = true;
    } else {
        status.ok = false;
        status.detail = format!(
            "wrote {} but no `{name}` entry was found on read-back",
            path.display()
        );
    }
    Ok(status)
}

/// Insert or update `context_servers.memnoth` in a JSONC Zed settings file by
/// splicing bytes into the original text. The masked copy is only used to find
/// offsets and to fail closed; it is never written back to disk.
fn write_zed_jsonc(
    path: &Path,
    text: &str,
    name: &str,
    entry: &Entry,
    dry_run: bool,
) -> Result<()> {
    let masked = mask_jsonc(text);
    let root: Value = serde_json::from_str(&masked).with_context(|| {
        format!(
            "{} is not valid JSON; refusing to rewrite it",
            path.display()
        )
    })?;
    let bytes = masked.as_bytes();
    let root_open = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .filter(|at| bytes[*at] == b'{')
        .with_context(|| format!("{} does not hold a JSON object", path.display()))?;
    let root_close = matching_close(bytes, root_open)
        .with_context(|| format!("{} has an unbalanced root object", path.display()))?;

    let wanted = zed_entry_json(entry);
    let existing = root
        .get("context_servers")
        .and_then(|servers| servers.get(name));
    let merged = merge_zed_entry(existing, wanted, entry);

    let mut edits: Vec<(usize, usize, Vec<u8>)> = Vec::new();
    match find_member_value(&masked, "context_servers", root_open + 1, root_close, 1) {
        Some(value_at) => {
            if bytes.get(value_at) != Some(&b'{') {
                bail!(
                    "`context_servers` in {} is not an object; refusing to rewrite it",
                    path.display()
                );
            }
            let close = matching_close(bytes, value_at).with_context(|| {
                format!(
                    "`context_servers` in {} is unbalanced; refusing to rewrite it",
                    path.display()
                )
            })?;
            match find_member_value(&masked, name, value_at + 1, close, 2) {
                Some(value_start) => {
                    let mut end_at = json_value_end(bytes, value_start).with_context(|| {
                        format!(
                            "cannot find the end of `{name}` in {}; refusing to rewrite it",
                            path.display()
                        )
                    })?;
                    while end_at > value_start && bytes[end_at - 1].is_ascii_whitespace() {
                        end_at -= 1;
                    }
                    let indent = line_indent(bytes, value_start);
                    edits.push((
                        value_start,
                        end_at,
                        indent_pretty(&merged, &indent).into_bytes(),
                    ));
                }
                None => {
                    let base = line_indent(bytes, value_at);
                    let child = format!("{base}  ");
                    let insertion =
                        format!("\n{child}\"{}\": {},", name, indent_pretty(&merged, &child));
                    edits.push((value_at + 1, value_at + 1, insertion.into_bytes()));
                }
            }
        }
        None => {
            let base = line_indent(bytes, root_open);
            let child = format!("{base}  ");
            let insertion = format!(
                "\n{child}\"context_servers\": {{\n{child}  \"{}\": {}\n{child}}},",
                name,
                indent_pretty(&merged, &format!("{child}  "))
            );
            edits.push((root_open + 1, root_open + 1, insertion.into_bytes()));
        }
    }

    // Apply from the end so the earlier offsets stay valid.
    edits.sort_by_key(|left| std::cmp::Reverse(left.0));
    let mut output = text.as_bytes().to_vec();
    for (start, end, replacement) in edits {
        output.splice(start..end, replacement);
    }
    // Fail closed: never write a file we cannot read back as JSONC.
    let edited = String::from_utf8(output.clone())
        .with_context(|| format!("{} would no longer be UTF-8", path.display()))?;
    serde_json::from_str::<Value>(&mask_jsonc(&edited)).with_context(|| {
        format!(
            "the edited {} is not valid JSONC; refusing to rewrite it",
            path.display()
        )
    })?;
    if dry_run {
        return Ok(());
    }
    clients::atomic_write(path, &edited, true)
}

/// The same entry shape the shared client writer uses, built from the fields
/// the public `Entry` exposes.
fn zed_entry_json(entry: &Entry) -> Value {
    let mut object = Map::new();
    if let Some(command) = &entry.command {
        object.insert("command".into(), json!(command));
        object.insert("args".into(), json!(entry.args));
        if !entry.env.is_empty() {
            object.insert("env".into(), json!(entry.env));
        }
        return Value::Object(object);
    }
    object.insert("url".into(), json!(entry.url));
    if let Some(token) = &entry.token {
        let mut headers = Map::new();
        headers.insert("Authorization".into(), json!(format!("Bearer {token}")));
        object.insert("headers".into(), Value::Object(headers));
    }
    Value::Object(object)
}

/// Merge the wanted entry into an existing one: fields we do not own survive,
/// headers merge by name, and switching transports drops stale fields.
fn merge_zed_entry(existing: Option<&Value>, wanted: Value, entry: &Entry) -> Value {
    let mut merged = match existing {
        Some(Value::Object(fields)) => fields.clone(),
        _ => Map::new(),
    };
    if let Value::Object(wanted) = wanted {
        for (key, value) in wanted {
            if key == "headers" {
                let headers = merged
                    .entry("headers".to_string())
                    .or_insert_with(|| Value::Object(Map::new()));
                if let (Some(headers), Value::Object(new_headers)) =
                    (headers.as_object_mut(), value)
                {
                    for (name, value) in new_headers {
                        headers.insert(name, value);
                    }
                }
            } else {
                merged.insert(key, value);
            }
        }
    }
    if entry.command.is_some() {
        merged.remove("url");
        merged.remove("headers");
    } else {
        merged.remove("command");
        merged.remove("args");
        merged.remove("env");
    }
    Value::Object(merged)
}

/// A byte-length-preserving JSONC mask: comments and trailing commas become
/// spaces, every other byte is copied. Offsets in the result name the same
/// bytes in the original file, so edits can be spliced into the original text.
fn mask_jsonc(text: &str) -> String {
    let original = text.as_bytes();
    let mut masked = original.to_vec();
    let mut index = 0;
    let mut in_string = false;
    let mut escaped = false;
    while index < original.len() {
        if in_string {
            if escaped {
                escaped = false;
            } else if original[index] == b'\\' {
                escaped = true;
            } else if original[index] == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        match original[index] {
            b'"' => {
                in_string = true;
                index += 1;
            }
            b'/' if original.get(index + 1) == Some(&b'/') => {
                let start = index;
                index += 2;
                while index < original.len() && original[index] != b'\n' {
                    index += 1;
                }
                blank_comment(&mut masked, start, index);
            }
            b'/' if original.get(index + 1) == Some(&b'*') => {
                let start = index;
                index += 2;
                while index + 1 < original.len()
                    && !(original[index] == b'*' && original[index + 1] == b'/')
                {
                    index += 1;
                }
                index = (index + 2).min(original.len());
                blank_comment(&mut masked, start, index);
            }
            _ => index += 1,
        }
    }

    let mut trailing_commas = Vec::new();
    let mut pending: Option<usize> = None;
    let mut in_string = false;
    let mut escaped = false;
    for (at, byte) in masked.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match *byte {
            b'"' => {
                in_string = true;
                pending = None;
            }
            b',' => pending = Some(at),
            b'}' | b']' => {
                if let Some(at) = pending.take() {
                    trailing_commas.push(at);
                }
            }
            b if b.is_ascii_whitespace() => {}
            _ => pending = None,
        }
    }
    for at in trailing_commas {
        masked[at] = b' ';
    }
    // Every changed byte became an ASCII space and comment regions were
    // blanked in full, including any multi-byte characters inside them.
    String::from_utf8(masked).expect("masked JSONC stays UTF-8")
}

fn blank_comment(out: &mut [u8], from: usize, to: usize) {
    for byte in &mut out[from..to] {
        if *byte != b'\n' && *byte != b'\r' {
            *byte = b' ';
        }
    }
}

/// Byte offset of the value of `key` at the expected object depth, or `None`.
fn find_member_value(
    masked: &str,
    key: &str,
    from: usize,
    to: usize,
    depth: usize,
) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let mut search = from;
    while search < to {
        let relative = masked.get(search..to)?.find(&needle)?;
        let key_start = search + relative;
        let bytes = masked.as_bytes();
        let mut at = key_start + needle.len();
        while at < to && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes.get(at) == Some(&b':') && jsonc_depth_at(bytes, key_start) == depth {
            at += 1;
            while at < to && bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            return Some(at);
        }
        search = key_start + needle.len();
    }
    None
}

/// Depth of `at` in masked JSON (a root-level member is at depth 1).
fn jsonc_depth_at(bytes: &[u8], at: usize) -> usize {
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    for byte in &bytes[..at] {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match *byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

/// Index of the closing bracket matching the one at `open`.
fn matching_close(bytes: &[u8], open: usize) -> Option<usize> {
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (at, &byte) in bytes.iter().enumerate().skip(open) {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// Exclusive end of the JSON value beginning at `start`.
fn json_value_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    for (at, &byte) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' if depth == 0 => return Some(at),
            b'}' | b']' => depth -= 1,
            b',' if depth == 0 => return Some(at),
            _ => {}
        }
    }
    None
}

/// Leading whitespace of the line containing `at`.
fn line_indent(bytes: &[u8], at: usize) -> String {
    let start = bytes[..at]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |index| index + 1);
    let mut indent = String::new();
    for byte in &bytes[start..at] {
        if *byte == b' ' || *byte == b'\t' {
            indent.push(*byte as char);
        } else {
            break;
        }
    }
    indent
}

/// Pretty value indented as the value of a key at `key_indent`.
fn indent_pretty(value: &Value, key_indent: &str) -> String {
    let pretty = serde_json::to_string_pretty(value).expect("entry is serializable");
    let inner = format!("{key_indent}  ");
    let lines: Vec<&str> = pretty.lines().collect();
    let mut out = String::new();
    for (index, line) in lines.iter().enumerate() {
        if index == 0 {
            out.push_str(line);
        } else {
            out.push('\n');
            out.push_str(if index + 1 == lines.len() {
                key_indent
            } else {
                &inner
            });
            out.push_str(line);
        }
    }
    out
}

/// The paths and expected URL one verification pass needs. The vault, profile
/// and read-only flag are deliberately *not* here: each client's probe reads
/// them from its own stored entry, so a `--team` registration is verified
/// against the team vault it actually names.
struct ProbeTarget<'a> {
    home: &'a Path,
    url: &'a str,
    root: &'a Path,
}

/// How long one client's verification probe gets. Shorter than a `mcp call`:
/// `add` verifies every written client, and a dead entry must not hold the
/// command hostage six times over (probes run in parallel regardless).
const VERIFY_TIMEOUT: Duration = Duration::from_secs(8);

/// Read back what was written and prove, per client, that the server answers.
fn verify_written(
    ctx: &AppContext,
    home: &Path,
    kinds: &[ClientKind],
    url: &str,
) -> VerificationReport {
    let target = ProbeTarget {
        home,
        url,
        root: &ctx.root,
    };
    verify_written_at(&target, kinds)
}

/// One client's probe outcome: whether it ran, whether it initialized, the
/// label of what was probed, and the sentence for the report.
struct ClientProbe {
    attempted: bool,
    initialized: bool,
    server: Option<String>,
    detail: String,
}

fn verify_written_at(target: &ProbeTarget<'_>, kinds: &[ClientKind]) -> VerificationReport {
    // Parallel per-client probes, restored to request order: a bogus binary
    // for one client fails that client only, and fast.
    let mut slots: Vec<Option<ClientVerification>> = vec![None; kinds.len()];
    let mut attempted_any = false;
    let mut server_label: Option<String> = None;
    std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for (index, kind) in kinds.iter().enumerate() {
            handles.push((
                index,
                scope.spawn(move || {
                    let status = clients::status_for_workspace(
                        *kind,
                        target.home,
                        Some(target.root),
                        target.url,
                    );
                    let config_ok = status.registered && !status.detail.contains("but url is");
                    let probe = probe_one_client(*kind, target);
                    let detail = if !config_ok {
                        status.detail.clone()
                    } else if probe.initialized {
                        format!("config ok · {}", probe.detail)
                    } else {
                        format!("config ok · probe failed: {}", probe.detail)
                    };
                    (
                        ClientVerification {
                            client: kind.name().to_string(),
                            path: status.path,
                            config_ok,
                            initialized: probe.initialized,
                            detail,
                        },
                        probe,
                    )
                }),
            ));
        }
        for (index, handle) in handles {
            if let Ok((verification, probe)) = handle.join() {
                attempted_any |= probe.attempted;
                if server_label.is_none() {
                    server_label = probe.server.clone();
                }
                slots[index] = Some(verification);
            }
        }
    });
    let clients: Vec<ClientVerification> = slots.into_iter().flatten().collect();
    let initialized = !clients.is_empty() && clients.iter().all(|client| client.initialized);
    let ok = !clients.is_empty()
        && clients
            .iter()
            .all(|client| client.config_ok && client.initialized);
    let server = server_label;
    let detail = if ok {
        format!(
            "every written client ({}) answered its own probe",
            clients.len()
        )
    } else if let Some(failed) = clients
        .iter()
        .find(|client| !client.config_ok || !client.initialized)
    {
        format!("{}: {}", failed.client, failed.detail)
    } else {
        "no client was written".to_string()
    };
    VerificationReport {
        ok,
        attempted: attempted_any,
        initialized,
        server,
        detail,
        clients,
    }
}

/// Probe one written client exactly as its host would: spawn its stored
/// stdio argv, or POST a discover to its stored HTTP endpoint.
fn probe_one_client(kind: ClientKind, target: &ProbeTarget<'_>) -> ClientProbe {
    if let Some(launch) = clients::registered_launch(kind, target.home, Some(target.root)) {
        let server = Some(launch.argv.join(" "));
        let result = StdioTransport::spawn(&launch.argv[0], &launch.argv[1..], &launch.env)
            .and_then(|transport| Client::connect(Box::new(transport), VERIFY_TIMEOUT));
        return match result {
            Ok(_) => ClientProbe {
                attempted: true,
                initialized: true,
                server,
                detail: "stored argv answered server/discover".to_string(),
            },
            Err(error) => ClientProbe {
                attempted: true,
                initialized: false,
                server,
                detail: format!("stored argv `{}` failed: {error:#}", launch.argv.join(" ")),
            },
        };
    }
    if let Some(http) = clients::registered_http(kind, target.home, Some(target.root)) {
        let server = Some(http.url.clone());
        let mut headers = resolve_probe_headers(&http.headers);
        if kind == ClientKind::Codex {
            let codex_path = ClientKind::Codex.config_path_for(target.home, Some(target.root));
            for (name, value) in codex_env_http_header_values(&codex_path) {
                headers.entry(name).or_insert(value);
            }
        }
        let result = memnoth_mcp_client::HttpTransport::new(
            http.url.clone(),
            headers,
            http.token_env.clone(),
        )
        .and_then(|transport| Client::connect(Box::new(transport), VERIFY_TIMEOUT));
        return match result {
            Ok(_) => ClientProbe {
                attempted: true,
                initialized: true,
                server,
                detail: "HTTP endpoint answered server/discover".to_string(),
            },
            Err(error) => ClientProbe {
                attempted: true,
                initialized: false,
                server,
                detail: format!("HTTP endpoint {} failed: {error:#}", http.url),
            },
        };
    }
    ClientProbe {
        attempted: false,
        initialized: false,
        server: None,
        detail: "no stdio argv or HTTP endpoint found on read-back".to_string(),
    }
}

/// Whether the host CLI refused because it already holds a `memnoth` entry.
///
/// Claude Code exits non-zero with "MCP server memnoth already exists in user
/// config" when the name is taken, which is the normal state of a machine that
/// ran `mn setup` before — or one whose vault moved.
fn host_cli_name_taken(output: &std::process::Output) -> bool {
    String::from_utf8_lossy(&output.stderr)
        .to_ascii_lowercase()
        .contains("already exists")
}

/// Register through the host's own CLI, replacing an entry it already holds.
///
/// `mcp remove` is the documented way to overwrite an entry: the CLI offers no
/// `--force`, so without this a second `mn setup` on a configured machine failed
/// with "already exists" and reported the host as not configured. The remove
/// uses the same `user` scope the add writes, so a project-scoped server of the
/// same name is left alone.
fn host_cli_add(
    binary: &std::path::Path,
    name: &str,
    args: &[String],
) -> std::io::Result<(std::process::Output, bool)> {
    let output = clients::run_host_cli(binary, args)?;
    if output.status.success() || !host_cli_name_taken(&output) {
        return Ok((output, false));
    }
    let remove = [
        "mcp".to_string(),
        "remove".to_string(),
        name.to_string(),
        "--scope".to_string(),
        "user".to_string(),
    ];
    clients::run_host_cli(binary, &remove)?;
    clients::run_host_cli(binary, args).map(|output| (output, true))
}

fn add_with_host_cli(
    binary: &std::path::Path,
    entry: &Entry,
    header_env: &BTreeMap<String, String>,
    dry_run: bool,
) -> ClientStatus {
    add_with_host_cli_named(binary, clients::SERVER_NAME, entry, header_env, dry_run)
}

fn add_with_host_cli_named(
    binary: &std::path::Path,
    name: &str,
    entry: &Entry,
    header_env: &BTreeMap<String, String>,
    dry_run: bool,
) -> ClientStatus {
    let mut args: Vec<String> = vec![
        "mcp".into(),
        "add".into(),
        name.to_string(),
        "--scope".into(),
        "user".into(),
    ];
    let displayed = if let Some(command) = &entry.command {
        args.push("--transport".into());
        args.push("stdio".into());
        for (key, value) in &entry.env {
            args.push("--env".into());
            args.push(format!("{key}={value}"));
        }
        args.push("--".into());
        args.push(command.clone());
        args.extend(entry.args.iter().cloned());
        format!(
            "{} mcp add {} --scope user --transport stdio -- {command} {}",
            binary.display(),
            name,
            entry.args.join(" ")
        )
    } else {
        args.push("--transport".into());
        args.push("http".into());
        // Token on argv is unavoidable here: Claude Code has no documented
        // env indirection for a bearer header, and its CLI is the only writer
        // for its config shape. Hosts with indirection (Codex) never see this.
        if let Some(token) = &entry.token {
            args.push("--header".into());
            args.push(format!("Authorization: Bearer {token}"));
        }
        // Upstream headers travel as env references, never values: the host
        // CLI stores the reference string and the host expands it when it
        // connects. (A credential-class variable name the host covers may
        // still expand empty — the reference is refused nowhere else.)
        let mut displayed = format!(
            "{} mcp add {} --scope user --transport http --header \"Authorization: {}\"",
            binary.display(),
            name,
            clients::mask_token(entry.token.as_deref()),
        );
        for (header_name, env_var) in header_env {
            if let Some(reference) = header_env_ref(ClientKind::Claude, env_var) {
                args.push("--header".into());
                args.push(format!("{header_name}: {reference}"));
                displayed.push_str(&format!(" --header \"{header_name}: {reference}\""));
            }
        }
        args.push(entry.url.clone());
        displayed.push(' ');
        displayed.push_str(&entry.url);
        displayed
    };

    if dry_run {
        return ClientStatus {
            client: ClientKind::Claude.name().to_string(),
            path: binary.display().to_string(),
            present: true,
            registered: false,
            found: false,
            ok: true,
            detail: format!("would run `{displayed}`"),
        };
    }

    match host_cli_add(binary, name, &args) {
        Ok((output, replaced)) if output.status.success() => ClientStatus {
            client: ClientKind::Claude.name().to_string(),
            path: binary.display().to_string(),
            present: true,
            registered: true,
            found: true,
            ok: true,
            detail: if replaced {
                format!("replaced the existing `{name}` entry via `claude mcp add`")
            } else {
                "registered via `claude mcp add`".to_string()
            },
        },
        Ok((output, _)) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let first = stderr.lines().next().unwrap_or("").trim();
            ClientStatus {
                client: ClientKind::Claude.name().to_string(),
                path: binary.display().to_string(),
                present: true,
                registered: false,
                found: false,
                ok: false,
                detail: format!(
                    "`claude mcp add` failed (exit {}): {}",
                    output
                        .status
                        .code()
                        .map(|code| code.to_string())
                        .unwrap_or_else(|| "signal".into()),
                    if first.is_empty() {
                        "no message"
                    } else {
                        first
                    }
                ),
            }
        }
        Err(error) => ClientStatus {
            client: ClientKind::Claude.name().to_string(),
            path: binary.display().to_string(),
            present: true,
            registered: false,
            found: false,
            ok: false,
            detail: format!("cannot run `claude`: {error}"),
        },
    }
}

/// Let OpenCode update the project config it owns. This preserves JSONC
/// comments and avoids a global server whose vault/workspace accidentally
/// follows the first project where it was installed.
fn add_with_opencode_cli(
    binary: &Path,
    root: &Path,
    home: &Path,
    entry: &Entry,
    header_env: &BTreeMap<String, String>,
    dry_run: bool,
) -> ClientStatus {
    add_with_opencode_cli_named(
        binary,
        root,
        home,
        clients::SERVER_NAME,
        entry,
        header_env,
        dry_run,
    )
}

fn add_with_opencode_cli_named(
    binary: &Path,
    root: &Path,
    home: &Path,
    name: &str,
    entry: &Entry,
    header_env: &BTreeMap<String, String>,
    dry_run: bool,
) -> ClientStatus {
    let mut args = vec!["mcp".into(), "add".into()];
    for (key, value) in &entry.env {
        args.push("--env".into());
        args.push(format!("{key}={value}"));
    }
    args.push(name.to_string());
    if let Some(command) = &entry.command {
        args.push("--".into());
        args.push(command.clone());
        args.extend(entry.args.iter().cloned());
    } else {
        args.push("--url".into());
        args.push(entry.url.clone());
        // Token on argv: OpenCode's CLI takes the header as an argument and
        // documents no env indirection for it, so there is no quieter channel.
        if let Some(token) = &entry.token {
            args.push("--header".into());
            args.push(format!("Authorization=Bearer {token}"));
        }
        // Upstream headers as env references in this host's brace form; the
        // host expands them in its config strings when it connects.
        for (header_name, env_var) in header_env {
            if let Some(reference) = header_env_ref(ClientKind::OpenCode, env_var) {
                args.push("--header".into());
                args.push(format!("{header_name}={reference}"));
            }
        }
    }
    let path = ClientKind::OpenCode
        .config_path_for(home, Some(root))
        .display()
        .to_string();
    if dry_run {
        let present = std::path::Path::new(&path).exists();
        return ClientStatus {
            client: ClientKind::OpenCode.name().to_string(),
            path,
            present,
            registered: false,
            found: false,
            ok: true,
            detail: "would register in the current project's OpenCode config".into(),
        };
    }

    match clients::run_host_cli_at(binary, &args, Some(root)) {
        Ok(output) if output.status.success() => {
            let mut status = clients::status_named_for_workspace(
                ClientKind::OpenCode,
                home,
                Some(root),
                &entry.url,
                name,
            );
            if !status.registered {
                status.ok = false;
                status.detail =
                    format!("OpenCode returned success but its project config has no {name} entry");
            } else {
                status.detail = "registered through OpenCode CLI in project scope".into();
            }
            status
        }
        Ok(output) => {
            let first = String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("")
                .trim()
                .to_string();
            ClientStatus {
                client: ClientKind::OpenCode.name().to_string(),
                path,
                present: true,
                registered: false,
                found: false,
                ok: false,
                detail: format!(
                    "`opencode mcp add` failed (exit {}): {}",
                    output
                        .status
                        .code()
                        .map_or_else(|| "signal".into(), |code| code.to_string()),
                    if first.is_empty() {
                        "no message"
                    } else {
                        &first
                    },
                ),
            }
        }
        Err(error) => ClientStatus {
            client: ClientKind::OpenCode.name().to_string(),
            path,
            present: true,
            registered: false,
            found: false,
            ok: false,
            detail: format!("cannot run `opencode mcp add`: {error}"),
        },
    }
}

/// Register one named server into one host through the same dispatch
/// `mcp add` uses for Memnoth itself: Claude/OpenCode host CLIs preferred,
/// Zed's JSONC surgical writer, direct writers otherwise — then a read-back
/// verification, so `ok` means the entry is actually in the file.
///
/// This is the shared path the `/mcps` Catalog installs through, so a
/// third-party entry gets exactly the shape care a Memnoth entry gets.
/// Live-probing a third-party stdio server here would mean running vendor
/// code on install (the Catalog's contract is config writes only), so
/// verification is read-back; Memnoth's own entries additionally get the
/// live per-client probe in [`verify_written_at`].
pub fn add_named(
    kind: ClientKind,
    home: &Path,
    workspace: &Path,
    name: &str,
    entry: &Entry,
    dry_run: bool,
) -> ClientStatus {
    let status = if kind == ClientKind::Claude
        && let Some(binary) = clients::find_binary(kind.binary())
    {
        // The catalog carries no upstream header-env references in this
        // slice; `add` is the entry point that does.
        add_with_host_cli_named(&binary, name, entry, &BTreeMap::new(), dry_run)
    } else if kind == ClientKind::OpenCode
        && let Some(binary) = clients::find_binary(kind.binary())
    {
        add_with_opencode_cli_named(
            &binary,
            workspace,
            home,
            name,
            entry,
            &BTreeMap::new(),
            dry_run,
        )
    } else if kind == ClientKind::Zed {
        match add_zed_settings_named(home, workspace, name, entry, dry_run) {
            Ok(status) => status,
            Err(error) => ClientStatus {
                client: kind.name().to_string(),
                path: kind
                    .config_path_for(home, Some(workspace))
                    .display()
                    .to_string(),
                present: true,
                registered: false,
                found: false,
                ok: false,
                detail: format!("not written: {error:#}"),
            },
        }
    } else {
        match clients::write_named_for_workspace(kind, home, Some(workspace), name, entry, dry_run)
        {
            Ok(status) => status,
            Err(error) => ClientStatus {
                client: kind.name().to_string(),
                path: kind
                    .config_path_for(home, Some(workspace))
                    .display()
                    .to_string(),
                present: true,
                registered: false,
                found: false,
                ok: false,
                detail: format!("not written: {error:#}"),
            },
        }
    };
    if dry_run || !status.ok || !status.registered {
        return status;
    }
    // Read-back verification on the named entry.
    let readback =
        clients::status_named_for_workspace(kind, home, Some(workspace), &entry.url, name);
    if readback.registered {
        let mut verified = status;
        verified.detail = format!("{} (verified on read-back)", verified.detail);
        verified
    } else {
        let mut failed = status;
        failed.ok = false;
        failed.detail = format!(
            "{} — but no `{name}` entry found on read-back ({})",
            failed.detail, readback.detail
        );
        failed
    }
}

/// `memnoth mcp call`.
///
/// Reaches the same dispatcher `tools/call` does: the profile gate, the
/// confirmation path and every tool body are the server's, not a copy.
/// Whether the registered server (or this process's env) is read-only.
/// A host entry's stored env wins equally with the process env: both are
/// how a read-only registration reaches a diagnostic call.
fn effective_read_only(ctx: &AppContext) -> bool {
    let env_flag = std::env::var("MEMNOTH_MCP_READ_ONLY")
        .map(|value| matches!(value.trim(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    if env_flag {
        return true;
    }
    let Some(home) = clients::home_dir() else {
        return false;
    };
    ClientKind::ALL.iter().any(|kind| {
        clients::registered_launch(*kind, &home, Some(&ctx.root))
            .and_then(|launch| launch.env.get("MEMNOTH_MCP_READ_ONLY").cloned())
            .is_some_and(|value| matches!(value.trim(), "1" | "true" | "yes" | "on"))
    })
}

pub fn call(
    ctx: &AppContext,
    tool: &str,
    args_json: &str,
    profile: Profile,
    allow_writes: bool,
) -> Result<Value> {
    let binary = require_server(ctx)?;
    if profile == Profile::Agent {
        bail!("the agent profile needs the HTTP transport; use `memnoth mcp serve --http`");
    }
    let parsed: Value = if args_json.trim().is_empty() {
        json!({})
    } else {
        serde_json::from_str(args_json)
            .with_context(|| format!("--args is not JSON: {args_json}"))?
    };
    let arguments = parsed
        .as_object()
        .with_context(|| format!("--args must be a JSON object, got {parsed}"))?
        .clone();

    let mut env = BTreeMap::new();
    env.insert(
        "MEMNOTH_MCP_PROFILE".to_string(),
        profile.name().to_string(),
    );
    // A vault registered read-only must stay read-only through this diagnostic
    // path too: the server reads the flag from its environment, so a call that
    // dropped it could write to a vault the user marked read-only. The
    // registered env counts, not only this process's env; an explicit
    // `--allow-writes` is the one override, and it drops the flag entirely.
    let read_only = effective_read_only(ctx) && !allow_writes;
    if read_only {
        env.insert("MEMNOTH_MCP_READ_ONLY".to_string(), "1".to_string());
    } else if !allow_writes && let Ok(read_only_env) = std::env::var("MEMNOTH_MCP_READ_ONLY") {
        env.insert("MEMNOTH_MCP_READ_ONLY".to_string(), read_only_env);
    }
    env.insert("MEMNOTH_HOME".to_string(), ctx.home.display().to_string());
    // A `kg_*` tool chooses its workspace from `MEMNOTH_MCP_WORKSPACE` and then
    // the server's cwd, not from `--root`, so a call made against one checkout
    // silently read another (or none) and reported "no code graph". The CLI
    // knows which workspace it was asked about, so it says so.
    env.insert(
        "MEMNOTH_MCP_WORKSPACE".to_string(),
        ctx.root.display().to_string(),
    );
    let vault = absolute_vault(ctx.vault_path.clone())?;
    let args = vec!["--db".to_string(), vault.display().to_string()];
    let transport = StdioTransport::spawn(&binary.display().to_string(), &args, &env)
        .with_context(|| format!("cannot start the MCP server at {}", binary.display()))?;
    let mut client = Client::connect(Box::new(transport), CALL_TIMEOUT)?;
    if read_only {
        // Refuse a known-mutating tool before calling it: the server would
        // refuse too, but a diagnostic that burns a write attempt on a
        // read-only registration to learn that is not honest probing.
        let hint = client
            .refresh_tools()
            .ok()
            .and_then(|tools| {
                tools
                    .iter()
                    .find(|candidate| candidate.name == tool)
                    .map(|candidate| candidate.read_only_hint)
            })
            .flatten();
        if hint == Some(false) && !READ_ONLY_ALLOWED_WRITES.contains(&tool) {
            bail!(
                "tool `{tool}` is mutating (readOnlyHint=false) and the registered server is read-only; refusing to call it. Pass --allow-writes to allow writes for this call (the read-only flag is dropped for the probe)"
            );
        }
    }
    let outcome = client.call(tool, Value::Object(arguments))?;
    if outcome.is_error {
        bail!("tool `{tool}` failed: {}", outcome.text());
    }
    // Compute the joined text before the content blocks move into the decoder.
    let text = outcome.text();
    Ok(decode_content(outcome.content, text))
}

/// Prefer the tool's own JSON payload when it sent one.
pub(crate) fn decode_content(content: Vec<Value>, text: String) -> Value {
    if content.len() == 1
        && let Some(text) = content[0].get("text").and_then(Value::as_str)
        && let Ok(parsed) = serde_json::from_str::<Value>(text)
    {
        return parsed;
    }
    json!({ "content": content, "text": text })
}

/// `memnoth mcp selftest` inner implementation.
pub fn selftest_inner(ctx: &AppContext) -> Result<SelftestReport> {
    let binary = require_server(ctx)?;
    let profile = resolve_profile(ctx, None)?;
    run_selftest(&binary, ctx, profile)
}

fn run_selftest(
    binary: &std::path::Path,
    ctx: &AppContext,
    profile: Profile,
) -> Result<SelftestReport> {
    // The probe runs in `ctx.root`; hand it the absolute vault for the same
    // reason `serve` does.
    let db = absolute_vault(ctx.vault_path.clone())?;
    // A fresh sandbox home has no vault directory yet; the selftest must not
    // fail on a missing parent it was never asked to create.
    if let Some(parent) = db.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create the vault directory {}", parent.display()))?;
    }
    let output = std::process::Command::new(binary)
        .arg("--selftest")
        .arg("--db")
        .arg(&db)
        .current_dir(&ctx.root)
        .env("MEMNOTH_MCP_WORKSPACE", ctx.root.display().to_string())
        .env("MEMNOTH_MCP_PROFILE", profile.name())
        .env("MEMNOTH_HOME", ctx.home.display().to_string())
        .output()
        .with_context(|| format!("cannot run {}", binary.display()))?;
    Ok(SelftestReport {
        server: binary.display().to_string(),
        ok: output.status.success(),
        exit_code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

fn summarize(report: &SelftestReport) -> String {
    if report.ok {
        if let Some(line) = report.stdout.lines().find(|line| !line.trim().is_empty()) {
            return line.trim().to_string();
        }
        return "ok (no output)".to_string();
    }
    if let Some(line) = report.stderr.lines().find(|line| !line.trim().is_empty()) {
        return format!("failed: {}", line.trim());
    }
    match report.exit_code {
        Some(code) => format!("failed with exit code {code}"),
        None => "failed without an exit code".to_string(),
    }
}

fn require_server(ctx: &AppContext) -> Result<PathBuf> {
    ctx.mcp_binary().ok_or_else(|| {
        anyhow::anyhow!(
            "no `memnoth-mcp` binary found; build `crates/memnoth-mcp` (its sibling crates are \
             not in this tree yet) or set MEMNOTH_MCP_BIN to its path"
        )
    })
}

/// `memnoth mcp remove`.
pub fn remove(
    ctx: &AppContext,
    client_names: &[String],
    remove_token: bool,
    dry_run: bool,
) -> Result<RemoveReport> {
    let _ = remove_token;
    let home = clients::home_dir().context(
        "cannot find a home directory (set HOME or USERPROFILE); no client config can be written",
    )?;

    // Unknown names are an error, not a silent no-op: the same parser `add`
    // uses, so a typo cannot report "removed" for a client never acted on.
    let kinds: Vec<ClientKind> = if client_names.is_empty() {
        clients::detect(&home)
    } else {
        ClientKind::parse_list(client_names)?
    };

    let mut results = Vec::new();
    let mut snippets = Vec::new();

    for kind in kinds {
        let status = match kind {
            ClientKind::Claude => remove_claude(&home, &ctx.root, dry_run),
            ClientKind::Zed => {
                match remove_zed_jsonc(&home, &ctx.root, clients::SERVER_NAME, dry_run) {
                    Some(status) => status,
                    None => clients::remove_for_workspace(kind, &home, Some(&ctx.root), dry_run),
                }
            }
            _ => clients::remove_for_workspace(kind, &home, Some(&ctx.root), dry_run),
        };
        if !status.ok && status.registered {
            // Still registered and we could not remove it: hand back the
            // shape so the manual step is concrete, not a shrug.
            let entry = Entry::http(ctx.mcp_url(), None);
            snippets.push(clients::snippet(kind, &entry));
        }
        results.push(status);
    }

    Ok(RemoveReport { results, snippets })
}

/// Remove Memnoth from Claude Code through its own CLI when present —
/// `mcp remove memnoth --scope user`, the same scope `add` writes — and
/// through the direct JSON writer otherwise. A dry run reports the exact
/// command and the real config path; it prints nothing itself.
fn remove_claude(home: &Path, workspace: &Path, dry_run: bool) -> ClientStatus {
    let path = ClientKind::Claude
        .config_path_for(home, Some(workspace))
        .display()
        .to_string();
    let was =
        clients::status_for_workspace(ClientKind::Claude, home, Some(workspace), "").registered;
    if let Some(binary) = clients::find_binary(ClientKind::Claude.binary()) {
        let args = vec![
            "mcp".to_string(),
            "remove".to_string(),
            clients::SERVER_NAME.to_string(),
            "--scope".to_string(),
            "user".to_string(),
        ];
        if dry_run {
            return ClientStatus {
                client: "claude".into(),
                ok: true,
                present: true,
                registered: was,
                found: was,
                detail: format!(
                    "would run `{} mcp remove {}` --scope user",
                    binary.display(),
                    clients::SERVER_NAME
                ),
                path,
            };
        }
        return match clients::run_host_cli(&binary, &args) {
            Ok(output) if output.status.success() => ClientStatus {
                client: "claude".into(),
                ok: true,
                present: true,
                registered: false,
                found: false,
                detail: "removed via `claude mcp remove --scope user`".into(),
                path,
            },
            Ok(output) => {
                let first = String::from_utf8_lossy(&output.stderr)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                ClientStatus {
                    client: "claude".into(),
                    ok: false,
                    present: true,
                    registered: was,
                    found: was,
                    detail: format!(
                        "not removed: `claude mcp remove` failed (exit {}): {}",
                        output
                            .status
                            .code()
                            .map_or_else(|| "signal".into(), |c| c.to_string()),
                        if first.is_empty() {
                            "no message"
                        } else {
                            &first
                        }
                    ),
                    path,
                }
            }
            Err(error) => ClientStatus {
                client: "claude".into(),
                ok: false,
                present: true,
                registered: was,
                found: was,
                detail: format!("not removed: cannot run `claude`: {error}"),
                path,
            },
        };
    }
    clients::remove_for_workspace(ClientKind::Claude, home, Some(workspace), dry_run)
}

/// Remove one entry from Zed's JSONC settings by splicing bytes out of the
/// original text: comments, trailing commas and peer servers survive.
/// Returns `None` when the file is strict JSON (the shared JSON remover
/// owns it) or absent.
fn remove_zed_jsonc(
    home: &Path,
    workspace: &Path,
    name: &str,
    dry_run: bool,
) -> Option<ClientStatus> {
    let path = ClientKind::Zed.config_path_for(home, Some(workspace));
    let path_text = path.display().to_string();
    let text = std::fs::read_to_string(&path).ok()?;
    if serde_json::from_str::<Value>(&text).is_ok() {
        return None;
    }
    let status = |ok: bool, registered: bool, detail: String| ClientStatus {
        client: ClientKind::Zed.name().to_string(),
        path: path_text.clone(),
        present: path.exists(),
        registered,
        found: registered,
        ok,
        detail,
    };
    let masked = mask_jsonc(&text);
    let root: Value = match serde_json::from_str(&masked) {
        Ok(root) => root,
        Err(error) => {
            return Some(status(
                false,
                false,
                format!("not removed: {path_text} is not valid JSONC ({error})"),
            ));
        }
    };
    let bytes = masked.as_bytes();
    let root_open = bytes.iter().position(|byte| !byte.is_ascii_whitespace())?;
    if bytes.get(root_open) != Some(&b'{') {
        return Some(status(
            false,
            false,
            format!("not removed: {path_text} does not hold a JSON object"),
        ));
    }
    let root_close = matching_close(bytes, root_open)?;
    let container_at = find_member_value(&masked, "context_servers", root_open + 1, root_close, 1)?;
    if bytes.get(container_at) != Some(&b'{') {
        return Some(status(
            false,
            true,
            format!("not removed: `context_servers` in {path_text} is not an object"),
        ));
    }
    let container_close = matching_close(bytes, container_at)?;
    let Some(value_start) = find_member_value(&masked, name, container_at + 1, container_close, 2)
    else {
        return Some(status(true, false, "not configured".into()));
    };
    let _ = &root;
    let key_start = find_member_key_start(&masked, name, container_at + 1, value_start)?;
    let mut value_end = json_value_end(bytes, value_start)?;
    while value_end > value_start && bytes[value_end - 1].is_ascii_whitespace() {
        value_end -= 1;
    }
    // Comma handling on the masked copy: a following comma goes with the
    // member; a last member instead takes its preceding comma with it.
    let (remove_start, remove_end) = {
        let mut after = value_end;
        while after < bytes.len() && bytes[after].is_ascii_whitespace() {
            after += 1;
        }
        if bytes.get(after) == Some(&b',') {
            (key_start, after + 1)
        } else {
            let mut before = key_start;
            while before > 0 && bytes[before - 1].is_ascii_whitespace() {
                before -= 1;
            }
            if before > 0 && bytes[before - 1] == b',' {
                (before - 1, value_end)
            } else {
                (key_start, value_end)
            }
        }
    };
    let mut output = text.as_bytes().to_vec();
    output.splice(remove_start..remove_end, []);
    let edited = match String::from_utf8(output) {
        Ok(edited) => edited,
        Err(_) => {
            return Some(status(
                false,
                true,
                format!("not removed: edited {path_text} would no longer be UTF-8"),
            ));
        }
    };
    if serde_json::from_str::<Value>(&mask_jsonc(&edited)).is_err() {
        return Some(status(
            false,
            true,
            format!(
                "not removed: edited {path_text} would no longer be valid JSONC; refusing to write it"
            ),
        ));
    }
    if dry_run {
        return Some(status(
            true,
            true,
            format!("would remove `{name}` from {path_text} (JSONC comments preserved)"),
        ));
    }
    match clients::atomic_write(&path, &edited, false) {
        Ok(()) => Some(status(
            true,
            false,
            format!("removed `{name}` from {path_text} (JSONC comments preserved)"),
        )),
        Err(error) => Some(status(
            false,
            true,
            format!("not removed: cannot write {path_text}: {error:#}"),
        )),
    }
}

/// Byte offset of a member key (`"name"`) whose value starts at or after
/// `value_at`, at the expected depth. Mirrors [`find_member_value`].
fn find_member_key_start(masked: &str, key: &str, from: usize, value_at: usize) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let mut search = from;
    while search < value_at {
        let relative = masked.get(search..value_at)?.find(&needle)?;
        let key_start = search + relative;
        let bytes = masked.as_bytes();
        let mut at = key_start + needle.len();
        while at < value_at && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if bytes.get(at) == Some(&b':') {
            return Some(key_start);
        }
        search = key_start + needle.len();
    }
    None
}

/// `memnoth mcp list`.
pub fn list(ctx: &AppContext) -> Result<ListReport> {
    let home = clients::home_dir();
    let url = ctx.mcp_url();
    let mut clients_vec = Vec::new();
    let mut registrations = std::collections::BTreeMap::new();
    if let Some(home) = home {
        for kind in ClientKind::ALL {
            let (status, registration) =
                clients::status_with_registration(kind, &home, Some(&ctx.root), &url);
            if let Some(registration) = registration {
                registrations.insert(status.client.clone(), registration);
            }
            clients_vec.push(status);
        }
    }

    Ok(ListReport {
        url,
        token_present: ctx.mcp_token().is_some(),
        clients: clients_vec,
        registrations,
    })
}

/// Status tools a probe prefers, cheapest first: read-only, no arguments.
const PROBE_PREFERENCE: &[&str] = &[
    "mem_stats",
    "kg_status",
    "coord_status",
    "git_status",
    "fs_list",
    "vault_top",
    "now",
];

/// Whether a tool can be called with `{}`: no schema, or nothing required.
fn takes_no_arguments(schema: &Value) -> bool {
    match schema.get("required").and_then(Value::as_array) {
        Some(required) => required.is_empty(),
        None => true,
    }
}

/// The tool `mcp test` should call.
///
/// The caller's own choice wins. Otherwise a cheap status read the profile
/// publishes, and failing that any published tool that needs no arguments — a
/// probe that fails on a missing argument says nothing about the server.
fn probe_tool(
    requested: &str,
    advertised: &[(String, bool, Option<bool>)],
    read_only: bool,
) -> Option<String> {
    if !requested.is_empty() {
        return Some(requested.to_string());
    }
    // Under a read-only registration a known-mutating tool is never chosen
    // as the default probe. Unknown hints stay eligible: the server itself
    // enforces read-only, and its denial is the honest answer then.
    let eligible = |hint: &Option<bool>| !read_only || *hint != Some(false);
    if let Some(name) = PROBE_PREFERENCE.iter().find(|name| {
        advertised
            .iter()
            .any(|(tool, bare, hint)| *bare && tool.as_str() == **name && eligible(hint))
    }) {
        return Some((*name).to_string());
    }
    advertised
        .iter()
        .find(|(_, bare, hint)| *bare && eligible(hint))
        .or_else(|| advertised.iter().find(|(_, _, hint)| eligible(hint)))
        .map(|(name, _, _)| name.clone())
}

/// `memnoth mcp test`.
pub fn test(
    ctx: &AppContext,
    tool: Option<&str>,
    profile: Option<Profile>,
    allow_writes: bool,
) -> Result<TestReport> {
    let profile = resolve_profile(ctx, profile)?;
    let url = ctx.mcp_url();
    let token = ctx.mcp_token();

    // The agent profile is HTTP-only, so a stdio probe would fail at initialize
    // with the server's own refusal; say the useful thing instead.
    if profile == Profile::Agent {
        bail!(
            "the agent profile needs the HTTP transport; use `memnoth mcp serve --http --profile agent`"
        );
    }

    // The caller may name the probe; otherwise it is chosen after `tools/list`,
    // from the tools this profile actually advertises.
    let requested = tool.unwrap_or_default().to_string();

    // The probe talks to the same server process a host would: stdio, the
    // vault, and the profile under test. `Client::connect` performs the
    // server/discover probe, so a failed discover is the first honest failure.
    let Some(binary) = ctx.mcp_binary() else {
        return Ok(TestReport {
            tools_list_ok: false,
            tool_count: 0,
            tools: Vec::new(),
            server_name: String::new(),
            server_version: String::new(),
            protocol_version: String::new(),
            call_ok: false,
            tool_called: requested.clone(),
            call_result: json!({
                "error": "no `memnoth-mcp` binary found; build `crates/memnoth-mcp` or set MEMNOTH_MCP_BIN"
            }),
            url,
            server: "local stdio (no `memnoth-mcp` binary found)".to_string(),
            profile: profile.name().to_string(),
            expected_denial: None,
        });
    };

    let tested_server = format!("local stdio · {}", binary.display());

    let mut env = BTreeMap::new();
    env.insert(
        "MEMNOTH_MCP_PROFILE".to_string(),
        profile.name().to_string(),
    );
    // A `kg_*` probe reads its workspace from this, not from the process cwd:
    // without it, `mcp test --profile code` asked about the directory the CLI
    // happened to run in and blamed the server for having no graph.
    env.insert(
        "MEMNOTH_MCP_WORKSPACE".to_string(),
        ctx.root.display().to_string(),
    );
    env.insert("MEMNOTH_HOME".to_string(), ctx.home.display().to_string());
    // Honor the registered read-only env: a probe against a read-only
    // registration runs read-only, and only an explicit `--allow-writes`
    // drops the flag for this probe.
    let read_only = effective_read_only(ctx) && !allow_writes;
    if read_only {
        env.insert("MEMNOTH_MCP_READ_ONLY".to_string(), "1".to_string());
    }
    if let Some(token) = token {
        env.insert("MEMNOTH_MCP_TOKEN".to_string(), token);
    }
    let vault = absolute_vault(ctx.vault_path.clone())?;
    let args = vec!["--db".to_string(), vault.display().to_string()];

    let transport = match StdioTransport::spawn(&binary.display().to_string(), &args, &env) {
        Ok(transport) => transport,
        Err(error) => {
            return Ok(TestReport {
                tools_list_ok: false,
                tool_count: 0,
                tools: Vec::new(),
                server_name: String::new(),
                server_version: String::new(),
                protocol_version: String::new(),
                call_ok: false,
                tool_called: requested.clone(),
                call_result: json!({
                    "error": format!("cannot start `{}`: {error:#}", binary.display())
                }),
                url,
                server: tested_server.clone(),
                profile: profile.name().to_string(),
                expected_denial: None,
            });
        }
    };

    let mut client = match Client::connect(Box::new(transport), CALL_TIMEOUT) {
        Ok(client) => client,
        Err(error) => {
            return Ok(TestReport {
                tools_list_ok: false,
                tool_count: 0,
                tools: Vec::new(),
                server_name: String::new(),
                server_version: String::new(),
                protocol_version: String::new(),
                call_ok: false,
                tool_called: requested.clone(),
                // `error:#` already starts with `initialize failed`, so no prefix.
                call_result: json!({ "error": format!("{error:#}") }),
                url,
                server: tested_server.clone(),
                profile: profile.name().to_string(),
                expected_denial: None,
            });
        }
    };

    // Capture the server's self-description before the mutable tools/call path
    // borrows the client. The receipt names the MCP server's version, not the
    // CLI's: they ship together but are different binaries and can drift.
    let server = client.server().clone();

    // Run tools/list. The probe has to be a tool the profile publishes: the old
    // default was `vault_status`, which no profile has ever advertised, so a
    // healthy server answered `unknown tool` and `mcp test` blamed the wire.
    let advertised = match client.refresh_tools() {
        Ok(tools) => tools
            .iter()
            .map(|tool| {
                (
                    tool.name.clone(),
                    takes_no_arguments(&tool.input_schema),
                    tool.read_only_hint,
                )
            })
            .collect::<Vec<_>>(),
        Err(error) => {
            return Ok(TestReport {
                tools_list_ok: false,
                tool_count: 0,
                tools: Vec::new(),
                server_name: String::new(),
                server_version: String::new(),
                protocol_version: String::new(),
                call_ok: false,
                tool_called: requested.clone(),
                call_result: json!({ "error": format!("tools/list failed: {error:#}") }),
                url,
                server: tested_server.clone(),
                profile: profile.name().to_string(),
                expected_denial: None,
            });
        }
    };

    let tool_count = advertised.len();
    let Some(tool_name) = probe_tool(&requested, &advertised, read_only) else {
        return Ok(TestReport {
            tools_list_ok: true,
            tool_count,
            tools: advertised.iter().map(|(name, _, _)| name.clone()).collect(),
            server_name: server.name.clone(),
            server_version: server.version.clone(),
            protocol_version: server.protocol.clone(),
            call_ok: false,
            tool_called: String::new(),
            call_result: json!({
                "error": if read_only {
                    format!(
                        "profile `{}` advertises no tool that is safe to probe under the registered read-only server; pass --allow-writes to probe a mutating tool",
                        profile.name()
                    )
                } else {
                    format!("profile `{}` advertises no tools", profile.name())
                }
            }),
            url,
            server: tested_server.clone(),
            profile: profile.name().to_string(),
            expected_denial: None,
        });
    };

    // An explicitly named mutating probe under a read-only registration is
    // refused *without calling it* — the refusal is the result, and it
    // names the rule and the one override. Unknown hints still call: the
    // server enforces read-only and its denial is evidence.
    if read_only {
        let hint = advertised
            .iter()
            .find(|(name, _, _)| name == &tool_name)
            .and_then(|(_, _, hint)| *hint);
        if hint == Some(false) && !READ_ONLY_ALLOWED_WRITES.contains(&tool_name.as_str()) {
            return Ok(TestReport {
                tools_list_ok: true,
                tool_count,
                tools: advertised.iter().map(|(name, _, _)| name.clone()).collect(),
                server_name: server.name.clone(),
                server_version: server.version.clone(),
                protocol_version: server.protocol.clone(),
                call_ok: false,
                tool_called: tool_name.clone(),
                call_result: json!({
                    "error": format!(
                        "tool `{tool_name}` is mutating (readOnlyHint=false) and the registered server is read-only (scope `mcp:write`); refusing to call it without --allow-writes"
                    )
                }),
                url,
                server: tested_server.clone(),
                profile: profile.name().to_string(),
                expected_denial: None,
            });
        }
    }

    // Call the probe. A tool that answers "no such file" is a working wire and a
    // failed question, which is exactly what `call_ok` distinguishes.
    let (call_ok, call_result) = match client.call(&tool_name, json!({})) {
        Ok(outcome) => {
            let call_ok = !outcome.is_error;
            let text = outcome.text();
            (call_ok, decode_content(outcome.content, text))
        }
        Err(error) => (
            false,
            json!({ "error": format!("tools/call failed: {error:#}") }),
        ),
    };

    // Expected-denial probe: only under a read-only registration, so a mutating
    // tool cannot change data even if policy is broken. The server's refusal is
    // the evidence; a successful call is recorded as a failed expectation.
    let expected_denial = if read_only {
        advertised
            .iter()
            .find(|(name, _, hint)| {
                *hint == Some(false) && !READ_ONLY_ALLOWED_WRITES.contains(&name.as_str())
            })
            .map(|(denial_tool, _, _)| {
                let tool = denial_tool.clone();
                match client.call(&tool, json!({})) {
                    Ok(outcome) if outcome.is_error => DenialReport {
                        tool,
                        denied: true,
                        reason: cap_text(&outcome.text(), MAX_RECEIPT_DETAIL_BYTES),
                    },
                    Ok(_) => DenialReport {
                        tool,
                        denied: false,
                        reason:
                            "read-only policy did not refuse the mutating probe; the call executed"
                                .to_string(),
                    },
                    Err(error) => DenialReport {
                        tool,
                        reason: cap_text(
                            &format!("denial probe could not complete: {error}"),
                            MAX_RECEIPT_DETAIL_BYTES,
                        ),
                        denied: false,
                    },
                }
            })
    } else {
        None
    };

    Ok(TestReport {
        tools_list_ok: true,
        tool_count,
        tools: advertised.iter().map(|(name, _, _)| name.clone()).collect(),
        server_name: server.name.clone(),
        server_version: server.version.clone(),
        protocol_version: server.protocol.clone(),
        call_ok,
        tool_called: tool_name,
        call_result,
        url,
        server: tested_server.clone(),
        profile: profile.name().to_string(),
        expected_denial,
    })
}

/// Parse `mcp test --clients` values into unique host kinds.
pub fn parse_host_clients(values: &[String]) -> Result<Vec<ClientKind>> {
    let mut out = Vec::new();
    for value in values {
        for part in value.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            let kind = ClientKind::from_name(part).ok_or_else(|| {
                anyhow::anyhow!(
                    "unknown client {part:?}; use claude, cursor, codex, zed, opencode, vscode, gemini"
                )
            })?;
            if !out.contains(&kind) {
                out.push(kind);
            }
        }
    }
    if out.is_empty() {
        bail!(
            "`--clients` needs at least one client name: claude, cursor, codex, zed, opencode, vscode, gemini"
        );
    }
    Ok(out)
}

/// The harness label a receipt from this host carries.
pub fn harness_label(kind: ClientKind) -> &'static str {
    match kind {
        ClientKind::Claude => "claude-code",
        kind => kind.name(),
    }
}

/// Verify the local MCP entry a host actually has in its own config.
///
/// This launches the stored argv, environment and working directory verbatim —
/// never a reconstructed default — so a receipt can attest what that host's
/// configuration does. The CLI must be registered for the client first; a
/// missing registration is a usage error, not a fabricated failed receipt.
pub fn test_registered_client(
    ctx: &AppContext,
    kind: ClientKind,
    tool: Option<&str>,
) -> Result<HostTestReport> {
    let home = clients::home_dir()
        .context("cannot determine the home directory that holds client configs")?;
    let config_path = kind.config_path_for(&home, Some(&ctx.root));
    let (status, registration) =
        clients::status_with_registration(kind, &home, Some(&ctx.root), &ctx.mcp_url());
    let parked = status.detail.starts_with("disabled") && status.detail.contains("parked");
    let host_state = if !status.ok || status.detail.starts_with("unreadable") {
        "unreadable"
    } else if parked {
        "parked"
    } else if status.detail.starts_with("disabled") {
        "disabled"
    } else if !status.registered {
        "not_connected"
    } else if registration.as_ref().is_some_and(|entry| {
        entry.transport == crate::mcp::clients::Transport::Stdio && !entry.command_exists
    }) {
        "needs_repair"
    } else {
        "connected"
    };
    let scope = if status.path.is_empty() {
        None
    } else if std::path::Path::new(&status.path).starts_with(&ctx.root) {
        Some("project".to_string())
    } else {
        Some("user".to_string())
    };
    if host_state == "not_connected" {
        bail!(
            "no local stdio `memnoth` registration found for {} in {}; register it with `mn mcp add --local --profile code --clients {}`",
            kind.name(),
            config_path.display(),
            kind.name()
        );
    }
    let harness = harness_label(kind).to_string();
    let url = format!("stdio://{}", kind.name());
    let server_label = format!(
        "{} registered config · {}",
        kind.name(),
        config_path.display()
    );
    let requested = tool.unwrap_or_default().to_string();
    let enabled = if parked {
        Some(false)
    } else {
        registration.as_ref().and_then(|entry| entry.enabled)
    };
    let raw_launch = if host_state == "connected" {
        clients::registered_launch(kind, &home, Some(&ctx.root))
    } else {
        None
    };
    let profile_name = raw_launch
        .as_ref()
        .and_then(|launch| launch.env.get("MEMNOTH_MCP_PROFILE"))
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
        .map(|value| value.chars().take(32).collect::<String>())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| ctx.profile());
    let profile_name = profile_name.chars().take(32).collect::<String>();
    let failed = |error: String| TestReport {
        tools_list_ok: false,
        tool_count: 0,
        tools: Vec::new(),
        server_name: String::new(),
        server_version: String::new(),
        protocol_version: String::new(),
        call_ok: false,
        tool_called: requested.clone(),
        call_result: json!({ "error": error }),
        url: url.clone(),
        server: server_label.clone(),
        profile: profile_name.clone(),
        expected_denial: None,
    };
    let scope_text = scope.clone();
    let host_with = |command: String, report: TestReport| HostTestReport {
        client: kind.name().to_string(),
        harness: harness.clone(),
        config_path: config_path.display().to_string(),
        command,
        host_state: host_state.to_string(),
        enabled,
        parked,
        scope: scope_text.clone(),
        report,
    };
    let Some(launch) = raw_launch else {
        let detail = match host_state {
            "parked" => {
                "host has Memnoth parked (disabled) — enable it before checking".to_string()
            }
            "disabled" => {
                "host has Memnoth switched off in its own config — enable it before checking"
                    .to_string()
            }
            "unreadable" => format!("host config is unreadable: {}", status.detail),
            "needs_repair" => {
                "registered command is missing on this machine — reconnect it".to_string()
            }
            _ => "no local stdio Memnoth registration is present".to_string(),
        };
        return Ok(host_with(String::new(), failed(detail)));
    };
    let command = launch.argv.join(" ");
    let cwd = clients::launch_cwd_for(&launch, &ctx.root);
    let read_only = launch
        .env
        .get("MEMNOTH_MCP_READ_ONLY")
        .is_some_and(|value| matches!(value.trim(), "1" | "true" | "yes" | "on"));
    let host = |report: TestReport| host_with(command.clone(), report);

    let Some(program) = launch.argv.first() else {
        bail!("registered {} entry has no command", kind.name());
    };
    let args = &launch.argv[1..];
    let transport = match StdioTransport::spawn_in(program, args, &launch.env, Some(cwd.as_path()))
    {
        Ok(transport) => transport,
        Err(error) => {
            return Ok(host(failed(format!("cannot start `{program}`: {error:#}"))));
        }
    };
    let mut client = match Client::connect(Box::new(transport), CALL_TIMEOUT) {
        Ok(client) => client,
        Err(error) => return Ok(host(failed(format!("{error:#}")))),
    };
    let server = client.server().clone();
    let advertised = match client.refresh_tools() {
        Ok(tools) => tools
            .iter()
            .map(|tool| {
                (
                    tool.name.clone(),
                    takes_no_arguments(&tool.input_schema),
                    tool.read_only_hint,
                )
            })
            .collect::<Vec<_>>(),
        Err(error) => {
            return Ok(host(failed(format!("tools/list failed: {error:#}"))));
        }
    };
    let tool_count = advertised.len();
    let tool_names: Vec<String> = advertised.iter().map(|(name, _, _)| name.clone()).collect();
    let base = |call_ok: bool,
                tool_called: String,
                call_result: Value,
                expected_denial: Option<DenialReport>| {
        TestReport {
            tools_list_ok: true,
            tool_count,
            tools: tool_names.clone(),
            server_name: server.name.clone(),
            server_version: server.version.clone(),
            protocol_version: server.protocol.clone(),
            call_ok,
            tool_called,
            call_result,
            url: url.clone(),
            server: server_label.clone(),
            profile: profile_name.clone(),
            expected_denial,
        }
    };
    let Some(tool_name) = probe_tool(&requested, &advertised, read_only) else {
        return Ok(host(base(
            false,
            String::new(),
            json!({
                "error": if read_only {
                    format!(
                        "profile `{profile_name}` advertises no tool that is safe to probe under the registered read-only server"
                    )
                } else {
                    format!("profile `{profile_name}` advertises no tools")
                }
            }),
            None,
        )));
    };
    if read_only {
        let hint = advertised
            .iter()
            .find(|(name, _, _)| name == &tool_name)
            .and_then(|(_, _, hint)| *hint);
        if hint == Some(false) {
            return Ok(host(base(
                false,
                tool_name.clone(),
                json!({
                    "error": format!(
                        "tool `{tool_name}` is mutating (readOnlyHint=false) and the registered config is read-only (scope `mcp:write`); refusing to call it"
                    )
                }),
                None,
            )));
        }
    }
    let (call_ok, call_result) = match client.call(&tool_name, json!({})) {
        Ok(outcome) => {
            let call_ok = !outcome.is_error;
            let text = outcome.text();
            (call_ok, decode_content(outcome.content, text))
        }
        Err(error) => (
            false,
            json!({ "error": format!("tools/call failed: {error:#}") }),
        ),
    };
    let expected_denial = if read_only {
        advertised
            .iter()
            .find(|(name, _, hint)| {
                *hint == Some(false) && !READ_ONLY_ALLOWED_WRITES.contains(&name.as_str())
            })
            .map(|(denial_tool, _, _)| {
                let tool = denial_tool.clone();
                match client.call(&tool, json!({})) {
                    Ok(outcome) if outcome.is_error => DenialReport {
                        tool,
                        denied: true,
                        reason: cap_text(&outcome.text(), MAX_RECEIPT_DETAIL_BYTES),
                    },
                    Ok(_) => DenialReport {
                        tool,
                        denied: false,
                        reason:
                            "read-only policy did not refuse the mutating probe; the call executed"
                                .to_string(),
                    },
                    Err(error) => DenialReport {
                        tool,
                        reason: cap_text(
                            &format!("denial probe could not complete: {error}"),
                            MAX_RECEIPT_DETAIL_BYTES,
                        ),
                        denied: false,
                    },
                }
            })
    } else {
        None
    };
    Ok(host(base(call_ok, tool_name, call_result, expected_denial)))
}

/// Cap one receipt free-text field without uploading tool content or breaking
/// the server's byte bound. UTF-8 safe: never cuts inside a code point.
fn cap_text(text: &str, max_bytes: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return "server refused the mutating probe under read-only policy".to_string();
    }
    if flat.len() <= max_bytes {
        return flat;
    }
    let keep = max_bytes.saturating_sub(3);
    let mut cut = String::new();
    for ch in flat.chars() {
        if cut.len() + ch.len_utf8() > keep {
            break;
        }
        cut.push(ch);
    }
    cut.push('…');
    cut
}

/// Maximum bytes for server-safe receipt free-text fields (matches the plane).
const MAX_RECEIPT_DETAIL_BYTES: usize = 480;

/// Stable id for one machine's receipt of one profile/project.
///
/// The profile and project are not unique across a team: two developers on the
/// same project would otherwise overwrite each other's receipt. The machine
/// identity is hashed so the wire id carries no hostname, while re-verifying on
/// one machine updates its own row.
pub fn machine_key(machine: &str) -> String {
    let digest = blake3::hash(machine.as_bytes()).to_hex().to_string();
    digest[..12].to_string()
}

fn receipt_id(harness: &str, profile: &str, project: Option<&str>, machine: &str) -> String {
    format!(
        "{harness}:{profile}:{}:{}",
        project.unwrap_or("org"),
        machine_key(machine)
    )
    .chars()
    .take(160)
    .collect()
}

/// Upload the report of a local `mcp test` as an evidence receipt.
///
/// Explicit, never background: the caller asked for `--upload`, so a failure to
/// sign in or reach the control plane is reported instead of swallowed. The
/// receipt carries only versions, tool names and this verifier's own verdict.
pub fn upload_receipt(
    ctx: &AppContext,
    report: &TestReport,
) -> Result<memnoth_cloud_client::types::ConnectionReceiptUpload> {
    upload_receipt_for_harness(ctx, report, "memnoth-cli")
}

/// Upload one verified host-config probe as a receipt labeled with that host.
pub fn upload_receipt_for_client(
    ctx: &AppContext,
    host: &HostTestReport,
) -> Result<memnoth_cloud_client::types::ConnectionReceiptUpload> {
    let client = crate::cloud::signed_in_client(ctx)?;
    let machine = crate::report::instance_id(ctx);
    let mut receipt = build_receipt_upload(
        &host.report,
        &host.harness,
        crate::report::project_id(ctx),
        &machine,
        chrono::Utc::now().to_rfc3339(),
    );
    receipt.host_enabled = host.enabled;
    receipt.host_scope = host.scope.clone();
    receipt.device_key = Some(machine_key(&machine));
    receipt.check_version = Some(1);
    if host.state_is_not_ready() && receipt.handshake.status == "failed" {
        receipt.handshake.detail = match host.host_state.as_str() {
            "parked" => "host has Memnoth parked (disabled); no handshake was run".to_string(),
            "disabled" => {
                "host has Memnoth switched off in its own config; no handshake was run".to_string()
            }
            "unreadable" => "host config could not be read; no handshake was run".to_string(),
            "needs_repair" => "registered command is missing; no handshake was run".to_string(),
            _ => receipt.handshake.detail,
        };
    }
    Ok(client.upload_connection_receipt(&receipt)?)
}

impl HostTestReport {
    /// Whether the host could not be tested because it was not in a runnable
    /// state (disabled, parked, unreadable, needs repair).
    pub fn state_is_not_ready(&self) -> bool {
        matches!(
            self.host_state.as_str(),
            "disabled" | "parked" | "unreadable" | "needs_repair"
        )
    }
}

/// Upload the selected host's full check, labelled for the web MCP surface.
pub fn upload_host_check(
    ctx: &AppContext,
    kind: ClientKind,
) -> Result<memnoth_cloud_client::types::ConnectionReceiptUpload> {
    let host = test_registered_client(ctx, kind, None)?;
    upload_receipt_for_client(ctx, &host)
}

/// Build the non-sensitive `/mcps` context snapshot for the web MCP surface.
pub fn build_context_snapshot(
    ctx: &AppContext,
) -> Result<memnoth_cloud_client::types::McpContextSnapshotUpload> {
    let home = clients::home_dir().context("cannot determine the home directory")?;
    build_context_snapshot_at(ctx, &home)
}

fn build_context_snapshot_at(
    ctx: &AppContext,
    home: &std::path::Path,
) -> Result<memnoth_cloud_client::types::McpContextSnapshotUpload> {
    let workspace = Some(ctx.root.as_path());
    let detected: Vec<ClientKind> = clients::detect(home);
    let project = crate::report::project_id(ctx).or_else(|| paired_project(ctx));
    let device_key = machine_key(&crate::report::instance_id(ctx));
    let mut hosts = Vec::with_capacity(ClientKind::ALL.len());
    for kind in ClientKind::ALL {
        let (status, registration) =
            clients::status_with_registration(kind, home, workspace, &ctx.mcp_url());
        let parked = status.detail.starts_with("disabled") && status.detail.contains("parked");
        let state = if !status.ok || status.detail.starts_with("unreadable") {
            "unreadable"
        } else if parked || status.detail.starts_with("disabled") {
            "disabled"
        } else if status.registered {
            if registration.as_ref().is_some_and(|entry| {
                entry.transport == clients::Transport::Stdio && !entry.command_exists
            }) {
                "needs_repair"
            } else {
                "connected"
            }
        } else if detected.contains(&kind) {
            "not_connected"
        } else {
            "not_installed"
        };
        let scope = if status.path.is_empty() {
            None
        } else if std::path::Path::new(&status.path).starts_with(&ctx.root) {
            Some("project".to_string())
        } else {
            Some("user".to_string())
        };
        let launch = clients::registered_launch(kind, home, workspace);
        let profile = launch
            .as_ref()
            .and_then(|launch| launch.env.get("MEMNOTH_MCP_PROFILE"))
            .cloned()
            .unwrap_or_else(|| "none".to_string());
        let enabled = if parked {
            Some(false)
        } else {
            registration.as_ref().and_then(|entry| entry.enabled)
        };
        let transport = registration
            .as_ref()
            .map(|entry| match entry.transport {
                clients::Transport::Stdio => "stdio",
                clients::Transport::Http => "http",
            })
            .unwrap_or("none");
        hosts.push(memnoth_cloud_client::types::McpContextHostUpload {
            harness: harness_label(kind).to_string(),
            detected: Some(detected.contains(&kind)),
            state: state.to_string(),
            enabled,
            parked,
            scope,
            profile,
            transport: transport.to_string(),
            receipt_id: None,
        });
    }
    let mut servers = Vec::new();
    let mut by_name: BTreeMap<String, Vec<&clients::DiscoveredServer>> = BTreeMap::new();
    let discovered = clients::discover_servers(home, workspace);
    for server in &discovered {
        by_name.entry(server.name.clone()).or_default().push(server);
    }
    for (name, rows) in by_name {
        let mut host_names: Vec<String> = rows.iter().map(|row| row.host.clone()).collect();
        host_names.sort();
        host_names.dedup();
        let on = rows.iter().any(|row| row.enabled == Some(true));
        let off = rows.iter().any(|row| row.enabled == Some(false));
        let unknown = rows.iter().any(|row| row.enabled.is_none());
        let state = match (on, off, unknown) {
            (true, false, false) => "on",
            (false, true, false) => "off",
            (false, false, true) => "unknown",
            _ => "mixed",
        };
        servers.push(memnoth_cloud_client::types::McpContextServerUpload {
            name,
            source: "host".to_string(),
            hosts: host_names,
            state: state.to_string(),
            enabled: match state {
                "on" => Some(true),
                "off" => Some(false),
                _ => None,
            },
        });
    }
    if let Ok(agent_servers) = crate::agent_mcp::all(ctx) {
        for server in agent_servers {
            servers.push(memnoth_cloud_client::types::McpContextServerUpload {
                name: server.name,
                source: "agent".to_string(),
                hosts: vec!["memnoth-agent".to_string()],
                state: if server.enabled { "on" } else { "off" }.to_string(),
                enabled: Some(server.enabled),
            });
        }
    }
    let id = format!(
        "device:{device_key}:project:{}",
        project.as_deref().unwrap_or("org")
    );
    Ok(memnoth_cloud_client::types::McpContextSnapshotUpload {
        id,
        device_key,
        cli_version: env!("CARGO_PKG_VERSION").to_string(),
        project,
        captured_at: chrono::Utc::now().to_rfc3339(),
        hosts,
        servers,
    })
}

/// Upload one `/mcps` context snapshot to the web MCP surface.
pub fn upload_context_snapshot(
    ctx: &AppContext,
) -> Result<memnoth_cloud_client::types::McpContextSnapshotUpload> {
    let client = crate::cloud::signed_in_client(ctx)?;
    let snapshot = build_context_snapshot(ctx)?;
    Ok(client.upload_mcp_context_snapshot(&snapshot)?)
}

/// One web-queued action's local outcome.
#[derive(Debug, Clone, Serialize)]
pub struct AppliedMcpAction {
    pub id: String,
    pub kind: String,
    pub target: String,
    pub ok: bool,
    pub detail: String,
}

/// Result of applying web-queued MCP actions for this device.
#[derive(Debug, Clone, Serialize, Default)]
pub struct McpApplyReport {
    pub device_key: String,
    pub applied: usize,
    pub failed: usize,
    /// Pending actions bound to a different project than this workspace.
    #[serde(default)]
    pub skipped: usize,
    pub results: Vec<AppliedMcpAction>,
}

/// Pull pending MCP changes for this device from the control plane, apply each
/// locally with the same writers `/mcps` uses, and report results back.
pub fn apply_remote_actions(ctx: &AppContext) -> Result<McpApplyReport> {
    let client = crate::cloud::signed_in_client(ctx)?;
    let device_key = machine_key(&crate::report::instance_id(ctx));
    let pending = client.mcp_actions(Some(&device_key), Some("pending"))?;
    let mut report = McpApplyReport {
        device_key: device_key.clone(),
        ..McpApplyReport::default()
    };
    let current_project = crate::report::project_id(ctx).or_else(|| paired_project(ctx));
    for action in pending.actions {
        if let Some(action_project) = action.project.as_deref()
            && current_project.as_deref() != Some(action_project)
        {
            // Leave another project's action pending for a CLI run in that
            // project; applying it here would write the wrong workspace.
            report.skipped += 1;
            continue;
        }
        let outcome = apply_one_action(ctx, &action);
        let (ok, detail) = match outcome {
            Ok(detail) => (true, detail),
            Err(error) => (false, format!("{error:#}")),
        };
        let result = memnoth_cloud_client::types::McpActionResultRequest {
            device_key: device_key.clone(),
            status: if ok { "applied" } else { "failed" }.to_string(),
            detail: detail.chars().take(480).collect(),
        };
        if let Err(error) = client.complete_mcp_action(&action.id.to_string(), &result) {
            // Keep the local result visible even when the result upload failed;
            // the action stays pending and idempotently reapplies next time.
            report.results.push(AppliedMcpAction {
                id: action.id.clone(),
                kind: action.kind.clone(),
                target: action.target.clone(),
                ok: false,
                detail: format!("{detail} (result upload failed: {error})"),
            });
            report.failed += 1;
            continue;
        }
        if ok {
            report.applied += 1;
        } else {
            report.failed += 1;
        }
        report.results.push(AppliedMcpAction {
            id: action.id,
            kind: action.kind,
            target: action.target,
            ok,
            detail,
        });
    }
    Ok(report)
}

/// Device fingerprint for this installation: the anonymous install id is
/// hashed so the wire value carries no hostname or machine label.
pub fn device_key(ctx: &AppContext) -> String {
    machine_key(&crate::report::instance_id(ctx))
}

/// Friendly, PII-free default name for a paired computer.
pub fn default_device_name() -> String {
    let label = match std::env::consts::OS {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        other if !other.is_empty() => other,
        _ => "Desktop",
    };
    format!("{label} computer")
}

fn device_platform() -> String {
    std::env::consts::OS.to_string()
}

fn normalize_device_name(name: Option<&str>) -> String {
    let cleaned: String = name
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned: String = cleaned.chars().take(80).collect();
    if cleaned.is_empty() {
        default_device_name()
    } else {
        cleaned
    }
}

fn normalize_project(ctx: &AppContext, project: Option<&str>) -> Option<String> {
    project
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| crate::report::project_id(ctx))
}

/// Accept a raw pairing code or a deep link (`memnoth://connect?code=...`)
/// and return the canonical uppercase code.
pub fn parse_connect_code(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("pairing code is empty; pass the code or link from the web");
    }
    let has_query = trimmed.contains('?');
    let looks_like_link = trimmed.contains("://") || trimmed.starts_with("memnoth:");
    let candidate = if has_query && looks_like_link {
        let (_, query) = trimmed.split_once('?').unwrap_or((trimmed, ""));
        let query = query.split('#').next().unwrap_or(query);
        let mut found = None;
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if key.eq_ignore_ascii_case("code") {
                let decoded = percent_decode(value)?;
                if !decoded.trim().is_empty() {
                    found = Some(decoded);
                    break;
                }
            }
        }
        found.ok_or_else(|| anyhow::anyhow!("pairing link has no code parameter"))?
    } else if looks_like_link {
        bail!("pairing link has no code parameter");
    } else {
        percent_decode(trimmed)?
    };
    let code = candidate.trim().to_ascii_uppercase();
    if code.is_empty() {
        bail!("pairing code is empty; pass the code or link from the web");
    }
    if code.len() > 128
        || !code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        bail!("invalid pairing code: expected letters, digits or dashes");
    }
    Ok(code)
}

fn percent_decode(value: &str) -> Result<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                bail!("invalid percent escape in pairing code");
            }
            let high = hex_nibble(bytes[index + 1])
                .ok_or_else(|| anyhow::anyhow!("invalid percent escape in pairing code"))?;
            let low = hex_nibble(bytes[index + 2])
                .ok_or_else(|| anyhow::anyhow!("invalid percent escape in pairing code"))?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out)
        .ok()
        .context("pairing code is not valid UTF-8")
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Pair this computer through a one-time code or the signed-in one-click path.
pub fn pair_device(
    ctx: &AppContext,
    code: Option<&str>,
    name: Option<&str>,
    project: Option<&str>,
) -> Result<memnoth_cloud_client::types::McpDevice> {
    use memnoth_cloud_client::types::{McpDeviceClaimRequest, McpDeviceRegisterRequest};
    let client = crate::cloud::signed_in_client(ctx)?;
    let device_key = device_key(ctx);
    let device_name = normalize_device_name(name);
    let platform = device_platform();
    let cli_version = env!("CARGO_PKG_VERSION").to_string();
    let project = normalize_project(ctx, project);
    let device = match code {
        Some(raw) => {
            let code = parse_connect_code(raw)?;
            let request = McpDeviceClaimRequest {
                code,
                device_key,
                device_name,
                platform,
                cli_version,
                project,
            };
            client.claim_mcp_device(&request)?
        }
        None => {
            let request = McpDeviceRegisterRequest {
                device_key,
                device_name,
                platform,
                cli_version,
                project,
            };
            client.register_mcp_device(&request)?
        }
    };
    // Keep the project id chosen by the web pairing link with this device so
    // snapshots, queued actions and re-registrations stay in the same project
    // even when the CLI workspace has no project configured.
    store_paired_project(ctx, device.project.as_deref());
    Ok(device)
}

/// Where the background companion's PID is recorded.
pub fn companion_pid_path(ctx: &AppContext) -> PathBuf {
    ctx.home.join("mcp").join("companion.pid")
}

/// Path of the claimed device's project id for this installation.
pub fn paired_project_path(ctx: &AppContext) -> PathBuf {
    ctx.home.join("mcp").join("device-project")
}

fn paired_project_at(home: &std::path::Path) -> Option<String> {
    let raw = std::fs::read_to_string(home.join("mcp").join("device-project")).ok()?;
    let value = raw.trim();
    if value.is_empty() || value.len() > 200 {
        return None;
    }
    Some(value.to_string())
}

fn paired_project(ctx: &AppContext) -> Option<String> {
    paired_project_at(&ctx.home)
}

fn store_paired_project(ctx: &AppContext, project: Option<&str>) {
    let path = paired_project_path(ctx);
    match project.map(str::trim).filter(|value| !value.is_empty()) {
        Some(project) => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&path, project);
        }
        None => {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// Where the quiet background companion appends errors.
pub fn companion_log_path(ctx: &AppContext) -> PathBuf {
    ctx.home.join("mcp").join("companion.log")
}

/// Maximum size of `mcp/companion.log` before it is truncated.
pub const COMPANION_LOG_LIMIT_BYTES: u64 = 256 * 1024;

/// Append one timestamped, bounded line to the companion log.
pub fn append_companion_log(path: &Path, message: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    if let Ok(metadata) = std::fs::metadata(path)
        && metadata.len() >= COMPANION_LOG_LIMIT_BYTES
    {
        let _ = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path);
    }
    let bounded: String = message
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(1000)
        .collect();
    let line = format!("{} {}\n", chrono::Utc::now().to_rfc3339(), bounded.trim());
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    file.write_all(line.as_bytes())
        .with_context(|| format!("cannot append to {}", path.display()))
}

fn watch_log(ctx: &AppContext, quiet: bool, message: &str) {
    if quiet {
        let _ = append_companion_log(&companion_log_path(ctx), message);
    } else {
        eprintln!("mcp watch: {message}");
    }
}

/// Whether an image name is the CLI binary the companion runs as.
fn pid_image_is_companion(image: &str) -> bool {
    let base = image
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(image)
        .trim()
        .to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    matches!(base, "memnoth" | "mn")
}

/// Stop the background companion recorded in `companion.pid`, if one is
/// running. Only the recorded PID is signalled, and only after its image is
/// verified to be this CLI, so a reused PID is never killed.
pub fn stop_companion(ctx: &AppContext) -> Result<bool> {
    let path = companion_pid_path(ctx);
    let Some(pid) = read_pid(&path) else {
        let _ = std::fs::remove_file(&path);
        return Ok(false);
    };
    if !pid_alive(pid) {
        let _ = std::fs::remove_file(&path);
        return Ok(false);
    }
    match pid_image_name(pid) {
        Some(image) if !pid_image_is_companion(&image) => {
            let _ = std::fs::remove_file(&path);
            return Ok(false);
        }
        Some(_) => {}
        None => {
            let _ = std::fs::remove_file(&path);
            return Ok(false);
        }
    }
    std::process::Command::new(kill_program())
        .args(kill_args(pid, true))
        .output()
        .with_context(|| format!("cannot stop companion PID {pid}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if pid_alive(pid) {
        bail!(
            "companion PID {pid} is still running after {}",
            kill_program()
        );
    }
    let _ = std::fs::remove_file(&path);
    Ok(true)
}

/// Start the detached background companion watcher and record its PID.
pub fn spawn_companion(ctx: &AppContext, interval: u64) -> Result<u32> {
    let exe = std::env::current_exe()
        .context("cannot find the memnoth executable to start the companion")?;
    let interval = interval.max(1).to_string();
    let mut command = Command::new(exe);
    command
        .arg("mcp")
        .arg("watch")
        .arg("--interval")
        .arg(&interval)
        .arg("--quiet");
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().context("cannot start the MCP companion")?;
    let pid = child.id();
    if let Err(error) = record_pid(&companion_pid_path(ctx), pid) {
        let _ = child.kill();
        return Err(error);
    }
    Ok(pid)
}

/// Result of `memnoth mcp disconnect`.
#[derive(Debug, Clone, Serialize)]
pub struct McpDisconnectReport {
    pub device_key: String,
    pub companion_stopped: bool,
    pub cloud_deleted: bool,
    pub detail: Option<String>,
}

/// Stop the local companion and unpair this computer in the cloud.
pub fn disconnect(ctx: &AppContext) -> Result<McpDisconnectReport> {
    let device_key = device_key(ctx);
    let companion_stopped = stop_companion(ctx)?;
    let mut cloud_deleted = false;
    let mut detail = None;
    match crate::cloud::signed_in_client(ctx) {
        Ok(client) => match client.delete_mcp_device(&device_key) {
            Ok(_) => cloud_deleted = true,
            Err(error) => detail = Some(format!("cloud unpair failed: {error}")),
        },
        Err(_) => {
            detail = Some("not signed in; stopped the local companion only".to_string());
        }
    }
    let _ = std::fs::remove_file(paired_project_path(ctx));
    Ok(McpDisconnectReport {
        device_key,
        companion_stopped,
        cloud_deleted,
        detail,
    })
}

/// Companion loop: heartbeat, apply queued actions, and refresh the context
/// snapshot automatically until the process is stopped.
pub fn run_watch(ctx: &AppContext, interval: u64, snapshot_every: u64, quiet: bool) -> Result<()> {
    let interval = interval.max(1);
    let snapshot_every = snapshot_every.max(1);
    let device_key = device_key(ctx);
    let cli_version = env!("CARGO_PKG_VERSION").to_string();
    let platform = device_platform();
    let mut client: Option<memnoth_cloud_client::CloudClient> = None;
    let mut announced = false;
    let mut last_snapshot: Option<Instant> = None;
    let mut last_host_refresh_check: Option<Instant> = None;
    let mut tick: u64 = 0;
    loop {
        tick = tick.saturating_add(1);
        if client.is_none() {
            match crate::cloud::signed_in_client(ctx) {
                Ok(signed_in) => client = Some(signed_in),
                Err(error) => {
                    watch_log(ctx, quiet, &format!("not signed in: {error:#}"));
                    std::thread::sleep(Duration::from_secs(interval));
                    continue;
                }
            }
        }
        let mut auth_failed = false;
        if let Some(active) = client.as_ref() {
            let request = memnoth_cloud_client::types::McpDeviceHeartbeatRequest {
                device_key: device_key.clone(),
                cli_version: cli_version.clone(),
                platform: platform.clone(),
            };
            match active.heartbeat_mcp_device(&request) {
                Ok(_) => {}
                Err(memnoth_cloud_client::CloudError::NotFound(_)) => {
                    // The server forgot this device: re-register on the signed-in path.
                    let register = memnoth_cloud_client::types::McpDeviceRegisterRequest {
                        device_key: device_key.clone(),
                        device_name: default_device_name(),
                        platform: platform.clone(),
                        cli_version: cli_version.clone(),
                        project: crate::report::project_id(ctx).or_else(|| paired_project(ctx)),
                    };
                    match active.register_mcp_device(&register) {
                        Ok(_) => {}
                        Err(memnoth_cloud_client::CloudError::AuthError(message)) => {
                            auth_failed = true;
                            watch_log(ctx, quiet, &format!("re-register failed (auth): {message}"));
                        }
                        Err(error) => {
                            watch_log(ctx, quiet, &format!("re-register failed: {error}"));
                        }
                    }
                }
                Err(memnoth_cloud_client::CloudError::AuthError(message)) => {
                    auth_failed = true;
                    watch_log(ctx, quiet, &format!("heartbeat failed (auth): {message}"));
                }
                Err(error) => {
                    watch_log(ctx, quiet, &format!("heartbeat failed: {error}"));
                }
            }
        }
        if auth_failed {
            client = None;
        }
        // Refresh stored hosted host tokens shortly before their expiring JWT
        // is due, preserving the token's project/team context. Checking at most
        // once a minute keeps the companion loop cheap; opaque tokens (no
        // readable `exp`) stay on the explicit `mn mcp refresh` path.
        let check_host_refresh =
            last_host_refresh_check.is_none_or(|at| at.elapsed() >= Duration::from_secs(60));
        if check_host_refresh {
            last_host_refresh_check = Some(Instant::now());
            if let Some(active) = client.as_ref()
                && let Some(home) = clients::home_dir()
                && let Some(claims) = hosted_host_token_due(ctx, &home)
            {
                let project = claim_string(&claims, "project_id")
                    .or_else(|| crate::report::project_id(ctx))
                    .or_else(|| paired_project(ctx));
                let team = claim_string(&claims, "team_id");
                let options = RefreshOptions {
                    client_names: &[],
                    project: project.as_deref(),
                    team: team.as_deref(),
                    home: Some(home.clone()),
                };
                match refresh_with_client(ctx, active, options, &home) {
                    Ok(report) => {
                        if report.updated > 0 || report.failed > 0 {
                            watch_log(
                                ctx,
                                quiet,
                                &format!(
                                    "host token refresh: {} updated, {} skipped, {} failed",
                                    report.updated, report.skipped, report.failed
                                ),
                            );
                        }
                        for row in &report.clients {
                            if row.status == "failed" {
                                watch_log(
                                    ctx,
                                    quiet,
                                    &format!(
                                        "host token refresh failed for {}: {}",
                                        row.client, row.detail
                                    ),
                                );
                            }
                        }
                    }
                    Err(error) => {
                        watch_log(ctx, quiet, &format!("host token refresh failed: {error:#}"));
                    }
                }
            }
        }
        let mut applied_this_tick = false;
        match apply_remote_actions(ctx) {
            Ok(report) => {
                if !announced && !quiet {
                    println!(
                        "mcp watch · device {} · polling every {interval}s (Ctrl+C to stop)",
                        report.device_key
                    );
                    announced = true;
                }
                if report.applied > 0 || report.failed > 0 {
                    applied_this_tick = true;
                    if !quiet {
                        println!(
                            "mcp apply · {} applied · {} failed",
                            report.applied, report.failed
                        );
                        for row in &report.results {
                            println!(
                                "  {} {} {}\n    {}",
                                if row.ok { "ok" } else { "failed" },
                                row.kind,
                                row.target,
                                row.detail
                            );
                        }
                    }
                }
            }
            Err(error) => {
                watch_log(ctx, quiet, &format!("apply failed: {error:#}"));
            }
        }
        let snapshot_due = applied_this_tick
            || match last_snapshot {
                None => true,
                Some(at) => at.elapsed() >= Duration::from_secs(snapshot_every),
            };
        if snapshot_due {
            match upload_context_snapshot(ctx) {
                Ok(_) => last_snapshot = Some(Instant::now()),
                Err(error) => {
                    watch_log(ctx, quiet, &format!("snapshot failed: {error:#}"));
                }
            }
        }
        if tick.is_multiple_of(12) {
            let _ = crate::report::sync_local_mcp(ctx);
        }
        std::thread::sleep(Duration::from_secs(interval));
    }
}

fn apply_one_action(
    ctx: &AppContext,
    action: &memnoth_cloud_client::types::WireMcpAction,
) -> Result<String> {
    apply_local_mcp_action(ctx, &action.kind, &action.target, &action.payload)
}

/// Apply one MCP change with the same local writers `/mcps` uses. Shared by
/// web-queued actions (`mcp apply`) and the chat agent's host tool.
pub fn apply_local_mcp_action(
    ctx: &AppContext,
    kind: &str,
    target: &str,
    payload: &Value,
) -> Result<String> {
    match kind {
        "connect" => {
            let kind = ClientKind::from_name(target)
                .with_context(|| format!("unknown host `{target}`"))?;
            let status =
                add_local_to_client(ctx, kind, Profile::Code, Some(&ctx.root), false, None)?;
            if !status.ok || !status.registered {
                bail!("{}: {}", status.client, status.detail);
            }
            Ok(format!(
                "connected {} at profile code ({} scope)",
                kind.name(),
                if kind.supports_project_scope() {
                    "project"
                } else {
                    "user"
                }
            ))
        }
        "disconnect" => {
            let kind = ClientKind::from_name(target)
                .with_context(|| format!("unknown host `{target}`"))?;
            let mut scopes: Vec<Option<std::path::PathBuf>> = vec![Some(ctx.root.clone())];
            if kind.supports_project_scope() {
                scopes.push(None);
            }
            let mut removed = false;
            let mut lines = Vec::new();
            for workspace in scopes {
                let status = remove_from_client(ctx, kind, workspace.as_deref(), None)?;
                if status.ok {
                    removed = true;
                    lines.push(status.detail);
                } else {
                    bail!("{}", status.detail);
                }
            }
            if removed {
                Ok(lines.join("; "))
            } else {
                Ok(format!("no {:?} registration was present", kind.name()))
            }
        }
        "enable" | "disable" => {
            let client = ClientKind::from_name(target)
                .with_context(|| format!("unknown host `{target}`"))?;
            let home = clients::home_dir().context("cannot locate the home directory")?;
            let enabled = kind == "enable";
            let path = clients::set_enabled(client, &home, Some(&ctx.root), enabled)?;
            Ok(format!(
                "{} {} in {}",
                client.name(),
                if enabled { "enabled" } else { "disabled" },
                path
            ))
        }
        "check" => {
            let kind = ClientKind::from_name(target)
                .with_context(|| format!("unknown host `{target}`"))?;
            let receipt = upload_host_check(ctx, kind)?;
            Ok(format!(
                "checked {} · {} · receipt {}",
                kind.name(),
                receipt.handshake.status,
                receipt.id
            ))
        }
        "sync_snapshot" => {
            let snapshot = upload_context_snapshot(ctx)?;
            Ok(format!(
                "synced snapshot {} ({} hosts, {} servers)",
                snapshot.id,
                snapshot.hosts.len(),
                snapshot.servers.len()
            ))
        }
        "agent_server_toggle" => {
            let enabled = payload
                .get("enabled")
                .and_then(Value::as_bool)
                .context("agent_server_toggle requires payload.enabled")?;
            let path = crate::agent_mcp::set_enabled(ctx, target, enabled)?;
            Ok(format!(
                "agent server `{target}` {} ({})",
                if enabled { "enabled" } else { "disabled" },
                path.display()
            ))
        }
        "agent_server_remove" => {
            let removed = crate::agent_mcp::remove_at(&crate::agent_mcp::path(ctx), target)?;
            Ok(if removed {
                format!("agent server `{target}` removed")
            } else {
                format!("agent server `{target}` was not configured")
            })
        }
        "agent_server_add" => {
            let input_name = payload
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(target);
            let name = if input_name.trim().is_empty() {
                target
            } else {
                input_name
            };
            let url = payload.get("url").and_then(Value::as_str);
            let command = payload.get("command").and_then(Value::as_str);
            let args: Vec<String> = payload
                .get("args")
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let server = crate::agent_mcp::add(ctx, name, command, args, BTreeMap::new(), url)?;
            Ok(format!(
                "agent server `{}` added ({})",
                server.name,
                if server.url.is_some() {
                    "http"
                } else {
                    "stdio"
                }
            ))
        }
        other => bail!("unsupported MCP action kind `{other}`"),
    }
}

fn upload_receipt_for_harness(
    ctx: &AppContext,
    report: &TestReport,
    harness: &str,
) -> Result<memnoth_cloud_client::types::ConnectionReceiptUpload> {
    let client = crate::cloud::signed_in_client(ctx)?;
    let machine = crate::report::instance_id(ctx);
    let mut receipt = build_receipt_upload(
        report,
        harness,
        crate::report::project_id(ctx),
        &machine,
        chrono::Utc::now().to_rfc3339(),
    );
    receipt.device_key = Some(machine_key(&machine));
    receipt.check_version = Some(1);
    Ok(client.upload_connection_receipt(&receipt)?)
}

/// Build the server-safe upload payload from one local verification report.
///
/// Pure over its inputs so the mapping can be tested without a signed-in
/// client or network: a failed probe after a good handshake stays a failed
/// probe, a failed handshake is never labeled verified, and error details are
/// never copied into the upload.
fn build_receipt_upload(
    report: &TestReport,
    harness: &str,
    project: Option<String>,
    machine: &str,
    now: String,
) -> memnoth_cloud_client::types::ConnectionReceiptUpload {
    let id = receipt_id(harness, &report.profile, project.as_deref(), machine);
    // The handshake verdict is about negotiation and tools/list. A failed probe
    // call travels in safe_retrieval instead of mislabeling the handshake.
    let status = if report.tools_list_ok {
        "verified"
    } else {
        "failed"
    };
    let detail = if report.tools_list_ok {
        let probe = if report.tool_called.is_empty() {
            "no safe probe tool was available".to_string()
        } else if report.call_ok {
            format!("the probe call to {} succeeded", report.tool_called)
        } else {
            format!("the probe call to {} failed", report.tool_called)
        };
        let denial = match &report.expected_denial {
            Some(denial) if denial.denied => {
                format!("; expected denial of {} held", denial.tool)
            }
            Some(denial) => format!("; expected denial of {} did NOT hold", denial.tool),
            None => String::new(),
        };
        cap_text(
            &format!(
                "server/discover answered; tools/list returned {} tools for the {} profile; {probe}{denial}",
                report.tool_count, report.profile
            ),
            MAX_RECEIPT_DETAIL_BYTES,
        )
    } else {
        "server/discover or tools/list did not complete".to_string()
    };
    // A failed probe is still evidence: keep the attempt as ok=false with a
    // safe sentence instead of dropping it into "no retrieval recorded".
    let safe_retrieval = (!report.tool_called.is_empty()).then(|| {
        let bytes = serde_json::to_vec(&report.call_result)
            .map(|bytes| bytes.len())
            .unwrap_or(0);
        memnoth_cloud_client::types::SafeRetrievalUpload {
            tool: report.tool_called.clone(),
            ok: report.call_ok,
            summary: if report.call_ok {
                format!("returned a result ({bytes} bytes of JSON); contents are not uploaded")
            } else {
                "probe call failed; error details stayed on this machine".to_string()
            },
        }
    });
    let expected_denial = report.expected_denial.as_ref().map(|denial| {
        memnoth_cloud_client::types::ExpectedDenialUpload {
            tool: denial.tool.clone(),
            denied: denial.denied,
            reason: cap_text(&denial.reason, MAX_RECEIPT_DETAIL_BYTES),
        }
    });
    memnoth_cloud_client::types::ConnectionReceiptUpload {
        id,
        harness: harness.to_string(),
        client_version: format!("mn {}", env!("CARGO_PKG_VERSION")),
        server_version: if report.server_name.is_empty() || report.server_version.is_empty() {
            format!(
                "memnoth-mcp (unreported, bundled with mn {})",
                env!("CARGO_PKG_VERSION")
            )
        } else {
            format!("{} {}", report.server_name, report.server_version)
        },
        mode: "local".to_string(),
        project,
        tool_profile: report.profile.clone(),
        handshake: memnoth_cloud_client::types::ReceiptHandshakeUpload {
            status: status.to_string(),
            detail,
            verified_at: Some(now),
            protocol_version: (!report.protocol_version.is_empty())
                .then(|| report.protocol_version.clone()),
        },
        discovered_tools: report.tools.clone(),
        safe_retrieval,
        expected_denial,
        // A receipt upload is not a telemetry check-in. Leaving this absent is
        // more honest than duplicating verified_at and implying live presence.
        last_seen_at: None,
        host_enabled: None,
        host_scope: None,
        device_key: None,
        check_version: None,
    }
}

/// Epoch milliseconds the given RFC 3339 instant names (0 when unparseable).
fn epoch_ms_of(rfc3339: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|at| at.timestamp_millis())
        .unwrap_or(0)
}

/// Non-blank contextual id (project/team) from a CLI flag.
fn context_id(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// Mint an MCP bearer through the same account credential path used by Cloud
/// commands. The returned token is for the hosted MCP resource only.
fn mint_mcp_token(
    ctx: &AppContext,
    project_id: Option<&str>,
    team_id: Option<&str>,
) -> Result<memnoth_cloud_client::McpTokenResponse> {
    crate::cloud::signed_in_client(ctx)?
        .mcp_token_with_context(project_id, team_id)
        .context("failed to get MCP token")
}

/// `memnoth mcp token` — legacy unscoped mint.
pub fn token(ctx: &AppContext) -> Result<TokenReport> {
    token_with_context(ctx, None, None)
}

/// `memnoth mcp token [--project ID] [--team ID]`.
pub fn token_with_context(
    ctx: &AppContext,
    project_id: Option<&str>,
    team_id: Option<&str>,
) -> Result<TokenReport> {
    let project_id = context_id(project_id);
    let team_id = context_id(team_id);
    let minted = mint_mcp_token(ctx, project_id.as_deref(), team_id.as_deref())?;
    let deadline_ms = epoch_ms_of(&minted.expires_at);
    let now = chrono::Utc::now().timestamp_millis();

    Ok(TokenReport {
        token: minted.token,
        // The server mints a bearer and names no token type; `Bearer` is what
        // the MCP transport sends with it.
        token_type: "Bearer".to_string(),
        expires_in: ((deadline_ms - now) / 1000).max(0) as u64,
        mcp_url: minted.endpoint,
        project_id,
        team_id,
        expires_at_ms: deadline_ms,
    })
}

/// Options for `memnoth mcp refresh`.
pub struct RefreshOptions<'a> {
    pub client_names: &'a [String],
    pub project: Option<&'a str>,
    pub team: Option<&'a str>,
    /// Where host configs live; tests pass a temp home, the command uses HOME.
    pub home: Option<PathBuf>,
}

/// `memnoth mcp refresh [--clients ...] [--project ID] [--team ID]` — mint one
/// fresh contextual hosted token and update the stored bearer tokens in host
/// configs already pointing at the hosted MCP endpoint.
pub fn refresh(ctx: &AppContext, options: RefreshOptions<'_>) -> Result<McpRefreshReport> {
    let home = match options.home.clone() {
        Some(home) => home,
        None => clients::home_dir()
            .context("cannot find a home directory (set HOME or USERPROFILE); no client config can be updated")?,
    };
    let client = crate::cloud::signed_in_client(ctx)?;
    refresh_with_client(ctx, &client, options, &home)
}

fn refresh_with_client(
    ctx: &AppContext,
    client: &memnoth_cloud_client::CloudClient,
    options: RefreshOptions<'_>,
    home: &Path,
) -> Result<McpRefreshReport> {
    let project_id = context_id(options.project);
    let team_id = context_id(options.team);
    let kinds = if options.client_names.is_empty() {
        clients::detect(home)
    } else {
        ClientKind::parse_list(options.client_names)?
    };
    let minted = client
        .mcp_token_with_context(project_id.as_deref(), team_id.as_deref())
        .context("failed to get MCP token")?;
    let expected_url = ctx.mcp_url();
    let workspace = Some(ctx.root.as_path());
    let mut rows = Vec::new();
    for kind in kinds {
        rows.push(refresh_host_entry(
            kind,
            home,
            workspace,
            &expected_url,
            &minted.token,
        ));
    }
    let updated = rows.iter().filter(|row| row.status == "updated").count();
    let skipped = rows.iter().filter(|row| row.status == "skipped").count();
    let failed = rows.iter().filter(|row| row.status == "failed").count();
    Ok(McpRefreshReport {
        endpoint: minted.endpoint,
        project_id,
        team_id,
        expires_at_ms: epoch_ms_of(&minted.expires_at),
        updated,
        skipped,
        failed,
        clients: rows,
    })
}

fn same_mcp_endpoint(left: &str, right: &str) -> bool {
    left.trim()
        .trim_end_matches('/')
        .eq_ignore_ascii_case(right.trim().trim_end_matches('/'))
}

/// Replace the bearer so a failed write can never echo it into a report/log.
fn redact_token(text: &str, token: &str) -> String {
    if token.is_empty() {
        text.to_string()
    } else {
        text.replace(token, "<redacted>")
    }
}

/// Refresh one host's stored Authorization bearer. Only an existing hosted
/// HTTP entry with a literal stored bearer is rewritten; local stdio entries,
/// non-hosted URLs and env/OAuth indirection are left untouched and reported.
fn refresh_host_entry(
    kind: ClientKind,
    home: &Path,
    workspace: Option<&Path>,
    expected_url: &str,
    token: &str,
) -> HostTokenRefresh {
    let path = kind.config_path_for(home, workspace);
    let row = |status: &str, detail: String| HostTokenRefresh {
        client: kind.name().to_string(),
        path: path.display().to_string(),
        status: status.to_string(),
        detail,
    };
    let Some(http) = clients::registered_http(kind, home, workspace) else {
        let detail = if path.exists() {
            "no HTTP MCP registration found for this host"
        } else {
            "no client config found"
        };
        return row("skipped", detail.to_string());
    };
    if !same_mcp_endpoint(&http.url, expected_url) {
        return row(
            "skipped",
            format!(
                "registered URL {} is not the hosted MCP endpoint {}",
                http.url, expected_url
            ),
        );
    }
    if let Some(env_var) = http.token_env.as_deref() {
        return row(
            "skipped",
            format!(
                "bearer comes from environment variable {env_var}; token is not stored in this config"
            ),
        );
    }
    let Some((_, authorization)) = http
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
    else {
        if kind == ClientKind::Codex
            && let Some(env_var) = codex_env_http_header_name(&path, "Authorization")
        {
            return row(
                "skipped",
                format!(
                    "Authorization comes from env_http_headers variable {env_var}; token is not stored in this config"
                ),
            );
        }
        return row(
            "skipped",
            "registered without a stored Authorization header".to_string(),
        );
    };
    if authorization_is_env_reference(authorization) {
        return row(
            "skipped",
            "Authorization is an environment reference; token is not stored in this config"
                .to_string(),
        );
    }

    let entry = Entry::http(http.url.clone(), Some(token.to_string()));
    let result = match kind {
        ClientKind::Zed => {
            add_zed_settings_named(home, workspace.unwrap_or(home), SERVER_NAME, &entry, false)
                .and_then(|status| {
                    if status.ok {
                        Ok(())
                    } else {
                        bail!("{}", status.detail)
                    }
                })
        }
        ClientKind::Gemini => refresh_gemini_authorization(&path, token),
        _ => clients::write_for_workspace(kind, home, workspace, &entry, false).map(|_| ()),
    };
    match result {
        Ok(()) => row(
            "updated",
            "stored Authorization bearer refreshed".to_string(),
        ),
        Err(error) => row("failed", redact_token(&format!("{error:#}"), token)),
    }
}

/// Gemini's config has a plain JSON header table, but its writer deliberately
/// refuses new HTTP registrations. Refreshing an existing hand-written entry
/// only replaces the Authorization value and preserves every peer entry.
fn refresh_gemini_authorization(path: &Path, token: &str) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut root: Value = serde_json::from_str(&text)
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    let servers = root
        .get_mut("mcpServers")
        .and_then(Value::as_object_mut)
        .with_context(|| format!("`mcpServers` in {} is not an object", path.display()))?;
    let key = servers
        .keys()
        .find(|key| key.eq_ignore_ascii_case(SERVER_NAME))
        .cloned()
        .with_context(|| format!("no `{SERVER_NAME}` entry in {}", path.display()))?;
    let entry = servers
        .get_mut(&key)
        .and_then(Value::as_object_mut)
        .with_context(|| format!("the `{key}` entry in {} is not an object", path.display()))?;
    let headers = entry
        .entry("headers".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .with_context(|| format!("`headers` in {} is not an object", path.display()))?;
    let auth_key = headers
        .keys()
        .find(|key| key.eq_ignore_ascii_case("authorization"))
        .cloned()
        .unwrap_or_else(|| "Authorization".to_string());
    headers.insert(auth_key, json!(format!("Bearer {token}")));
    let mut text =
        serde_json::to_string_pretty(&root).context("cannot serialize the Gemini config")?;
    text.push('\n');
    clients::atomic_write(path, &text, true)
}

/// Whether a stored Authorization header is an environment reference,
/// including the common `Bearer ${VAR}` spelling.
fn authorization_is_env_reference(value: &str) -> bool {
    header_reference(value).is_some()
        || authorization_bearer(value).is_some_and(|token| header_reference(token).is_some())
}

/// The bearer token from an Authorization header value, case-insensitive.
fn authorization_bearer(value: &str) -> Option<&str> {
    let (scheme, token) = value.trim().split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|token| !token.is_empty())
}

/// A stored hosted-host bearer due for refresh within the watch companion's
/// lead window. Returns that token's claims (unverified, display/context only)
/// so the refresh preserves project/team context instead of dropping it.
fn hosted_host_token_due(ctx: &AppContext, home: &Path) -> Option<Value> {
    const REFRESH_LEAD_SECS: i64 = 15 * 60;
    let expected_url = ctx.mcp_url();
    let workspace = Some(ctx.root.as_path());
    let now = chrono::Utc::now().timestamp();
    for kind in ClientKind::ALL {
        let Some(http) = clients::registered_http(kind, home, workspace) else {
            continue;
        };
        if !same_mcp_endpoint(&http.url, &expected_url) || http.token_env.is_some() {
            continue;
        }
        let Some((_, authorization)) = http
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        else {
            continue;
        };
        if authorization_is_env_reference(authorization) {
            continue;
        }
        let Some(token) = authorization_bearer(authorization) else {
            continue;
        };
        let Some(claims) = clients::jwt_claims(token) else {
            continue;
        };
        let Some(exp) = claims.get("exp").and_then(Value::as_i64) else {
            continue;
        };
        if exp <= now + REFRESH_LEAD_SECS {
            return Some(claims);
        }
    }
    None
}

fn claim_string(claims: &Value, key: &str) -> Option<String> {
    claims
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// `memnoth mcp add` - wrapper for commands.rs.
pub fn add_client(ctx: &AppContext, args: &crate::cli::McpCommand) -> Result<AddReport> {
    if let crate::cli::McpCommand::Add {
        clients,
        profile,
        url,
        token,
        token_env,
        local,
        db,
        team,
        allow_writes,
        dry_run,
    } = args
    {
        let profile_opt = profile
            .as_ref()
            .map(|p| Profile::from_name(p).with_context(|| format!("unknown tool profile `{p}`")))
            .transpose()?;
        add(
            ctx,
            AddOptions {
                client_names: clients,
                profile: profile_opt,
                url: url.as_deref(),
                token: token.as_deref(),
                token_env: token_env.clone(),
                local: *local,
                db: db.clone(),
                team: team.as_deref(),
                allow_writes: *allow_writes,
                dry_run: *dry_run,
                home: None,
            },
        )
    } else {
        bail!("add_client called with non-Add command")
    }
}

/// `memnoth mcp call` - wrapper for commands.rs.
pub fn call_tool(ctx: &AppContext, args: &crate::cli::McpCommand) -> Result<Value> {
    if let crate::cli::McpCommand::Call {
        tool,
        args: args_json,
        profile,
        allow_writes,
    } = args
    {
        let explicit = profile
            .as_ref()
            .map(|p| Profile::from_name(p).with_context(|| format!("unknown tool profile `{p}`")))
            .transpose()?;
        let profile_opt = resolve_profile(ctx, explicit)?;
        call(ctx, tool, args_json, profile_opt, *allow_writes)
    } else {
        bail!("call_tool called with non-Call command")
    }
}

/// `memnoth mcp list` - wrapper for commands.rs.
pub fn list_clients(ctx: &AppContext, _args: &crate::cli::McpCommand) -> Result<ListReport> {
    list(ctx)
}

fn profile_source(ctx: &AppContext) -> String {
    if std::env::var("MEMNOTH_MCP_PROFILE").is_ok() {
        "environment (MEMNOTH_MCP_PROFILE)".to_string()
    } else if ctx.config.profile.is_some() {
        "config file".to_string()
    } else {
        "default".to_string()
    }
}

/// The headers that authenticate one request to the hosted MCP endpoint: a
/// bearer when a token is set, nothing otherwise.
fn bearer_headers(token: Option<String>) -> BTreeMap<String, String> {
    token
        .map(|token| ("Authorization".to_string(), format!("Bearer {token}")))
        .into_iter()
        .collect()
}

/// `memnoth mcp logs`.
/// `memnoth mcp logs` implementation.
pub fn logs_impl(
    ctx: &AppContext,
    session: Option<String>,
    tail: usize,
    _json_output: bool,
) -> Result<LogsReport> {
    // A log query is a tool call; it needs a server to answer it.
    require_server(ctx)?;
    let profile = resolve_profile(ctx, None)?;
    let url = ctx.mcp_url();

    use memnoth_mcp_client::HttpTransport;

    let mut sessions_log = Vec::new();

    // If URL is set (HTTP), we can connect and query
    if let Ok(http_url) = reqwest::Url::parse(&url) {
        // The hosted endpoint answers 401 to a request with no bearer, so the
        // token `mcp list` reports as set has to travel with this request too.
        let token = ctx.mcp_token();
        let has_token = token.is_some();
        let transport = HttpTransport::new(http_url.to_string(), bearer_headers(token), None)?;
        let mut client = Client::connect(Box::new(transport), CALL_TIMEOUT)
            .context("failed to connect to MCP server")
            .map_err(|error| {
                if has_token {
                    error
                } else {
                    error.context(
                        "no MCP token is set — mint one at https://memnoth.astrivya.ai/app/api-keys, then export MEMNOTH_MCP_TOKEN",
                    )
                }
            })?;

        // Call the agent_events tool and read its single JSON payload.
        let args = if let Some(sess) = session {
            json!({ "session": sess, "tail": tail })
        } else {
            json!({ "tail": tail })
        };

        // A failed call used to be dropped here, so a server error read as
        // "no logs". Say what went wrong instead.
        let outcome = client
            .call("agent_events", args)
            .context("the server did not return its logs (`agent_events`)")?;
        let text = outcome.text();
        if let Ok(events_json) = serde_json::from_str::<Value>(&text)
            && let Some(events) = events_json["events"].as_array()
        {
            let session_log = SessionLogEntry {
                session: events_json["session"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
                status: events_json["status"]
                    .as_str()
                    .unwrap_or("unknown")
                    .to_string(),
                events: events
                    .iter()
                    .map(|event| LogEvent {
                        age_ms: event["age_ms"].as_u64().unwrap_or(0),
                        kind: event["kind"].as_str().unwrap_or("unknown").to_string(),
                        detail: event["detail"].as_str().map(String::from),
                    })
                    .collect(),
            };
            sessions_log.push(session_log);
        }
    }

    Ok(LogsReport {
        sessions: sessions_log,
        profile: profile.name().to_string(),
        url,
    })
}

/// `memnoth mcp profile show` - which profile is active, and where it came from.
pub fn profile_show(ctx: &AppContext) -> Result<ProfileShowReport> {
    let profile = resolve_profile(ctx, None)?;

    Ok(ProfileShowReport {
        profile: profile.name().to_string(),
        source: profile_source(ctx),
    })
}

fn registration_profile(
    ctx: &AppContext,
    explicit: Option<Profile>,
    local: bool,
    team: bool,
) -> Result<Profile> {
    if let Some(profile) = explicit {
        return Ok(profile);
    }
    let saved = ctx.config.profile.is_some() || std::env::var_os("MEMNOTH_MCP_PROFILE").is_some();
    if saved {
        return resolve_profile(ctx, None);
    }
    Ok(if local && team {
        Profile::Coord
    } else if local {
        Profile::Memory
    } else {
        Profile::Full
    })
}

/// `memnoth mcp profile set` - persist the profile every client reads.
pub fn profile_set(ctx: &AppContext, profile_name: &str) -> Result<ProfileSetReport> {
    let profile = Profile::from_name(profile_name).with_context(|| {
        format!("unknown profile `{profile_name}`; valid: micro, memory, coord, code, full, agent")
    })?;

    let mut config = ctx.config.clone();
    config.profile = Some(profile.name().to_string());
    config
        .save(&ctx.config_path)
        .context("failed to save config")?;

    Ok(ProfileSetReport {
        profile: profile.name().to_string(),
        updated: true,
    })
}

pub fn exposes(_ctx: &AppContext) -> Result<ExposesReport> {
    // The advertised projection, not the capability table: KG collapse and
    // the web opt-out applied (see `advertised_names`). The byte count is
    // the name list's, honestly named — the wire `tools/list` payload
    // carries schemas and only a live server can measure it.
    let profiles = advertised_profile_names()
        .into_iter()
        .map(|(profile, tools)| {
            let name_list_bytes = serde_json::to_string(&tools).map(|s| s.len()).unwrap_or(0);
            ProfileExposure {
                profile,
                tool_count: tools.len(),
                name_list_bytes,
                tools,
            }
        })
        .collect();

    Ok(ExposesReport { profiles })
}

/// Compact the shared MCP ledger by **age on read**, not only when it crosses
/// 2 MiB on write. A quiet installation can hold a year of calls in a small
/// file; `/stats` must not keep counting ancient rows as recent activity.
pub fn compact_activity(home: &Path, now_ms: i64) {
    const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
    const MAX_LINES: usize = 5_000;
    let path = crate::stats::activity_path(home);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let mut lines: Vec<&str> = text
        .lines()
        .filter(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|value| value.get("at_ms").and_then(Value::as_i64))
                .is_none_or(|at| now_ms.saturating_sub(at) <= WEEK_MS)
        })
        .collect();
    if lines.len() > MAX_LINES {
        lines.drain(..lines.len() - MAX_LINES);
    }
    if lines.len() == text.lines().count() {
        return;
    }
    let tmp = path.with_extension("jsonl.tmp");
    if std::fs::write(&tmp, format!("{}\n", lines.join("\n"))).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// One filename component naming a recorded server. Accepting separators or
/// `..` here would let `--server` point the kill at a file outside the state
/// directory, so the name is checked before it becomes a path.
fn safe_server_component(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\'])
        || std::path::Path::new(name).is_absolute()
        || name.chars().any(|c| c.is_control())
    {
        bail!("invalid MCP server name `{name}`: expected a single path component");
    }
    Ok(name)
}

/// Where a server's recorded PID lives, scoped to this installation's home.
fn pid_path(ctx: &AppContext, name: &str) -> PathBuf {
    ctx.home.join("mcp").join(format!("{name}.pid"))
}

fn record_pid(path: &Path, pid: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    std::fs::write(path, pid.to_string())
        .with_context(|| format!("cannot record server PID in {}", path.display()))
}

/// Remove a PID file only when it still names our child. A host may have
/// relaunched the server under a new PID between our spawn and our exit.
fn clear_pid(path: &Path, pid: u32) {
    if read_pid(path) == Some(pid) {
        let _ = std::fs::remove_file(path);
    }
}

fn read_pid(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|pid| *pid > 0)
}

/// Whether that exact PID is alive. `kill -0` probes without signalling.
fn pid_alive(pid: u32) -> bool {
    #[cfg(windows)]
    {
        // A *probe*: tasklist only reports, it never signals the process.
        // Using taskkill here would stop the server while merely checking it.
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}")])
            .output()
            .map(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains(&pid.to_string())
            })
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("kill")
            .args(["-0", &pid.to_string()])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }
}

/// The image name of one PID, or `None` when it cannot be determined.
/// Report-only (`tasklist`/`ps`): never signals the process.
fn pid_image_name(pid: u32) -> Option<String> {
    #[cfg(windows)]
    {
        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let first = text.lines().next()?.trim();
        // CSV rows are quoted: `"memnoth-mcp.exe","1234",...`
        let image = first.strip_prefix('"')?.split('"').next()?;
        (!image.is_empty()).then(|| image.to_string())
    }
    #[cfg(not(windows))]
    {
        let output = std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let comm = text.trim();
        let base = comm.rsplit(['/', '\\']).next().unwrap_or(comm).trim();
        (!base.is_empty()).then(|| base.to_string())
    }
}

/// Whether an image name is the MCP server binary. Pure so the identity
/// rule is pinned without a live PID.
fn pid_image_is_mcp_server(image: &str) -> bool {
    let base = image
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(image)
        .trim()
        .to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    base == "memnoth-mcp"
}

/// Arguments that target exactly one recorded PID. No `/IM`, no `pkill -f`.
/// Kept pure so the "never machine-wide" rule is pinned by a test.
fn kill_args(pid: u32, force: bool) -> Vec<String> {
    #[cfg(windows)]
    {
        let mut args = vec!["/PID".to_string(), pid.to_string(), "/T".to_string()];
        if force {
            args.push("/F".to_string());
        }
        args
    }
    #[cfg(not(windows))]
    {
        vec![
            if force { "-KILL" } else { "-TERM" }.to_string(),
            pid.to_string(),
        ]
    }
}

fn kill_program() -> &'static str {
    if cfg!(windows) { "taskkill" } else { "kill" }
}

/// Stop one recorded server by PID. Returns what actually happened, not an
/// optimistic "restarted" line: the host, not this CLI, relaunches stdio MCP
/// servers, so the honest report is whether the old process is gone.
fn stop_mcp_server(path: &Path, force: bool) -> Result<(bool, String)> {
    let Some(pid) = read_pid(path) else {
        return Ok((
            true,
            format!("no recorded server at {}; nothing to stop", path.display()),
        ));
    };
    if !pid_alive(pid) {
        let _ = std::fs::remove_file(path);
        return Ok((
            true,
            format!("recorded PID {pid} was not running; stale record removed"),
        ));
    }
    // PID identity before signalling: PIDs are reused, and this home's
    // record is only ours while the image still is. A foreign image means
    // our server is already gone — drop the stale record, signal nothing.
    match pid_image_name(pid) {
        Some(image) if !pid_image_is_mcp_server(&image) => {
            let _ = std::fs::remove_file(path);
            return Ok((
                true,
                format!(
                    "recorded PID {pid} is now `{image}`, not memnoth-mcp; not signalling another process, stale record removed"
                ),
            ));
        }
        Some(_) => {}
        None => {
            let _ = std::fs::remove_file(path);
            return Ok((
                false,
                format!(
                    "recorded PID {pid} is running but its image could not be verified as memnoth-mcp; not signalling it (record kept at {})",
                    path.display()
                ),
            ));
        }
    }
    let output = std::process::Command::new(kill_program())
        .args(kill_args(pid, force))
        .output()
        .with_context(|| format!("cannot stop recorded MCP server PID {pid}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    if pid_alive(pid) {
        return Ok((
            false,
            format!(
                "recorded PID {pid} is still running after {} (exit {}); try `memnoth mcp restart --force`",
                kill_program(),
                output
                    .status
                    .code()
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "signal".into())
            ),
        ));
    }
    let _ = std::fs::remove_file(path);
    Ok((
        true,
        format!(
            "stopped recorded MCP server PID {pid} with {}; stdio hosts relaunch it, run `memnoth mcp serve --http` again for an HTTP server",
            kill_program()
        ),
    ))
}

/// `memnoth mcp restart` implementation.
pub fn restart_impl(
    ctx: &AppContext,
    server: Option<String>,
    force: bool,
) -> Result<RestartReport> {
    let name = match server {
        Some(name) => safe_server_component(&name)?.to_string(),
        None => SERVER_NAME.to_string(),
    };
    let binary = require_server(ctx)?;
    let (success, message) = stop_mcp_server(&pid_path(ctx, &name), force)?;
    Ok(RestartReport {
        success,
        message,
        server: Some(binary.display().to_string()),
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_registration_prefers_stable_binary_over_a_dev_snapshot() {
        let snapshot =
            PathBuf::from(r"C:\Users\me\AppData\Local\memnoth\dev-run\123_456\memnoth.exe");
        let launcher = std::ffi::OsString::from(r"E:\memnoth-prod\bin\memnoth-dev.exe");
        assert_eq!(
            choose_mcp_binary(None, snapshot.clone(), Some(launcher.clone()), None),
            PathBuf::from(launcher)
        );
        let explicit = std::ffi::OsString::from(r"D:\tools\memnoth.exe");
        assert_eq!(
            choose_mcp_binary(Some(explicit), snapshot.clone(), None, None),
            PathBuf::from(r"D:\tools\memnoth.exe")
        );
        let installed = PathBuf::from(r"C:\Program Files\memnoth\memnoth.exe");
        assert_eq!(
            choose_mcp_binary(None, installed.clone(), None, None),
            installed
        );
    }

    /// Accept one HTTP request on a local port, answer 401, and hand back the
    /// request's `Authorization` header (or `None`).
    fn record_authorization() -> (String, std::thread::JoinHandle<Option<String>>) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/mcp", listener.local_addr().expect("addr"));
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().ok()?;
            let mut reader = BufReader::new(stream.try_clone().ok()?);
            let mut authorization = None;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).ok()? == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("authorization")
                {
                    authorization = Some(value.trim().to_string());
                }
            }
            let mut stream = stream;
            let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\n\r\n");
            authorization
        });
        (url, handle)
    }

    #[test]
    fn the_logs_request_carries_the_token_as_a_bearer() {
        // `mcp logs` used to build its transport with no headers at all, so a
        // set MEMNOTH_MCP_TOKEN never left the machine and every call got 401.
        let (url, seen) = record_authorization();
        let transport =
            memnoth_mcp_client::HttpTransport::new(url, bearer_headers(Some("tok-1".into())), None)
                .expect("transport");
        assert!(Client::connect(Box::new(transport), CALL_TIMEOUT).is_err());
        assert_eq!(
            seen.join().expect("server"),
            Some("Bearer tok-1".to_string())
        );
    }

    #[test]
    fn no_token_sends_no_authorization_header() {
        assert!(bearer_headers(None).is_empty());
    }

    #[test]
    fn an_ancient_ledger_is_compacted_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let path = crate::stats::activity_path(home);
        let now = 2_000_000_000_000i64;
        let week = 7 * 24 * 60 * 60 * 1000;
        let lines = [
            format!("{{\"at_ms\":{},\"tool\":\"old\"}}", now - week * 2),
            format!("{{\"at_ms\":{},\"tool\":\"fresh\"}}", now - 1000),
        ]
        .join("\n");
        std::fs::write(&path, format!("{lines}\n")).unwrap();
        compact_activity(home, now);
        let kept = std::fs::read_to_string(&path).unwrap();
        assert!(kept.contains("fresh"));
        assert!(!kept.contains("old"));
        assert_eq!(kept.lines().count(), 1);
    }

    #[test]
    fn refresh_rewrites_only_the_hosted_authorization_bearer_and_keeps_peers() {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = ClientKind::Cursor.config_path(home.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"peer":{"url":"https://peer.example/mcp","headers":{"Authorization":"Bearer peer-token"}},"memnoth":{"url":"https://mcp.example/mcp","headers":{"Authorization":"Bearer old-token","X-Trace":"1"},"timeout":5000}}}"#,
        )
        .unwrap();

        let row = refresh_host_entry(
            ClientKind::Cursor,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp/",
            "new-token-value",
        );

        assert_eq!(row.status, "updated", "{}", row.detail);
        assert!(
            !row.detail.contains("new-token-value"),
            "the report must not echo the bearer: {}",
            row.detail
        );
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            root["mcpServers"]["memnoth"]["headers"]["Authorization"],
            "Bearer new-token-value"
        );
        assert_eq!(
            root["mcpServers"]["memnoth"]["headers"]["X-Trace"], "1",
            "unrelated headers survive"
        );
        assert_eq!(root["mcpServers"]["memnoth"]["timeout"], 5000);
        assert_eq!(
            root["mcpServers"]["peer"]["headers"]["Authorization"], "Bearer peer-token",
            "peer entries are untouched"
        );
    }

    #[test]
    fn refresh_skips_env_backed_non_hosted_and_local_entries_without_writing() {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = ClientKind::Cursor.config_path(home.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = r#"{"mcpServers":{"memnoth":{"url":"https://mcp.example/mcp","headers":{"Authorization":"${MEMNOTH_MCP_TOKEN}"}}}}"#;
        std::fs::write(&path, original).unwrap();

        let row = refresh_host_entry(
            ClientKind::Cursor,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp",
            "new-token-value",
        );
        assert_eq!(row.status, "skipped", "{}", row.detail);
        assert!(
            row.detail.contains("environment reference"),
            "{}",
            row.detail
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        // A different local endpoint is not the hosted MCP registration.
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"url":"http://127.0.0.1:7842/mcp","headers":{"Authorization":"Bearer local"}}}}"#,
        )
        .unwrap();
        let row = refresh_host_entry(
            ClientKind::Cursor,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp",
            "new-token-value",
        );
        assert_eq!(row.status, "skipped", "{}", row.detail);
        assert!(
            row.detail.contains("not the hosted MCP endpoint"),
            "{}",
            row.detail
        );

        // A local stdio registration has no stored HTTP bearer.
        std::fs::write(
            &path,
            r#"{"mcpServers":{"memnoth":{"command":"memnoth","args":["mcp","serve"]}}}"#,
        )
        .unwrap();
        let row = refresh_host_entry(
            ClientKind::Cursor,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp",
            "new-token-value",
        );
        assert_eq!(row.status, "skipped", "{}", row.detail);
    }

    #[test]
    fn refresh_updates_codex_http_headers_and_skips_env_indirection() {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = ClientKind::Codex.config_path(home.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "[mcp_servers.memnoth]\nurl = \"https://mcp.example/mcp\"\nhttp_headers = { Authorization = \"Bearer old-token\", X-Trace = \"1\" }\n\n[mcp_servers.peer]\nurl = \"https://peer.example/mcp\"\nhttp_headers = { Authorization = \"Bearer peer-token\" }\n",
        )
        .unwrap();

        let row = refresh_host_entry(
            ClientKind::Codex,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp",
            "new-codex-token",
        );
        assert_eq!(row.status, "updated", "{}", row.detail);
        let written: toml::Value =
            toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written["mcp_servers"]["memnoth"]["http_headers"]["Authorization"].as_str(),
            Some("Bearer new-codex-token")
        );
        assert_eq!(
            written["mcp_servers"]["memnoth"]["http_headers"]["X-Trace"].as_str(),
            Some("1")
        );
        assert_eq!(
            written["mcp_servers"]["peer"]["http_headers"]["Authorization"].as_str(),
            Some("Bearer peer-token")
        );

        let env_backed = "[mcp_servers.memnoth]\nurl = \"https://mcp.example/mcp\"\nbearer_token_env_var = \"MEMNOTH_MCP_TOKEN\"\n";
        std::fs::write(&path, env_backed).unwrap();
        let row = refresh_host_entry(
            ClientKind::Codex,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp",
            "new-codex-token",
        );
        assert_eq!(row.status, "skipped", "{}", row.detail);
        assert!(row.detail.contains("MEMNOTH_MCP_TOKEN"), "{}", row.detail);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), env_backed);

        let env_http = "[mcp_servers.memnoth]\nurl = \"https://mcp.example/mcp\"\nenv_http_headers = { Authorization = \"MEMNOTH_MCP_TOKEN\" }\n";
        std::fs::write(&path, env_http).unwrap();
        let row = refresh_host_entry(
            ClientKind::Codex,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp",
            "new-codex-token",
        );
        assert_eq!(row.status, "skipped", "{}", row.detail);
        assert!(row.detail.contains("env_http_headers"), "{}", row.detail);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), env_http);
    }

    #[test]
    fn refresh_updates_gemini_headers_without_touching_other_entries() {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let path = ClientKind::Gemini.config_path(home.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"mcpServers":{"peer":{"url":"https://peer.example/mcp"},"memnoth":{"url":"https://mcp.example/mcp","headers":{"Authorization":"Bearer old-token","X-Trace":"1"},"timeout":5000}}}"#,
        )
        .unwrap();
        let row = refresh_host_entry(
            ClientKind::Gemini,
            home.path(),
            Some(root.path()),
            "https://mcp.example/mcp",
            "new-gemini-token",
        );
        assert_eq!(row.status, "updated", "{}", row.detail);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written["mcpServers"]["memnoth"]["headers"]["Authorization"],
            "Bearer new-gemini-token"
        );
        assert_eq!(written["mcpServers"]["memnoth"]["timeout"], 5000);
        assert_eq!(
            written["mcpServers"]["peer"]["url"],
            "https://peer.example/mcp"
        );
    }

    #[test]
    fn watch_refresh_due_finds_only_hosted_near_expiry_jwts() {
        fn base64url(bytes: &[u8]) -> String {
            const TABLE: &[u8; 64] =
                b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
            let mut out = String::new();
            for chunk in bytes.chunks(3) {
                let b = [
                    chunk[0],
                    chunk.get(1).copied().unwrap_or(0),
                    chunk.get(2).copied().unwrap_or(0),
                ];
                let triple = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
                out.push(TABLE[((triple >> 18) & 63) as usize] as char);
                out.push(TABLE[((triple >> 12) & 63) as usize] as char);
                if chunk.len() > 1 {
                    out.push(TABLE[((triple >> 6) & 63) as usize] as char);
                }
                if chunk.len() > 2 {
                    out.push(TABLE[(triple & 63) as usize] as char);
                }
            }
            out
        }
        fn jwt(claims: &Value) -> String {
            format!(
                "{}.{}.sig",
                base64url(b"{}"),
                base64url(serde_json::to_string(claims).unwrap().as_bytes())
            )
        }
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let ctx = AppContext {
            root: root.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: home.path().to_path_buf(),
            vault_path: home.path().join("vault.db"),
            namespace: "default".to_string(),
            graph_path: home.path().join("graph.db"),
            sessions_dir: home.path().join("sessions"),
            config_path: home.path().join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        };
        let url = ctx.mcp_url();
        let path = ClientKind::Cursor.config_path(home.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let now = chrono::Utc::now().timestamp();
        let due = jwt(&json!({
            "sub": "u",
            "exp": now + 600,
            "project_id": "proj-1",
            "team_id": "team-1"
        }));
        std::fs::write(
            &path,
            json!({"mcpServers":{"memnoth":{"url":url,"headers":{"Authorization":format!("Bearer {due}")}}}})
                .to_string(),
        )
        .unwrap();
        let claims = hosted_host_token_due(&ctx, home.path()).expect("near-expiry token is due");
        assert_eq!(
            claim_string(&claims, "project_id").as_deref(),
            Some("proj-1")
        );
        assert_eq!(claim_string(&claims, "team_id").as_deref(), Some("team-1"));

        let fresh = jwt(&json!({"sub": "u", "exp": now + 3600}));
        std::fs::write(
            &path,
            json!({"mcpServers":{"memnoth":{"url":url,"headers":{"Authorization":format!("Bearer {fresh}")}}}})
                .to_string(),
        )
        .unwrap();
        assert!(
            hosted_host_token_due(&ctx, home.path()).is_none(),
            "a host token far from expiry is not refreshed"
        );

        std::fs::write(
            &path,
            json!({"mcpServers":{"memnoth":{"url":url,"headers":{"Authorization":"Bearer ${MEMNOTH_MCP_TOKEN}"}}}})
                .to_string(),
        )
        .unwrap();
        assert!(
            hosted_host_token_due(&ctx, home.path()).is_none(),
            "env-backed authorization never triggers a refresh"
        );
    }

    #[test]
    fn doctor_reads_the_registered_profile_and_ignores_a_typo() {
        let mut env = BTreeMap::new();
        assert_eq!(profile_from_registered_env(&env), None);
        env.insert("MEMNOTH_MCP_PROFILE".into(), "code".into());
        assert_eq!(profile_from_registered_env(&env), Some(Profile::Code));
        env.insert("MEMNOTH_MCP_PROFILE".into(), "fulll".into());
        assert_eq!(
            profile_from_registered_env(&env),
            None,
            "a typo must not widen the reported profile to full"
        );
    }

    #[test]
    fn a_restart_name_is_one_safe_component() {
        assert_eq!(safe_server_component("memnoth").unwrap(), "memnoth");
        for bad in ["", "  ", ".", "..", "../evil", "a/b", "a\\b", "/abs"] {
            assert!(safe_server_component(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn a_recorded_pid_is_only_signalled_when_the_image_is_the_server() {
        assert!(pid_image_is_mcp_server("memnoth-mcp.exe"));
        assert!(pid_image_is_mcp_server("memnoth-mcp"));
        assert!(pid_image_is_mcp_server(r"C:\tools\memnoth-mcp.exe"));
        assert!(!pid_image_is_mcp_server("memnoth.exe"));
        assert!(!pid_image_is_mcp_server("notepad.exe"));
        assert!(!pid_image_is_mcp_server("memnoth-mcp-helper"));
    }

    #[test]
    fn a_reused_pid_belonging_to_another_image_is_never_signalled() {
        // This test process's own PID is alive and is certainly not the MCP
        // server image: stop must refuse to signal it and clear the record.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memnoth.pid");
        record_pid(&path, std::process::id()).unwrap();
        let (stopped, message) = stop_mcp_server(&path, false).unwrap();
        assert!(stopped, "{message}");
        assert!(
            message.contains("not memnoth-mcp"),
            "refusal must be honest: {message}"
        );
        assert_eq!(read_pid(&path), None, "stale record removed");
        // We are still here to assert it.
    }

    #[test]
    fn advertised_names_apply_the_kg_collapse_and_web_opt_out() {
        let full = advertised_names(Profile::Full, false);
        assert!(full.contains(&"kg_more".to_string()), "{full:?}");
        assert!(full.contains(&"kg_status".to_string()), "{full:?}");
        assert!(
            full.iter().filter(|name| name.starts_with("kg_")).count() <= 12,
            "at most twelve kg tools advertised: {full:?}"
        );
        assert!(!full.contains(&"web_search".to_string()), "{full:?}");
        let web_on = advertised_names(Profile::Full, true);
        assert!(web_on.contains(&"web_search".to_string()), "{web_on:?}");
        let memory = advertised_names(Profile::Memory, false);
        assert!(!memory.contains(&"web_fetch".to_string()), "{memory:?}");
    }

    #[test]
    fn doctor_profile_count_uses_the_advertised_tool_projection() {
        for (name, tools) in advertised_profile_names() {
            let profile = Profile::from_name(&name).expect("advertised profile name parses");
            assert_eq!(
                advertised_tool_count(profile),
                tools.len(),
                "the profile line must match the published count for {name}"
            );
        }
    }

    #[test]
    fn a_read_only_probe_never_chooses_a_known_mutating_tool() {
        let advertised = vec![
            ("mem_add_fact".to_string(), true, Some(false)),
            ("mem_search".to_string(), false, Some(true)),
        ];
        assert_eq!(
            probe_tool("", &advertised, true).as_deref(),
            Some("mem_search")
        );
        assert_eq!(
            probe_tool("", &advertised, false).as_deref(),
            Some("mem_add_fact"),
            "without read-only the first bare tool may be probed"
        );
        // An explicit request still wins here; test() refuses it before calling.
        assert_eq!(
            probe_tool("mem_add_fact", &advertised, true).as_deref(),
            Some("mem_add_fact")
        );
    }

    #[test]
    fn a_restart_targets_one_recorded_pid_never_every_process() {
        let args = kill_args(4242, false);
        assert!(args.iter().any(|arg| arg == "4242"));
        let all = args.join(" ");
        assert!(!all.contains("/IM"), "no image-name kill: {all}");
        assert!(!all.contains("memnoth-mcp"), "no name pattern: {all}");
        assert!(!all.contains("-f"), "no process-name matching: {all}");
        let forced = kill_args(4242, true).join(" ");
        assert_ne!(
            forced, all,
            "--force must change how the recorded PID is killed"
        );
    }

    #[test]
    fn a_recorded_pid_round_trips_and_a_wrong_writer_cannot_clear_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("memnoth.pid");
        record_pid(&path, 777).unwrap();
        assert_eq!(read_pid(&path), Some(777));
        clear_pid(&path, 778);
        assert_eq!(
            read_pid(&path),
            Some(777),
            "a stale writer must not clear it"
        );
        clear_pid(&path, 777);
        assert_eq!(read_pid(&path), None);
    }

    #[test]
    fn a_single_json_text_block_is_unwrapped_for_a_shell_caller() {
        let value = decode_content(
            vec![json!({"type": "text", "text": "{\"count\": 2}"})],
            "{\"count\": 2}".into(),
        );
        assert_eq!(value["count"], 2);
    }

    #[test]
    fn prose_is_kept_as_both_content_and_text() {
        let value = decode_content(
            vec![json!({"type": "text", "text": "no such symbol"})],
            "no such symbol".into(),
        );
        assert_eq!(value["text"], "no such symbol");
        assert_eq!(value["content"][0]["text"], "no such symbol");
    }

    #[test]
    fn add_verification_reads_the_config_and_reports_a_bad_binary() {
        // The stored argv itself is bogus: verification must fail *this*
        // client from its own probe, not from a shared binary check, and
        // must never touch the network for a stdio entry.
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bad = home.join("memnoth-mcp");
        std::fs::write(&bad, b"not an executable").unwrap();
        let config = home.join(".cursor").join("mcp.json");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let bad_text = bad.display().to_string().replace('\\', "\\\\");
        std::fs::write(
            &config,
            format!(
                r#"{{"mcpServers":{{"memnoth":{{"command":"{bad_text}","args":["mcp","serve"]}}}}}}"#
            ),
        )
        .unwrap();

        let target = ProbeTarget {
            home,
            url: "",
            root: home,
        };
        let report = verify_written_at(&target, &[ClientKind::Cursor]);

        assert!(!report.ok, "a bad binary must not be reported as verified");
        assert!(report.attempted, "the stored argv probe must have run");
        assert_eq!(report.clients.len(), 1);
        assert!(report.clients[0].config_ok);
        assert!(!report.clients[0].initialized);
        assert!(!report.initialized);
        assert!(!report.detail.is_empty());
    }

    #[test]
    fn verification_of_two_clients_does_not_inherit_one_result_to_the_other() {
        // Cursor's stored argv is bogus; Codex has no entry at all. Both
        // must report initialized=false from their own rows — and neither
        // may borrow a success that never happened.
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let bad = home.join("memnoth-mcp");
        std::fs::write(&bad, b"not an executable").unwrap();
        let config = home.join(".cursor").join("mcp.json");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let bad_text = bad.display().to_string().replace('\\', "\\\\");
        std::fs::write(
            &config,
            format!(r#"{{"mcpServers":{{"memnoth":{{"command":"{bad_text}","args":[]}}}}}}"#),
        )
        .unwrap();

        let target = ProbeTarget {
            home,
            url: "",
            root: home,
        };
        let report = verify_written_at(&target, &[ClientKind::Cursor, ClientKind::Codex]);
        assert_eq!(report.clients.len(), 2);
        assert!(report.clients.iter().all(|client| !client.initialized));
        assert!(!report.ok);
        assert!(!report.initialized);
    }

    /// W11-02: `mcp add --team <name>` gives every host the same shared
    /// vault. The registration is dry-run here — it must resolve the path and
    /// create the dir without touching any host's real config.
    #[test]
    fn add_with_a_team_names_the_shared_vault_path() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = crate::context::AppContext {
            root: dir.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".to_string(),
            graph_path: home.join("graph.db"),
            sessions_dir: home.join("sessions"),
            config_path: home.join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        };
        let report = add(
            &ctx,
            AddOptions {
                client_names: &["cursor".to_string()],
                profile: None,
                url: None,
                token: None,
                token_env: None,
                local: true,
                db: None,
                team: Some("acme"),
                allow_writes: false,
                dry_run: true,
                home: None,
            },
        )
        .unwrap();
        let vault = report.vault.expect("a local registration names its vault");
        let team_vault = home.join("teams").join("acme").join("vault.db");
        assert_eq!(
            vault,
            team_vault.to_string_lossy().to_string(),
            "--team must resolve to the shared team vault, not the personal one"
        );
        assert!(
            !home.join("teams").join("acme").exists(),
            "a dry run must not create the team vault dir"
        );
        assert!(
            report.results.iter().any(|row| row.ok),
            "the dry run must succeed for the named client: {:?}",
            report.results
        );
        assert_eq!(
            report.profile, "coord",
            "a team registration must default to the coord profile"
        );
    }

    #[test]
    fn add_with_an_unsafe_team_name_never_resolves_a_vault_outside_teams() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = crate::context::AppContext {
            root: dir.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".to_string(),
            graph_path: home.join("graph.db"),
            sessions_dir: home.join("sessions"),
            config_path: home.join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        };
        for bad in ["../evil", "a/b", "..", "/abs", ""] {
            let result = add(
                &ctx,
                AddOptions {
                    client_names: &["cursor".to_string()],
                    profile: None,
                    url: None,
                    token: None,
                    token_env: None,
                    local: true,
                    db: None,
                    team: Some(bad),
                    allow_writes: false,
                    dry_run: true,
                    home: None,
                },
            );
            assert!(result.is_err(), "team `{bad}` must be refused");
        }
    }

    #[test]
    fn read_only_disabled_tools_match_the_profile_and_never_name_a_serving_tool() {
        let memory = read_only_disabled_tools(Profile::Memory);
        assert!(memory.contains(&"mem_add_fact".to_string()), "{memory:?}");
        assert!(
            !memory.contains(&"kg_index".to_string()),
            "kg_index is exempt from read-only refusal on the server: {memory:?}"
        );
        assert!(READ_ONLY_ALLOWED_WRITES.contains(&"kg_index"));
        assert_eq!(
            read_only_disabled_tools(Profile::Micro),
            vec!["mem_add_fact".to_string()],
            "the micro profile advertises exactly one refused tool"
        );
        let coord = read_only_disabled_tools(Profile::Coord);
        assert!(coord.contains(&"coord_claim".to_string()), "{coord:?}");
        assert!(coord.contains(&"coord_send".to_string()), "{coord:?}");
        // Tools that still serve while read-only must never be denied: the
        // search surface is the read-only registration's whole point.
        for profile in [
            Profile::Micro,
            Profile::Memory,
            Profile::Coord,
            Profile::Code,
            Profile::Full,
        ] {
            let disabled = read_only_disabled_tools(profile);
            for serving in [
                "mem_search",
                "mem_find_facts",
                "think",
                "kg_explore",
                "kg_index",
                "now",
            ] {
                assert!(
                    !disabled.iter().any(|name| name == serving),
                    "{profile:?} must not deny {serving}: {disabled:?}"
                );
            }
        }
    }

    /// A host launches the server with no terminal, so the trust prompt can
    /// never be answered. The written argv carries the one-run escape; without
    /// it the first launch in a project memnoth has not opened dies at the
    /// gate and the host reports a server that failed to start.
    #[test]
    fn a_local_registration_runs_without_a_terminal_for_the_trust_prompt() {
        let args = local_server_args("/home/me/.memnoth/vault.db");
        assert_eq!(args[0], "mcp");
        assert_eq!(args[1], "serve");
        assert_eq!(args[2], "--db");
        assert_eq!(args[3], "/home/me/.memnoth/vault.db");
        assert!(
            args.iter().any(|arg| arg == "--trust-folder"),
            "the host cannot answer the trust prompt: {args:?}"
        );
    }

    #[test]
    fn a_failed_selftest_summary_names_the_first_error_line() {
        let report = SelftestReport {
            server: "memnoth-mcp".into(),
            ok: false,
            exit_code: Some(2),
            stdout: String::new(),
            stderr: "\nboom: database locked\nmore".into(),
        };
        assert_eq!(summarize(&report), "failed: boom: database locked");
    }

    #[test]
    fn a_receipt_id_is_stable_per_machine_and_profile_without_the_hostname() {
        let first = receipt_id("memnoth-cli", "memory", Some("memnoth"), "laptop-a");
        assert_eq!(
            first,
            receipt_id("memnoth-cli", "memory", Some("memnoth"), "laptop-a")
        );
        assert_ne!(
            first,
            receipt_id("memnoth-cli", "memory", Some("memnoth"), "laptop-b")
        );
        assert_ne!(
            first,
            receipt_id("memnoth-cli", "code", Some("memnoth"), "laptop-a")
        );
        assert_ne!(
            first,
            receipt_id("claude-code", "memory", Some("memnoth"), "laptop-a")
        );
        assert!(
            !first.contains("laptop-a"),
            "the hostname must not be on the wire"
        );
        assert!(first.len() <= 160);
    }

    #[test]
    fn context_snapshot_rows_cover_hosts_without_carrying_paths_or_commands() {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let ctx = upstream_header_ctx(root.path(), home.path());

        let empty = build_context_snapshot_at(&ctx, home.path()).unwrap();
        let cursor = empty
            .hosts
            .iter()
            .find(|host| host.harness == "cursor")
            .expect("cursor row");
        assert_eq!(cursor.state, "not_installed");
        assert_eq!(cursor.detected, Some(false));

        let cursor_dir = home.path().join(".cursor");
        std::fs::create_dir_all(&cursor_dir).unwrap();
        let exe = std::env::current_exe().unwrap();
        let config = json!({
            "mcpServers": {
                "memnoth": {
                    "command": exe.display().to_string(),
                    "args": ["serve", "--local"],
                    "env": {
                        "MEMNOTH_MCP_PROFILE": "code",
                        "MEMNOTH_MCP_READ_ONLY": "1"
                    }
                }
            }
        });
        std::fs::write(
            cursor_dir.join("mcp.json"),
            serde_json::to_string_pretty(&config).unwrap(),
        )
        .unwrap();

        let snapshot = build_context_snapshot_at(&ctx, home.path()).unwrap();
        let cursor = snapshot
            .hosts
            .iter()
            .find(|host| host.harness == "cursor")
            .expect("cursor row");
        assert_eq!(cursor.state, "connected");
        assert_eq!(cursor.transport, "stdio");
        assert_eq!(cursor.scope.as_deref(), Some("user"));
        assert_eq!(cursor.profile, "code");
        assert_eq!(cursor.enabled, Some(true));

        let wire = serde_json::to_value(&snapshot).unwrap();
        let text = wire.to_string();
        assert!(!text.contains("mcp.json"), "path leaked: {text}");
        assert!(
            !text.contains(&exe.display().to_string().replace('\\', "\\\\")),
            "command leaked: {text}"
        );
        for host in wire["hosts"].as_array().unwrap() {
            let object = host.as_object().unwrap();
            for forbidden in ["command", "args", "env", "path", "url", "headers", "token"] {
                assert!(
                    !object.contains_key(forbidden),
                    "unexpected {forbidden}: {host}"
                );
            }
        }
    }

    #[test]
    fn upstream_header_ctx_rejects_nothing_and_sets_temp_home() {
        let home = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let ctx = upstream_header_ctx(root.path(), home.path());
        assert_eq!(ctx.home, home.path());
        assert_eq!(ctx.root, root.path());
    }

    fn upstream_header_ctx(root: &Path, home: &Path) -> AppContext {
        AppContext {
            root: root.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: home.to_path_buf(),
            vault_path: home.join("vault.db"),
            namespace: "default".to_string(),
            graph_path: home.join("graph.db"),
            sessions_dir: home.join("sessions"),
            config_path: home.join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        }
    }

    #[test]
    fn verify_parser_reads_a_canned_handshake_and_tool_list() {
        let replies = vec![
            serde_json::json!({
                "jsonrpc": "2.0", "id": 1,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "serverInfo": {"name": "memnoth-mcp", "version": "0.2.8"}
                }
            }),
            serde_json::json!({
                "jsonrpc": "2.0", "id": 2,
                "result": {"tools": [{"name": "a"}, {"name": "b"}, {"name": "c"}]}
            }),
        ];
        let parsed = parse_verify_replies(&replies);
        assert!(parsed.initialized);
        assert_eq!(parsed.server_version.as_deref(), Some("0.2.8"));
        assert_eq!(parsed.tool_count, 3);
        assert!(parsed.tools_ok);
        assert!(parsed.first_error.is_none());
    }

    #[test]
    fn verify_parser_surfaces_the_first_error_line() {
        let replies = vec![serde_json::json!({
            "jsonrpc": "2.0", "id": 2,
            "error": {"code": -32601, "message": "method not found\nsecond line"}
        })];
        let parsed = parse_verify_replies(&replies);
        assert!(!parsed.initialized);
        assert!(!parsed.tools_ok);
        assert_eq!(parsed.first_error.as_deref(), Some("method not found"));
    }

    #[test]
    fn tab_connect_entry_carries_the_code_profile_and_read_only_default() {
        // The entry builder is shared with `mn mcp add --local`: the only
        // tab difference is the profile it asks for.
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        let (entry, command, vault) =
            build_local_entry(&ctx, Profile::Code, false, None, None, false).unwrap();
        assert!(!command.is_empty(), "the registration launches this binary");
        assert_eq!(entry.command.as_deref(), Some(command.as_str()));
        assert_eq!(
            entry.args,
            local_server_args(&vault),
            "argv is `mcp serve --db <vault> --trust-folder`, as the CLI writes"
        );
        assert_eq!(
            entry.env.get("MEMNOTH_MCP_PROFILE").map(String::as_str),
            Some("code")
        );
        assert_eq!(
            entry.env.get("MEMNOTH_MCP_READ_ONLY").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn scoped_add_writes_the_code_profile_preserves_peers_and_backs_up() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cursor_dir = home.join(".cursor");
        std::fs::create_dir_all(&cursor_dir).unwrap();
        let seeded = "{\"mcpServers\":{\"other\":{\"command\":\"other-bin\",\"args\":[]}}}\n";
        std::fs::write(cursor_dir.join("mcp.json"), seeded).unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        let status = add_local_to_client(
            &ctx,
            ClientKind::Cursor,
            Profile::Code,
            Some(dir.path()),
            false,
            Some(home.clone()),
        )
        .unwrap();
        assert!(status.ok && status.registered, "{status:?}");
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(cursor_dir.join("mcp.json")).unwrap())
                .unwrap();
        let memnoth = &written["mcpServers"]["memnoth"];
        assert!(memnoth.is_object(), "{written}");
        assert_eq!(memnoth["env"]["MEMNOTH_MCP_PROFILE"], "code");
        assert_eq!(
            written["mcpServers"]["other"]["command"], "other-bin",
            "a peer server entry survives the write"
        );
        let backup = clients::backup_path(&cursor_dir.join("mcp.json"));
        assert_eq!(
            std::fs::read_to_string(&backup).unwrap(),
            seeded,
            "the pre-write config is backed up once to <path>.bak"
        );
    }

    #[test]
    fn scoped_remove_removes_only_the_memnoth_entry() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let cursor_dir = home.join(".cursor");
        std::fs::create_dir_all(&cursor_dir).unwrap();
        std::fs::write(
            cursor_dir.join("mcp.json"),
            "{\"mcpServers\":{\"other\":{\"command\":\"other-bin\",\"args\":[]}}}\n",
        )
        .unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        add_local_to_client(
            &ctx,
            ClientKind::Cursor,
            Profile::Code,
            Some(dir.path()),
            false,
            Some(home.clone()),
        )
        .unwrap();
        let status =
            remove_from_client(&ctx, ClientKind::Cursor, Some(dir.path()), Some(home)).unwrap();
        assert!(status.ok && !status.registered, "{status:?}");
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(cursor_dir.join("mcp.json")).unwrap())
                .unwrap();
        assert!(written["mcpServers"]["memnoth"].is_null(), "{written}");
        assert_eq!(written["mcpServers"]["other"]["command"], "other-bin");
    }

    #[test]
    fn scoped_add_at_project_scope_writes_the_workspace_vscode_config() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let workspace = dir.path().join("ws");
        std::fs::create_dir_all(&workspace).unwrap();
        let ctx = upstream_header_ctx(&workspace, &home);
        let status = add_local_to_client(
            &ctx,
            ClientKind::VSCode,
            Profile::Code,
            Some(&workspace),
            false,
            Some(home.clone()),
        )
        .unwrap();
        assert!(status.ok && status.registered, "{status:?}");
        let project = workspace.join(".vscode").join("mcp.json");
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
        let memnoth = &written["servers"]["memnoth"];
        assert!(memnoth.is_object(), "{written}");
        assert_eq!(memnoth["env"]["MEMNOTH_MCP_PROFILE"], "code");
        assert_eq!(
            memnoth["env"]["MEMNOTH_MCP_WORKSPACE"],
            workspace.display().to_string(),
            "a project entry pins the workspace it serves"
        );
        // Global scope writes the user file instead, with no pin.
        let status = add_local_to_client(
            &ctx,
            ClientKind::VSCode,
            Profile::Code,
            None,
            false,
            Some(home.clone()),
        )
        .unwrap();
        assert!(status.ok && status.registered, "{status:?}");
        let user_path = ClientKind::VSCode.config_path_for(&home, None);
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&user_path).unwrap()).unwrap();
        assert!(written["servers"]["memnoth"].is_object(), "{written}");
        assert!(written["servers"]["memnoth"]["env"]["MEMNOTH_MCP_WORKSPACE"].is_null());
    }

    fn upstream_header_options<'a>(
        client: &'a str,
        url: Option<&'a str>,
        home: Option<PathBuf>,
        local: bool,
    ) -> AddOptions<'a> {
        AddOptions {
            client_names: Box::leak(vec![client.to_string()].into_boxed_slice()),
            profile: None,
            url,
            token: None,
            token_env: None,
            local,
            db: None,
            team: None,
            allow_writes: false,
            dry_run: false,
            home,
        }
    }

    #[test]
    fn header_env_parsing_accepts_references_and_refuses_bad_shapes() {
        let parsed = parse_header_env(&[
            "x-upstream-key=MN_UPSTREAM_KEY".to_string(),
            "x-trace = MN_TRACE_ID ".to_string(),
        ])
        .unwrap();
        assert_eq!(parsed["x-upstream-key"], "MN_UPSTREAM_KEY");
        assert_eq!(parsed["x-trace"], "MN_TRACE_ID");
        for bad in [
            "x-upstream-key",
            "=MN_UPSTREAM_KEY",
            "x-upstream-key=",
            "x-upstream-key: v=MN_UPSTREAM_KEY",
            "bad name=MN_UPSTREAM_KEY",
            "x-a\r\nb=MN_UPSTREAM_KEY",
            "x-upstream-key=9BAD",
            "x-upstream-key=HAS-DASH",
            "x-upstream-key=HAS SPACE",
            "Authorization=MN_UPSTREAM_KEY",
            "authorization=MN_UPSTREAM_KEY",
        ] {
            assert!(
                parse_header_env(&[bad.to_string()]).is_err(),
                "{bad:?} must be refused"
            );
        }
        assert!(
            parse_header_env(&["x-a=MN_ONE".to_string(), "X-A=MN_TWO".to_string()]).is_err(),
            "a case-insensitive duplicate header must be refused"
        );
        assert!(
            parse_header_env(&["x-a=MN_ONE".to_string(), "x-a=MN_ONE".to_string()]).is_err(),
            "an exact duplicate header must be refused"
        );
    }

    #[test]
    fn header_env_references_match_each_hosts_documented_form() {
        assert_eq!(
            header_env_ref(ClientKind::Claude, "MN_KEY").as_deref(),
            Some("${MN_KEY}")
        );
        assert_eq!(
            header_env_ref(ClientKind::Cursor, "MN_KEY").as_deref(),
            Some("${env:MN_KEY}")
        );
        assert_eq!(
            header_env_ref(ClientKind::VSCode, "MN_KEY").as_deref(),
            Some("${env:MN_KEY}")
        );
        assert_eq!(
            header_env_ref(ClientKind::OpenCode, "MN_KEY").as_deref(),
            Some("{env:MN_KEY}")
        );
        assert_eq!(
            header_env_ref(ClientKind::Codex, "MN_KEY"),
            None,
            "codex names the variable in its env_http_headers table, not a string"
        );
        assert_eq!(
            header_env_ref(ClientKind::Zed, "MN_KEY"),
            None,
            "zed documents no expansion, so add refuses it instead of guessing"
        );
        assert_eq!(
            header_env_ref(ClientKind::Gemini, "MN_KEY"),
            None,
            "gemini documents expansion for its env block only, not headers"
        );
    }

    /// The secret exists only in this process's environment. The written
    /// config must carry the env reference and grep clean for the value.
    #[test]
    fn upstream_header_env_is_written_as_a_reference_never_the_secret() {
        const CANARY: &str = "canary-upstream-secret-7f3a";
        unsafe { std::env::set_var("MN_UPSTREAM_TEST_KEY", CANARY) };
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        let header_env =
            parse_header_env(&["x-upstream-key=MN_UPSTREAM_TEST_KEY".to_string()]).unwrap();
        let report = add_with_header_env(
            &ctx,
            upstream_header_options(
                "cursor",
                Some("http://127.0.0.1:9/mcp"),
                Some(home.clone()),
                false,
            ),
            &header_env,
        )
        .unwrap();
        unsafe { std::env::remove_var("MN_UPSTREAM_TEST_KEY") };
        assert!(
            report
                .results
                .iter()
                .any(|row| row.client == "cursor" && row.registered && row.ok),
            "the cursor registration must succeed: {:?}",
            report.results
        );
        let text = std::fs::read_to_string(home.join(".cursor").join("mcp.json")).unwrap();
        assert!(
            text.contains("\"x-upstream-key\": \"${env:MN_UPSTREAM_TEST_KEY}\""),
            "the config must carry the env reference: {text}"
        );
        assert!(
            !text.contains(CANARY),
            "the secret value must never reach the config: {text}"
        );
    }

    #[test]
    fn codex_upstream_header_env_is_written_by_name_not_by_value() {
        const CANARY: &str = "canary-upstream-secret-7f3a";
        unsafe { std::env::set_var("MN_UPSTREAM_TEST_KEY", CANARY) };
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        let header_env =
            parse_header_env(&["x-upstream-key=MN_UPSTREAM_TEST_KEY".to_string()]).unwrap();
        let report = add_with_header_env(
            &ctx,
            upstream_header_options(
                "codex",
                Some("http://127.0.0.1:9/mcp"),
                Some(home.clone()),
                false,
            ),
            &header_env,
        )
        .unwrap();
        unsafe { std::env::remove_var("MN_UPSTREAM_TEST_KEY") };
        assert!(
            report
                .results
                .iter()
                .any(|row| row.client == "codex" && row.registered && row.ok),
            "the codex registration must succeed: {:?}",
            report.results
        );
        let text = std::fs::read_to_string(home.join(".codex").join("config.toml")).unwrap();
        assert!(
            text.contains("env_http_headers = { \"x-upstream-key\" = \"MN_UPSTREAM_TEST_KEY\" }"),
            "codex must name the variable in env_http_headers: {text}"
        );
        assert!(
            !text.contains(CANARY),
            "the secret value must never reach the config: {text}"
        );
    }

    #[test]
    fn opencode_upstream_header_env_uses_env_braces_and_static_auth() {
        const CANARY: &str = "canary-upstream-secret-7f3a";
        unsafe { std::env::set_var("MN_UPSTREAM_TEST_KEY", CANARY) };
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        let header_env =
            parse_header_env(&["x-upstream-key=MN_UPSTREAM_TEST_KEY".to_string()]).unwrap();
        let report = add_with_header_env(
            &ctx,
            upstream_header_options(
                "opencode",
                Some("http://127.0.0.1:9/mcp"),
                Some(home.clone()),
                false,
            ),
            &header_env,
        )
        .unwrap();
        unsafe { std::env::remove_var("MN_UPSTREAM_TEST_KEY") };
        assert!(
            report
                .results
                .iter()
                .any(|row| row.client == "opencode" && row.registered && row.ok),
            "the opencode registration must succeed: {:?}",
            report.results
        );
        let text = std::fs::read_to_string(dir.path().join("opencode.json")).unwrap();
        assert!(
            text.contains("\"x-upstream-key\": \"{env:MN_UPSTREAM_TEST_KEY}\""),
            "opencode must carry its brace env reference: {text}"
        );
        assert!(
            text.contains("\"oauth\": false"),
            "an env-resolved header is static auth: {text}"
        );
        assert!(
            !text.contains(CANARY),
            "the secret value must never reach the config: {text}"
        );
    }

    #[test]
    fn zed_refuses_upstream_header_env_rather_than_writing_a_literal() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        let header_env =
            parse_header_env(&["x-upstream-key=MN_UPSTREAM_TEST_KEY".to_string()]).unwrap();
        let error = add_with_header_env(
            &ctx,
            upstream_header_options(
                "zed",
                Some("http://127.0.0.1:9/mcp"),
                Some(home.clone()),
                false,
            ),
            &header_env,
        )
        .expect_err("zed must refuse header-env instead of storing a literal secret");
        let message = format!("{error:#}");
        assert!(
            message.contains("zed has no documented environment expansion"),
            "the refusal must name the reason: {message}"
        );
        assert!(
            !ClientKind::Zed
                .config_path_for(&home, Some(dir.path()))
                .exists(),
            "nothing may be written for a refused client"
        );
    }

    #[test]
    fn a_local_registration_refuses_upstream_header_env() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = upstream_header_ctx(dir.path(), &home);
        let header_env =
            parse_header_env(&["x-upstream-key=MN_UPSTREAM_TEST_KEY".to_string()]).unwrap();
        let error = add_with_header_env(
            &ctx,
            upstream_header_options("cursor", None, Some(home), true),
            &header_env,
        )
        .expect_err("a local stdio registration sends no headers");
        let message = format!("{error:#}");
        assert!(message.contains("--header-env"), "{message}");
        assert!(message.contains("--local"), "{message}");
    }

    #[test]
    fn claude_host_cli_display_shows_the_reference_not_a_secret() {
        let entry = Entry::http("https://example.test/mcp", None);
        let header_env =
            parse_header_env(&["x-upstream-key=MN_UPSTREAM_TEST_KEY".to_string()]).unwrap();
        let status =
            add_with_host_cli_named(Path::new("claude"), "memnoth", &entry, &header_env, true);
        assert!(
            status
                .detail
                .contains("--header \"x-upstream-key: ${MN_UPSTREAM_TEST_KEY}\""),
            "the dry-run display must show the reference: {}",
            status.detail
        );
        assert!(
            !status.detail.contains("canary"),
            "no secret value may be displayed: {}",
            status.detail
        );
    }

    #[test]
    fn probe_headers_resolve_references_and_keep_literals() {
        unsafe { std::env::set_var("MN_PROBE_TEST_KEY", "probe-value") };
        let mut headers = BTreeMap::new();
        headers.insert("x-a".to_string(), "${env:MN_PROBE_TEST_KEY}".to_string());
        headers.insert("x-b".to_string(), "{env:MN_PROBE_TEST_KEY}".to_string());
        headers.insert("x-c".to_string(), "${MN_PROBE_TEST_KEY}".to_string());
        headers.insert(
            "x-d".to_string(),
            "${MN_PROBE_TEST_KEY:-fallback}".to_string(),
        );
        headers.insert("x-e".to_string(), "plain".to_string());
        headers.insert("x-f".to_string(), "${env:MN_PROBE_MISSING_X7}".to_string());
        let resolved = resolve_probe_headers(&headers);
        unsafe { std::env::remove_var("MN_PROBE_TEST_KEY") };
        assert_eq!(resolved["x-a"], "probe-value");
        assert_eq!(resolved["x-b"], "probe-value");
        assert_eq!(resolved["x-c"], "probe-value");
        assert_eq!(resolved["x-d"], "probe-value");
        assert_eq!(resolved["x-e"], "plain");
        assert_eq!(
            resolved["x-f"], "${env:MN_PROBE_MISSING_X7}",
            "an unset variable leaves the reference for the probe to fail on"
        );
    }

    #[test]
    fn codex_probe_headers_come_from_the_by_name_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[mcp_servers.memnoth]\nurl = \"https://example.test/mcp\"\nenv_http_headers = { \"x-upstream-key\" = \"MN_CODEX_PROBE_TEST_KEY\" }\n",
        )
        .unwrap();
        // A distinct name keeps this test independent of other env-var tests
        // that run in parallel in the same process.
        unsafe { std::env::set_var("MN_CODEX_PROBE_TEST_KEY", "probe-value") };
        let values = codex_env_http_header_values(&path);
        unsafe { std::env::remove_var("MN_CODEX_PROBE_TEST_KEY") };
        assert_eq!(values["x-upstream-key"], "probe-value");
    }

    /// A machine that already holds a `memnoth` entry cannot add it again:
    /// Claude Code exits 1 with "already exists" and has no `--force`. The user
    /// scope entry is removed and the add retried, so a second `mn setup`
    /// succeeds instead of reporting every configured host as unconfigured.
    #[test]
    fn a_taken_name_is_removed_and_the_add_retried() {
        let dir = tempfile::tempdir().expect("tempdir");
        let log = dir.path().join("calls.txt");
        let marker = dir.path().join("has-memnoth");
        std::fs::write(&marker, "seeded\n").expect("seed the taken name");
        let binary = stateful_host_cli(dir.path(), &log, &marker);
        let args = [
            "mcp".to_string(),
            "add".to_string(),
            clients::SERVER_NAME.to_string(),
            "--scope".to_string(),
            "user".to_string(),
        ];

        let (output, replaced) =
            host_cli_add(&binary, clients::SERVER_NAME, &args).expect("run the host cli");
        assert!(output.status.success(), "{output:?}");
        assert!(replaced, "a retried add must report the replacement");

        let calls = std::fs::read_to_string(&log).expect("the fake cli must log its calls");
        let removed = calls
            .find("mcp remove memnoth")
            .unwrap_or_else(|| panic!("no remove between the two adds: {calls:?}"));
        let readded = calls
            .rfind("mcp add memnoth")
            .unwrap_or_else(|| panic!("the add was never retried: {calls:?}"));
        assert!(removed < readded, "{calls:?}");
        assert!(
            name_is_taken(&marker),
            "the retried add must leave the name registered: {calls:?}"
        );
    }

    /// The seeded marker says "already registered"; an empty or missing one says
    /// "not registered". Windows deletes the file, POSIX truncates it.
    fn name_is_taken(marker: &std::path::Path) -> bool {
        std::fs::read_to_string(marker)
            .map(|text| !text.trim().is_empty())
            .unwrap_or(false)
    }

    #[cfg(windows)]
    fn stateful_host_cli(
        dir: &std::path::Path,
        log: &std::path::Path,
        marker: &std::path::Path,
    ) -> std::path::PathBuf {
        let script = dir.join("claude.cmd");
        // Only cmd builtins, so the script works off any PATH.
        let body = format!(
            "@echo off\r\n\
             echo %*>>\"{}\"\r\n\
             if \"%1 %2 %3\"==\"mcp remove memnoth\" goto remove\r\n\
             if exist \"{}\" (\r\n\
             \x20 echo MCP server memnoth already exists in user config 1>&2\r\n\
             \x20 exit /b 1\r\n\
             )\r\n\
             >\"{}\" echo seeded\r\n\
             exit /b 0\r\n\
             :remove\r\n\
             if exist \"{}\" del \"{}\"\r\n\
             exit /b 0\r\n",
            log.display(),
            marker.display(),
            marker.display(),
            marker.display(),
            marker.display()
        );
        std::fs::write(&script, body).expect("write the fake claude");
        script
    }

    #[cfg(not(windows))]
    fn stateful_host_cli(
        dir: &std::path::Path,
        log: &std::path::Path,
        marker: &std::path::Path,
    ) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("claude");
        // Only shell builtins, so the script works off any PATH.
        let body = format!(
            "#!/bin/sh\n\
             echo \"$*\" >> \"{log}\"\n\
             case \"$*\" in\n\
             \x20 *\"mcp remove\"*) : > \"{marker}\"; exit 0 ;;\n\
             esac\n\
             if [ -s \"{marker}\" ]; then\n\
             \x20 echo \"MCP server memnoth already exists in user config\" >&2\n\
             \x20 exit 1\n\
             fi\n\
             echo seeded > \"{marker}\"\n\
             exit 0\n",
            log = log.display(),
            marker = marker.display()
        );
        std::fs::write(&script, body).expect("write the fake claude");
        let mut permissions = std::fs::metadata(&script)
            .expect("script metadata")
            .permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&script, permissions).expect("make the fake claude executable");
        script
    }
}

#[cfg(test)]
mod receipt_text_tests {
    use super::cap_text;

    #[test]
    fn receipt_text_is_bounded_and_utf8_safe() {
        let long = "read-only refusal — ".repeat(80);
        let capped = cap_text(&long, 64);
        assert!(capped.len() <= 64, "{} bytes", capped.len());
        assert!(capped.ends_with('…'));
        assert!(std::str::from_utf8(capped.as_bytes()).is_ok());
        assert_eq!(cap_text("  short  rule ", 64), "short rule");
        assert_eq!(
            cap_text("   ", 64),
            "server refused the mutating probe under read-only policy"
        );
    }
}

#[cfg(test)]
mod receipt_upload_tests {
    use super::*;

    fn report() -> TestReport {
        TestReport {
            tools_list_ok: true,
            tool_count: 1,
            tools: vec!["mem_search".into()],
            server_name: "memnoth-mcp".into(),
            server_version: "0.3.0".into(),
            protocol_version: "2025-06-18".into(),
            call_ok: true,
            tool_called: "mem_search".into(),
            call_result: json!({ "text": "ok" }),
            url: "stdio://memnoth-mcp".into(),
            server: "local stdio · memnoth-mcp".into(),
            profile: "memory".into(),
            expected_denial: None,
        }
    }

    #[test]
    fn failed_probe_stays_failed_without_mislabeling_the_handshake_or_leaking_error() {
        let mut source = report();
        source.call_ok = false;
        source.call_result = json!({ "error": "secret server detail" });
        source.expected_denial = Some(DenialReport {
            tool: "mem_add_fact".into(),
            denied: false,
            reason: "read-only policy did not refuse the mutating probe".into(),
        });
        let receipt = build_receipt_upload(
            &source,
            "memnoth-cli",
            Some("project-a".into()),
            "machine-a",
            "2026-12-20T12:00:00Z".into(),
        );
        assert_eq!(receipt.handshake.status, "verified");
        let handshake = &receipt.handshake.detail;
        assert!(
            handshake.contains("probe call to mem_search failed"),
            "{handshake}"
        );
        assert!(handshake.contains("did NOT hold"), "{handshake}");
        let read = receipt
            .safe_retrieval
            .expect("failed probe is still evidence");
        assert_eq!(read.tool, "mem_search");
        assert!(!read.ok);
        assert!(!read.summary.contains("secret"));
        assert!(read.summary.contains("stayed on this machine"));
        let denial = receipt.expected_denial.expect("denial verdict travels");
        assert_eq!(denial.tool, "mem_add_fact");
        assert!(!denial.denied);
        assert!(receipt.last_seen_at.is_none());
        assert_eq!(receipt.harness, "memnoth-cli");
        assert_eq!(receipt.project.as_deref(), Some("project-a"));
        assert_eq!(
            receipt.id,
            receipt_id("memnoth-cli", "memory", Some("project-a"), "machine-a")
        );
    }

    #[test]
    fn failed_handshake_is_failed_and_omits_unattempted_probes() {
        let mut source = report();
        source.tools_list_ok = false;
        source.tools.clear();
        source.tool_count = 0;
        source.tool_called.clear();
        source.call_ok = false;
        source.call_result = json!({ "error": "cannot start server" });
        source.expected_denial = None;
        let receipt = build_receipt_upload(&source, "memnoth-cli", None, "machine-a", "now".into());
        assert_eq!(receipt.handshake.status, "failed");
        assert!(receipt.handshake.detail.contains("did not complete"));
        assert!(receipt.safe_retrieval.is_none());
        assert!(receipt.expected_denial.is_none());
        assert!(receipt.discovered_tools.is_empty());
        assert!(receipt.project.is_none());
        assert!(receipt.id.starts_with("memnoth-cli:memory:org:"));
    }

    #[test]
    fn connect_code_accepts_raw_codes_and_deep_links() {
        assert_eq!(parse_connect_code("abc123").unwrap(), "ABC123");
        assert_eq!(parse_connect_code("  ab-12  ").unwrap(), "AB-12");
        assert_eq!(
            parse_connect_code("memnoth://connect?code=abc123").unwrap(),
            "ABC123"
        );
        assert_eq!(
            parse_connect_code("memnoth://connect?source=web&code=ab%2D12#top").unwrap(),
            "AB-12"
        );
        assert!(parse_connect_code("").is_err());
        assert!(parse_connect_code("   ").is_err());
        assert!(parse_connect_code("memnoth://connect?foo=bar").is_err());
        assert!(parse_connect_code("bad code").is_err());
    }

    #[test]
    fn companion_log_is_bounded_and_keeps_the_latest_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp").join("companion.log");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![b'x'; COMPANION_LOG_LIMIT_BYTES as usize + 10]).unwrap();
        append_companion_log(&path, "network error\nsecond line").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("network error second line"));
        assert_eq!(text.lines().count(), 1);
        assert!(
            std::fs::metadata(&path).unwrap().len() < COMPANION_LOG_LIMIT_BYTES,
            "the oversized log must be truncated before appending"
        );
        append_companion_log(&path, "next error").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2);
    }

    #[test]
    fn companion_pid_identity_only_matches_this_cli() {
        assert!(pid_image_is_companion("memnoth.exe"));
        assert!(pid_image_is_companion("mn.exe"));
        assert!(pid_image_is_companion(r"C:\Program Files\memnoth\mn.exe"));
        assert!(pid_image_is_companion("/usr/local/bin/memnoth"));
        assert!(!pid_image_is_companion("memnoth-mcp.exe"));
        assert!(!pid_image_is_companion("notepad.exe"));
        assert!(!pid_image_is_companion("memnoth-helper"));
    }

    #[test]
    fn stop_companion_never_signals_a_foreign_recorded_pid() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let ctx = AppContext {
            root: dir.path().to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".to_string(),
            graph_path: home.join("graph.db"),
            sessions_dir: home.join("sessions"),
            config_path: home.join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        };
        let path = companion_pid_path(&ctx);
        record_pid(&path, std::process::id()).unwrap();
        // The test process is not `memnoth`/`mn`, so its reused PID must be
        // rejected and the stale record removed without killing the process.
        assert!(!stop_companion(&ctx).unwrap());
        assert!(!path.exists(), "stale companion PID record removed");
        assert_eq!(
            companion_pid_path(&ctx),
            home.join("mcp").join("companion.pid")
        );
    }
}
