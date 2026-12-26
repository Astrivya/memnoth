//! Update, install, and uninstall commands for memnoth.
//!
//! This command is a sequence of refusals, and the order is the point: a
//! managed install, a release on another channel, a version that walks the
//! machine backwards, an unsigned release, a digest for some other platform, a
//! checksum that does not match, a binary that does not run — each decided
//! before the step it guards, so a refusal costs nothing and nothing is
//! replaced until every check has passed.
//!
//! Progress is returned as text rather than printed. `println!` in the CLI is
//! harmless and `println!` in the TUI writes over the alternate screen, so the
//! log is the outcome and each front end decides where it goes.

use super::binaries;
use anyhow::{Result, anyhow, bail};
use memnoth_update::{
    Channel, Manifest, UpdateCheckResult, UpdateConfig, check_for_update, detect_managed_install,
    fetch_manifest, fetch_manifest_at, running_from_npm_package,
};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::cli::{InstallArgs, UninstallArgs, UpdateArgs};
use crate::completion::{self, Shell};
use crate::output::{ErrorOutcome, ExitCode, Outcome, confirm};

/// Map an engine or I/O failure into the CLI's error envelope.
fn failure(error: impl std::fmt::Display) -> ErrorOutcome {
    ErrorOutcome::new(ExitCode::Unexpected, error.to_string())
}

/// The release host the one-line installers and `/download` use.
const CANONICAL_DIST_BASE: &str = "https://memnoth.astrivya.ai/dist";

/// The npm command that replaces a package-managed binary with a newer build.
const NPM_UPGRADE_COMMAND: &str = "npm install -g @astrivya/memnoth@latest";

/// The Bun command for the same package-managed upgrade.
const BUN_UPGRADE_COMMAND: &str = "bun add -g @astrivya/memnoth@latest";

/// The configuration every branch shares.
///
/// `MEMNOTH_UPDATE_BASE` exists so a staging host — the same one the installer
/// already accepts — can be tested end to end. Without it the only reachable
/// release host was the production one, which made the update path untestable
/// except in production. The npm launcher passes its environment through
/// untouched, so the same override works for a package install; a stale value
/// in the shell is the other way someone can end up reading an old manifest.
fn config_for(channel: Channel) -> UpdateConfig {
    UpdateConfig {
        channel,
        current_version: env!("CARGO_PKG_VERSION").to_string(),
        // The compiled-in key only. A runtime `MEMNOTH_MINISIGN_PUBKEY` env
        // override would let whoever sets the environment (a folder `.env`,
        // a wrapper script, a CI step) choose the key that "verifies" the
        // release it also serves — verification against a supplied key
        // proves nothing. `option_env!` at compile time is the only door.
        minisign_pubkey: memnoth_update::compiled_in_pubkey(),
        ..Default::default()
    }
}

/// The channel one `mn update` run uses: the flag, else the persisted
/// `[update]` policy, else `stable`. The policy is validated here as well as
/// at config load, because a context built without loading a file (a session,
/// a test) must not carry an uninterpretable channel into the updater.
fn resolve_update_channel(
    explicit: Option<&str>,
    policy: &crate::context::UpdatePolicy,
) -> Result<Channel, ErrorOutcome> {
    policy
        .validate()
        .map_err(|error| ErrorOutcome::usage(error.to_string()))?;
    if let Some(name) = explicit {
        return Channel::parse(name).map_err(|error| ErrorOutcome::usage(error.to_string()));
    }
    if let Some(name) = &policy.channel {
        return Channel::parse(name).map_err(|_| {
            ErrorOutcome::usage(format!(
                "invalid [update] channel '{name}'; must be one of: stable, beta, nightly"
            ))
        });
    }
    Ok(Channel::Stable)
}

/// Execute update verb.
///
/// The download engine has no screen of its own. In the TUI the bytes are
/// handed to the session's progress rail; a plain shell keeps the stderr bar
/// that `lib.rs` switches on. Either way the sink is removed before returning,
/// so a later download cannot inherit this verb's channel.
pub fn execute_update(
    ctx: &crate::context::AppContext,
    args: &UpdateArgs,
) -> Result<Outcome, ErrorOutcome> {
    if ctx.progress_tx.is_some() {
        let ctx = ctx.clone();
        let last = std::sync::Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
        memnoth_update::set_progress_handler(Some(std::sync::Arc::new(
            move |done: u64, total: u64| {
                // One line per ~100 ms: the rail repaints every frame, and a
                // message per 64 KiB would drown it.
                let due = last
                    .lock()
                    .map(|mut at| {
                        let now = std::time::Instant::now();
                        let due = at.is_none_or(|previous| {
                            now.duration_since(previous) >= std::time::Duration::from_millis(100)
                        });
                        if due {
                            *at = Some(now);
                        }
                        due
                    })
                    .unwrap_or(true);
                if due {
                    ctx.progress(format!(
                        "download · {} of {}",
                        memnoth_update::human_size(done),
                        memnoth_update::human_size(total)
                    ));
                }
            },
        )));
    }
    let result = run_update(ctx, args);
    memnoth_update::set_progress_handler(None);
    result
}

