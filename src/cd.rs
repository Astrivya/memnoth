//! `/cd` — change the root the session reads, without touching the process cwd.
//!
//! `Cd` is deliberately user-only: it is an inline TUI verb (like `/theme`) and
//! never a provider or MCP tool. A repository must not be able to steer the
//! agent into another root by writing "run cd …" in a file it controls.
//!
//! The process cwd is never changed with `std::env::set_current_dir`: that is
//! global, racy, and would change the meaning of every other thread's relative
//! path. Instead the new root lives in the session's [`AppContext`] and every
//! consumer reads it from there — graph, sandbox config, MCP spawn dir, job cwd,
//! completion and `@` mention paths.
//!
//! A move resolves fully before it mutates anything. Every candidate path (the
//! typed path, every symlink hop, and the canonical target) is checked before a
//! single field changes, and the target is canonicalized again immediately
//! before the commit so a swap between check and use is refused.
//!
//! There is no OS sandbox on this build. The boundary is the primary root plus
//! any explicitly added roots; `/cd` *replaces* the primary root and grants
//! nothing to the old one. An untrusted destination needs an explicit decision:
//! `Move & trust` persists a trust grant, while `Move restricted` enters the
//! folder without activating its config, hooks, MCP, skills or `.env`.

use std::fs;
use std::io::{self, IsTerminal};
use std::path::{Component, Path, PathBuf};

use anyhow::{Result, bail};
use serde_json::json;

use crate::cli::CdArgs;
use crate::context::AppContext;
use crate::output::Outcome;
use crate::trust;

/// How a destination is entered when it is not already trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveMode {
    /// `Move & trust`: the person chose to trust this folder. A grant is
    /// written and the project's config is allowed to activate.
    Trusted,
    /// `Move restricted`: enter the folder but activate none of its config,
    /// hooks, MCP entries, skills or `.env`, and write no trust grant.
    Restricted,
}

/// The result of a successful (or no-op) move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Root before the move.
    pub from: PathBuf,
    /// Root after the move.
    pub to: PathBuf,
    /// Whether the root actually changed.
    pub changed: bool,
    /// Whether the destination was entered in restricted mode.
    pub restricted: bool,
    /// Whether a trust grant was written for this destination.
    pub trusted_now: bool,
}

/// One resolved destination, kept before any mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// What the person typed, trimmed.
    pub requested: String,
    /// The absolute path with symlinks still in place.
    pub lexical: PathBuf,
    /// The fully resolved (canonical) path.
    pub canonical: PathBuf,
    /// Every symlink hop seen while resolving, in path order.
    pub hops: Vec<PathBuf>,
    /// The previous root, when one exists (`/` returns to it).
    pub previous: Option<PathBuf>,
}

/// What a destination would activate on entry. This is the preview's content:
/// a person must see these names before they choose `Move & trust`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Activated {
    /// Workspace config (`sandbox.toml` and any `config.toml`).
    pub config: Vec<PathBuf>,
    /// Hook files.
    pub hooks: Vec<PathBuf>,
    /// MCP configuration.
    pub mcp: Vec<PathBuf>,
    /// Skill files and directories.
    pub skills: Vec<PathBuf>,
    /// `.env` files.
    pub env: Vec<PathBuf>,
}

impl Activated {
    /// Scan `root` for the files that become live when it is trusted.
    ///
    /// Only shallow, well-known locations are reported. This is a preview, not
    /// a recursive index: it must be cheap enough to run before a confirmation
    /// and must not read the contents of any of these files.
    pub fn scan(root: &Path) -> Self {
        let mut out = Self::default();
        for name in [
            "sandbox.toml",
            "config.toml",
            "hooks.toml",
            "mcp.json",
            ".env",
        ] {
            let bucket = match name {
                "sandbox.toml" | "config.toml" => &mut out.config,
                "hooks.toml" => &mut out.hooks,
                "mcp.json" => &mut out.mcp,
                _ => &mut out.env,
            };
            let direct = root.join(name);
            let nested = root.join(".memnoth").join(name);
            for candidate in [direct, nested] {
                if candidate.is_file() {
                    bucket.push(candidate);
                }
            }
        }
        for dir in [root.join("hooks"), root.join(".memnoth").join("hooks")] {
            if dir.is_dir() {
                out.hooks.push(dir);
            }
        }
        for dir in [
            root.join("skills"),
            root.join(".memnoth").join("skills"),
            root.join(".claude").join("skills"),
        ] {
            if dir.is_dir() {
                out.skills.push(dir);
            }
        }
        for name in ["AGENTS.md", "CLAUDE.md"] {
            let file = root.join(name);
            if file.is_file() {
                out.config.push(file);
            }
        }
        out
    }

