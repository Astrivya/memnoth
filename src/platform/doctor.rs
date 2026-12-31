//! `memnoth doctor`: what is wired, and what is not.
//!
//! The failure this exists for is the quiet one. An agent registers a client
//! against a binary that has since moved, indexes the parent of the repository
//! instead of its root, or points at a vault that was never created — and every
//! answer still looks fluent. So doctor prints paths rather than names, and says
//! which half is missing before printing anything that could be mistaken for an
//! answer.
//!
//! It reads; it never initialises. A diagnostic that creates the vault it is
//! diagnosing answers the next question wrong.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::{Value, json};

use super::binaries;
use crate::cli::DoctorArgs;
use crate::completion;
use crate::context::AppContext;
use crate::kg;
use crate::mcp::clients::{self, ClientKind, Entry};
use crate::output::{ExitCode, Outcome, human_bytes};
use crate::vault;
use memnoth_auth;
use memnoth_context::Scope;
/// `memnoth doctor`.
pub fn report(ctx: &AppContext) -> Result<Outcome> {
    let vault = vault_section(ctx);
    let graph = graph_section(ctx);
    let mcp = mcp_section(ctx);
    let provider = provider_section(ctx);
    let profiles = profile_section();
    let instructions = instruction_section(ctx);
    let sandbox = sandbox_section(ctx);
    let rows = checks(ctx)?;
    let state_alias = crate::context::aliased_path(&ctx.home);

    let mut text = String::new();
    text.push_str(&format!(
        "memnoth {} · {} · {}\n\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    text.push_str(&format!("workspace   {}\n", ctx.root.display()));
    text.push_str(&format!("state       {}\n", ctx.home.display()));
    if let Some(real) = &state_alias {
        text.push_str(&format!(
            "real state  {} (through a shortcut/junction)\n",
            real.display()
        ));
    }
    text.push_str(&format!("config      {}\n", ctx.config_path.display()));
    text.push_str(&format!("binary      {}\n\n", ctx.exe_path.display()));

    for section in [
        &vault,
        &graph,
        &provider,
        &mcp,
        &profiles,
        &instructions,
        &sandbox,
    ] {
        text.push_str(section.text.trim_end());
        text.push_str("\n\n");
    }
    text.push_str(&checks_text(&rows));
    text.push_str(&checks_summary(&rows));
    text.push('\n');

    let next = next_step(&vault, &graph, &provider, &mcp);
    // One suggested command, not a menu. Doctor is the `git status` of the
    // CLI: a status that lists four possible first moves has made no decision
    // for the reader. The per-check `next_step` fields in JSON carry the rest
    // for a machine that wants the full set.
    if let Some(first) = next.first() {
        text.push_str("next\n");
        text.push_str(&format!("  {first}\n"));
    }

    let mut data = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "workspace": ctx.root.display().to_string(),
        "state": ctx.home.display().to_string(),
        "state_real": state_alias.as_ref().map(|path| path.display().to_string()),
        "state_aliased": state_alias.is_some(),
        "config": ctx.config_path.display().to_string(),
        "binary": ctx.exe_path.display().to_string(),
        "vault": vault.data,
        "graph": graph.data,
        "provider": provider.data,
        "mcp": mcp.data,
        "profiles": profiles.data,
        "instructions": instructions.data,
        "sandbox": sandbox.data,
        "checks": checks_json(&rows),
    });
    // Additive, and only present when something is actually missing. A bare
    // "missing" is a dead end; the command is the way out of it.
    if let Some(first) = next.first() {
        data["next_step"] = json!(first);
    }

    let mut outcome = Outcome::new("doctor", text, data);
    outcome.exit_code = doctor_exit_code(&rows);
    Ok(outcome)
}
/// `memnoth doctor` with optional `--fix` or `--bundle`.
pub fn run(ctx: &AppContext, args: &DoctorArgs) -> Result<Outcome> {
    if let Some(path) = &args.bundle {
        bundle(ctx, path, ctx.json)
    } else if args.fix {
        fix(ctx, args)
    } else {
        report(ctx)
    }
}

/// `doctor --bundle <path>` — the support artifact that cannot leak the workspace.
///
/// A support bundle is read by someone outside the machine, so it is built from
/// an allow-list rather than by redacting a report: counts, versions and the
/// namespace label go in; paths, environment values, prompts, session rows and
/// vault content never get read at all. Redaction that starts from everything
/// is a filter with a hole; this starts from nothing.
pub fn bundle(ctx: &AppContext, out: &str, as_json: bool) -> Result<Outcome> {
    let document = bundle_document(ctx)?;
    let body = format!("{}\n", serde_json::to_string_pretty(&document)?);
    if let Some(parent) = std::path::Path::new(out).parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    std::fs::write(out, &body).with_context(|| format!("write support bundle {out}"))?;
    let data = json!({
        "schema": "mn-support/1",
        "path": out,
        "bytes": body.len(),
        "redacted": true,
    });
    let text = if as_json {
        serde_json::to_string_pretty(&data)?
    } else {
        format!(
            "Wrote redacted support bundle to {out} ({} bytes)\n\
             Included: versions, platform, workspace label, store sizes, audit counts, profile, MCP call counts.\n\
             Excluded: absolute paths, credentials, prompts, session rows and vault content.",
            body.len()
        )
    };
    Ok(Outcome::new("doctor.bundle", text, data))
}

/// The bundle's content, built only from values that are safe to share.
fn bundle_document(ctx: &AppContext) -> Result<Value> {
    let audit_path = ctx.audit_path();
    let audit = if audit_path.is_file() {
        memnoth_engine::verify_log(&audit_path)?
    } else {
        memnoth_engine::AuditVerification {
            events: 0,
            ok: true,
            first_bad_seq: None,
            reason: None,
        }
    };
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mcp = crate::stats::read_mcp(&ctx.home, now_ms);
    let generated_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    Ok(json!({
        "schema": "mn-support/1",
        "generated_at_ms": generated_at_ms,
        "version": env!("CARGO_PKG_VERSION"),
        "platform": {
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        },
        "redaction": {
            "paths": "absolute paths replaced by labels",
            "secrets": "no environment or config value is read",
            "content": "no prompts, session rows, file contents or vault rows",
        },
        // The directory name is the one human label that helps a maintainer
        // recognise the report; the absolute path is where identity leaks.
        "workspace": {
            "label": ctx
                .root
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("<root>"),
            "root": "<workspace>",
        },
        "state": {
            "home": "<state>",
            "config_exists": ctx.config_path.is_file(),
        },
        "vault": {
            "namespace": ctx.namespace,
            "exists": ctx.vault_path.is_file(),
            "bytes": file_len(&ctx.vault_path),
        },
        "graph": {
            "exists": ctx.graph_path.is_file(),
            "bytes": file_len(&ctx.graph_path),
        },
        "audit": {
            "path": "<state>/audit/<namespace>.jsonl",
            "exists": audit_path.is_file(),
            "events": audit.events,
            "ok": audit.ok,
        },
        // Counts and distinct names, never tool arguments, callers or paths.
        "mcp": {
            "recorded": crate::stats::activity_path(&ctx.home).is_file(),
            "calls": mcp.calls,
            "errors": mcp.errors,
            "distinct_tools": mcp.top_tools.len(),
            "distinct_callers": mcp.top_clients.len(),
        },
        "profile": ctx.profile(),
    }))
}

fn file_len(path: &std::path::Path) -> Option<u64> {
    std::fs::metadata(path).ok().map(|meta| meta.len())
}
/// One diagnostic check, in the shape `doctor --fix` needs: a state, and whether
/// a fix exists for it.
///
/// `Ok` is a fact, not a pass mark: it says the thing was observed. `Warn` is
/// something the tool can live without, `Fail` something it cannot answer past.
/// Both carry `fixable`, because "broken" and "broken and unfixable here" need
/// different next steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Ok,
    Warn,
    Fail,
}

impl CheckState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

/// One line of diagnosis, and whether `--fix` can act on it.
#[derive(Debug, Clone)]
pub struct Check {
    pub name: &'static str,
    pub state: CheckState,
    pub fixable: bool,
    pub detail: String,
}

fn observed(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        state: CheckState::Ok,
        fixable: false,
        detail: detail.into(),
    }
}

fn warn(name: &'static str, detail: impl Into<String>, fixable: bool) -> Check {
    Check {
        name,
        state: CheckState::Warn,
        fixable,
        detail: detail.into(),
    }
}

fn failed(name: &'static str, detail: impl Into<String>) -> Check {
    Check {
        name,
        state: CheckState::Fail,
        fixable: false,
        detail: detail.into(),
    }
}

/// Every check, without applying anything.
///
/// The `auth` row is part of every run, `--fix` or not: its probe is the
/// read-only `signed_in_readonly`, which creates nothing, so a plain
/// `mn doctor` can name the sign-in remedy instead of leaving the one row
/// that needs an account out of the report entirely.
fn checks(ctx: &AppContext) -> Result<Vec<Check>> {
    let mut rows = Vec::new();

    rows.push(if ctx.home.is_dir() {
        let detail = state_detail(&ctx.home);
        observed("state", detail)
    } else {
        warn("state", format!("{} missing", ctx.home.display()), true)
    });

    rows.push(if ctx.config_path.is_file() {
        observed("config", ctx.config_path.display().to_string())
    } else {
        warn(
            "config",
            "no config file; built-in defaults are in use".to_string(),
            true,
        )
    });

    rows.push(vault_check(ctx));
    rows.push(graph_check(ctx));

    let shell = completion::detect_shell();
    rows.push(path_check(ctx, shell));
    rows.push(binaries_check(ctx));
    rows.push(completions_check(shell)?);

    rows.push(mcp_config_check(ctx)?);
    rows.push(call_receipts_check(ctx));
    rows.push(keyring_check(ctx));
    rows.push(stale_lock_files_check(ctx));
    rows.push(telemetry_check(ctx));
    rows.push(trust_check(ctx));

    // Use the read-only probe: the real auth_status opens a credential
    // store that creates ~/.memnoth, which would make a `--dry-run` flip
    // the very "state" check it is comparing.
    rows.push(if crate::auth::signed_in_readonly() {
        observed("auth", "signed in".to_string())
    } else {
        warn(
            "auth",
            "not signed in — run `mn auth login` (never run automatically by --fix)".to_string(),
            false,
        )
    });

    Ok(rows)
}