fn run_update(
    ctx: &crate::context::AppContext,
    args: &UpdateArgs,
) -> Result<Outcome, ErrorOutcome> {
    let policy = ctx.config.update.clone().unwrap_or_default();
    let channel = resolve_update_channel(args.channel.as_deref(), &policy)?;
    let config = config_for(channel);

    if args.list {
        return list_versions(&config);
    }
    if args.history {
        return show_update_history(&ctx.home);
    }

    if args.rollback {
        let running = env::current_exe().map_err(|error| {
            failure(anyhow::Error::msg(format!(
                "cannot locate the running binary: {error}"
            )))
        })?;

        // The single `.old` slot is still the cheapest way back: it holds the
        // exact bytes the last update replaced and needs no network at all.
        let backup = memnoth_update::backup_path(&running);
        if backup.exists() {
            let restored = memnoth_update::rollback_install(&running).map_err(failure)?;
            let components = restored
                .iter()
                .map(|(name, _)| *name)
                .collect::<Vec<_>>()
                .join(", ");
            let from = restored
                .iter()
                .map(|(_, path)| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            return Ok(Outcome::text(format!(
                "Restored {components} from {from}.\nStart it again to run the previous build."
            )));
        }

        // No slot left — a second update overwrote it, or this machine never
        // took one. Fall back to the release directory: the versions the tree
        // still advertises in `previous_versions` are the sanctioned rollback
        // targets. This is a deliberate downgrade, and `--rollback` is the
        // explicit request for it; everything else the updater checks (the
        // signature, the per-target checksum, the artifact's existence and the
        // version it reports) is checked again before the swap.
        return rollback_from_release(&running, &config, &update_history_path(&ctx.home));
    }

    if args.check {
        return check_update(ctx, &config);
    }

    if let Some(version) = args.version.as_deref() {
        return install_specific_version(&config, version, args, &update_history_path(&ctx.home));
    }

    match check_for_update(&config) {
        Ok(result) if result.update_available => apply(
            &config,
            &result.manifest,
            "latest",
            false,
            args,
            &update_history_path(&ctx.home),
        ),
        Ok(result) => Ok(Outcome::text(status_for(&config, &result))),
        Err(e) => Err(failure(e)),
    }
}

/// Read the versions a release tree still advertises as available for a
/// rollback. This is the manifest's `previous_versions` field — previously a
/// dead text hint in `mn update --check`. It is now the allowlist a downgrade
/// has to name, so an arbitrary version cannot be fetched just because someone
/// typed it.
pub fn available_rollback_versions(config: &UpdateConfig) -> Result<Vec<String>> {
    let latest = fetch_manifest(config, config.channel)?;
    Ok(latest
        .previous_versions
        .iter()
        .map(|entry| entry.version.trim_start_matches('v').to_string())
        .collect())
}

/// The newest version in `versions`, compared with the updater's own semver
/// policy rather than a string sort (`0.1.10` must sort above `0.1.9`).
/// `check_version_policy(b, a, false)` is `Ok` exactly when `a >= b`.
fn newest_version(versions: &[String]) -> Option<String> {
    versions
        .iter()
        .max_by(|a, b| {
            if memnoth_update::check_version_policy(b, a, false).is_ok() {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Less
            }
        })
        .cloned()
}

/// Roll back without a `.old` slot by picking the newest version the release
/// tree still advertises and installing it with the full verification path.
///
/// `--rollback` is itself the explicit request for a downgrade, which is why
/// `allow_downgrade` is true here. The choice is still bounded by
/// `previous_versions` and every authenticity check still runs.
fn rollback_from_release(
    current_exe: &Path,
    config: &UpdateConfig,
    history_path: &Path,
) -> Result<Outcome, ErrorOutcome> {
    let available = available_rollback_versions(config).map_err(failure)?;
    let Some(target) = newest_version(&available) else {
        return Err(ErrorOutcome::usage(format!(
            "no previous binary at {} and no previous versions are advertised by {} — \
             nothing to roll back to",
            memnoth_update::backup_path(current_exe).display(),
            config.dist_base_url
        )));
    };
    rollback_to_version_with_history(
        current_exe,
        config,
        &target,
        true,
        false,
        Some(history_path),
    )
    .map_err(failure)?;
    Ok(Outcome::text(format!(
        "Rolled back to memnoth {target} from the release directory.\n\
         Start it again to run that build. Available versions: {}",
        available.join(", ")
    )))
}

/// Install a previously released version selected from the release directory.
///
/// This is the version picker that closes the gap left by the single `<exe>.old`
/// slot. A version is a valid rollback target only when `latest/manifest.json`
/// lists it in `previous_versions`; a name outside that list is refused, so
/// rollback cannot become a way to fetch an arbitrary artifact. The chosen
/// version's own manifest is then read and handed to `apply_update_to`, which
/// re-checks the signature, the per-target checksum, that an artifact exists for
/// this platform, and that the unpacked binary answers the promised version
/// *before* it swaps. Every one of those failures is fail-closed.
///
/// `allow_downgrade` gates the version policy: rolling back to an older build
/// is refused unless the caller was explicit (`--force`/`--yes`, or the
/// `--rollback` verb itself). `no_verify` mirrors the rest of the update API;
/// the normal path passes `false` so the signature is always checked.
pub fn rollback_to_version(
    current_exe: &Path,
    config: &UpdateConfig,
    version: &str,
    allow_downgrade: bool,
    no_verify: bool,
) -> Result<()> {
    rollback_to_version_with_history(
        current_exe,
        config,
        version,
        allow_downgrade,
        no_verify,
        None,
    )
}

/// [`rollback_to_version`] with history recording: a successful rollback
/// appends a `kind: "rollback"` entry to `history_path` when one is given.
fn rollback_to_version_with_history(
    current_exe: &Path,
    config: &UpdateConfig,
    version: &str,
    allow_downgrade: bool,
    no_verify: bool,
    history_path: Option<&Path>,
) -> Result<()> {
    let wanted = version.trim().trim_start_matches('v').to_string();
    if wanted.is_empty() {
        bail!("no version was given for the rollback");
    }

    // `previous_versions` is the authority, not the text hint it used to be.
    let latest = fetch_manifest(config, config.channel)?;
    let is_advertised = latest
        .previous_versions
        .iter()
        .any(|entry| entry.version.trim().trim_start_matches('v') == wanted);
    if !is_advertised {
        bail!(
            "version {wanted} is not in this release's previous_versions; \
             refusing to fetch an unlisted artifact"
        );
    }

    // dist.sh publishes each release under `v<version>/` (and some hosts under
    // the bare version). Try both, exactly as a deliberate `--version` does.
    let mut last_error = None;
    let mut chosen = None;
    for dir in [format!("v{wanted}"), wanted.clone()] {
        match fetch_manifest_at(&config.dist_base_url, &dir) {
            Ok(manifest) => {
                if manifest.version.trim_start_matches('v') != wanted {
                    bail!(
                        "the manifest at {dir} describes {} instead of {wanted}",
                        manifest.version
                    );
                }
                chosen = Some((dir, manifest));
                break;
            }
            Err(error) => last_error = Some(error),
        }
    }
    let (dir, manifest) = chosen.ok_or_else(|| {
        anyhow!(
            "no release directory for version {wanted} at {}: {}",
            config.dist_base_url,
            last_error.map(|e| e.to_string()).unwrap_or_default()
        )
    })?;

    if manifest.channel != config.channel {
        bail!(
            "version {wanted} is on the {} channel, but {} was requested",
            manifest.channel.dist_subdir(),
            config.channel.dist_subdir()
        );
    }

    // Fail closed on a downgrade unless the caller asked for it explicitly.
    memnoth_update::check_version_policy(
        &config.current_version,
        &manifest.version,
        allow_downgrade,
    )?;

    // `explicit = true` is safe here: the downgrade decision was just made
    // above. `apply_update_to` still runs signature (unless no_verify),
    // checksum, target-platform and `--version` checks before swapping.
    memnoth_update::apply_update_to(current_exe, config, &manifest, true, &dir, no_verify)?;

    // The rollback has landed, so a history write that fails must not turn it
    // into an error — the same bargain `apply` makes for its cache. Only a
    // successful rollback reaches this line, so a refused one records nothing.
    if let Some(path) = history_path {
        let _ = record_rollback_history(path, &manifest.version, manifest.channel.dist_subdir());
    }

    Ok(())
}

/// What kind of change one history line records.
const HISTORY_KIND_UPDATE: &str = "update";
const HISTORY_KIND_ROLLBACK: &str = "rollback";

fn default_history_kind() -> String {
    HISTORY_KIND_UPDATE.to_string()
}

/// One successful update or rollback, as recorded by [`append_update_history`].
///
/// `kind` was added after the first history files were written, so it defaults
/// to `"update"` when a line has no `kind` field: every line written before
/// rollbacks were recorded still reads as the update it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UpdateHistoryEntry {
    version: String,
    channel: String,
    applied_at: String,
    #[serde(default = "default_history_kind")]
    kind: String,
}

impl UpdateHistoryEntry {
    fn is_rollback(&self) -> bool {
        self.kind.trim().eq_ignore_ascii_case(HISTORY_KIND_ROLLBACK)
    }

    /// The canonical kind: a rollback, or an update for anything else —
    /// including a line written before `kind` existed.
    fn normalized_kind(&self) -> &'static str {
        if self.is_rollback() {
            HISTORY_KIND_ROLLBACK
        } else {
            HISTORY_KIND_UPDATE
        }
    }
}

/// Where recorded updates live: one JSON object per line beside the config,
/// appended to, never rewritten.
fn update_history_path(home: &Path) -> PathBuf {
    home.join("update-history.jsonl")
}

fn append_update_history(path: &Path, entry: &UpdateHistoryEntry) -> Result<()> {
    use std::io::Write as _;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{}", serde_json::to_string(entry)?)?;
    Ok(())
}

fn load_update_history(path: &Path) -> Result<Vec<UpdateHistoryEntry>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    for (index, line) in fs::read_to_string(path)?.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut entry: UpdateHistoryEntry = serde_json::from_str(line).map_err(|error| {
            anyhow!(
                "{} line {} is not a recorded update: {error}",
                path.display(),
                index + 1
            )
        })?;
        entry.kind = entry.normalized_kind().to_string();
        entries.push(entry);
    }
    Ok(entries)
}

fn record_update_history(path: &Path, version: &str, channel: &str) -> Result<()> {
    record_history(path, version, channel, HISTORY_KIND_UPDATE)
}

fn record_rollback_history(path: &Path, version: &str, channel: &str) -> Result<()> {
    record_history(path, version, channel, HISTORY_KIND_ROLLBACK)
}

fn record_history(path: &Path, version: &str, channel: &str, kind: &str) -> Result<()> {
    append_update_history(
        path,
        &UpdateHistoryEntry {
            version: version.trim_start_matches('v').to_string(),
            channel: channel.to_string(),
            applied_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            kind: kind.to_string(),
        },
    )
}

/// The history `--history` shows: the append-only file when it has entries,
/// otherwise the single `installed_version` the updater's cache already kept
/// in `update.json` from before this file existed. That fallback entry has no
/// channel or time to claim, so both stay empty rather than invented.
fn load_history_for_home(home: &Path) -> Result<Vec<UpdateHistoryEntry>> {
    let entries = load_update_history(&update_history_path(home))?;
    if !entries.is_empty() {
        return Ok(entries);
    }
    #[derive(Deserialize)]
    struct Cached {
        installed_version: Option<String>,
    }
    if let Ok(text) = fs::read_to_string(home.join("update.json"))
        && let Ok(cached) = serde_json::from_str::<Cached>(&text)
        && let Some(version) = cached
            .installed_version
            .filter(|version| !version.trim().is_empty())
    {
        return Ok(vec![UpdateHistoryEntry {
            version,
            channel: String::new(),
            applied_at: String::new(),
            kind: default_history_kind(),
        }]);
    }
    Ok(Vec::new())
}

fn format_update_history(
    entries: &[UpdateHistoryEntry],
    history_path: &Path,
) -> (String, serde_json::Value) {
    let data = serde_json::json!({
        "history_path": history_path.display().to_string(),
        "entries": entries,
    });
    if entries.is_empty() {
        return (
            format!(
                "No updates have been recorded on this machine yet.\nHistory file: {}",
                history_path.display()
            ),
            data,
        );
    }
    let mut lines = vec!["Updates recorded on this machine:".to_string()];
    for entry in entries {
        let when = if entry.applied_at.is_empty() {
            "unknown time"
        } else {
            entry.applied_at.as_str()
        };
        let kind = entry.normalized_kind();
        if entry.channel.is_empty() {
            lines.push(format!("  {when}  {kind}  {}", entry.version));
        } else {
            lines.push(format!(
                "  {when}  {kind}  {}  (channel: {})",
                entry.version, entry.channel
            ));
        }
    }
    (lines.join("\n"), data)
}