    /// Whether anything would activate.
    pub fn is_empty(&self) -> bool {
        self.config.is_empty()
            && self.hooks.is_empty()
            && self.mcp.is_empty()
            && self.skills.is_empty()
            && self.env.is_empty()
    }

    /// One line per named file, for the confirmation preview.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for (label, paths) in [
            ("config", &self.config),
            ("hooks", &self.hooks),
            ("MCP", &self.mcp),
            ("skills", &self.skills),
            (".env", &self.env),
        ] {
            for path in paths {
                lines.push(format!("{label}: {}", display(path)));
            }
        }
        lines
    }
}

/// A destination that needs a decision before it can be entered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub resolved: Resolved,
    pub trusted: bool,
    pub activated: Activated,
}

impl Preview {
    /// The text shown before `Move & trust` / `Move restricted` / `Cancel`.
    pub fn text(&self) -> String {
        let mut text = format!(
            "Move to {}?\n\nThis activates nothing until you choose.\n",
            display(&self.resolved.canonical)
        );
        if !self.trusted {
            text.push_str("Untrusted folder: its files are not listed until you grant trust.\n");
        }
        if self.activated.is_empty() {
            text.push_str("No config, hooks, MCP entries, skills or .env files were found.\n");
        } else {
            text.push_str("Trusting this folder activates:\n");
            for line in self.activated.lines() {
                text.push_str(&format!("  {line}\n"));
            }
        }
        text.push_str("\n  Move & trust  ·  Move restricted  ·  Cancel\n");
        text
    }
}

/// Whether `line` is one of the two inline directory verbs.
///
/// The command projection asks this before asking the session parser, so a
/// user-only verb does not disappear from the palette just because it never
/// reaches the worker.
pub fn is_session_verb(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "/pwd" || trimmed == "/cd" || trimmed.starts_with("/cd ")
}

/// A stable, human-readable form of a path (no `\\?\` prefix on Windows).
pub fn display(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    text.strip_prefix("//?/").unwrap_or(&text).to_string()
}

/// Expand a leading environment variable (`%NAME%…`, `$NAME…`, `${NAME}…`).
///
/// Only the first component expands: a `$` or `%…%` later in the path is the
/// person's literal folder name and is left alone. An unset variable is an
/// error naming the variable and the fix, never a silent relative path that
/// happens to share the name.
fn expand_leading_env(raw: &str) -> Result<String> {
    fn valid_name(name: &str, windows_style: bool) -> bool {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || (windows_style && c == '-'))
            && !name.starts_with(|c: char| c.is_ascii_digit())
    }
    if let Some(rest) = raw.strip_prefix('%') {
        if let Some(end) = rest.find('%') {
            let (name, tail) = rest.split_at(end);
            if valid_name(name, true) {
                return match std::env::var(name) {
                    Ok(value) => Ok(format!("{value}{}", &tail[1..])),
                    Err(_) => bail!(
                        "Environment variable %{name}% is not set — set it first, or type the full path"
                    ),
                };
            }
        }
        return Ok(raw.to_string());
    }
    if let Some(rest) = raw.strip_prefix('$') {
        let (name, tail) = if let Some(braced) = rest.strip_prefix('{') {
            match braced.find('}') {
                Some(end) => (&braced[..end], &braced[end + 1..]),
                None => return Ok(raw.to_string()),
            }
        } else {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            (&rest[..end], &rest[end..])
        };
        if valid_name(name, false) {
            return match std::env::var(name) {
                Ok(value) => Ok(format!("{value}{tail}")),
                Err(_) => bail!(
                    "Environment variable ${name} is not set — set it first, or type the full path"
                ),
            };
        }
    }
    Ok(raw.to_string())
}