/// The vault row, from the same open the vault section performs, so the two
/// cannot disagree: a vault file that exists but cannot be opened — an
/// audit chain that refuses to resume, say — is `Fail`, where a bare
/// existence test reported `Ok "initialised"` beside a section printing
/// `unreadable`.
fn vault_check(ctx: &AppContext) -> Check {
    if !ctx.vault_path.is_file() {
        return warn(
            "vault",
            format!("{} missing", ctx.vault_path.display()),
            true,
        );
    }
    match ctx.open_vault() {
        Ok(engine) => match engine.stats() {
            Ok(_) => observed("vault", "initialised".to_string()),
            Err(error) => failed("vault", format!("unreadable {error:#}")),
        },
        Err(error) => failed("vault", format!("unreadable {error:#}")),
    }
}

fn graph_check(ctx: &AppContext) -> Check {
    match crate::kg::status(ctx) {
        Ok(status) => graph_check_for(&status),
        Err(error) => failed("graph", format!("{error:#}")),
    }
}

/// The graph row for a status the graph section already printed, so the
/// section's own bad news downgrades the row: stale files, a capped stale
/// sweep, or a graph built from another root is `Warn`, never the `Ok` an
/// indexed-only test reported beside them.
fn graph_check_for(status: &kg::IndexStatus) -> Check {
    if !status.indexed {
        return warn("graph", "not indexed", true);
    }
    let mut detail = format!("{} files · {} symbols", status.files, status.symbols);
    let mut downgraded = false;
    if status.wrong_root {
        downgraded = true;
        detail.push_str(&format!(
            "; root mismatch — graph built from {}, not {}",
            status.root, status.workspace
        ));
    }
    if status.stale_files > 0 {
        downgraded = true;
        detail.push_str(&format!("; {} stale file(s)", status.stale_files));
    }
    if status.truncated {
        downgraded = true;
        detail.push_str("; checked capped — the stale count is a lower bound");
    }
    if downgraded {
        warn("graph", detail, true)
    } else {
        observed("graph", detail)
    }
}

/// Process exit for a doctor report, mirroring `mn mcp doctor` (whose
/// `commands` handler maps a not-ok report to `ExitCode::Unexpected`): any
/// `Fail` row exits 1. Warns are facts a fresh install legitimately
/// carries — no vault yet, telemetry on by default — so a warn-only report
/// still exits 0 and says how many of each it found.
fn doctor_exit_code(rows: &[Check]) -> u8 {
    if rows.iter().any(|check| check.state == CheckState::Fail) {
        ExitCode::Unexpected as u8
    } else {
        ExitCode::Ok as u8
    }
}

fn checks_summary(rows: &[Check]) -> String {
    let fails = rows
        .iter()
        .filter(|check| check.state == CheckState::Fail)
        .count();
    let warns = rows
        .iter()
        .filter(|check| check.state == CheckState::Warn)
        .count();
    format!("summary   {fails} fail · {warns} warn\n")
}

/// Suffix for a remedy that names a verb `mn --help` hides.
///
/// The verb still parses and still works; the note only says it will not be
/// found by reading the short help, so nobody has to guess whether they
/// mistyped it.
const HIDDEN_VERB_NOTE: &str = " (hidden verb — `mn help --all` lists it)";

/// Whether this folder is trusted, named as a state rather than a problem.
///
/// The first launch in an untrusted folder asks before it reads anything, so
/// the answer here is what the next launch will do. `--trust-folder` is the
/// one-run escape and is deliberately not written by `--fix`.
fn trust_check(ctx: &AppContext) -> Check {
    if crate::trust::is_trusted(&ctx.root) {
        observed("trust", "this folder is trusted".to_string())
    } else {
        warn(
            "trust",
            format!(
                "not trusted — the next launch in this folder asks; `mn trust list`{HIDDEN_VERB_NOTE} shows the store, `--trust-folder` allows one run"
            ),
            false,
        )
    }
}

/// Telemetry state, with the local off switch named in the same line.
///
/// A fresh install now reports (telemetry is on during the beta), so the check
/// is a warning: `doctor` names the switch that stops it instead of asking for
/// trust it cannot grant.
fn telemetry_check(ctx: &AppContext) -> Check {
    if ctx.config.telemetry_enabled() {
        warn(
            "telemetry",
            "on — set `privacy.telemetry_enabled = false` in config.toml to stop it".to_string(),
            false,
        )
    } else {
        observed("telemetry", "off — nothing leaves this machine".to_string())
    }
}

/// Whether MCP client configs hold a `memnoth` entry, and whether one can be
/// written.
///
/// A client whose config file does not exist is not fixable here:
/// `mn mcp add --local --clients <names>` creates it. A client whose config
/// exists but has no entry is fixable.
fn mcp_config_check(ctx: &AppContext) -> Result<Check> {
    let home = match clients::home_dir() {
        Some(home) => home,
        None => {
            return Ok(warn(
                "mcp_config",
                "no home directory; cannot check MCP client configs".to_string(),
                false,
            ));
        }
    };

    let mut missing = Vec::new();
    let mut unregistered = Vec::new();
    let mut parse_errors = Vec::new();
    let mut stale = Vec::new();

    for kind in ClientKind::ALL {
        let (status, registration) =
            clients::status_with_registration(kind, &home, Some(&ctx.root), &ctx.mcp_url());
        if !status.present {
            missing.push(kind.name().to_string());
        } else if !status.registered {
            unregistered.push(kind.name().to_string());
        }
        if let Some(registration) = registration
            && status.registered
            && registration.transport == clients::Transport::Stdio
            && (!registration.command_exists || registration.vault_exists == Some(false))
        {
            stale.push(kind.name().to_string());
        }
        if !status.ok && status.detail.contains("cannot parse") {
            parse_errors.push(kind.name().to_string());
        }
    }

    if parse_errors.is_empty() && stale.is_empty() && unregistered.is_empty() && missing.is_empty()
    {
        return Ok(observed("mcp_config", "MCP clients registered".to_string()));
    }

    let mut detail = String::new();
    let mut push_bucket = |label: &str, names: &[String]| {
        if names.is_empty() {
            return;
        }
        if !detail.is_empty() {
            detail.push_str("; ");
        }
        detail.push_str(&format!("{label}: {}", names.join(", ")));
    };
    push_bucket("not registered", &unregistered);
    push_bucket("no config", &missing);
    push_bucket("unparseable", &parse_errors);
    push_bucket("stale registration", &stale);

    Ok(warn("mcp_config", detail, !unregistered.is_empty()))
}

/// Whether the credential store can be opened and its files have sane
/// permissions. The keyring is never written to by --fix; only file-store
/// permissions are corrected.
fn keyring_check(_ctx: &AppContext) -> Check {
    // Read-only: constructing the credential store calls ensure_config_dir(),
    // which creates ~/.memnoth via create_dir_all. A diagnostic must not create
    // state — otherwise `doctor --fix --dry-run` flips its own "state" check
    // between before and after. Inspect the credential file with metadata only.
    let (exists, permissions_ok) = crate::auth::credential_file_state();
    if !exists {
        return observed(
            "keyring",
            "keyring first, 0600 file fallback (no file store yet)".to_string(),
        );
    }
    if permissions_ok {
        observed(
            "keyring",
            "keyring first, 0600 file fallback (file store present)".to_string(),
        )
    } else {
        warn(
            "keyring",
            "0600 file fallback has permissions that are too open".to_string(),
            true,
        )
    }
}

/// Stale lock files left behind by a crashed indexer or server.
///
/// SQLite `-wal`/`-shm` files beside a missing database, and orphaned lock
/// files in the state directory, are removed by --fix.
fn stale_lock_files_check(ctx: &AppContext) -> Check {
    let mut stale: Vec<PathBuf> = Vec::new();

    // SQLite sidecar files whose primary database is gone.
    for db in [&ctx.graph_path, &ctx.coord_path()] {
        for sidecar in [db.with_extension("db-wal"), db.with_extension("db-shm")] {
            if sidecar.is_file() && !db.is_file() {
                stale.push(sidecar);
            }
        }
    }

    // Orphaned lock files in the state directory.
    if let Ok(entries) = std::fs::read_dir(&ctx.home) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path.extension().is_some_and(|ext| ext == "lock")
                && !path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .contains("coord")
            {
                stale.push(path);
            }
        }
    }

    if stale.is_empty() {
        return observed("lock_files", "no stale lock files".to_string());
    }

    let detail = stale
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    warn("lock_files", format!("stale lock file(s): {detail}"), true)
}

/// Environment variable naming the call-receipt file explicitly; mirrors
/// `call_receipt::RECEIPT_PATH_ENV` in the server crate.
const CALL_RECEIPT_PATH_ENV: &str = "MEMNOTH_MCP_CALL_RECEIPT_PATH";
/// The only call-receipt schema this build reads; mirrors `call_receipt::SCHEMA`.
const CALL_RECEIPT_SCHEMA: &str = "mn-call/1";
/// Hash of the empty predecessor; mirrors `call_receipt::GENESIS_HASH`.
const CALL_RECEIPT_GENESIS_HASH: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

/// Pure status of the receipt chain at a path, apart from doctor's row shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiptChainStatus {
    Missing,
    Verified { count: usize },
    Broken { detail: String },
}

impl ReceiptChainStatus {
    /// Doctor severity for this status: a missing log is a fresh-install
    /// fact (`Warn`), a verified chain is `Ok`, and a broken chain is
    /// `Fail`, which gates the doctor exit code.
    pub fn doctor_severity(&self) -> CheckState {
        match self {
            Self::Missing => CheckState::Warn,
            Self::Verified { .. } => CheckState::Ok,
            Self::Broken { .. } => CheckState::Fail,
        }
    }
}