fn show_update_history(home: &Path) -> Result<Outcome, ErrorOutcome> {
    let entries = load_history_for_home(home).map_err(failure)?;
    let (text, data) = format_update_history(&entries, &update_history_path(home));
    Ok(Outcome::new("update.history", text, data))
}

/// `mn update --list`: what this release host advertises, from the same
/// manifest `--check` reads — the latest build plus its `previous_versions`.
fn list_versions(config: &UpdateConfig) -> Result<Outcome, ErrorOutcome> {
    let manifest = fetch_manifest(config, config.channel).map_err(failure)?;
    let (text, data) = format_version_list(&config.current_version, &manifest);
    Ok(Outcome::new("update.list", text, data))
}

fn format_version_list(current: &str, manifest: &Manifest) -> (String, serde_json::Value) {
    let channel = manifest.channel.dist_subdir();
    let mut versions = vec![manifest.version.trim_start_matches('v').to_string()];
    versions.extend(
        manifest
            .previous_versions
            .iter()
            .map(|entry| entry.version.trim_start_matches('v').to_string()),
    );
    let data = serde_json::json!({
        "current_version": current,
        "latest_version": manifest.version,
        "channel": channel,
        "versions": versions,
        "previous_versions": manifest
            .previous_versions
            .iter()
            .map(|entry| serde_json::json!({"version": entry.version, "url": entry.url}))
            .collect::<Vec<_>>(),
    });

    let mut lines = vec![
        format!("Available versions (channel: {channel}):"),
        format!("  current  {current}"),
        format!("  latest   {}", manifest.version),
    ];
    if manifest.previous_versions.is_empty() {
        lines.push(String::new());
        lines.push("Previous versions: none are advertised by this release host.".to_string());
    } else {
        lines.push(String::new());
        lines.push("Previous versions:".to_string());
        for entry in &manifest.previous_versions {
            lines.push(format!("  {} → {}", entry.version, entry.url));
        }
    }
    (lines.join("\n"), data)
}

/// Execute install verb.
///
/// Installs the build that is running: the executable is copied to the
/// destination both installers use, the `mn` alias is made beside it, and the
/// MCP server that shipped next to this binary travels with it. Nothing is
/// downloaded. The release installer is the route for a machine with no
/// memnoth at all, and `mn update` is the route for an installed build; a
/// downloader here would be a third answer about checksums and platform
/// artifacts, and the build a person is already running is the one thing
/// neither of those can install.
pub fn execute_install(
    _ctx: &crate::context::AppContext,
    args: &InstallArgs,
) -> Result<Outcome, ErrorOutcome> {
    let current = env::current_exe().map_err(failure)?;
    let install_dir = default_install_dir()?;
    let installed = install_into(&current, &install_dir, args.force)?;

    let on_path = env::var_os("PATH")
        .is_some_and(|paths| env::split_paths(&paths).any(|entry| entry == install_dir));

    let body = if installed.is_empty() {
        format!(
            "memnoth is already installed at {}\n\n\
             Nothing was copied. Pass --force to install this build over it.",
            install_dir.display()
        )
    } else {
        format!(
            "Installed this build into {}:\n  {}\n\n\
             Your vault and sessions were not touched.",
            install_dir.display(),
            installed.join("\n  ")
        )
    };

    let path_note = if on_path {
        String::new()
    } else {
        #[cfg(windows)]
        {
            format!(
                "\n\n{} is not on PATH. Add it to your user PATH so `memnoth` \
                 and `mn` work from any shell.",
                install_dir.display()
            )
        }
        #[cfg(not(windows))]
        {
            format!(
                "\n\n{} is not on PATH. Add it:\n  export PATH=\"{}:$PATH\"",
                install_dir.display(),
                install_dir.display()
            )
        }
    };

    Ok(Outcome::text(format!("{body}{path_note}")))
}

/// Where an install goes: the same default both installers use, overridable the
/// same way they allow.
pub fn default_install_dir() -> Result<PathBuf, ErrorOutcome> {
    if let Some(dir) = env::var_os("MEMNOTH_INSTALL_DIR").filter(|dir| !dir.is_empty()) {
        return Ok(PathBuf::from(dir));
    }

    #[cfg(windows)]
    let default =
        env::var_os("LOCALAPPDATA").map(|base| PathBuf::from(base).join("memnoth").join("bin"));
    #[cfg(not(windows))]
    let default = env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("bin"));

    default.ok_or_else(|| {
        ErrorOutcome::usage(
            "could not determine a default install directory; set MEMNOTH_INSTALL_DIR",
        )
    })
}

/// Copy this build, its alias, and its companion server into `install_dir`.
///
/// The copy is staged and renamed rather than written in place: a shell that
/// looks during the copy must not find half a binary at the installed name. An
/// existing install is replaced only with `--force`, because the build there
/// may be the one a session is running.
fn install_into(
    current: &Path,
    install_dir: &Path,
    force: bool,
) -> Result<Vec<String>, ErrorOutcome> {
    let suffix = env::consts::EXE_SUFFIX;
    let binary = install_dir.join(format!("memnoth{suffix}"));
    let running_here =
        binary.exists() && fs::canonicalize(&binary).ok() == fs::canonicalize(current).ok();

    if binary.exists() && !running_here && !force {
        return Err(ErrorOutcome::usage(format!(
            "already installed at {}; pass --force to replace it",
            binary.display()
        )));
    }

    fs::create_dir_all(install_dir).map_err(failure)?;
    let mut installed = Vec::new();

    if !running_here {
        install_copy(current, &binary)?;
        installed.push(file_label(&binary, install_dir));
    }

    installed.push(install_alias(&binary, install_dir)?);

    let server_name = format!("memnoth-mcp{suffix}");
    let server = current.parent().map(|dir| dir.join(&server_name));
    let server_here = install_dir.join(&server_name);
    if let Some(server) = server
        && server.exists()
        && server != server_here
    {
        fs::copy(&server, &server_here).map_err(failure)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&server_here, fs::Permissions::from_mode(0o755))
                .map_err(failure)?;
        }
        installed.push(server_name);
    }

    Ok(installed)
}

/// Put `source` at `destination`, keeping any image the system will not let go.
///
/// The copy is staged beside the destination and renamed, so a shell never
/// finds half a binary. Windows refuses to delete an image a process is running
/// from, but it allows the name to be renamed: the running session keeps its
/// handle and the next launch gets the new build. A delete would fail with
/// `Access is denied` — which is what an install over a live session is.
fn install_copy(source: &Path, destination: &Path) -> Result<(), ErrorOutcome> {
    let name = destination
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "memnoth".to_string());
    let staging = destination.with_file_name(format!(".{name}.new"));
    let _ = fs::remove_file(&staging);
    fs::copy(source, &staging).map_err(failure)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o755)).map_err(failure)?;
    }
    if destination.exists() {
        #[cfg(windows)]
        {
            let backup = destination.with_file_name(format!("{name}.old"));
            let _ = fs::remove_file(&backup);
            if fs::rename(destination, &backup).is_err() {
                let aside =
                    destination.with_file_name(format!("{name}.old-{}", crate::session::now_ms()));
                fs::rename(destination, &aside).map_err(failure)?;
            }
        }
        #[cfg(not(windows))]
        fs::remove_file(destination).map_err(failure)?;
    }
    fs::rename(&staging, destination).map_err(failure)?;
    Ok(())
}

/// The short name, beside the installed binary.
///
/// Unix gets the relative symlink the shell installer makes — one file to
/// update. Windows gets the `mn.ps1` forwarding script the PowerShell
/// installer makes; there is no symlink to create and copying the executable
/// again would double what an upgrade has to replace.
fn install_alias(binary: &Path, install_dir: &Path) -> Result<String, ErrorOutcome> {
    #[cfg(unix)]
    {
        let alias = install_dir.join("mn");
        let _ = fs::remove_file(&alias);
        if std::os::unix::fs::symlink("memnoth", &alias).is_err() {
            use std::os::unix::fs::PermissionsExt;
            fs::copy(binary, &alias).map_err(failure)?;
            fs::set_permissions(&alias, fs::Permissions::from_mode(0o755)).map_err(failure)?;
        }
        Ok("mn (points at memnoth)".to_string())
    }
    #[cfg(windows)]
    {
        // A copy, not a script: `mn` typed in cmd or PowerShell finds an .exe
        // on PATH, while a .ps1 needs its extension. This is the name the
        // previous installs already have, so the new build replaces it.
        let alias = install_dir.join(format!("mn{}", env::consts::EXE_SUFFIX));
        install_copy(binary, &alias)?;
        Ok(format!("mn{} (same build)", env::consts::EXE_SUFFIX))
    }
}