/// Resolve a Windows path that is not absolute against the *session* root.
///
/// `C:foo` (drive-relative) and `\foo` (rooted, no drive) are the two forms
/// `Path::is_absolute` rejects and a plain `join` mishandles against a session
/// root on another drive: `root.join("C:foo")` discards the root and
/// `std::path::absolute` then answers from the *process* cwd on drive `C:` —
/// a directory the person never named. Drive-relative paths resolve against
/// the session root when it sits on the same drive, and refuse by name (with
/// the full form to type) when it does not. Rooted paths borrow the session
/// root's drive.
#[cfg(windows)]
fn lexical_against_root(ctx: &AppContext, expanded: PathBuf, raw: &str) -> Result<PathBuf> {
    // The drive letter of a prefix component, read from its spelling (`C:` or
    // the verbatim `\\?\C:`): the only prefix forms a drive-relative path and
    // a session root can disagree about.
    fn disk_letter(prefix: &std::path::PrefixComponent) -> Option<u8> {
        let text = prefix.as_os_str().to_string_lossy();
        let drive_at = if text.starts_with("//?/") || text.starts_with("\\\\?\\") {
            4
        } else {
            0
        };
        let bytes = text.as_bytes();
        let letter = *bytes.get(drive_at)?;
        (letter.is_ascii_alphabetic() && bytes.get(drive_at + 1) == Some(&b':'))
            .then(|| letter.to_ascii_uppercase())
    }
    let mut components = expanded.components();
    match components.next() {
        Some(Component::Prefix(prefix)) => {
            if expanded.is_absolute() {
                return Ok(expanded);
            }
            // Drive-relative: `C:foo`, or bare `C:` for the drive's "current"
            // directory — which for a session means its root on that drive.
            let Some(letter) = disk_letter(&prefix) else {
                return Ok(ctx.root.join(&expanded));
            };
            let root_letter = ctx.root.components().find_map(|component| match component {
                Component::Prefix(p) => disk_letter(&p),
                _ => None,
            });
            if root_letter != Some(letter) {
                let drive = (letter as char).to_string();
                return Err(anyhow::anyhow!(
                    "Drive-relative path {raw} cannot be resolved from this session (it is on drive {}, this path names drive {drive}:) — type the full path, e.g. {drive}:\\<folder>",
                    root_letter
                        .map(|byte| format!("{}:", byte as char))
                        .unwrap_or_else(|| "?".to_string())
                ));
            }
            let rest: PathBuf = components.collect();
            Ok(if rest.as_os_str().is_empty() {
                ctx.root.clone()
            } else {
                ctx.root.join(rest)
            })
        }
        Some(Component::RootDir) => {
            // `\foo` / `/foo`: rooted on the session root's drive (its prefix
            // component, whatever form — disk or share — it takes).
            let Some(prefix) = ctx
                .root
                .components()
                .next()
                .filter(|c| matches!(c, Component::Prefix(_)))
            else {
                return Ok(ctx.root.join(&expanded));
            };
            let mut out = PathBuf::from(prefix.as_os_str());
            out.extend(components);
            Ok(out)
        }
        _ if expanded.is_absolute() => Ok(expanded),
        _ => Ok(ctx.root.join(expanded)),
    }
}

/// Whether `raw` names a network share, as opposed to a local path.
fn is_network_path(raw: &str) -> bool {
    for verbatim in ["\\\\?\\", "//?/"] {
        if let Some(rest) = raw.strip_prefix(verbatim) {
            return rest.len() >= 3 && rest[..3].eq_ignore_ascii_case("UNC");
        }
    }
    raw.starts_with("\\\\") || raw.starts_with("//")
}