/// The receipt-chain status at `path`: `Missing` when no file is there,
/// `Verified` with the receipt count when the chain verifies, otherwise
/// `Broken` with the verifier's detail for the first bad receipt.
pub fn receipt_chain_status(path: &Path) -> ReceiptChainStatus {
    if !path.is_file() {
        return ReceiptChainStatus::Missing;
    }
    match verify_call_receipt_log(path) {
        Ok(count) => ReceiptChainStatus::Verified { count },
        Err(detail) => ReceiptChainStatus::Broken { detail },
    }
}

/// The MCP call-receipt chain, verified before its head is trusted.
///
/// The root crate does not depend on the server crate, so its public
/// `call_receipt::path_for_vault` / `verify_path` helpers are not reachable
/// from here; the path rule and the checks below mirror `call_receipt.rs`
/// (the env override when set and non-blank, else
/// `<vault parent>/receipts/mcp-call-receipts.jsonl`) so the two cannot
/// silently disagree about which file is the chain. A missing log is
/// `Warn`, not `Fail`: no call recorded yet is a fact about a fresh
/// install, and absence must not be upgraded to a broken chain — the
/// server's own verifier likewise refuses to call a missing log verified.
fn call_receipts_check(ctx: &AppContext) -> Check {
    match call_receipt_path(&ctx.vault_path) {
        Some(path) => call_receipts_check_at(&path),
        None => warn("call receipts", "no call receipts yet".to_string(), false),
    }
}

fn call_receipts_check_at(path: &Path) -> Check {
    let status = receipt_chain_status(path);
    let detail = match &status {
        ReceiptChainStatus::Missing => "no call receipts yet".to_string(),
        ReceiptChainStatus::Verified { count } => {
            format!("{count} receipt(s) verified · {}", path.display())
        }
        ReceiptChainStatus::Broken { detail } => {
            format!("chain broken at {}: {detail}", path.display())
        }
    };
    Check {
        name: "call receipts",
        state: status.doctor_severity(),
        fixable: false,
        detail,
    }
}

fn call_receipt_path(vault: &std::path::Path) -> Option<PathBuf> {
    call_receipt_path_for(vault, std::env::var(CALL_RECEIPT_PATH_ENV).ok())
}

/// The receipt file for `vault`: the env override when set and non-blank,
/// else `<vault parent>/receipts/mcp-call-receipts.jsonl`. Taken as a
/// value rather than read from the environment here so tests can pin the
/// rule without mutating process-global state.
fn call_receipt_path_for(vault: &std::path::Path, env_value: Option<String>) -> Option<PathBuf> {
    if let Some(explicit) = env_value {
        let explicit = explicit.trim();
        if !explicit.is_empty() {
            return Some(PathBuf::from(explicit));
        }
    }
    vault
        .parent()
        .map(|parent| parent.join("receipts").join("mcp-call-receipts.jsonl"))
}

/// Verify the chain at `path`, mirroring `call_receipt::verify_receipts`:
/// schema, the exact `origin_seq` sequence from 1, predecessor links, and
/// every `receipt_hash` recomputed over the canonical body with that
/// field removed. Returns the receipt count, or the first bad receipt's
/// detail, naming its `origin_seq` where one is stored.
fn verify_call_receipt_log(path: &std::path::Path) -> std::result::Result<usize, String> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        format!(
            "call receipt log {} cannot be read: {error}",
            path.display()
        )
    })?;
    let mut expected_seq: u64 = 1;
    let mut expected_prev = CALL_RECEIPT_GENESIS_HASH.to_string();
    let mut count = 0usize;
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut receipt: Value = serde_json::from_str(line).map_err(|_| {
            format!(
                "line {} of {} is not a call receipt",
                index + 1,
                path.display()
            )
        })?;
        let Some(origin_seq) = receipt.get("origin_seq").and_then(Value::as_u64) else {
            return Err(format!(
                "line {} of {} is not a call receipt",
                index + 1,
                path.display()
            ));
        };
        let schema = receipt.get("schema").and_then(Value::as_str).unwrap_or("");
        if schema != CALL_RECEIPT_SCHEMA {
            return Err(format!(
                "unsupported call receipt schema {schema:?} at origin_seq {origin_seq}: \
                 this build reads {CALL_RECEIPT_SCHEMA}"
            ));
        }
        if origin_seq != expected_seq {
            return Err(format!(
                "chain break at origin_seq {origin_seq}: expected origin_seq {expected_seq}"
            ));
        }
        let prev_hash = receipt
            .get("prev_hash")
            .and_then(Value::as_str)
            .unwrap_or("");
        if prev_hash != expected_prev {
            return Err(format!(
                "chain break at origin_seq {origin_seq}: prev_hash is {prev_hash} but \
                 the predecessor's receipt_hash is {expected_prev}"
            ));
        }
        let stored_hash = receipt
            .get("receipt_hash")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let tool_name = receipt
            .get("tool_name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if let Some(object) = receipt.as_object_mut() {
            object.remove("receipt_hash");
        }
        let computed = call_receipt_hash(&receipt);
        if computed != stored_hash {
            return Err(format!(
                "receipt_hash mismatch at origin_seq {origin_seq} ({tool_name}): \
                 recomputed {computed} from the stored fields, found {stored_hash}"
            ));
        }
        expected_prev.clone_from(&stored_hash);
        expected_seq += 1;
        count += 1;
    }
    Ok(count)
}

/// `sha256:<hex>` over the canonical JSON text of `value`: keys sorted
/// recursively, so key order in the stored line never changes the hash.
fn call_receipt_hash(value: &Value) -> String {
    use sha2::Digest;
    let canonical = canonical_call_receipt_value(value);
    let text = serde_json::to_string(&canonical).unwrap_or_default();
    let digest = sha2::Sha256::digest(text.as_bytes());
    let mut out = String::with_capacity(7 + digest.len() * 2);
    out.push_str("sha256:");
    for byte in digest.iter() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn canonical_call_receipt_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = serde_json::Map::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                sorted.insert(key.clone(), canonical_call_receipt_value(&map[key]));
            }
            Value::Object(sorted)
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(canonical_call_receipt_value).collect())
        }
        other => other.clone(),
    }
}

fn state_detail(home: &Path) -> String {
    match crate::context::aliased_path(home) {
        Some(real) => format!(
            "{} -> {} (through a shortcut/junction)",
            home.display(),
            real.display()
        ),
        None => home.display().to_string(),
    }
}

/// Which `mn`/`memnoth` copy a shell would actually run.
///
/// The running binary can be correct while `PATH` still resolves another
/// install (the npm shim often sits before the installer directory). Doctor
/// names the winner, lists every copy and their versions, and never deletes a
/// binary: which package manager owns which copy is the person's choice.
fn binaries_check(ctx: &AppContext) -> Check {
    let found = binaries::discover_cli_binaries(Some(&ctx.exe_path));
    if found.is_empty() {
        return warn(
            "binaries",
            format!(
                "no `mn` or `memnoth` command found on PATH (running {})",
                ctx.exe_path.display()
            ),
            false,
        );
    }
    let mut groups: std::collections::BTreeMap<PathBuf, Vec<String>> =
        std::collections::BTreeMap::new();
    for binary in &found {
        let dir = binary
            .path
            .parent()
            .map(|dir| crate::context::physical_path(dir).unwrap_or_else(|| dir.to_path_buf()))
            .unwrap_or_default();
        let version =
            binaries::version_at(&binary.path).unwrap_or_else(|| "version unknown".to_string());
        let mut label = format!("{} {version}", binary.command);
        if binary.winner {
            label.push_str(" (wins PATH)");
        }
        if binary.current {
            label.push_str(" (this binary)");
        }
        groups.entry(dir).or_default().push(label);
    }
    let parts: Vec<String> = groups
        .iter()
        .map(|(dir, labels)| format!("{}: {}", dir.display(), labels.join(", ")))
        .collect();
    if let Some(winner) = binaries::shadowing_binary(&ctx.exe_path, &found) {
        return warn(
            "binaries",
            format!(
                "this binary ({}) is not what `{}` resolves to on PATH: {} wins. Copies: {}",
                ctx.exe_path.display(),
                winner.command,
                winner.path.display(),
                parts.join("; ")
            ),
            false,
        );
    }
    if groups.len() > 1 {
        return warn(
            "binaries",
            format!("{} installs on PATH: {}", groups.len(), parts.join("; ")),
            false,
        );
    }
    observed("binaries", parts.join("; "))
}

fn path_check(ctx: &AppContext, shell: Option<completion::Shell>) -> Check {
    let dir = ctx.exe_path.parent().unwrap_or(std::path::Path::new(""));
    if in_path(&ctx.exe_path) {
        return observed("path", format!("{} is on PATH", dir.display()));
    }
    if let Some(rc) = shell_rc(shell)
        && let Ok(content) = std::fs::read_to_string(&rc)
        && content.contains(&dir.display().to_string())
    {
        return warn(
            "path",
            format!(
                "the PATH line is already in {}; open a new shell",
                rc.display()
            ),
            false,
        );
    }
    warn(
        "path",
        format!(
            "{} is not on PATH — `mn doctor --fix` prints the line, `--fix --yes` adds it",
            dir.display()
        ),
        true,
    )
}

fn completions_check(shell: Option<completion::Shell>) -> Result<Check> {
    match shell {
        Some(shell) => {
            let path = completion::completion_path(shell)?;
            if completion::is_installed(shell)? {
                Ok(observed("completions", path.display().to_string()))
            } else {
                Ok(warn(
                    "completions",
                    format!("none for {shell:?} — `mn completion install`"),
                    true,
                ))
            }
        }
        None => Ok(warn(
            "completions",
            "shell not detected; set SHELL or run `mn completion install --shell <shell>`"
                .to_string(),
            false,
        )),
    }
}

/// The automatic fixes, one per fixable check.
enum Fix {
    StateDir,
    Config,
    Vault,
    Graph,
    PathLine,
    Completions,
    McpConfig,
    Keyring,
    LockFiles,
}