/// Execute uninstall verb.
///
/// Removes the local binaries and shell completions, and removes config.
/// Vault data (`~/.memnoth` — vault.db, sessions, audit logs, coord.db) is
/// always preserved, regardless of `--keep-state`.
pub fn execute_uninstall(
    ctx: &crate::context::AppContext,
    args: &UninstallArgs,
) -> Result<Outcome, ErrorOutcome> {
    // Ask before anything else. A remote uninstaller URL, a managed-install
    // error, or a local removal are all answers to a destructive request; with
    // no terminal there is nobody to ask, so a piped run refuses with exit 2
    // instead of blocking or proceeding.
    // A dry run removes nothing, so it never asks: treating it like `--yes`
    // here keeps `uninstall --dry-run` usable from a pipe.
    if !confirm(
        "Uninstall memnoth from this machine? Your vault and sessions are kept.",
        args.yes || args.dry_run,
    )? {
        return Ok(Outcome::new(
            "uninstall",
            "Cancelled; nothing was removed.
",
            serde_json::json!({ "cancelled": true }),
        ));
    }

    // The release manifest's `uninstall` URL used to short-circuit this verb:
    // a published uninstall page turned `mn uninstall` into a message that
    // removed nothing. Removing what is actually on this machine is the local
    // command's job, so the network is not consulted at all.
    let current_exe = env::current_exe().map_err(failure)?;

    if let Some(manager) = detect_managed_install() {
        return Err(ErrorOutcome::usage(format!(
            "memnoth is managed by {}. Use {} to uninstall.",
            manager, manager
        )));
    }
    let install_dir = current_exe
        .parent()
        .ok_or_else(|| ErrorOutcome::usage("Could not determine install directory"))?
        .to_path_buf();

    // Everything the installer and the updater put here: both names, the MCP
    // server the installer places beside them, the Windows `mn` alias, and the
    // `.old` copy an update keeps for rollback. Names that are not present are
    // skipped, so a partial install still uninstalls cleanly.
    let installed = installed_files(&install_dir);

    if args.dry_run {
        let mut would_remove: Vec<String> = installed
            .iter()
            .map(|path| file_label(path, &install_dir))
            .collect();
        for shell in COMPLETION_SHELLS {
            if let Ok(path) = completion::completion_path(shell)
                && path.exists()
            {
                would_remove.push(format!("completion ({shell:?})"));
            }
        }
        if !args.keep_state && ctx.home.join("config.toml").exists() {
            would_remove.push("config".to_string());
        }
        if install_dir.is_dir() {
            would_remove.push("the install directory, once it is empty".to_string());
        }
        let summary = if would_remove.is_empty() {
            "nothing".to_string()
        } else {
            would_remove.join(", ")
        };
        return Ok(Outcome::new(
            "uninstall.dry_run",
            format!("Would uninstall: {summary}\nNothing was removed.\n"),
            serde_json::json!({"dry_run": true}),
        ));
    }

    let mut removed: Vec<String> = Vec::new();

    for shell in COMPLETION_SHELLS {
        if let Ok(path) = completion::completion_path(shell)
            && path.exists()
        {
            fs::remove_file(&path).map_err(failure)?;
            removed.push(format!("completion ({shell:?})"));
        }
    }

    // The vault (`ctx.home` — `~/.memnoth`) holds vault.db, sessions,
    // audit logs and coord.db. Only config.toml is removed; vault data is
    // always preserved, regardless of --keep-state.
    if !args.keep_state {
        let config_path = ctx.home.join("config.toml");
        if config_path.exists() {
            fs::remove_file(&config_path).map_err(failure)?;
            removed.push("config".to_string());
        }
    }

    removed.extend(remove_installation(&installed, &install_dir, &current_exe)?);

    // A PATH entry pointing at a directory that no longer exists is harmless
    // but confusing. Rewriting the user's PATH from here is not: on Windows it
    // is a registry value whose type preserves other tools' `%VAR%` expansions,
    // and a shell one-liner would flatten them. The entry is named, not edited.
    let still_on_path = env::var_os("PATH")
        .is_some_and(|paths| env::split_paths(&paths).any(|entry| entry == install_dir));

    Ok(Outcome::text(format!(
        "Uninstalled: {}\nInstall directory: {}{}",
        if removed.is_empty() {
            "nothing (the binary is not in this directory)".to_string()
        } else {
            removed.join(", ")
        },
        install_dir.display(),
        if still_on_path {
            "\n\nThe install directory is still on PATH; remove that entry if you want it gone."
        } else {
            ""
        }
    )))
}

/// The shells completions may have been written for.
const COMPLETION_SHELLS: [Shell; 5] = [
    Shell::Bash,
    Shell::Zsh,
    Shell::Fish,
    Shell::PowerShell,
    Shell::Elvish,
];

/// Files an install of this product owns in its directory.
///
/// The installed names carry the platform's executable suffix: on Windows the
/// file is `memnoth.exe`, and looking for `memnoth` removed nothing and then
/// reported success. `memnoth-mcp` is installed beside the CLI by both
/// installers; `.old` is the copy `memnoth_update::backup_path` keeps for
/// `update --rollback`; `mn.ps1` and `mn.cmd` are the Windows aliases
/// (`install.ps1` emits both: a `.ps1` is invisible to cmd, so `mn.cmd`
/// carries the short name there).
fn installed_files(install_dir: &Path) -> Vec<PathBuf> {
    let suffix = env::consts::EXE_SUFFIX;
    let mut names: Vec<String> = Vec::new();
    for name in ["memnoth", "mn", "memnoth-mcp"] {
        names.push(format!("{name}{suffix}"));
        names.push(format!("{name}{suffix}.old"));
    }
    names.push("mn.ps1".to_string());
    names.push("mn.cmd".to_string());
    names
        .into_iter()
        .map(|name| install_dir.join(name))
        .filter(|path| path.exists())
        .collect()
}

/// The part of a path worth printing, relative to the heading below it.
fn file_label(path: &Path, install_dir: &Path) -> String {
    path.strip_prefix(install_dir)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Remove every file, then every directory the removal left empty.
///
/// The `memnoth` parent the Windows installer creates by default
/// (`%LOCALAPPDATA%\memnoth\bin`) goes too, and only when it is empty. A shared
/// destination — the unix default is `~/.local/bin` — is left alone as soon as
/// anything else lives in it, and never with `/S`: another tool's file is not
/// ours to delete to get rid of ours.
fn remove_installation(
    files: &[PathBuf],
    install_dir: &Path,
    running: &Path,
) -> Result<Vec<String>, ErrorOutcome> {
    let mut removed = Vec::new();
    let mut deferred: Vec<&Path> = Vec::new();

    for path in files {
        // Only Windows locks images that a process is running from; elsewhere
        // the running binary is unlinked like any other file. On Windows the
        // MCP server can be held by an editor and an `.old` copy by another
        // CLI, so any permission-denied removal is deferred, not just our own
        // image. One deferred helper then cleans up all of them after exit.
        if cfg!(windows) && path == running {
            deferred.push(path);
            continue;
        }
        match fs::remove_file(path) {
            Ok(()) => removed.push(file_label(path, install_dir)),
            Err(error) if cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied => {
                deferred.push(path);
            }
            Err(error) => return Err(failure(error)),
        }
    }

    if !deferred.is_empty() {
        // The locked files cannot go before their processes exit, and neither
        // can the directory that holds them, so one helper does both after.
        let mut dirs = vec![install_dir.to_path_buf()];
        if let Some(parent) = install_dir.parent()
            && parent
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("memnoth"))
        {
            dirs.push(parent.to_path_buf());
        }
        defer_removal(&deferred, &dirs)?;
        for path in &deferred {
            removed.push(file_label(path, install_dir));
        }
        removed.push("install directory (after this process exits)".to_string());
    } else {
        for dir in empty_dirs_to_remove(install_dir) {
            fs::remove_dir(&dir).map_err(failure)?;
            removed.push(if dir == install_dir {
                "install directory".to_string()
            } else {
                dir.display().to_string()
            });
        }
    }

    Ok(removed)
}

/// Directories the removal leaves empty, deepest first.
///
/// The parent of the install directory counts only when it is the installer's
/// own `memnoth` directory and removing the child empties it — checking the
/// parent before the child is gone would always find the child inside.
fn empty_dirs_to_remove(install_dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut dir = install_dir.to_path_buf();
    loop {
        let Ok(entries) = fs::read_dir(&dir) else {
            break;
        };
        let children: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        let emptied_by_us = match (children.as_slice(), dirs.last()) {
            ([], _) => true,
            ([only], Some(next)) => only == next,
            _ => false,
        };
        if !emptied_by_us {
            break;
        }
        dirs.push(dir.clone());
        if dirs.len() >= 2 {
            break;
        }
        let Some(parent) = dir.parent() else {
            break;
        };
        if !parent
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("memnoth"))
        {
            break;
        }
        dir = parent.to_path_buf();
    }
    dirs
}