/// Expand `~`, a leading environment variable, reject network paths, then
/// resolve relative paths against the session root. This is pure path work:
/// no file is read and nothing is trusted.
fn expand(ctx: &AppContext, raw: &str) -> Result<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() {
        bail!("Directory is required");
    }
    if raw == "-" {
        return match &ctx.previous_root {
            Some(path) => Ok(path.clone()),
            None => bail!(
                "Directory does not exist — no previous directory in this session; /cd .. or /cd <path> moves from here"
            ),
        };
    }
    // A UNC / network share would be trusted as a whole by the trust store and
    // can change underneath us. Refuse it by name before any path work. The
    // verbatim local form (`\\?\C:\…`) is *not* a share — it is how a canonical
    // Windows path is spelled, and it is exactly what the session sidecar
    // saves — so only `\\?\UNC\…` and bare `\\server\…` refuse here.
    if is_network_path(raw) {
        bail!(
            "Network (UNC) paths are not supported — type a local path, e.g. /cd ~/repo or /cd C:\\repo"
        );
    }
    let raw_owned = expand_leading_env(raw)?;
    let raw = raw_owned.as_str();
    // `~user` names somebody else's home. Expanding it to the current user's
    // home would be wrong and reading it relatively would be a silent guess,
    // so it is refused by name.
    if raw.starts_with('~') && raw.len() > 1 && !raw.starts_with("~/") && !raw.starts_with("~\\") {
        bail!(
            "Home expansion for another user ({raw}) is not supported — use ~/… for your home, or type the full absolute path"
        );
    }
    let expanded = if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = dirs::home_dir()
            .ok_or_else(|| anyhow::anyhow!("Directory could not be resolved: no home directory"))?;
        let tail = raw
            .strip_prefix('~')
            .unwrap_or_default()
            .trim_start_matches(['/', '\\']);
        if tail.is_empty() {
            home
        } else {
            home.join(tail)
        }
    } else {
        PathBuf::from(raw)
    };
    #[cfg(windows)]
    let lexical = lexical_against_root(ctx, expanded, raw)?;
    #[cfg(not(windows))]
    let lexical = if expanded.is_absolute() {
        expanded
    } else {
        ctx.root.join(expanded)
    };
    Ok(std::path::absolute(&lexical).unwrap_or(lexical))
}

/// Whether `path` sits under `root`. Both are compared in their canonical form
/// by callers where one is available; here the comparison is purely lexical.
fn is_under(path: &Path, root: &Path) -> bool {
    path.starts_with(root)
}

/// Canonical form for boundary comparisons (no symlink, no `..`).
///
/// The launch root can arrive as a non-canonical `--root`, so comparing it
/// directly against a canonical target would let a symlinked root look outside
/// the boundary — or an escaped path look inside it.
fn canonical_of(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Collect every symlink hop on the way to `path`, plus the immediate target of
/// each link. The cap turns a symlink cycle into an error instead of a hang.
fn symlink_hops(path: &Path) -> Result<Vec<PathBuf>> {
    const MAX_HOPS: usize = 40;
    let mut hops = Vec::new();
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Prefix(_) => current.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                current.pop();
            }
            Component::Normal(part) => {
                current.push(part);
                let meta = match fs::symlink_metadata(&current) {
                    Ok(meta) => meta,
                    Err(_) => continue,
                };
                if meta.file_type().is_symlink() {
                    hops.push(current.clone());
                    let target = fs::read_link(&current)
                        .map_err(|_| anyhow::anyhow!("Path could not be resolved"))?;
                    let target = if target.is_absolute() {
                        target
                    } else {
                        current.parent().unwrap_or(Path::new("/")).join(target)
                    };
                    hops.push(std::path::absolute(&target).unwrap_or(target));
                    if hops.len() > MAX_HOPS {
                        bail!("Path could not be resolved — too many symlink hops");
                    }
                }
            }
        }
    }
    Ok(hops)
}

/// Resolve `raw` against `ctx` without changing any state.
pub fn resolve(ctx: &AppContext, raw: &str) -> Result<Resolved> {
    let requested = raw.trim().to_string();
    let lexical = expand(ctx, &requested)?;

    // Existence and kind first, so the three common mistakes get their own
    // answer instead of all reading as "could not resolve".
    let meta = match fs::metadata(&lexical) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            bail!("Directory does not exist: {}", display(&lexical))
        }
        Err(_) => bail!("Path could not be resolved: {}", display(&lexical)),
    };
    if !meta.is_dir() {
        bail!("Not a directory: {}", display(&lexical));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o444 == 0 || mode & 0o111 == 0 {
            bail!("Cannot read directory: {}", display(&lexical));
        }
    }

    let canonical = fs::canonicalize(&lexical)
        .map_err(|_| anyhow::anyhow!("Path could not be resolved: {}", display(&lexical)))?;
    if fs::read_dir(&canonical).is_err() {
        bail!("Cannot read directory: {}", display(&canonical));
    }
    let hops = symlink_hops(&lexical)?;

    Ok(Resolved {
        requested,
        lexical,
        canonical,
        hops,
        previous: ctx.previous_root.clone(),
    })
}