impl Fix {
    fn from_check(name: &str) -> Option<Self> {
        Some(match name {
            "state" => Self::StateDir,
            "config" => Self::Config,
            "vault" => Self::Vault,
            "graph" => Self::Graph,
            "path" => Self::PathLine,
            "completions" => Self::Completions,
            "mcp_config" => Self::McpConfig,
            "keyring" => Self::Keyring,
            "lock_files" => Self::LockFiles,
            _ => return None,
        })
    }

    fn label(&self) -> &'static str {
        match self {
            Self::StateDir => "create state directory",
            Self::Config => "write default config",
            Self::Vault => "initialise vault",
            Self::Graph => "build code graph",
            Self::PathLine => "PATH line",
            Self::Completions => "install shell completions",
            Self::McpConfig => "MCP client config",
            Self::Keyring => "keyring permissions",
            Self::LockFiles => "stale lock files",
        }
    }
}

/// What one fix did. `Manual` is not a failure: a line the user has to paste is
/// the correct outcome for a dotfile we must not edit.
enum Applied {
    Done(String),
    Manual(String),
    Skipped(String),
}

/// `doctor --fix`: run each fix once, then re-check and say what changed.
///
/// Three properties matter more than the list of fixes. It is **idempotent** — a
/// second run finds nothing to do. It is **dry-runnable** — `--dry-run` prints
/// the plan and touches nothing. And it **never edits a dotfile or signs anyone
/// in** without `--yes`: a diagnostic that rewrites `.zshrc` or opens a browser
/// has become a side effect.
fn fix(ctx: &AppContext, args: &DoctorArgs) -> Result<Outcome> {
    let before = checks(ctx)?;
    let plan: Vec<Fix> = before
        .iter()
        .filter(|check| check.fixable && check.state != CheckState::Ok)
        .filter_map(|check| Fix::from_check(check.name))
        .collect();

    let mut fixed = Vec::new();
    let mut manual = Vec::new();
    let mut skipped = Vec::new();

    if !args.dry_run {
        for fix in &plan {
            match apply(ctx, fix, args.yes)? {
                Applied::Done(detail) => fixed.push(format!("{}: {detail}", fix.label())),
                Applied::Manual(line) => manual.push(format!("{}: {line}", fix.label())),
                Applied::Skipped(reason) => skipped.push(format!("{}: {reason}", fix.label())),
            }
        }
    }

    let after = checks(ctx)?;

    let mut text = format!(
        "memnoth {} · {} · {}\n\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );

    if args.dry_run {
        text.push_str("would fix (nothing applied)\n");
        if plan.is_empty() {
            text.push_str("  none\n");
        }
        for fix in &plan {
            text.push_str(&format!("  → {}\n", fix.label()));
        }
        text.push('\n');
    } else {
        if !fixed.is_empty() {
            text.push_str("fixed\n");
            for item in &fixed {
                text.push_str(&format!("  ✓ {item}\n"));
            }
            text.push('\n');
        }
        if !manual.is_empty() {
            text.push_str("needs you\n");
            for item in &manual {
                text.push_str(&format!("  ! {item}\n"));
            }
            text.push('\n');
        }
        if !skipped.is_empty() {
            text.push_str("skipped\n");
            for item in &skipped {
                text.push_str(&format!("  ○ {item}\n"));
            }
            text.push('\n');
        }
    }

    text.push_str(&checks_text(&after));
    text.push_str(&checks_summary(&after));
    text.push('\n');
    if after.iter().all(|check| check.state == CheckState::Ok) {
        text.push_str("nothing to fix — every check is green\n");
    } else if !args.dry_run && fixed.is_empty() && manual.is_empty() {
        text.push_str("no automatic fixes left; the warn and fail lines above need you\n");
    }

    let report = report(ctx)?;
    let mut outcome = Outcome::new(
        "doctor.fix",
        text,
        json!({
            "dry_run": args.dry_run,
            "would_fix": plan.iter().map(|fix| fix.label()).collect::<Vec<_>>(),
            "fixed": fixed,
            "manual": manual,
            "skipped": skipped,
            "checks": checks_json(&after),
            "before": checks_json(&before),
            "report": report.data,
        }),
    );
    // The verdict is the post-fix row set: a `Fail` the fixes could not
    // clear (or, dry-run, did not attempt to) still gates the exit code.
    outcome.exit_code = doctor_exit_code(&after);
    Ok(outcome)
}

fn apply(ctx: &AppContext, fix: &Fix, yes: bool) -> Result<Applied> {
    match fix {
        Fix::StateDir => {
            std::fs::create_dir_all(&ctx.home)
                .with_context(|| format!("create {}", ctx.home.display()))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&ctx.home, std::fs::Permissions::from_mode(0o700));
            }
            Ok(Applied::Done(format!("created {}", ctx.home.display())))
        }
        Fix::Config => {
            std::fs::create_dir_all(&ctx.home)?;
            if let Some(backup) = backup_if_exists(&ctx.config_path)? {
                eprintln!(
                    "Backed up {} to {}",
                    ctx.config_path.display(),
                    backup.display()
                );
            }
            crate::context::Config::default().save(&ctx.config_path)?;
            Ok(Applied::Done(format!(
                "wrote {}",
                ctx.config_path.display()
            )))
        }
        Fix::Vault => {
            // `vault::init` speaks the CLI's error envelope; this function speaks
            // `anyhow`, so the message is carried across without losing it.
            vault::init(ctx).map_err(|error| anyhow::anyhow!("{}", error.message))?;
            Ok(Applied::Done(format!(
                "initialised {}",
                ctx.vault_path.display()
            )))
        }
        Fix::Graph => {
            // Same rule as the verbs: a repair run from `/doctor` sits inside the
            // session screen, so its stages go to the host rather than to a
            // stderr line that paints over the composer.
            let mut progress = |msg: &str| ctx.progress(msg);
            kg::index(ctx, false, false, &mut progress)?;
            Ok(Applied::Done("indexed the code graph".to_string()))
        }
        Fix::PathLine => path_fix(ctx, yes),
        Fix::McpConfig => mcp_config_fix(ctx),
        Fix::Keyring => keyring_fix(ctx),
        Fix::LockFiles => stale_lock_files_fix(ctx),
        Fix::Completions => match completion::detect_shell() {
            Some(shell) => {
                let path = completion::install_completions(shell)?;
                Ok(Applied::Done(format!("wrote {}", path.display())))
            }
            None => Ok(Applied::Skipped("no shell detected".to_string())),
        },
    }
}

/// Write MCP client configs for every detected client that lacks a `memnoth`
/// entry.
///
/// Only clients whose config file already exists are written:
/// `mn mcp add --local --clients <names>` creates missing ones. The local
/// `memnoth-mcp` binary is preferred over the hosted endpoint when it is
/// available.
fn mcp_config_fix(ctx: &AppContext) -> Result<Applied> {
    let home = match clients::home_dir() {
        Some(home) => home,
        None => {
            return Ok(Applied::Skipped("no home directory".to_string()));
        }
    };

    let binary = ctx.mcp_binary();
    let url = ctx.mcp_url();
    let token = ctx.mcp_token();
    let profile = ctx.profile();

    let entry = if let Some(path) = binary {
        let path = path.display().to_string();
        let mut env = std::collections::BTreeMap::new();
        env.insert("MEMNOTH_ROOT".to_string(), ctx.root.display().to_string());
        env.insert("MEMNOTH_MCP_READ_ONLY".to_string(), "1".to_string());
        if let Some(t) = token {
            env.insert("MEMNOTH_MCP_TOKEN".to_string(), t);
        }
        Entry::stdio(
            path,
            vec!["serve".to_string(), "--profile".to_string(), profile],
            env,
        )
    } else {
        Entry::http(url.clone(), token.clone())
    };

    let mut written = Vec::new();
    for kind in ClientKind::ALL {
        let status = clients::status_for_workspace(kind, &home, Some(&ctx.root), &url);
        if !status.present {
            continue;
        }
        if status.registered {
            continue;
        }
        clients::write_for_workspace(kind, &home, Some(&ctx.root), &entry, false)?;
        written.push(kind.name().to_string());
    }

    if written.is_empty() {
        Ok(Applied::Skipped(
            "no unregistered client configs found".to_string(),
        ))
    } else {
        Ok(Applied::Done(format!("wrote {}", written.join(", "))))
    }
}

/// Correct file-store credential permissions: make the credentials file
/// owner-readable only on Unix.
fn keyring_fix(_ctx: &AppContext) -> Result<Applied> {
    let path = memnoth_auth::default_credentials_path();
    if !path.is_file() {
        return Ok(Applied::Skipped("no credentials file".to_string()));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&path, perms)
            .with_context(|| format!("set permissions on {}", path.display()))?;
    }

    // On Windows there is no std-only ACL tightening to apply, and claiming
    // "fixed" for a no-op made every `doctor --fix` re-apply the same
    // non-fix forever. Say so honestly and apply nothing.
    #[cfg(not(unix))]
    {
        return Ok(Applied::Skipped(
            "cannot verify or tighten NTFS ACLs from here; the keyring is the primary store - \
             delete the fallback file to rely on it alone"
                .to_string(),
        ));
    }

    #[allow(unreachable_code)]
    Ok(Applied::Done(format!(
        "fixed permissions on {}",
        path.display()
    )))
}

/// Remove stale lock files: SQLite sidecars whose primary database is gone,
/// and orphaned `.lock` files in the state directory.
fn stale_lock_files_fix(ctx: &AppContext) -> Result<Applied> {
    let mut removed: Vec<PathBuf> = Vec::new();

    for db in [&ctx.graph_path, &ctx.coord_path()] {
        for sidecar in [db.with_extension("db-wal"), db.with_extension("db-shm")] {
            if sidecar.is_file() && !db.is_file() {
                std::fs::remove_file(&sidecar)
                    .with_context(|| format!("remove {}", sidecar.display()))?;
                removed.push(sidecar);
            }
        }
    }

    if ctx.home.is_dir()
        && let Ok(entries) = std::fs::read_dir(&ctx.home)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path.extension().is_some_and(|ext| ext == "lock")
                && !path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .contains("coord")
            {
                std::fs::remove_file(&path)
                    .with_context(|| format!("remove {}", path.display()))?;
                removed.push(path);
            }
        }
    }

    if removed.is_empty() {
        Ok(Applied::Skipped("none found".to_string()))
    } else {
        let detail = removed
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        Ok(Applied::Done(format!("removed {detail}")))
    }
}