/// The command line a deferred uninstall runs after this process exits.
///
/// Every locked file is retried for a few seconds: an MCP client can hold the
/// server open longer than the old single `ping -n 3` waited, and a second CLI
/// can hold an `.old` copy. `rd /Q` removes the directory only once it is
/// empty, so a file that is still locked leaves the directory in place rather
/// than taking anything else with it.
#[cfg(any(windows, test))]
fn deferred_removal_script(files: &[&Path], dirs: &[PathBuf]) -> String {
    let mut script = String::from("ping -n 2 127.0.0.1 >NUL");
    for file in files {
        script.push_str(&format!(
            " & for /L %i in (1,1,30) do @(if exist \"{0}\" del /F /Q \"{0}\" & ping -n 1 127.0.0.1 >NUL)",
            file.display()
        ));
    }
    for dir in dirs {
        script.push_str(&format!(" & rd /Q \"{}\"", dir.display()));
    }
    script
}

/// Delete files a live process is holding (and the directories they block)
/// after this process exits. The updater's rollback uses the same shape: a
/// short-lived shell with a wait long enough for the image handle to close.
#[cfg(windows)]
fn defer_removal(files: &[&Path], dirs: &[PathBuf]) -> Result<(), ErrorOutcome> {
    use std::os::windows::process::CommandExt;
    let script = deferred_removal_script(files, dirs);
    std::process::Command::new("cmd")
        .arg("/C")
        .raw_arg(script)
        .spawn()
        .map_err(|error| failure(anyhow::Error::from(error)))?;
    Ok(())
}

#[cfg(not(windows))]
fn defer_removal(_files: &[&Path], _dirs: &[PathBuf]) -> Result<(), ErrorOutcome> {
    Ok(())
}

fn check_update(
    ctx: &crate::context::AppContext,
    config: &UpdateConfig,
) -> Result<Outcome, ErrorOutcome> {
    match check_for_update(config) {
        Ok(result) if result.update_available => {
            let manifest = &result.manifest;
            let mut previous = String::new();
            if !manifest.previous_versions.is_empty() {
                previous = format!(
                    "\n\nPrevious versions still available:\n{}",
                    manifest
                        .previous_versions
                        .iter()
                        .map(|p| format!("  {} → {}", p.version, p.url))
                        .collect::<Vec<_>>()
                        .join("\n")
                );
            }
            let installed = crate::components::installed(ctx);
            let mcp_now = installed
                .iter()
                .find(|row| row.name == "mcp")
                .and_then(|row| row.version.clone())
                .unwrap_or_else(|| "not installed".to_string());
            let components = format!(
                "Components this update replaces:\n  \
                 cli, kg, vault  {} → {}  (one CLI binary)\n  \
                 mcp             {} → {}  (bundled server)",
                config.current_version, manifest.version, mcp_now, manifest.version
            );
            let policy = ctx.config.update.clone().unwrap_or_default();
            let policy_line = format!(
                "Update policy: channel {}, pin {}, auto-apply {} (stored only; \
                 this build never applies an update by itself)",
                config.channel.dist_subdir(),
                policy.pin_version.as_deref().unwrap_or("(none)"),
                if policy.auto_apply_enabled() {
                    "on"
                } else {
                    "off"
                }
            );
            Ok(Outcome::new(
                "update.check",
                format!(
                    "Update available: {} → {} (channel: {})\nPublished: {}\n\n{}{}\n\n\
                     {}\n\n{}\n\nRun `memnoth update` to install it.",
                    config.current_version,
                    manifest.version,
                    manifest.channel.dist_subdir(),
                    manifest.published_at.format("%Y-%m-%d %H:%M UTC"),
                    manifest.notes.as_deref().unwrap_or("No release notes"),
                    previous,
                    components,
                    policy_line
                ),
                serde_json::json!({
                    "current_version": config.current_version,
                    "latest_version": manifest.version,
                    "channel": manifest.channel.dist_subdir(),
                    "components": ["cli", "kg", "vault", "mcp"],
                    "update_policy": {
                        "channel": config.channel.dist_subdir(),
                        "pin_version": policy.pin_version,
                        "auto_apply": policy.auto_apply_enabled(),
                    },
                }),
            ))
        }
        Ok(result) => Ok(Outcome::text(status_for(config, &result))),
        Err(e) => Err(failure(e)),
    }
}