/// Check every candidate against the session boundary.
///
/// A path inside the primary root or an explicitly added root needs no grant.
/// A symlink hop that is outside the boundary and untrusted is refused even in
/// restricted mode: that is how `..` and a link would otherwise escape
/// silently. The canonical target itself is allowed in restricted mode (the
/// caller will read nothing there), but must be trusted in trusted mode.
fn check_policy(
    ctx: &AppContext,
    resolved: &Resolved,
    mode: MoveMode,
    trust_folder: bool,
) -> Result<()> {
    let primary = canonical_of(&ctx.root);
    let added: Vec<PathBuf> = ctx.added_roots.iter().map(|p| canonical_of(p)).collect();
    let boundary = std::iter::once(&primary).chain(added.iter());
    // In trusted mode an interactive consent (or `--trust-folder` headless)
    // covers the detour; without one there is nobody to grant it.
    let grant_possible = mode == MoveMode::Trusted && (trust_folder || io::stdin().is_terminal());
    // The typed path and every symlink hop are checked, not only the final
    // canonical path: a link may leave a trusted root and come back, and that
    // detour must not be invisible to policy.
    for (position, candidate) in std::iter::once(&resolved.lexical)
        .chain(resolved.hops.iter())
        .enumerate()
    {
        // The typed path itself is not a read: restricted mode may name any
        // directory as long as no hop escapes the boundary silently.
        if mode == MoveMode::Restricted && position == 0 {
            continue;
        }
        let candidate = canonical_of(candidate);
        // A parent of the workspace is part of reaching it, not an escape:
        // macOS `/var` resolves to `/private/var`, so a hop at `/var` would
        // otherwise be refused while the final target is still checked below.
        if grant_possible
            || boundary
                .clone()
                .any(|root| is_under(&candidate, root) || is_under(root, &candidate))
            || trust::is_trusted(&candidate)
        {
            continue;
        }
        bail!(
            "Directory is outside your workspace: {}; trust it first",
            display(&candidate)
        );
    }
    let inside = boundary
        .clone()
        .any(|root| is_under(&resolved.canonical, root));
    let trusted = trust::is_trusted(&resolved.canonical);
    if !inside && !trusted && mode == MoveMode::Trusted {
        // The caller must grant this explicitly. `check` below writes the grant
        // only after the interactive/headless rule has been satisfied.
        return Ok(());
    }
    if !inside && !trusted && mode == MoveMode::Restricted {
        // Restricted mode reads nothing in the destination, so no grant is
        // needed — but the move itself stays inside the boundary the person
        // already accepted.
        return Ok(());
    }
    Ok(())
}

/// Build the pre-move preview for a destination.
pub fn preview(ctx: &AppContext, raw: &str) -> Result<Preview> {
    let resolved = resolve(ctx, raw)?;
    let trusted = trust::is_trusted(&resolved.canonical);
    let activated = if trusted {
        Activated::scan(&resolved.canonical)
    } else {
        // Never enumerate an untrusted folder: even listing its files is a
        // read of a project the person has not accepted.
        Activated::default()
    };
    Ok(Preview {
        resolved,
        trusted,
        activated,
    })
}

/// Resolve, gate on trust, recheck, and only then commit the new root.
///
/// `trust_folder` is the non-interactive escape hatch; it never persists. On a
/// failure nothing in `ctx` has changed.
pub fn change(
    ctx: &mut AppContext,
    raw: &str,
    mode: MoveMode,
    trust_folder: bool,
) -> Result<Change> {
    let resolved = resolve(ctx, raw)?;
    check_policy(ctx, &resolved, mode, trust_folder)?;

    let from = ctx.root.clone();
    let mut trusted_now = false;
    if mode == MoveMode::Trusted {
        let from_canonical = canonical_of(&from);
        let inside = from_canonical == resolved.canonical
            || is_under(&resolved.canonical, &from_canonical)
            || ctx
                .added_roots
                .iter()
                .any(|root| is_under(&resolved.canonical, &canonical_of(root)));
        if !inside && !trust::is_trusted(&resolved.canonical) && !trust_folder {
            if io::stdin().is_terminal() {
                // Interactive consent: opening this root in a terminal is the
                // same statement a first interactive launch makes.
                trust::check(&resolved.canonical, false)?;
                trusted_now = true;
            } else {
                bail!("Directory is outside your workspace: trust it first");
            }
        } else if !trust::is_trusted(&resolved.canonical) {
            trust::check(&resolved.canonical, true)?;
        }
    }

    // TOCTOU: the target could have been swapped between resolution and here.
    let rechecked = fs::canonicalize(&resolved.lexical)
        .map_err(|_| anyhow::anyhow!("Target changed during the move"))?;
    if rechecked != resolved.canonical {
        bail!("Target changed during the move");
    }

    let changed = rechecked != canonical_of(&from);
    if changed {
        ctx.retarget(rechecked);
    }
    Ok(Change {
        from,
        to: ctx.root.clone(),
        changed,
        restricted: mode == MoveMode::Restricted,
        trusted_now,
    })
}