/// The PATH fix prints by default and edits only when told twice: `--fix --yes`.
///
/// A diagnostic that silently appends to a shell rc has changed the user's
/// environment in a way `mn doctor` cannot undo, so the default is a line they
/// paste and the opt-in is explicit.
fn path_fix(ctx: &AppContext, yes: bool) -> Result<Applied> {
    let dir = ctx.exe_path.parent().unwrap_or(std::path::Path::new(""));
    let line = path_line(dir, completion::detect_shell());
    #[cfg(unix)]
    {
        if yes && let Some(rc) = shell_rc(completion::detect_shell()) {
            if let Some(backup) = backup_if_exists(&rc)? {
                eprintln!("Backed up {} to {}", rc.display(), backup.display());
            }
            let mut content = std::fs::read_to_string(&rc).unwrap_or_default();
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(&line);
            content.push('\n');
            std::fs::write(&rc, content).with_context(|| format!("write {}", rc.display()))?;
            return Ok(Applied::Done(format!("added to {}", rc.display())));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = yes;
    }
    Ok(Applied::Manual(line))
}

fn path_line(dir: &std::path::Path, shell: Option<completion::Shell>) -> String {
    #[cfg(windows)]
    {
        let _ = shell;
        format!("setx PATH \"{};%PATH%\"", dir.display())
    }
    #[cfg(not(windows))]
    {
        match shell {
            Some(completion::Shell::Fish) => format!("fish_add_path {}", dir.display()),
            _ => format!("export PATH=\"{}:$PATH\"", dir.display()),
        }
    }
}

fn shell_rc(shell: Option<completion::Shell>) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    {
        let _ = shell;
        None
    }
    #[cfg(not(windows))]
    {
        let home = dirs::home_dir()?;
        Some(match shell {
            Some(completion::Shell::Fish) => home.join(".config/fish/config.fish"),
            Some(completion::Shell::Zsh) => home.join(".zshrc"),
            _ => home.join(".bashrc"),
        })
    }
}

/// Copy a file aside before it is overwritten, never clobbering an older backup.
fn backup_if_exists(path: &std::path::Path) -> Result<Option<std::path::PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let mut candidate = {
        let mut name = path.as_os_str().to_os_string();
        name.push(".bak");
        std::path::PathBuf::from(name)
    };
    let mut n = 1;
    while candidate.exists() {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(".bak.{n}"));
        candidate = std::path::PathBuf::from(name);
        n += 1;
        if n > 99 {
            anyhow::bail!("too many backups beside {}", path.display());
        }
    }
    std::fs::copy(path, &candidate)
        .with_context(|| format!("back up {} to {}", path.display(), candidate.display()))?;
    Ok(Some(candidate))
}

/// The one local command that unblocks a non-Ok check, when there is one.
///
/// Only checks that are missing or fixable get a command; a fact that was
/// merely observed must not invent a next step, and a failure with no local
/// remedy must not suggest a command that cannot help. Every command is a real
/// verb (or a real global flag of one), needs no account, and never claims a
/// cloud session — first-run work is local work. A remedy that names a verb
/// `mn --help` hides says so (see `HIDDEN_VERB_NOTE`), and the `mcp_config`
/// remedy is guidance rather than a bare command when no command can help
/// until a hand repair lands first.
fn next_step_for(check: &Check) -> Option<String> {
    if check.state == CheckState::Ok {
        return None;
    }
    match check.name {
        "state" | "config" | "path" | "keyring" | "lock_files" => {
            Some("mn doctor --fix".to_string())
        }
        "binaries" => Some(
            "keep the copy that wins PATH and remove the other, or reorder PATH; then run `mn doctor`".to_string(),
        ),
        "vault" => Some("mn vault init".to_string()),
        "graph" => Some("mn kg index".to_string()),
        "completions" => Some("mn completion install".to_string()),
        "mcp_config" => mcp_config_remedy(&check.detail),
        "auth" => Some("mn auth login".to_string()),
        "telemetry" => Some(format!("mn telemetry off{HIDDEN_VERB_NOTE}")),
        // The trust gate is a flag on the same verb, not a new account step.
        "trust" => Some("mn doctor --trust-folder".to_string()),
        _ => None,
    }
}

/// The `mcp_config` remedy, matched to what `--fix` does with each bucket.
///
/// `--fix` writes only configs that already exist (`mcp_config_fix` skips
/// missing ones), and the writer refuses an unparseable config outright. So
/// an existing-but-unregistered client is a `--fix`, a missing config needs
/// the explicit `--clients` form (`mn mcp add` creates it), and an
/// unparseable one needs a hand repair first. The bare auto-detect form is
/// deliberately not offered: with nothing detected it writes only snippets,
/// which is a remedy that looks done and changes nothing.
fn mcp_config_remedy(detail: &str) -> Option<String> {
    if detail.starts_with("no home directory") {
        return Some("set HOME or USERPROFILE, then re-run `mn doctor`".to_string());
    }
    let mut unregistered: Vec<&str> = Vec::new();
    let mut missing: Vec<&str> = Vec::new();
    let mut unparseable: Vec<&str> = Vec::new();
    let mut stale: Vec<&str> = Vec::new();
    for segment in detail.split("; ") {
        let Some((label, names)) = segment.split_once(": ") else {
            continue;
        };
        let names: Vec<&str> = names
            .split(", ")
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .collect();
        match label {
            "not registered" => unregistered = names,
            "no config" => missing = names,
            "unparseable" => unparseable = names,
            "stale registration" => stale = names,
            _ => {}
        }
    }
    if unregistered.is_empty() && missing.is_empty() && unparseable.is_empty() && stale.is_empty() {
        return None;
    }
    if !unparseable.is_empty() {
        let mut rest: Vec<&str> = Vec::new();
        for name in unregistered.iter().chain(&missing).chain(&stale) {
            if !unparseable.contains(name) && !rest.contains(name) {
                rest.push(name);
            }
        }
        let hand = format!(
            "repair the unparseable config(s) ({}) by hand first — neither `mn doctor --fix` nor `mn mcp add` will rewrite them",
            unparseable.join(", ")
        );
        return Some(if rest.is_empty() {
            hand
        } else {
            format!(
                "{hand}; then `mn mcp add --local --clients {}`",
                rest.join(",")
            )
        });
    }
    if !missing.is_empty() || !stale.is_empty() {
        let mut rewrite: Vec<&str> = Vec::new();
        for name in unregistered.iter().chain(&missing).chain(&stale) {
            if !rewrite.contains(name) {
                rewrite.push(name);
            }
        }
        let why = if stale.is_empty() {
            "doctor --fix writes existing configs only; it does not create missing ones"
        } else {
            "stale paths are rewritten by mcp add, not by doctor --fix"
        };
        return Some(format!(
            "mn mcp add --local --clients {} ({why})",
            rewrite.join(",")
        ));
    }
    Some("mn doctor --fix".to_string())
}

fn checks_json(rows: &[Check]) -> Value {
    Value::Array(
        rows.iter()
            .map(|check| {
                let mut row = json!({
                    "name": check.name,
                    "state": check.state.as_str(),
                    "fixable": check.fixable,
                    "detail": check.detail,
                });
                // Additive: only a non-Ok check that has a concrete next action
                // carries this field. The four original fields never move.
                if let Some(step) = next_step_for(check) {
                    row["next_step"] = json!(step);
                }
                row
            })
            .collect(),
    )
}

fn checks_text(rows: &[Check]) -> String {
    let mut text = String::from("checks\n");
    for check in rows {
        let suffix = if check.fixable && check.state != CheckState::Ok {
            " — fixable"
        } else {
            ""
        };
        text.push_str(&format!(
            "  {:<4} {:<12} {}{}\n",
            check.state.as_str(),
            check.name,
            check.detail,
            suffix
        ));
        // The text form gets the same hint as the JSON form: no check ends in
        // "missing" without naming the command that makes it true.
        if let Some(step) = next_step_for(check) {
            text.push_str(&format!("      next: {step}\n"));
        }
    }
    text
}

/// Check if a path is in PATH environment variable.
fn in_path(exe_path: &std::path::Path) -> bool {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir == exe_path.parent().unwrap_or(std::path::Path::new("")) {
                return true;
            }
        }
    }
    false
}

struct Section {
    text: String,
    data: Value,
}