/// Fetch one release by name and install it.
///
/// The directory is `v<version>` in the published bundle and the plain version
/// on some static hosts, so both are tried before giving up. Naming a version
/// is what makes a downgrade deliberate, which is why `explicit` is true here
/// and only here.
fn install_specific_version(
    config: &UpdateConfig,
    version: &str,
    args: &UpdateArgs,
    history_path: &Path,
) -> Result<Outcome, ErrorOutcome> {
    let bare = version.trim().trim_start_matches('v').to_string();
    let mut last_error = None;
    for dir in [format!("v{bare}"), bare.clone()] {
        match fetch_manifest_at(&config.dist_base_url, &dir) {
            Ok(manifest) => {
                if manifest.version.trim_start_matches('v') != bare {
                    return Err(ErrorOutcome::usage(format!(
                        "the manifest at {dir} describes {} instead of {bare}",
                        manifest.version
                    )));
                }
                return apply(config, &manifest, &dir, true, args, history_path);
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(failure(anyhow!(
        "no release named {version} at {}: {}",
        config.dist_base_url,
        last_error.map(|e| e.to_string()).unwrap_or_default()
    )))
}

/// Refuse what can be refused without the artifact, then hand the verified
/// release to the update engine.
fn apply(
    config: &UpdateConfig,
    manifest: &Manifest,
    artifact_dir: &str,
    explicit: bool,
    args: &UpdateArgs,
    history_path: &Path,
) -> Result<Outcome, ErrorOutcome> {
    if let Some(manager) = detect_managed_install()
        && !args.no_verify
    {
        return Err(ErrorOutcome::usage(format!(
            "memnoth is managed by {manager}. Use {manager} to update, or pass --no-verify to override."
        )));
    }

    // A release channel is a promise about what the artifact is. Installing a
    // stable build someone asked for by beta name would be a silent lie about
    // which channel is on the machine.
    if manifest.channel != config.channel {
        return Err(ErrorOutcome::usage(format!(
            "this release is on the {} channel, but {} was requested",
            manifest.channel.dist_subdir(),
            config.channel.dist_subdir()
        )));
    }

    let applied =
        memnoth_update::apply_update(config, manifest, explicit, artifact_dir, args.no_verify)
            .map_err(failure)?;
    // A cache failure is not an update failure: the binaries are already in
    // place. The only cost is that the next launch may repeat the notice.
    let _ = memnoth_update::record_installed_version(&applied.version);
    // Same bargain as the cache above: the binaries are already in place, so
    // a history write that fails must not turn a landed update into an error.
    let _ = record_update_history(
        history_path,
        &applied.version,
        manifest.channel.dist_subdir(),
    );
    // The swap already refreshes the sibling alias; do it once more from the
    // canonical running path so a symlinked `mn` invocation cannot leave its
    // copy-alias (`mn.exe` on Windows) on the previous build. Best-effort:
    // the update has landed either way.
    if let Ok(running) = env::current_exe()
        && let Ok(canonical) = fs::canonicalize(&running)
    {
        let _ = memnoth_update::refresh_sibling_alias(&canonical);
    }
    let components = applied.components();
    let installed = components.join(", ");
    let shadow_note = env::current_exe()
        .ok()
        .and_then(|running| binaries::shadow_warning(&running));
    let mut text = format!(
        "Updated {installed} to memnoth {} (channel: {}){}\n\n\
         This process is the old binary until it exits. Run \
         `memnoth version --components` to confirm what is now installed, \
         then restart any open session.",
        applied.version,
        manifest.channel.dist_subdir(),
        if args.no_verify {
            "\nThe release signature was not checked (--no-verify); the artifact checksum was."
        } else {
            ""
        }
    );
    if let Some(note) = &shadow_note {
        text.push_str("\n\n");
        text.push_str(note);
    }
    let mut data = serde_json::json!({
        "installed_version": applied.version,
        "channel": manifest.channel.dist_subdir(),
        "components": components,
    });
    if let Some(note) = shadow_note {
        data["path_warning"] = serde_json::json!(note);
    }

    Ok(Outcome::new("update", text, data))
}

/// Whether a plain shell should ask about releases after this verb.
///
/// The TUI has its own notice on the home screen. In a terminal a person who
/// only runs `mn` verbs would otherwise never hear about a release until they
/// thought to ask. The gate keeps that notice off pipes, JSON, and the two
/// verbs that already talk about versions — a notice before `mn version` is
/// noise, and one before `mn update` is an answer to a question not asked.
pub fn wants_shell_notice(verb: &crate::cli::Verb, interactive: bool, json: bool) -> bool {
    interactive
        && !json
        && !matches!(
            verb,
            crate::cli::Verb::Update(_)
                | crate::cli::Verb::Version(_)
                | crate::cli::Verb::Completion(_)
                | crate::cli::Verb::Help(_)
        )
}

/// One sentence about a newer release, for a screen that has already opened.
///
/// `None` for every reason there is nothing to say: an opted-out machine, an
/// install a package manager owns, a release host that cannot be reached, and
/// the ordinary case of being current. A launch is never slower or noisier
/// because of this, and the day-long cache in [`memnoth_update::passive_check`]
/// is what keeps it from asking the network on every start.
///
/// `MEMNOTH_UPDATE_BASE` decides where the answer comes from, so a release
/// staged in a directory on this machine exercises the same path a published
/// one does.
pub fn passive_notice(channel: Channel) -> Option<UpdateNotice> {
    let config = config_for(channel);
    // A managed install is not ours to replace: the package manager would put
    // its copy back, so the notice would be advice nobody can take.
    if detect_managed_install().is_some() {
        return None;
    }
    let found = memnoth_update::passive_check(&config).ok()??;
    if !found.update_available {
        return None;
    }
    Some(UpdateNotice {
        current: found.current_version.to_string(),
        latest: found.latest_version.to_string(),
    })
}

/// A newer release, for both the transcript and the home masthead.
///
/// The masthead needs the version number without parsing the sentence back out
/// of prose, so the check returns the two facts and the sentence is rendered by
/// [`UpdateNotice::text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateNotice {
    pub current: String,
    pub latest: String,
}

impl UpdateNotice {
    pub fn text(&self) -> String {
        notice_text(&self.current, &self.latest)
    }
}

/// What `/update` says when it did not install anything.
///
/// A release host that serves an older build than the one running is not the
/// same thing as being current: calling it "up to date" is how a stale `/dist`
/// (0.2.0 while 0.2.4 was on npm) stayed invisible for four releases.
///
/// The old wording said the *latest published build* was 0.2.0, which stops
/// being true the moment npm carries a newer package, and told a
/// package-managed install that "no update is available" when its package
/// manager has one. State only what was checked — the manifest this channel
/// actually served — and name a door that can deliver an update.
fn status_text(
    current: &str,
    latest: &str,
    channel: &str,
    channel_is_older: bool,
    base: &str,
    from_npm: bool,
) -> String {
    if !channel_is_older {
        return format!("memnoth {current} is up to date (channel: {channel})");
    }

    let mut text = format!(
        "memnoth {current} is newer than the build served by {base} ({latest}, channel \
         {channel}), so there is no self-update from this release channel."
    );
    if from_npm {
        text.push_str(
            "\n\nThis build was installed by a package manager. Upgrade the package instead:\n  ",
        );
        text.push_str(NPM_UPGRADE_COMMAND);
        text.push_str("\n  ");
        text.push_str(BUN_UPGRADE_COMMAND);
        text.push_str("\nor use the one-line installer at https://memnoth.astrivya.ai/download.");
    } else {
        text.push_str(
            "\n\nInstall the signed release with the one-line installer at \
             https://memnoth.astrivya.ai/download.",
        );
    }
    if base != CANONICAL_DIST_BASE {
        text.push_str(
            "\n\nMEMNOTH_UPDATE_BASE points at a non-canonical release host; unset it to use ",
        );
        text.push_str(CANONICAL_DIST_BASE);
        text.push('.');
    }
    text
}

/// Build the no-update answer from the facts the check actually observed.
///
/// Both versions were semver-parsed in `check_for_update`, so this branch only
/// decides which side is older; the number printed is the manifest's own, not
/// a literal that goes stale on the next release.
fn status_for(config: &UpdateConfig, result: &UpdateCheckResult) -> String {
    status_text(
        &config.current_version,
        &result.manifest.version,
        result.manifest.channel.dist_subdir(),
        result.latest_version < result.current_version,
        &config.dist_base_url,
        running_from_npm_package(),
    )
}

/// The sentence a session shows when a newer release exists.
///
/// Three facts, in the order a person needs them: which build is newer, which
/// one is running, and what happens if they say yes. It deliberately offers no
/// `[y]` key: the update downloads and swaps while they keep working, so
/// "install now" would be a question with no cost either way.
fn notice_text(current: &str, latest: &str) -> String {
    format!(
        "memnoth {latest} is available — this build is {current}.\n\
         /update installs it in the background; this session keeps running, and the \
         new build is what starts next time."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parsing the full clap tree can exceed libtest's default thread stack
    /// (the same pattern as `startup_tests::with_large_stack` in lib.rs).
    /// Run clap-parsing tests on a 32 MiB stack so they pass under plain
    /// `cargo test` with no `RUST_MIN_STACK` env var set.
    fn with_large_stack<F: FnOnce() + Send + 'static>(body: F) {
        std::thread::Builder::new()
            .name("update-cmd-large-stack".to_string())
            .stack_size(32 * 1024 * 1024)
            .spawn(body)
            .expect("spawn large-stack update_cmd test")
            .join()
            .expect("update_cmd test panicked");
    }

    #[test]
    fn a_deferred_uninstall_retries_every_locked_image_then_removes_the_dir() {
        let cli = Path::new(r"C:\apps\memnoth\memnoth.exe");
        let server = Path::new(r"C:\apps\memnoth\memnoth-mcp.exe");
        let script = deferred_removal_script(&[cli, server], &[PathBuf::from(r"C:\apps\memnoth")]);
        assert!(
            script.contains("(1,1,30)"),
            "retry loop is missing: {script}"
        );
        assert_eq!(
            script.matches("del /F /Q").count(),
            2,
            "both locked images must be scheduled: {script}"
        );
        assert!(script.contains("memnoth-mcp.exe"), "{script}");
        assert!(
            script.contains("rd /Q"),
            "the install directory must be removed: {script}"
        );
    }

    #[test]
    fn the_notice_names_both_versions_and_the_door_to_use() {
        let text = notice_text("0.1.0-beta.4", "0.1.0-beta.5");
        assert!(text.contains("0.1.0-beta.5"), "{text}");
        assert!(text.contains("0.1.0-beta.4"), "{text}");
        assert!(text.contains("/update"), "{text}");
        // It must not claim the session is replaced under the person's hands.
        assert!(text.contains("keeps running"), "{text}");
        assert!(text.contains("next time"), "{text}");
    }

    #[test]
    fn the_shell_notice_stays_off_pipes_and_version_verbs() {
        with_large_stack(|| {
            use clap::Parser;

            let doctor = crate::cli::Cli::try_parse_from(["memnoth", "doctor"])
                .unwrap()
                .verb
                .unwrap();
            let version = crate::cli::Cli::try_parse_from(["memnoth", "version"])
                .unwrap()
                .verb
                .unwrap();
            let update = crate::cli::Cli::try_parse_from(["memnoth", "update"])
                .unwrap()
                .verb
                .unwrap();

            assert!(wants_shell_notice(&doctor, true, false));
            assert!(!wants_shell_notice(&doctor, false, false));
            assert!(!wants_shell_notice(&doctor, true, true));
            assert!(!wants_shell_notice(&version, true, false));
            assert!(!wants_shell_notice(&update, true, false));
        });
    }

    const FIXTURE_V0_2_0: &str = r#"{
  "version": "0.2.0",
  "channel": "stable",
  "targets": [],
  "checksums": {"sha256": ""},
  "signatures": {"minisign": null, "cosign": null},
  "previous_versions": [],
  "published_at": "2026-12-05T12:25:31Z",
  "notes": null
}"#;

    const FIXTURE_V0_2_4: &str = r#"{
  "version": "0.2.4",
  "channel": "stable",
  "targets": [],
  "checksums": {"sha256": ""},
  "signatures": {"minisign": null, "cosign": null},
  "previous_versions": [],
  "published_at": "2026-12-09T20:00:00Z",
  "notes": null
}"#;

    fn stage_fixture_manifest(version: &str, json: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("latest")).unwrap();
        fs::write(dir.path().join("latest").join("manifest.json"), json).unwrap();
        let parsed: Manifest = serde_json::from_str(json).unwrap();
        assert_eq!(parsed.version, version);
        dir
    }

    #[test]
    fn a_stale_release_channel_is_reported_with_its_actual_version() {
        // The exact answer a 0.2.3 build saw from the 0.2.0 mirror. It names
        // what was checked and a way forward; it does not claim 0.2.0 is the
        // newest build anywhere, or that no update exists.
        let dir = stage_fixture_manifest("0.2.0", FIXTURE_V0_2_0);
        let config = UpdateConfig {
            dist_base_url: dir.path().to_string_lossy().to_string(),
            current_version: "0.2.3".into(),
            ..Default::default()
        };
        let result = check_for_update(&config).unwrap();
        assert!(!result.update_available);

        let text = status_for(&config, &result);
        let expected = format!(
            "memnoth 0.2.3 is newer than the build served by {} (0.2.0, channel stable), so there is no self-update from this release channel.\n\nInstall the signed release with the one-line installer at https://memnoth.astrivya.ai/download.\n\nMEMNOTH_UPDATE_BASE points at a non-canonical release host; unset it to use https://memnoth.astrivya.ai/dist.",
            config.dist_base_url
        );
        assert_eq!(text, expected);
        assert!(!text.contains("latest published build"), "{text}");
        assert!(!text.contains("No update is available"), "{text}");
    }

    #[test]
    fn a_fixture_manifest_for_0_2_4_is_never_reported_as_0_2_0() {
        let dir = stage_fixture_manifest("0.2.4", FIXTURE_V0_2_4);
        let config = UpdateConfig {
            dist_base_url: dir.path().to_string_lossy().to_string(),
            current_version: "0.2.5".into(),
            ..Default::default()
        };
        let result = check_for_update(&config).unwrap();
        let text = status_for(&config, &result);
        assert!(text.contains("0.2.4"), "{text}");
        assert!(!text.contains("0.2.0"), "{text}");

        // A 0.2.3 build on the same channel sees an update, not a stale answer.
        let older = UpdateConfig {
            current_version: "0.2.3".into(),
            ..config
        };
        assert!(check_for_update(&older).unwrap().update_available);
    }

    #[test]
    fn a_package_install_is_told_to_upgrade_the_package() {
        let text = status_text("0.2.3", "0.2.0", "stable", true, CANONICAL_DIST_BASE, true);
        assert!(text.contains("installed by a package manager"), "{text}");
        assert!(text.contains(NPM_UPGRADE_COMMAND), "{text}");
        assert!(text.contains(BUN_UPGRADE_COMMAND), "{text}");
        assert!(!text.contains("mirror is stale"), "{text}");
        assert!(!text.contains("No update is available"), "{text}");
        assert!(!text.contains("MEMNOTH_UPDATE_BASE"), "{text}");
    }

    #[test]
    fn the_no_update_answer_names_the_manifest_channel() {
        let text = status_text("0.2.3", "0.2.0", "beta", true, CANONICAL_DIST_BASE, false);
        assert!(text.contains("channel beta"), "{text}");
        assert!(!text.contains("channel stable"), "{text}");
    }

    #[test]
    fn a_current_build_still_gets_the_ordinary_message() {
        let text = status_text(
            "0.1.7",
            "0.1.7",
            "stable",
            false,
            CANONICAL_DIST_BASE,
            false,
        );
        assert_eq!(text, "memnoth 0.1.7 is up to date (channel: stable)");
    }

    #[test]
    fn the_update_notice_keeps_the_version_for_the_masthead() {
        let notice = UpdateNotice {
            current: "0.1.7".into(),
            latest: "0.1.8".into(),
        };
        assert_eq!(notice.latest, "0.1.8");
        assert!(notice.text().contains("0.1.8"), "{}", notice.text());
    }

    #[test]
    fn test_channel_parse() {
        assert!(Channel::parse("stable").is_ok());
        assert!(Channel::parse("beta").is_ok());
        assert!(Channel::parse("nightly").is_ok());
        assert!(Channel::parse("unknown").is_err());
    }

    #[test]
    fn an_install_owns_both_names_the_mcp_server_the_alias_and_the_rollback_copy() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let suffix = env::consts::EXE_SUFFIX;
        for name in ["memnoth", "mn", "memnoth-mcp"] {
            fs::write(dir.join(format!("{name}{suffix}")), b"ours").unwrap();
            fs::write(dir.join(format!("{name}{suffix}.old")), b"ours").unwrap();
        }
        fs::write(dir.join("mn.ps1"), b"ours").unwrap();
        fs::write(dir.join("mn.cmd"), b"ours").unwrap();
        fs::write(dir.join("someone-elses-tool.exe"), b"theirs").unwrap();

        let found: Vec<String> = installed_files(dir)
            .iter()
            .map(|path| file_label(path, dir))
            .collect();
        for expected in [
            format!("memnoth{suffix}"),
            format!("mn{suffix}"),
            format!("memnoth-mcp{suffix}"),
            format!("memnoth{suffix}.old"),
            "mn.ps1".to_string(),
            "mn.cmd".to_string(),
        ] {
            assert!(
                found.contains(&expected),
                "{expected} missing from {found:?}"
            );
        }
        assert!(
            !found.iter().any(|name| name.contains("someone-elses-tool")),
            "only this product's files are the product's to remove: {found:?}"
        );

        // A shared destination survives as long as anyone else is in it.
        assert!(
            empty_dirs_to_remove(dir).is_empty(),
            "a directory with another tool's file must not be offered for removal"
        );
        fs::remove_file(dir.join("someone-elses-tool.exe")).unwrap();
        for path in installed_files(dir) {
            fs::remove_file(path).unwrap();
        }
        assert_eq!(empty_dirs_to_remove(dir), vec![dir.to_path_buf()]);
    }

    #[test]
    fn the_directory_the_installer_made_is_removed_when_it_is_empty() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("memnoth").join("bin");
        fs::create_dir_all(&dir).unwrap();
        let binary = dir.join(format!("memnoth{}", env::consts::EXE_SUFFIX));
        fs::write(&binary, b"ours").unwrap();

        // The running image is elsewhere, so nothing has to wait for exit.
        let removed = remove_installation(
            &installed_files(&dir),
            &dir,
            temp.path().join("elsewhere").as_path(),
        )
        .unwrap();
        assert!(
            removed.iter().any(|label| label == "install directory"),
            "{removed:?}"
        );
        assert!(!dir.exists());
        assert!(
            !temp.path().join("memnoth").exists(),
            "the parent the Windows installer creates is empty and goes too"
        );
    }

    #[test]
    fn installing_a_build_copies_it_with_its_alias_and_server() {
        let temp = tempfile::tempdir().unwrap();
        let suffix = env::consts::EXE_SUFFIX;
        let source_dir = temp.path().join("source");
        fs::create_dir_all(&source_dir).unwrap();
        let source = source_dir.join(format!("memnoth{suffix}"));
        fs::write(&source, b"this build").unwrap();
        fs::write(
            source_dir.join(format!("memnoth-mcp{suffix}")),
            b"its server",
        )
        .unwrap();
        let install_dir = temp.path().join("bin");

        let installed = install_into(&source, &install_dir, false).unwrap();
        assert!(
            installed.iter().any(|label| label.starts_with("memnoth")),
            "{installed:?}"
        );
        assert_eq!(
            fs::read(install_dir.join(format!("memnoth{suffix}"))).unwrap(),
            b"this build"
        );
        assert_eq!(
            fs::read(install_dir.join(format!("memnoth-mcp{suffix}"))).unwrap(),
            b"its server"
        );
        #[cfg(unix)]
        assert!(
            fs::symlink_metadata(install_dir.join("mn"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the short name is the shell installer's relative symlink"
        );
        #[cfg(windows)]
        assert!(
            install_dir.join(format!("mn{suffix}")).exists(),
            "the Windows short name is a copy that cmd and PowerShell both run"
        );

        // A second install must not replace a build that may be running.
        let refused = install_into(&source, &install_dir, false).unwrap_err();
        assert!(
            refused.to_string().contains("already installed"),
            "{refused}"
        );

        fs::write(&source, b"a newer build").unwrap();
        install_into(&source, &install_dir, true).unwrap();
        assert_eq!(
            fs::read(install_dir.join(format!("memnoth{suffix}"))).unwrap(),
            b"a newer build"
        );
    }

    #[test]
    fn the_version_directory_is_the_published_name() {
        // dist.sh publishes `v<version>/`, and a person types the version
        // without the prefix. Both spellings have to resolve.
        let args = UpdateArgs {
            check: false,
            channel: None,
            version: Some("0.1.0-beta.1".to_string()),
            no_verify: false,
            rollback: false,
            list: false,
            history: false,
        };
        assert_eq!(args.version.as_deref(), Some("0.1.0-beta.1"));
        assert_eq!("v0.1.0-beta.1".trim_start_matches('v'), "0.1.0-beta.1");
    }

    #[test]
    fn the_persisted_channel_is_the_default_and_the_flag_wins() {
        let policy = crate::context::UpdatePolicy {
            channel: Some("beta".to_string()),
            ..Default::default()
        };
        assert_eq!(
            resolve_update_channel(None, &policy).unwrap(),
            Channel::Beta
        );
        assert_eq!(
            resolve_update_channel(Some("nightly"), &policy).unwrap(),
            Channel::Nightly,
            "an explicit --channel outranks the stored policy"
        );
        assert_eq!(
            resolve_update_channel(None, &crate::context::UpdatePolicy::default()).unwrap(),
            Channel::Stable
        );

        let invalid = crate::context::UpdatePolicy {
            channel: Some("canary".to_string()),
            ..Default::default()
        };
        let error = resolve_update_channel(None, &invalid).unwrap_err();
        assert!(
            error.to_string().contains("stable, beta, nightly"),
            "{error}"
        );
        assert!(resolve_update_channel(Some("canary"), &policy).is_err());
    }

    #[test]
    fn recorded_updates_round_trip_through_the_history_file() {
        let dir = tempfile::tempdir().unwrap();
        // A nested path: appending must create the directory, not assume it.
        let path = dir.path().join("state").join("update-history.jsonl");
        let first = UpdateHistoryEntry {
            version: "0.2.8".to_string(),
            channel: "stable".to_string(),
            applied_at: "2026-12-13T10:00:00Z".to_string(),
            kind: HISTORY_KIND_UPDATE.to_string(),
        };
        let second = UpdateHistoryEntry {
            version: "0.2.9".to_string(),
            channel: "beta".to_string(),
            applied_at: "2026-12-13T11:00:00Z".to_string(),
            kind: HISTORY_KIND_UPDATE.to_string(),
        };
        append_update_history(&path, &first).unwrap();
        append_update_history(&path, &second).unwrap();

        assert_eq!(load_update_history(&path).unwrap(), vec![first, second]);
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        assert_eq!(lines.len(), 2, "one JSON object per recorded update");

        let (text, data) = format_update_history(&load_update_history(&path).unwrap(), &path);
        assert!(text.contains("0.2.8"), "{text}");
        assert!(text.contains("channel: beta"), "{text}");
        assert_eq!(data["entries"][1]["version"], "0.2.9");
        assert_eq!(data["entries"][1]["kind"], "update");
    }

    #[test]
    fn history_falls_back_to_the_installed_version_cache() {
        let dir = tempfile::tempdir().unwrap();
        // Before the history file existed, the cache in update.json was the
        // only record. It names one version and no time or channel.
        fs::write(
            dir.path().join("update.json"),
            r#"{"installed_version":"0.2.7"}"#,
        )
        .unwrap();
        let entries = load_history_for_home(dir.path()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].version, "0.2.7");
        assert!(entries[0].channel.is_empty());
        assert!(entries[0].applied_at.is_empty());
        assert_eq!(entries[0].kind, HISTORY_KIND_UPDATE);

        let (text, _) = format_update_history(&entries, &update_history_path(dir.path()));
        assert!(text.contains("unknown time"), "{text}");
        assert!(text.contains("0.2.7"), "{text}");
    }

    #[test]
    fn a_rollback_is_recorded_in_the_history_file_and_shown_as_a_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-history.jsonl");
        record_update_history(&path, "0.2.9", "stable").unwrap();
        record_rollback_history(&path, "v0.2.8", "stable").unwrap();

        let entries = load_update_history(&path).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].kind, HISTORY_KIND_UPDATE);
        assert_eq!(entries[1].version, "0.2.8");
        assert_eq!(entries[1].channel, "stable");
        assert_eq!(entries[1].kind, HISTORY_KIND_ROLLBACK);
        assert!(!entries[1].applied_at.is_empty());

        // On disk the rollback line carries its kind explicitly.
        let raw = fs::read_to_string(&path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(raw.lines().nth(1).unwrap()).unwrap();
        assert_eq!(parsed["kind"], "rollback");
        assert_eq!(parsed["version"], "0.2.8");

        let (text, data) = format_update_history(&entries, &path);
        assert!(
            text.lines()
                .any(|line| line.contains("update") && line.contains("0.2.9")),
            "{text}"
        );
        assert!(
            text.lines()
                .any(|line| line.contains("rollback") && line.contains("0.2.8")),
            "{text}"
        );
        assert_eq!(data["entries"][1]["kind"], "rollback");
    }

    #[test]
    fn lines_written_before_kind_existed_still_read_as_updates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("update-history.jsonl");
        // The shape written before rollbacks were recorded: no `kind` field.
        fs::write(
            &path,
            concat!(
                "{\"version\":\"0.2.8\",\"channel\":\"stable\",\
                 \"applied_at\":\"2026-12-13T10:00:00Z\"}\n",
                "{\"version\":\"0.2.7\",\"channel\":\"beta\",\
                 \"applied_at\":\"2026-12-12T10:00:00Z\"}\n",
            ),
        )
        .unwrap();
        record_rollback_history(&path, "0.2.6", "stable").unwrap();

        let entries = load_update_history(&path).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].kind, HISTORY_KIND_UPDATE);
        assert_eq!(entries[1].kind, HISTORY_KIND_UPDATE);
        assert_eq!(entries[2].kind, HISTORY_KIND_ROLLBACK);
        assert_eq!(entries[2].version, "0.2.6");

        let (text, data) = format_update_history(&entries, &path);
        assert!(
            text.lines()
                .any(|line| line.contains("update") && line.contains("0.2.8")),
            "{text}"
        );
        assert!(
            text.lines()
                .any(|line| line.contains("rollback") && line.contains("0.2.6")),
            "{text}"
        );
        assert_eq!(data["entries"][0]["kind"], "update");
    }

    #[test]
    fn a_refused_rollback_records_no_history() {
        // The fixture advertises no previous versions, so the target is
        // refused before anything is fetched or swapped — and nothing may be
        // appended for a rollback that never landed.
        let dir = stage_fixture_manifest("0.2.4", FIXTURE_V0_2_4);
        let history = dir.path().join("update-history.jsonl");
        let config = UpdateConfig {
            dist_base_url: dir.path().to_string_lossy().to_string(),
            current_version: "0.2.9".into(),
            ..Default::default()
        };
        let error = rollback_to_version_with_history(
            &dir.path().join("memnoth"),
            &config,
            "0.2.4",
            true,
            true,
            Some(&history),
        )
        .unwrap_err();
        assert!(error.to_string().contains("previous_versions"), "{error}");
        assert!(
            !history.exists(),
            "a refused rollback must not append a history line"
        );
        assert!(load_update_history(&history).unwrap().is_empty());
    }

    #[test]
    fn an_empty_history_says_so_plainly() {
        let dir = tempfile::tempdir().unwrap();
        let entries = load_history_for_home(dir.path()).unwrap();
        assert!(entries.is_empty());
        let (text, data) = format_update_history(&entries, &update_history_path(dir.path()));
        assert!(text.contains("No updates have been recorded"), "{text}");
        assert_eq!(data["entries"], serde_json::json!([]));
    }

    #[test]
    fn the_version_list_names_the_latest_and_every_advertised_previous() {
        let json = r#"{
  "version": "0.2.9",
  "channel": "stable",
  "targets": [],
  "checksums": {"sha256": ""},
  "signatures": {"minisign": null, "cosign": null},
  "previous_versions": [
    {"version": "0.2.8", "url": "https://example.invalid/v0.2.8/manifest.json"},
    {"version": "0.2.7", "url": "https://example.invalid/v0.2.7/manifest.json"}
  ],
  "published_at": "2026-12-13T10:00:00Z",
  "notes": null
}"#;
        let manifest: Manifest = serde_json::from_str(json).unwrap();
        let (text, data) = format_version_list("0.2.8", &manifest);
        assert!(text.contains("current  0.2.8"), "{text}");
        assert!(text.contains("latest   0.2.9"), "{text}");
        assert!(text.contains("0.2.7"), "{text}");
        assert!(text.contains("channel: stable"), "{text}");
        assert_eq!(data["latest_version"], "0.2.9");
        assert_eq!(
            data["versions"],
            serde_json::json!(["0.2.9", "0.2.8", "0.2.7"])
        );
        assert_eq!(data["previous_versions"][0]["version"], "0.2.8");
    }

    #[test]
    fn the_version_list_says_when_no_previous_versions_are_advertised() {
        let manifest: Manifest = serde_json::from_str(FIXTURE_V0_2_4).unwrap();
        let (text, data) = format_version_list("0.2.4", &manifest);
        assert!(
            text.contains("none are advertised by this release host"),
            "{text}"
        );
        assert_eq!(data["previous_versions"], serde_json::json!([]));
        assert_eq!(data["versions"], serde_json::json!(["0.2.4"]));
    }

    #[test]
    fn list_and_history_parse_and_refuse_each_other() {
        with_large_stack(|| {
            use clap::Parser;

            let parsed = |argv: &[&str]| crate::cli::Cli::try_parse_from(argv).map(|cli| cli.verb);
            match parsed(&["memnoth", "update", "--list"]).unwrap() {
                Some(crate::cli::Verb::Update(args)) => assert!(args.list && !args.history),
                other => panic!("--list must parse as the update verb: {other:?}"),
            }
            match parsed(&["memnoth", "update", "--history"]).unwrap() {
                Some(crate::cli::Verb::Update(args)) => assert!(args.history && !args.list),
                other => panic!("--history must parse as the update verb: {other:?}"),
            }
            assert!(
                crate::cli::Cli::try_parse_from(["memnoth", "update", "--list", "--check"])
                    .is_err(),
                "--list installs nothing and cannot also be a check-that-applies"
            );
            assert!(
                crate::cli::Cli::try_parse_from(["memnoth", "update", "--history", "--rollback"])
                    .is_err(),
                "--history is read-only and cannot also roll back"
            );
        });
    }
}