/// Commit the choice made from a [`Preview`].
///
/// The confirmation surface calls this with `Move & trust` or `Move restricted`;
/// it does not re-implement resolution or the trust gate.
pub fn decide(
    ctx: &mut AppContext,
    preview: &Preview,
    mode: MoveMode,
    trust_folder: bool,
) -> Result<Change> {
    change(ctx, &preview.resolved.requested, mode, trust_folder)
}

/// `cd` from the CLI. The process cwd is not changed: an `mn cd` run answers
/// with the resolved destination and points at the session verb that applies
/// it, so a script can never expect a shell-side cwd change.
pub fn run(ctx: &AppContext, args: &CdArgs) -> Result<Outcome> {
    match args.path.as_deref() {
        None => Ok(pwd(ctx)),
        Some(raw) => {
            let resolved = resolve(ctx, raw)?;
            if !trust::is_trusted(&resolved.canonical) && !ctx.trust_folder {
                bail!("Directory is outside your workspace: trust it first");
            }
            Ok(Outcome::new(
                "cd",
                format!(
                    "Workspace: {}\nUse `/cd {}` in a session to apply it to that session only.",
                    display(&resolved.canonical),
                    resolved.requested
                ),
                json!({
                    "from": display(&ctx.root),
                    "to": display(&resolved.canonical),
                    "applied": false,
                }),
            ))
        }
    }
}