fn vault_section(ctx: &AppContext) -> Section {
    let exists = ctx.vault_path.exists();
    let bytes = std::fs::metadata(&ctx.vault_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let real_path =
        crate::context::physical_path(&ctx.vault_path).unwrap_or_else(|| ctx.vault_path.clone());
    let aliased = crate::context::aliased_path(&ctx.vault_path);
    let local = ctx.project_local_vault();
    let scope = if local { "project-local" } else { "user" };
    let mut text = format!("vault\n  path       {}\n", ctx.vault_path.display());
    if let Some(real) = &aliased {
        text.push_str(&format!(
            "  real       {} (through a shortcut/junction)\n",
            real.display()
        ));
    }
    text.push_str(&format!(
        "  scope      {scope}\n  namespace  {}\n",
        ctx.namespace
    ));
    let mut data = json!({
        "path": ctx.vault_path.display().to_string(),
        "real_path": real_path.display().to_string(),
        "aliased": aliased.is_some(),
        "scope": scope,
        "namespace": ctx.namespace,
        "initialised": exists,
        "bytes": bytes,
    });
    if exists {
        match ctx.open_vault() {
            Ok(engine) => match engine.stats() {
                Ok(stats) => {
                    text.push_str(&format!(
                        "  entities   {}\n  facts      {}\n  size       {}\n",
                        stats.entities_current,
                        stats.observations_total,
                        human_bytes(bytes)
                    ));
                    data["entities_current"] = json!(stats.entities_current);
                    data["observations_total"] = json!(stats.observations_total);
                }
                Err(error) => {
                    text.push_str(&format!("  unreadable {error}\n"));
                    data["error"] = json!(error.to_string());
                }
            },
            Err(error) => {
                text.push_str(&format!("  unreadable {error}\n"));
                data["error"] = json!(error.to_string());
            }
        }
    } else {
        text.push_str("  state      missing — `mn vault init`\n");
    }
    Section { text, data }
}

fn graph_section(ctx: &AppContext) -> Section {
    let path = ctx.graph_path.display().to_string();
    let mut text = format!("code graph\n  path       {path}\n");
    let mut data = json!({ "path": path });
    match crate::kg::status(ctx) {
        Ok(status) => {
            if status.indexed {
                text.push_str(&format!(
                    "  indexed    {} files · {} symbols · {} references\n  built      {}\n  stale      {} file(s)\n",
                    status.files,
                    status.symbols,
                    status.references,
                    crate::output::human_age(status.built_at_ms, memnoth_engine::now_ms()),
                    status.stale_files
                ));
            } else {
                text.push_str("  state      not indexed — `mn kg index`\n");
            }
            data["indexed"] = json!(status.indexed);
            data["files"] = json!(status.files);
            data["symbols"] = json!(status.symbols);
            data["references"] = json!(status.references);
            data["stale_files"] = json!(status.stale_files);
            data["stale_check_truncated"] = json!(status.truncated);
            data["wrong_root"] = json!(status.wrong_root);
            if status.truncated {
                text.push_str("  checked    capped — the stale count is a lower bound\n");
            }
            if status.wrong_root {
                text.push_str(&format!(
                    "  root       mismatch — graph built from {}, not {}\n",
                    status.root, status.workspace
                ));
            }
        }
        Err(error) => {
            text.push_str(&format!("  unreadable {error}\n"));
            data["error"] = json!(error.to_string());
        }
    }
    Section { text, data }
}

/// Which model a session turn would use, and whether its key is present.
///
/// A configured provider with no key is the quiet failure this section exists
/// for: a turn would fall back to store search, and the screen would read as the
/// model declining to answer rather than as nothing being wired.
fn provider_section(ctx: &AppContext) -> Section {
    let mut text = String::from("model\n");
    let settings = match crate::provider::Settings::load(&ctx.config) {
        Ok(settings) => settings,
        Err(error) => {
            text.push_str(&format!("  misconfigured {error:#}\n"));
            return Section {
                text,
                data: json!({ "error": format!("{error:#}") }),
            };
        }
    };

    text.push_str(&format!("  provider   {}\n", settings.kind.name()));
    text.push_str(&format!("  model      {}\n", settings.model));
    text.push_str(&format!("  endpoint   {}\n", settings.base_url));
    match settings.pricing {
        Some(pricing) => text.push_str(&format!(
            "  rates      ${:.2} in / ${:.2} out per Mtok (estimate)\n",
            pricing.input_per_mtok, pricing.output_per_mtok
        )),
        None => text.push_str("  rates      unset — turn cost is reported as unknown\n"),
    }
    text.push_str(&format!(
        "  key        {}\n",
        if settings.ready() {
            "set".to_string()
        } else {
            format!(
                "missing — `mn connect add`{HIDDEN_VERB_NOTE}; or export {}",
                settings.key_hint()
            )
        }
    ));
    Section {
        text,
        data: json!({
            "kind": settings.kind.name(),
            "model": settings.model,
            "base_url": settings.base_url,
            "max_tokens": settings.max_tokens,
            "priced": settings.pricing.is_some(),
            "ready": settings.ready(),
            "key_env": settings.key_hint(),
            "describe": settings.describe(),
        }),
    }
}

fn mcp_section(ctx: &AppContext) -> Section {
    let server = ctx.mcp_server();
    let mut text = String::from("mcp\n");
    let mut data = json!({
        "url": ctx.mcp_url(),
        "profile": ctx.profile(),
        "token_present": ctx.mcp_token().is_some(),
    });
    match &server {
        Some(server) => {
            text.push_str(&format!("  server     {}\n", server.path.display()));
            // A PATH hit can be a server from an older install; the version and
            // where it came from are what turn "found" into "the right one".
            text.push_str(&format!(
                "  version    {}\n  found via  {}\n",
                server.version_line(),
                server.source.name()
            ));
            data["server"] = json!(server.path.display().to_string());
            data["server_version"] = json!(server.version());
            data["server_source"] = json!(server.source.name());
            data["server_matches_cli"] = json!(server.matches_this_build());
        }
        None => {
            text.push_str(
                "  server     not found — build `crates/memnoth-mcp` or set MEMNOTH_MCP_BIN\n",
            );
            data["server"] = Value::Null;
        }
    }
    text.push_str(&format!(
        "  endpoint   {}\n  profile    {}\n",
        ctx.mcp_url(),
        ctx.profile()
    ));
    text.push_str(&format!(
        "  token      {}\n",
        if ctx.mcp_token().is_some() {
            "MEMNOTH_MCP_TOKEN is set".to_string()
        } else {
            format!(
                "missing — mint one at {}, then export MEMNOTH_MCP_TOKEN",
                crate::context::console_url("api-keys")
            )
        }
    ));
    Section { text, data }
}

fn profile_section() -> Section {
    let rows = memnoth_capability::surface();
    let mut text = String::from("tool profiles\n");
    let mut data = Vec::new();
    for row in &rows {
        text.push_str(&format!(
            "  {:<8} {:>2} tools\n",
            row.profile, row.tool_count
        ));
        data.push(json!({ "profile": row.profile, "tools": row.tool_count }));
    }
    text.push_str("  agent    transport-gated (HTTP only)\n");
    Section {
        text,
        data: json!(data),
    }
}

fn instruction_section(ctx: &AppContext) -> Section {
    let files = [
        (Scope::Enterprise, ctx.home.join("enterprise-policy.md")),
        (Scope::Team, ctx.root.join("TEAM.md")),
        (Scope::Project, ctx.root.join("AGENTS.md")),
        (Scope::User, ctx.home.join("AGENTS.md")),
    ];
    let present: Vec<String> = files
        .iter()
        .filter(|(_, path)| path.exists())
        .map(|(_, path)| path.display().to_string())
        .collect();
    let mut text = String::from("instructions\n");
    let mut data = json!({ "files": present });
    match memnoth_context::load_from(&files) {
        Ok(set) => {
            if present.is_empty() {
                text.push_str("  none       (no AGENTS.md, TEAM.md or enterprise policy found)\n");
            } else {
                text.push_str(&format!(
                    "  effective  {} rules · {} dropped\n",
                    set.rules.len(),
                    set.dropped.len()
                ));
                for path in &present {
                    text.push_str(&format!("  source     {path}\n"));
                }
            }
            data["rules"] = json!(set.rules.len());
            data["dropped"] = json!(set.dropped.len());
        }
        Err(error) => {
            text.push_str(&format!("  unreadable {error}\n"));
            data["error"] = json!(error.to_string());
        }
    }
    Section { text, data }
}

/// The sandbox config for this machine, read the same way the governor reads
/// it — including the refusal: a file that does not parse is reported here
/// rather than quietly becoming "0 profiles defined", because that number is
/// exactly what a dropped deny list looks like.
fn sandbox_config(ctx: &AppContext) -> Result<memnoth_sandbox::SandboxConfig, String> {
    memnoth_sandbox::profiles::load_sandbox_config(&ctx.root).map_err(|error| {
        // A TOML parse error is several lines; the report is one line per fact,
        // so it is flattened rather than allowed to break the section.
        format!("{error:#}")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    })
}

fn sandbox_section(ctx: &AppContext) -> Section {
    let (config, config_error) = match sandbox_config(ctx) {
        Ok(config) => (config, None),
        Err(error) => (memnoth_sandbox::SandboxConfig::default(), Some(error)),
    };
    let conflicts = memnoth_sandbox::profiles::sandbox_profile_conflicts(&ctx.root);
    // The backend question is answered by asking it, not by looking at a config
    // file: `profiles 3 defined` printed a number for a year while nothing was
    // confined, which is how a policy engine came to read as a sandbox.
    let mut plan_error: Option<String> = None;
    let plan = if config_error.is_some() {
        None
    } else {
        match memnoth_sandbox::backend::BackendPlan::build(
            memnoth_sandbox::backend::OsBackend::host(),
            &memnoth_sandbox::profiles::ProfileName::Workspace,
            &ctx.root,
            &config,
        ) {
            Ok(plan) => Some(plan),
            Err(error) => {
                plan_error = Some(format!("{error:#}"));
                None
            }
        }
    };
    let confinement = match (&config_error, &plan) {
        // A policy that cannot be read is not a policy: the commands that
        // would have run under it are refused, so the report says that instead
        // of describing a plan nobody will use.
        (Some(_), _) => memnoth_sandbox::Confinement::Unavailable {
            reason: "the sandbox policy cannot be read, so commands are refused (see `policy` \
                     above)"
                .to_string(),
        },
        (None, Some(plan)) => memnoth_sandbox::confine(plan, &ctx.root, &["true".to_string()]),
        (None, None) => memnoth_sandbox::Confinement::Unavailable {
            reason: plan_error
                .clone()
                .unwrap_or_else(|| "no backend plan could be built".to_string()),
        },
    };
    // One status model for `doctor`, `/status`, and the statusline. The rows
    // come from the same plan `confine` read, so a report cannot say `enforced`
    // while execution refuses.
    let sandbox_status = plan.as_ref().map(memnoth_sandbox::status::status);
    let mut text = String::from("sandbox\n");
    text.push_str(&format!("  profiles   {} defined\n", config.profiles.len()));
    if let Some(error) = &config_error {
        text.push_str(&format!("  policy     {error}\n"));
    }
    text.push_str("  rules      enforced (every !cmd, /tasks run and session exec)\n");
    match &sandbox_status {
        Some(status) => {
            for line in status.lines() {
                text.push_str(&line);
                text.push('\n');
            }
        }
        None => text.push_str(&format!("  backend    {}\n", confinement.describe())),
    }
    match config.governor() {
        Some(governor) => text.push_str(&format!(
            "  governed   {governor} (project config ignored)\n"
        )),
        None => text.push_str("  governed   locally\n"),
    }
    if !conflicts.is_empty() {
        text.push_str(&format!(
            "  conflicts  {} project profile(s) tried to redefine a managed name\n",
            conflicts.len()
        ));
    }
    Section {
        text,
        data: json!({
            "profiles": config.profiles.len(),
            "governor": config.governor(),
            "conflicts": conflicts,
            "rules_enforced": true,
            "backend_enforced": confinement.is_enforced(),
            "backend": confinement.describe(),
            "status": sandbox_status.as_ref().map(|status| status.to_json()),
            "config_error": config_error,
        }),
    }
}

/// Commands that unblock a half-wired machine, in the order they help.
///
/// Each is a real verb the binary parses, and none of them asks for an account
/// or describes a cloud session: vault, graph and provider are all local. The
/// first entry is the one `doctor` prints as *the* next step; the rest stay
/// available in the per-check `next_step` fields for a machine that wants them.
fn next_step(vault: &Section, graph: &Section, provider: &Section, mcp: &Section) -> Vec<String> {
    let mut lines = Vec::new();
    if vault.data["initialised"] == false {
        lines.push("mn vault init".to_string());
    }
    if graph.data["indexed"] == false {
        lines.push("mn kg index".to_string());
    }
    if provider.data["ready"] == false {
        // A model key is local provider configuration. `connect add` stores it
        // without an account; an env var is the escape hatch, not the headline.
        // The verb is hidden from `mn --help`, so the note travels with it.
        lines.push(format!("mn connect add{HIDDEN_VERB_NOTE}"));
    }
    if mcp.data["server"].is_null() {
        lines.push("mn mcp doctor".to_string());
    }
    lines
}

#[cfg(test)]
mod bundle_tests {
    use super::*;

    fn context(root: &std::path::Path) -> AppContext {
        AppContext {
            root: root.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: root.join("home"),
            vault_path: root.join("home").join("vault.db"),
            namespace: "default".to_string(),
            graph_path: root.join(".memnoth").join("graph.db"),
            sessions_dir: root.join("home").join("sessions"),
            config_path: root.join("home").join("config.toml"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        }
    }

    #[test]
    fn a_bundle_carries_counts_not_paths_or_content() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        std::fs::write(dir.path().join("home").join("vault.db"), "SECRET-VAULT-ROW").unwrap();
        let ctx = context(dir.path());
        let text = bundle_document(&ctx).unwrap().to_string();
        assert!(!text.contains("SECRET-VAULT-ROW"), "{text}");
        assert!(
            !text.contains(&dir.path().display().to_string()),
            "an absolute path leaked: {text}"
        );
        assert!(text.contains("<workspace>"), "{text}");
        assert!(text.contains("<state>"), "{text}");
        assert!(text.contains("\"exists\":true"), "{text}");
        assert!(
            text.contains("\"mcp\""),
            "MCP counts belong in the bundle: {text}"
        );
    }

    #[test]
    fn writing_a_bundle_reports_the_path_it_wrote() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let out = dir.path().join("support.json");
        let outcome = bundle(&ctx, out.to_str().unwrap(), false).expect("bundle");
        let body = std::fs::read_to_string(&out).expect("written");
        assert!(body.contains("mn-support/1"), "{body}");
        assert_eq!(outcome.data["redacted"], true);
        assert!(
            !body.contains(&ctx.home.display().to_string()),
            "the state path leaked: {body}"
        );
    }

    #[test]
    fn backups_never_overwrite_an_earlier_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("config.toml");
        std::fs::write(&file, "first").unwrap();
        let first = backup_if_exists(&file).unwrap().expect("a backup");
        std::fs::write(&file, "second").unwrap();
        let second = backup_if_exists(&file).unwrap().expect("a backup");
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "first");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "second");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "second");
    }
}