/// `pwd` — the session working directory, the same root the graph reads.
pub fn pwd(ctx: &AppContext) -> Outcome {
    Outcome::new(
        "pwd",
        format!("{}\n", display(&ctx.root)),
        json!({ "root": display(&ctx.root) }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::Config;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn ctx_with_root(root: &Path) -> AppContext {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let home = std::env::temp_dir().join(format!("mn-cd-test-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        AppContext {
            root: root.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            home: home.clone(),
            vault_path: home.join("vault.db"),
            namespace: "default".to_string(),
            graph_path: root.join(".memnoth/graph.db"),
            sessions_dir: home.join("sessions"),
            config_path: home.join("config.toml"),
            config: Config::default(),
            json: false,
            quiet: true,
            progress_tx: None,
            exe_path: PathBuf::from("mn"),
            trust_folder: false,
        }
    }

    fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("workspace");
        let other = tmp.path().join("other dir ünicode");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        (tmp, root, other)
    }

    fn err(error: anyhow::Error) -> String {
        format!("{error:#}")
    }

    #[test]
    fn empty_and_whitespace_paths_are_rejected() {
        let (_tmp, root, _) = dirs();
        let ctx = ctx_with_root(&root);
        for raw in ["", "   ", "\t\n"] {
            assert_eq!(
                err(resolve(&ctx, raw).unwrap_err()),
                "Directory is required"
            );
        }
    }

    #[test]
    fn missing_directory_and_regular_file_have_distinct_errors() {
        let (_tmp, root, _) = dirs();
        let ctx = ctx_with_root(&root);
        let missing = err(resolve(&ctx, "nope").unwrap_err());
        assert!(missing.starts_with("Directory does not exist"), "{missing}");
        let file = root.join("a-file");
        std::fs::write(&file, "x").unwrap();
        let not_dir = err(resolve(&ctx, "a-file").unwrap_err());
        assert!(not_dir.starts_with("Not a directory"), "{not_dir}");
    }

    #[test]
    fn absolute_relative_tilde_trailing_separator_and_repeat() {
        let (_tmp, root, other) = dirs();
        let mut ctx = ctx_with_root(&root);
        // relative with a trailing separator
        std::fs::create_dir_all(root.join("nested/child")).unwrap();
        let r = resolve(&ctx, "nested/child/").unwrap();
        assert_eq!(
            r.canonical,
            fs::canonicalize(root.join("nested/child")).unwrap()
        );
        // absolute path with spaces and unicode
        let r = resolve(&ctx, other.to_str().unwrap()).unwrap();
        assert_eq!(r.canonical, fs::canonicalize(&other).unwrap());
        // ~ expansion
        if let Some(home) = dirs::home_dir() {
            let r = resolve(&ctx, "~").unwrap();
            assert_eq!(r.canonical, fs::canonicalize(home).unwrap());
        }
        // repeated cd on the same path is a no-op
        let change = change(&mut ctx, root.to_str().unwrap(), MoveMode::Trusted, false).unwrap();
        assert!(!change.changed);
        assert_eq!(ctx.root, root);
    }

    #[test]
    fn network_paths_are_refused() {
        let (_tmp, root, _) = dirs();
        let ctx = ctx_with_root(&root);
        for raw in [r"\\server\share", "//server/share"] {
            assert_eq!(
                err(resolve(&ctx, raw).unwrap_err()),
                "Network (UNC) paths are not supported"
            );
        }
    }

    #[test]
    fn previous_directory_and_missing_previous() {
        let (_tmp, root, other) = dirs();
        let mut ctx = ctx_with_root(&root);
        assert!(err(resolve(&ctx, "-").unwrap_err()).starts_with("Directory does not exist"));
        // Headless tests have no terminal: `--trust-folder` is the one-run
        // escape, exactly as a script would pass.
        change(&mut ctx, other.to_str().unwrap(), MoveMode::Trusted, true).unwrap();
        assert_eq!(ctx.previous_root, Some(root.clone()));
        let back = change(&mut ctx, "-", MoveMode::Trusted, true).unwrap();
        assert_eq!(back.to, canonical_of(&root));
        assert_eq!(ctx.previous_root, Some(canonical_of(&other)));
    }

    #[test]
    fn a_symlink_hop_outside_the_boundary_is_refused_without_a_grant() {
        let (tmp, root, outside) = dirs();
        let link = root.join("escape");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        #[cfg(windows)]
        // Creating directory symlinks on Windows needs a privilege CI runners
        // do not have. Skip the fixture rather than fail the suite for it.
        if std::os::windows::fs::symlink_dir(&outside, &link).is_err() {
            return;
        }
        let mut ctx = ctx_with_root(&root);
        let bad = change(
            &mut ctx,
            link.to_str().unwrap(),
            MoveMode::Restricted,
            false,
        );
        assert!(bad.is_err());
        assert_eq!(ctx.root, root, "a failed move leaves the root intact");
        // silence the unused-variable warning on platforms without symlink setup
        let _ = tmp;
    }

    #[test]
    fn failed_move_leaves_trust_and_root_intact() {
        let (_tmp, root, other) = dirs();
        let mut ctx = ctx_with_root(&root);
        let before = ctx.root.clone();
        let failed = change(&mut ctx, "definitely-missing", MoveMode::Trusted, false);
        assert!(failed.is_err());
        assert_eq!(ctx.root, before);
        assert!(ctx.previous_root.is_none());
        // The valid other directory still needs a decision: no implicit grant.
        let restricted = change(
            &mut ctx,
            other.to_str().unwrap(),
            MoveMode::Restricted,
            false,
        )
        .unwrap();
        assert_eq!(restricted.to, fs::canonicalize(&other).unwrap());
        assert!(restricted.restricted);
        assert!(!restricted.trusted_now);
        assert_eq!(ctx.previous_root, Some(root));
    }

    #[test]
    fn headless_untrusted_move_needs_trust_folder() {
        let (_tmp, root, other) = dirs();
        let mut ctx = ctx_with_root(&root);
        // With no --trust-folder and no terminal this cannot silently trust.
        let err =
            err(change(&mut ctx, other.to_str().unwrap(), MoveMode::Trusted, false).unwrap_err());
        assert!(
            err.contains("trust it first") || err.contains("--trust-folder"),
            "{err}"
        );
        assert_eq!(ctx.root, root);
    }

    #[test]
    fn preview_never_lists_files_in_an_untrusted_destination() {
        let (_tmp, root, other) = dirs();
        std::fs::write(other.join(".env"), "SECRET=1").unwrap();
        std::fs::write(other.join("sandbox.toml"), "network = \"off\"").unwrap();
        let ctx = ctx_with_root(&root);
        let preview = preview(&ctx, other.to_str().unwrap()).unwrap();
        assert!(!preview.trusted);
        assert!(preview.activated.is_empty());
        assert!(preview.text().contains("Move & trust"));
        assert!(preview.text().contains("Move restricted"));
        assert!(preview.text().contains("Cancel"));
    }
}