#[cfg(test)]
mod checks_tests {
    use super::*;

    fn row(state: CheckState) -> Check {
        Check {
            name: "x",
            state,
            fixable: false,
            detail: String::new(),
        }
    }

    fn context(root: &std::path::Path) -> AppContext {
        AppContext {
            root: root.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
            home: root.join("home"),
            vault_path: root.join("home").join("vault.db"),
            namespace: "default".to_string(),
            graph_path: root.join(".memnoth").join("graph.db"),
            sessions_dir: root.join("home").join("sessions"),
            config_path: root.join("home").join("config.toml"),
            config: crate::context::Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: std::path::PathBuf::from("memnoth"),
        }
    }

    fn status(
        indexed: bool,
        stale_files: usize,
        truncated: bool,
        wrong_root: bool,
    ) -> kg::IndexStatus {
        kg::IndexStatus {
            indexed,
            workspace: "/ws".to_string(),
            root: "/ws".to_string(),
            path: "/ws/graph.db".to_string(),
            files: 10,
            symbols: 20,
            references: 30,
            built_at_ms: 0,
            stale_files,
            truncated,
            skipped_oversized_files: 0,
            skipped_oversized: Vec::new(),
            wrong_root,
            languages: Vec::new(),
            embed_model: None,
        }
    }

    #[test]
    fn any_fail_row_exits_one_and_warn_only_exits_zero() {
        assert_eq!(doctor_exit_code(&[]), ExitCode::Ok as u8);
        assert_eq!(
            doctor_exit_code(&[row(CheckState::Ok), row(CheckState::Ok)]),
            ExitCode::Ok as u8
        );
        assert_eq!(
            doctor_exit_code(&[row(CheckState::Ok), row(CheckState::Warn)]),
            ExitCode::Ok as u8,
            "warns alone must not gate the exit code, as they do not for mcp doctor rows that are merely absent"
        );
        assert_eq!(
            doctor_exit_code(&[row(CheckState::Warn), row(CheckState::Fail)]),
            ExitCode::Unexpected as u8
        );
        assert_eq!(
            doctor_exit_code(&[row(CheckState::Fail)]),
            ExitCode::Unexpected as u8
        );
    }

    #[test]
    fn summary_counts_fail_and_warn_rows() {
        let rows = [
            row(CheckState::Ok),
            row(CheckState::Warn),
            row(CheckState::Warn),
            row(CheckState::Fail),
        ];
        assert_eq!(checks_summary(&rows), "summary   1 fail · 2 warn\n");
        assert_eq!(checks_summary(&[]), "summary   0 fail · 0 warn\n");
    }

    #[test]
    fn auth_and_telemetry_warns_name_their_remedies() {
        let auth = warn("auth", "not signed in", false);
        assert_eq!(next_step_for(&auth), Some("mn auth login".to_string()));
        let telemetry = warn("telemetry", "on", false);
        assert_eq!(
            next_step_for(&telemetry),
            Some(format!("mn telemetry off{HIDDEN_VERB_NOTE}"))
        );
        let telemetry_off = observed("telemetry", "off");
        assert_eq!(next_step_for(&telemetry_off), None);
    }

    #[test]
    fn mcp_config_remedy_matches_what_fix_actually_does() {
        // Existing config, no entry: `--fix` writes it, so it is the remedy.
        let unregistered = warn("mcp_config", "not registered: cursor", true);
        assert_eq!(
            next_step_for(&unregistered),
            Some("mn doctor --fix".to_string())
        );

        // No config file: `--fix` creates nothing. The explicit-clients form
        // creates it; the bare auto-detect form may write only snippets.
        let missing = warn("mcp_config", "no config: cursor, zed", false);
        let step = next_step_for(&missing).expect("a missing config gets a remedy");
        assert_eq!(
            step,
            "mn mcp add --local --clients cursor,zed \
             (doctor --fix writes existing configs only; it does not create missing ones)"
        );
        assert_ne!(step, "mn mcp add --local");

        // Mixed buckets: the explicit form covers both, and says why `--fix`
        // alone would leave the missing config behind.
        let mixed = warn("mcp_config", "not registered: cursor; no config: zed", true);
        assert_eq!(
            next_step_for(&mixed),
            Some(
                "mn mcp add --local --clients cursor,zed \
                 (doctor --fix writes existing configs only; it does not create missing ones)"
                    .to_string()
            )
        );

        // Unparseable: neither writer rewrites it, so the hand repair comes
        // first and the remaining client is named explicitly.
        let unparseable = warn(
            "mcp_config",
            "not registered: cursor, zed; unparseable: zed",
            true,
        );
        assert_eq!(
            next_step_for(&unparseable),
            Some(
                "repair the unparseable config(s) (zed) by hand first — \
                 neither `mn doctor --fix` nor `mn mcp add` will rewrite them; \
                 then `mn mcp add --local --clients cursor`"
                    .to_string()
            )
        );

        let registered = observed("mcp_config", "MCP clients registered");
        assert_eq!(next_step_for(&registered), None);
    }

    #[test]
    fn hidden_verb_remedies_say_they_are_hidden() {
        // The top-level `next` line is printed on its own, so the visibility
        // note has to travel with the command that needs it.
        let section = |data: Value| Section {
            text: String::new(),
            data,
        };
        let lines = next_step(
            &section(json!({ "initialised": true })),
            &section(json!({ "indexed": true })),
            &section(json!({ "ready": false })),
            &section(json!({ "server": "/bin/memnoth-mcp" })),
        );
        assert_eq!(
            lines,
            vec![format!("mn connect add{HIDDEN_VERB_NOTE}")],
            "the provider remedy must not send the reader to a verb `mn --help` hides"
        );

        // The trust row names its hidden verb inline, beside the public flag.
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let trust = trust_check(&ctx);
        assert_eq!(trust.state, CheckState::Warn);
        assert!(
            trust
                .detail
                .contains(&format!("`mn trust list`{HIDDEN_VERB_NOTE}")),
            "trust remedy must say the verb is hidden: {}",
            trust.detail
        );

        // The provider section headlines the same hidden verb when the key is
        // missing; a machine with a key already set takes the other branch.
        let provider = provider_section(&ctx);
        if provider.data["ready"] == false {
            assert!(
                provider
                    .text
                    .contains(&format!("`mn connect add`{HIDDEN_VERB_NOTE}")),
                "provider remedy must say the verb is hidden:\n{}",
                provider.text
            );
        }
    }

    #[test]
    fn a_missing_vault_is_a_fixable_warn_and_an_unreadable_one_is_fail() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let missing = vault_check(&ctx);
        assert_eq!(missing.state, CheckState::Warn);
        assert!(missing.fixable);

        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        std::fs::write(&ctx.vault_path, b"not a sqlite database").unwrap();
        let unreadable = vault_check(&ctx);
        assert_eq!(
            unreadable.state,
            CheckState::Fail,
            "an existing vault that cannot be opened must not read as initialised: {}",
            unreadable.detail
        );
        assert!(
            unreadable.detail.contains("unreadable"),
            "{}",
            unreadable.detail
        );
    }

    #[test]
    fn graph_stale_wrong_root_or_capped_sweep_is_warn_never_ok() {
        assert_eq!(
            graph_check_for(&status(true, 0, false, false)).state,
            CheckState::Ok
        );
        let not_indexed = graph_check_for(&status(false, 0, false, false));
        assert_eq!(not_indexed.state, CheckState::Warn);
        assert_eq!(not_indexed.detail, "not indexed");

        let stale = graph_check_for(&status(true, 3, false, false));
        assert_eq!(stale.state, CheckState::Warn);
        assert!(stale.fixable, "re-indexing is the fix: {}", stale.detail);
        assert!(stale.detail.contains("3 stale file(s)"), "{}", stale.detail);

        let wrong = graph_check_for(&status(true, 0, false, true));
        assert_eq!(wrong.state, CheckState::Warn);
        assert!(wrong.detail.contains("root mismatch"), "{}", wrong.detail);

        let capped = graph_check_for(&status(true, 0, true, false));
        assert_eq!(capped.state, CheckState::Warn);
        assert!(capped.detail.contains("lower bound"), "{}", capped.detail);
    }

    /// A two-receipt chain sealed outside this module (canonical JSON,
    /// `receipt_hash` excluded, SHA-256 over the body): seq 1 from the
    /// genesis hash, seq 2 chained to seq 1's hash.
    fn valid_receipt_chain() -> String {
        concat!(
            "{\"schema\":\"mn-call/1\",\"origin_seq\":1,\"prev_hash\":\"sha256:0000000000000000000000000000000000000000000000000000000000000000\",\"recorded_at_ms\":1000,\"tool_name\":\"mem_search\",\"definition_hash\":\"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"args_hash\":\"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\",\"result_hash\":\"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc\",\"principal\":\"alice\",\"session_id\":\"session-1\",\"client\":\"test-host\",\"ok\":true,\"duration_ms\":3,\"receipt_hash\":\"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee\"}\n",
            "{\"schema\":\"mn-call/1\",\"origin_seq\":2,\"prev_hash\":\"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee\",\"recorded_at_ms\":2000,\"tool_name\":\"now\",\"definition_hash\":\"sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd\",\"args_hash\":\"sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee\",\"result_hash\":\"sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff\",\"principal\":null,\"session_id\":null,\"client\":null,\"ok\":true,\"duration_ms\":1,\"receipt_hash\":\"sha256:2c315d037d66e5d4b99784a732bbaf1c647205877bd84ec1233a0cafa3535465\"}\n",
        )
        .to_string()
    }

    fn receipt_path_for(ctx: &AppContext) -> PathBuf {
        call_receipt_path_for(&ctx.vault_path, None).expect("a vault-relative receipt path")
    }

    fn write_receipt_chain(ctx: &AppContext, body: &str) -> PathBuf {
        let path = receipt_path_for(ctx);
        std::fs::create_dir_all(path.parent().expect("receipts dir")).unwrap();
        std::fs::write(&path, body).unwrap();
        path
    }

    #[test]
    fn call_receipt_path_prefers_a_nonblank_env_override_over_the_vault_default() {
        let vault = PathBuf::from("home").join("vault.db");
        let default = PathBuf::from("home")
            .join("receipts")
            .join("mcp-call-receipts.jsonl");
        assert_eq!(call_receipt_path_for(&vault, None), Some(default.clone()));
        assert_eq!(
            call_receipt_path_for(&vault, Some("  ".to_string())),
            Some(default),
            "a blank override falls through to the vault-relative default"
        );
        let explicit = PathBuf::from("elsewhere").join("receipts.jsonl");
        assert_eq!(
            call_receipt_path_for(&vault, Some(format!("  {}  ", explicit.display()))),
            Some(explicit)
        );
    }

    #[test]
    fn a_missing_call_receipt_log_is_a_warn_not_a_fail() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let path = receipt_path_for(&ctx);
        assert_eq!(
            path,
            dir.path()
                .join("home")
                .join("receipts")
                .join("mcp-call-receipts.jsonl"),
            "the default path is vault-relative, beside the vault file"
        );
        let checked = call_receipts_check_at(&path);
        assert_eq!(checked.name, "call receipts");
        assert_eq!(checked.state, CheckState::Warn);
        assert_eq!(checked.detail, "no call receipts yet");
        assert!(!checked.fixable);
        assert_eq!(
            next_step_for(&checked),
            None,
            "no command verifies or repairs this chain, so no remedy is invented"
        );
    }

    #[test]
    fn a_valid_call_receipt_chain_is_ok_with_its_count() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        write_receipt_chain(&ctx, &valid_receipt_chain());
        let checked = call_receipts_check_at(&receipt_path_for(&ctx));
        assert_eq!(checked.state, CheckState::Ok, "{}", checked.detail);
        assert!(
            checked.detail.contains("2 receipt(s) verified"),
            "{}",
            checked.detail
        );
        assert_eq!(next_step_for(&checked), None);
    }

    #[test]
    fn a_broken_call_receipt_chain_is_fail_at_the_first_bad_seq() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());

        // Editing a stored field breaks that receipt's own hash.
        let tampered = valid_receipt_chain().replacen(
            "\"tool_name\":\"mem_search\"",
            "\"tool_name\":\"mem_search_tampered\"",
            1,
        );
        write_receipt_chain(&ctx, &tampered);
        let checked = call_receipts_check_at(&receipt_path_for(&ctx));
        assert_eq!(checked.state, CheckState::Fail, "{}", checked.detail);
        assert!(
            checked.detail.contains("origin_seq 1"),
            "{}",
            checked.detail
        );
        assert!(
            checked.detail.contains("receipt_hash mismatch"),
            "{}",
            checked.detail
        );
        assert!(!checked.fixable);
        assert_eq!(
            next_step_for(&checked),
            None,
            "audit verify checks a different log; it cannot verify or repair \
             this chain, so no next step is offered for it"
        );

        // Rewriting the second receipt's predecessor link breaks at seq 2.
        let relinked = valid_receipt_chain().replacen(
            "\"origin_seq\":2,\"prev_hash\":\"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee\"",
            "\"origin_seq\":2,\"prev_hash\":\"sha256:0000000000000000000000000000000000000000000000000000000000000000\"",
            1,
        );
        write_receipt_chain(&ctx, &relinked);
        let checked = call_receipts_check_at(&receipt_path_for(&ctx));
        assert_eq!(checked.state, CheckState::Fail, "{}", checked.detail);
        assert!(
            checked.detail.contains("origin_seq 2"),
            "{}",
            checked.detail
        );
        assert!(checked.detail.contains("prev_hash"), "{}", checked.detail);
    }

    #[test]
    fn receipt_chain_status_is_missing_for_an_absent_log() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let status = receipt_chain_status(&receipt_path_for(&ctx));
        assert_eq!(status, ReceiptChainStatus::Missing);
        assert_eq!(status.doctor_severity(), CheckState::Warn);
    }

    #[test]
    fn receipt_chain_status_is_verified_for_a_valid_chain() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        write_receipt_chain(&ctx, &valid_receipt_chain());
        let status = receipt_chain_status(&receipt_path_for(&ctx));
        assert_eq!(status, ReceiptChainStatus::Verified { count: 2 });
        assert_eq!(status.doctor_severity(), CheckState::Ok);
    }

    #[test]
    fn receipt_chain_status_is_broken_for_a_tampered_chain() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let tampered = valid_receipt_chain().replacen(
            "\"tool_name\":\"mem_search\"",
            "\"tool_name\":\"mem_search_tampered\"",
            1,
        );
        write_receipt_chain(&ctx, &tampered);
        let status = receipt_chain_status(&receipt_path_for(&ctx));
        match &status {
            ReceiptChainStatus::Broken { detail } => {
                assert!(detail.contains("origin_seq 1"), "{detail}");
                assert!(detail.contains("receipt_hash mismatch"), "{detail}");
            }
            other => panic!("expected Broken, got {other:?}"),
        }
        assert_eq!(status.doctor_severity(), CheckState::Fail);
    }

    #[test]
    fn a_plain_report_includes_the_auth_row_and_the_summary() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = context(dir.path());
        let outcome = report(&ctx).expect("report");
        let checks = outcome.data["checks"].as_array().expect("checks");
        assert!(
            checks.iter().any(|check| check["name"] == "auth"),
            "plain doctor must carry the auth row: {checks:?}"
        );
        assert!(
            outcome.text.contains("summary   0 fail ·"),
            "the fail/warn summary belongs in the text:\n{}",
            outcome.text
        );
        assert_eq!(
            outcome.exit_code,
            ExitCode::Ok as u8,
            "a fresh fixture carries warns only, so the plain report exits 0:\n{}",
            outcome.text
        );
    }
}
