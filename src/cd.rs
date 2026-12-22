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
//! The interactive preview carries its resolution into the confirmation
//! ([`decide`]): committing re-checks one canonicalization and the symlink-hop
//! list against what was previewed, then reuses the previewed canonical target
//! and its trust answer instead of resolving (and re-reading the trust store)
//! a second time. The trust grant is written only after that re-check, so a
//! target deleted or swapped while the person decides leaves no grant behind.
//!
//! There is no OS sandbox on this build. The boundary is the primary root plus
//! any explicitly added roots; `/cd` *replaces* the primary root and grants
//! nothing to the old one. An untrusted destination needs an explicit decision:
//! `Move & trust` persists a trust grant, while `Move restricted` enters the
//! folder without activating its config, hooks, MCP, skills or `.env`.

use std::collections::{HashMap, HashSet};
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
        // The detour is part of the decision: a hop that leaves the current
        // workspace (and the folder it lands in) is named before `y` is asked
        // for, not discovered after it. The hops were already collected during
        // resolution, so showing them costs no filesystem work.
        if !self.resolved.hops.is_empty() {
            text.push_str("Via symlinks:\n");
            for hop in &self.resolved.hops {
                text.push_str(&format!("  {}\n", display(hop)));
            }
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
    if let Some(rest) = text.strip_prefix("//?/UNC/") {
        return format!("//{rest}");
    }
    text.strip_prefix("//?/").unwrap_or(&text).to_string()
}

/// One-line result of a `cd` move, for logs and plain (non-JSON) output.
///
/// Pure formatting: no filesystem, no context. `from` and `to` are used verbatim
/// so callers pass paths already run through [`display`]; a blank path is left
/// as-is, so an empty side keeps the spaces that surround it. The line has no
/// trailing newline.
pub fn render_cd_result_text(from: &str, to: &str, ok: bool) -> String {
    format!("cd {from} -> {to} {}", if ok { "ok" } else { "failed" })
}

/// Render a session's `cd` history as one `cd <step>` per line, in input order.
///
/// Pure formatting: no filesystem, no context. Steps are used verbatim — no
/// trimming, no deduplication, no path work — so the text mirrors exactly what
/// the session recorded, including repeats. An empty history names that fact
/// instead of rendering a blank string. The result has no trailing newline.
pub fn render_cd_history(steps: &[String]) -> String {
    if steps.is_empty() {
        return "no cd history".to_string();
    }
    steps
        .iter()
        .map(|step| format!("cd {step}"))
        .collect::<Vec<_>>()
        .join("\n")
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

/// Whether `canonical` is the session's current root, compared canonically.
///
/// A launch root can be a non-canonical `--root` (a symlinked spelling), so a
/// raw path comparison would call the folder the session is already in a
/// *different* folder and prompt to move there.
pub fn is_at_root(ctx: &AppContext, canonical: &Path) -> bool {
    canonical == canonical_of(&ctx.root)
}

/// The one cheap re-check a previewed destination gets at commit time.
///
/// One canonicalization of the typed path, compared with the canonical form
/// captured at preview, plus one metadata call on it. That is the whole
/// TOCTOU answer — no second resolution, no hop-by-hop canonicalization, no
/// trust-store reads — and it turns a destination deleted, renamed, or
/// repointed while the person was deciding into an error that leaves the
/// session (and the trust store) untouched.
fn recheck_target(resolved: &Resolved) -> Result<()> {
    let now = fs::canonicalize(&resolved.lexical).map_err(|error| {
        anyhow::anyhow!(
            "Directory changed or disappeared during the move: {} ({error}) — it may have been moved or deleted; run /cd again to check the new path",
            display(&resolved.lexical)
        )
    })?;
    if now != resolved.canonical {
        bail!(
            "Directory changed during the move: {} now resolves to {} — run /cd again to review the new destination",
            display(&resolved.lexical),
            display(&now)
        );
    }
    let meta = fs::metadata(&resolved.canonical).map_err(|error| {
        anyhow::anyhow!(
            "Directory changed or disappeared during the move: {} ({error}) — run /cd again to check the new path",
            display(&resolved.canonical)
        )
    })?;
    if !meta.is_dir() {
        bail!(
            "Not a directory: {} — /cd needs a folder; try its parent with /cd ..",
            display(&resolved.canonical)
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o444 == 0 || mode & 0o111 == 0 {
            bail!(
                "Cannot read directory: {} — check its permissions, or pick another directory with /cd ..",
                display(&resolved.canonical)
            );
        }
    }
    Ok(())
}

/// Resolve `raw` against `ctx` without changing any state.
///
/// One canonicalization does the existence, symlink and kind work that used to
/// cost a `metadata` on the lexical path *and* a canonicalize: canonicalizing
/// a missing path or a dangling link fails, canonicalizing a file succeeds and
/// is then refused by kind. The metadata fallback on the failure path exists
/// only so `some-file/` still reads "Not a directory", not "cannot resolve".
pub fn resolve(ctx: &AppContext, raw: &str) -> Result<Resolved> {
    let requested = raw.trim().to_string();
    let lexical = expand(ctx, &requested)?;

    let canonical = match fs::canonicalize(&lexical) {
        Ok(canonical) => canonical,
        Err(error) => {
            if let Ok(meta) = fs::metadata(&lexical)
                && !meta.is_dir()
            {
                bail!(
                    "Not a directory: {} — /cd needs a folder; try its parent with /cd ..",
                    display(&lexical)
                );
            }
            if error.kind() == io::ErrorKind::NotFound {
                bail!(
                    "Directory does not exist: {} — check the spelling, or /cd .. to its parent and look from there",
                    display(&lexical)
                );
            }
            bail!(
                "Path could not be resolved: {} ({error}) — a symlink loop, a missing target or permissions are the usual cause; pick another directory with /cd ..",
                display(&lexical)
            );
        }
    };
    let meta = fs::metadata(&canonical).map_err(|error| {
        anyhow::anyhow!(
            "Path could not be resolved: {} ({error}) — run /cd again to check the new path",
            display(&lexical)
        )
    })?;
    if !meta.is_dir() {
        bail!(
            "Not a directory: {} — /cd needs a folder; try its parent with /cd ..",
            display(&lexical)
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o444 == 0 || mode & 0o111 == 0 {
            bail!(
                "Cannot read directory: {} — check its permissions, or pick another directory with /cd ..",
                display(&lexical)
            );
        }
    }
    if fs::read_dir(&canonical).is_err() {
        bail!(
            "Cannot read directory: {} — check its permissions, or pick another directory with /cd ..",
            display(&canonical)
        );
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

/// Check every candidate against the session boundary, and answer whether the
/// canonical destination is trusted (asked once, reused by the grant step).
///
/// A path inside the primary root or an explicitly added root needs no grant.
/// A symlink hop that is outside the boundary and untrusted is refused even in
/// restricted mode: that is how `..` and a link would otherwise escape
/// silently. The canonical target itself is allowed in restricted mode (the
/// caller will read nothing there).
///
/// `boundary` is the caller's canonical root list, computed once per move.
/// The typed path's canonical form is the resolution's own — it is not
/// canonicalized again — and each distinct hop canonical form is checked (and
/// trust-asked) once, however many spellings reach it. When a grant is
/// possible (trusted mode with a terminal or `--trust-folder`) every detour
/// is covered by that consent, so the hop walk is skipped outright: canonicalizing
/// each hop to reach an answer that was already decided was pure cost.
fn check_policy(
    resolved: &Resolved,
    boundary: &[PathBuf],
    mode: MoveMode,
    trust_folder: bool,
) -> Result<bool> {
    // In trusted mode an interactive consent (or `--trust-folder` headless)
    // covers the detour; without one there is nobody to grant it.
    let grant_possible = mode == MoveMode::Trusted && (trust_folder || io::stdin().is_terminal());
    let destination_trusted = trust::is_trusted(&resolved.canonical);
    if grant_possible {
        return Ok(destination_trusted);
    }
    let mut trusted_cache: HashMap<PathBuf, bool> =
        HashMap::from([(resolved.canonical.clone(), destination_trusted)]);
    let mut seen: HashSet<PathBuf> = HashSet::new();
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
        let candidate = if position == 0 {
            resolved.canonical.clone()
        } else {
            canonical_of(candidate)
        };
        if !seen.insert(candidate.clone()) {
            continue;
        }
        // A parent of the workspace is part of reaching it, not an escape:
        // macOS `/var` resolves to `/private/var`, so a hop at `/var` would
        // otherwise be refused while the final target is still checked below.
        let trusted = *trusted_cache
            .entry(candidate.clone())
            .or_insert_with(|| trust::is_trusted(&candidate));
        if boundary
            .iter()
            .any(|root| is_under(&candidate, root) || is_under(root, &candidate))
            || trusted
        {
            continue;
        }
        bail!(
            "Directory is outside your workspace: {} — trust it first (at the /cd prompt press y, or pass --trust-folder for this run)",
            display(&candidate)
        );
    }
    Ok(destination_trusted)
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

/// Commit an already-resolved destination: re-check, gate on trust, retarget.
///
/// Order is the contract. The TOCTOU re-check runs *before* any trust grant is
/// written, so a folder swapped or deleted between resolution and commit
/// leaves no grant behind; policy and the destination's trust answer are each
/// computed once (the boundary list and the trusted flag are shared by both
/// steps); and `retarget` is the only mutation, reached only when every check
/// has passed. `rechecked` says the caller already ran [`recheck_target`]
/// against this exact resolution (the [`decide`] path), so it is not repeated.
fn commit(
    ctx: &mut AppContext,
    resolved: &Resolved,
    mode: MoveMode,
    trust_folder: bool,
    rechecked: bool,
) -> Result<Change> {
    if !rechecked {
        recheck_target(resolved)?;
    }
    let boundary = ctx.boundary_roots();
    let destination_trusted = check_policy(resolved, &boundary, mode, trust_folder)?;

    let from = ctx.root.clone();
    let inside = boundary
        .iter()
        .any(|root| resolved.canonical == *root || is_under(&resolved.canonical, root));
    let mut trusted_now = false;
    if mode == MoveMode::Trusted && !destination_trusted && !trust_folder {
        if io::stdin().is_terminal() {
            // Interactive consent: the `y` at the preview prompt, or opening
            // this root in a terminal — the same statement a first interactive
            // launch makes. It covers destinations inside the boundary too:
            // the person was shown an "Untrusted folder" preview and said yes,
            // and a grant that was never written would lose this folder again
            // on the next resume. It also upgrades a restricted stay-put move
            // (`/cd .` → `y`) to a trusted one without moving.
            trust::check(&resolved.canonical, false)?;
            trusted_now = true;
        } else if !inside {
            bail!(
                "Directory is outside your workspace: {} — trust it first: run in a terminal and press y at the /cd prompt, or pass --trust-folder for this run",
                display(&resolved.canonical)
            );
        }
        // Headless and inside the boundary: allowed, and no grant is written
        // (there is nobody here to consent — same rule as a launch root).
    }

    // The boundary list's head is the primary root's canonical form, computed
    // once above; a no-op move keeps `previous_root` exactly as it was.
    let changed = resolved.canonical != boundary[0];
    if changed {
        ctx.retarget(resolved.canonical.clone());
    }
    Ok(Change {
        from,
        to: ctx.root.clone(),
        changed,
        restricted: mode == MoveMode::Restricted,
        trusted_now,
    })
}

/// Resolve, gate on trust, recheck, and only then commit the new root.
///
/// `trust_folder` is the non-interactive escape hatch; it never persists. On a
/// failure nothing in `ctx` has changed, and no trust grant has been written.
pub fn change(
    ctx: &mut AppContext,
    raw: &str,
    mode: MoveMode,
    trust_folder: bool,
) -> Result<Change> {
    let resolved = resolve(ctx, raw)?;
    commit(ctx, &resolved, mode, trust_folder, false)
}

/// Commit the choice made from a [`Preview`], reusing its resolution.
///
/// The confirmation surface calls this with `Move & trust` or `Move restricted`;
/// it does not re-implement resolution or the trust gate. What runs here is
/// the cheap re-check only: one canonicalization of the typed path against
/// the previewed canonical form, one metadata call, and a re-walk of the
/// symlink hops (metadata only, no canonicalization per hop) compared with
/// the previewed list — a hop repointed to a different detour that happens to
/// land on the same folder is still a changed destination, and is refused.
/// Everything else (boundary, trust, retarget) reads the policy decision from
/// the previewed resolution, against the context as it stands *now*, so a
/// root moved between preview and answer becomes the `previous_root` a later
/// `/cd -` returns to.
pub fn decide(
    ctx: &mut AppContext,
    preview: &Preview,
    mode: MoveMode,
    trust_folder: bool,
) -> Result<Change> {
    let resolved = &preview.resolved;
    recheck_target(resolved)?;
    let hops_now = symlink_hops(&resolved.lexical)?;
    if hops_now != resolved.hops {
        bail!(
            "Directory changed during the move: its symlink hops changed — run /cd again to review the new destination"
        );
    }
    commit(ctx, resolved, mode, trust_folder, true)
}

/// `cd` from the CLI. The process cwd is not changed: an `mn cd` run answers
/// with the resolved destination and points at the session verb that applies
/// it, so a script can never expect a shell-side cwd change.
pub fn run(ctx: &AppContext, args: &CdArgs) -> Result<Outcome> {
    match args.path.as_deref() {
        None => Ok(pwd(ctx)),
        Some(raw) => {
            let resolved = resolve(ctx, raw)?;
            // This verb applies nothing — it only answers — so a destination
            // inside the boundary needs no grant to be *named*. Outside it, a
            // headless run still needs the explicit one-run escape.
            let inside = ctx
                .boundary_roots()
                .iter()
                .any(|root| resolved.canonical == *root || is_under(&resolved.canonical, root));
            if !inside && !trust::is_trusted(&resolved.canonical) && !ctx.trust_folder {
                bail!(
                    "Directory is outside your workspace: {} — trust it first: in a session run /cd {} and press y, or pass --trust-folder for this run",
                    display(&resolved.canonical),
                    resolved.requested
                );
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
///
/// The root stays the first line (scripts scrape it); the trust grant and the
/// previous directory follow, because "where am I" in a session that can move
/// is only half answered by a path. The trust line is the *grant* state: no
/// grant on this machine means a restricted entry (or a headless launch)
/// activated nothing by trust, and `/cd .` then `y` is the way to grant it
/// once the person is looking at it.
pub fn pwd(ctx: &AppContext) -> Outcome {
    let trusted = trust::is_trusted(&canonical_of(&ctx.root));
    let mut text = format!("{}\n", display(&ctx.root));
    text.push_str(if trusted {
        "trust: granted on this machine\n"
    } else {
        "trust: no grant on this machine — a restricted entry activates no project config; /cd . then y grants trust here\n"
    });
    if let Some(previous) = &ctx.previous_root {
        text.push_str(&format!("previous: {} (/cd -)\n", display(previous)));
    }
    Outcome::new(
        "pwd",
        text,
        json!({
            "root": display(&ctx.root),
            "trusted": trusted,
            "previous": ctx.previous_root.as_ref().map(|p| display(p)),
        }),
    )
}

/// What a resumed session's saved working directory should become.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedRoot {
    /// The saved folder *is* the launch root: nothing to restore, no warning,
    /// and `previous_root` stays empty for a later `/cd -` to mean something.
    Current,
    /// Restore this canonical folder as the root.
    Restore(PathBuf),
    /// The saved folder belongs to another project: it is neither the launch
    /// folder nor a folder inside it. The launch folder wins and nothing is
    /// said, because a session that opens in the folder the terminal sat in
    /// has nothing to explain.
    Elsewhere(PathBuf),
    /// The saved folder cannot be used; the reason names the next action.
    Unavailable(String),
}

/// Whether `saved` is `launch` itself or a folder inside it.
///
/// Compared component by component on canonical paths, so `C:\project` does
/// not contain `C:\project-two`. A folder *above* the launch folder is not
/// included: starting memnoth in `project/src` must open `project/src`, not
/// the parent a previous `/cd ..` left behind.
fn within_launch(saved: &Path, launch: &Path) -> bool {
    saved == launch || saved.starts_with(launch)
}

/// Decide a saved working directory against the launch context.
///
/// The saved path is compared canonically: a session that `/cd`'d home to its
/// launch root saved the canonical spelling, and a raw comparison against a
/// non-canonical `--root` would warn "no longer available" about the folder
/// the session is already in. Deleted folders and folders whose trust was
/// forgotten fall back to the launch root with the reason attached.
///
/// A saved folder outside the launch folder's own tree is [`SavedRoot::Elsewhere`]:
/// memnoth was started in another project, and opening the old project there
/// would ignore the folder the terminal opened in. Inside the launch folder
/// the saved folder still wins, so a `/cd src` from yesterday survives a
/// relaunch from the project root.
pub fn saved_root(ctx: &AppContext, saved: &Path) -> SavedRoot {
    match resolve(ctx, &saved.to_string_lossy()) {
        Ok(resolved) if resolved.canonical == canonical_of(&ctx.root) => SavedRoot::Current,
        Ok(resolved) if !within_launch(&resolved.canonical, &canonical_of(&ctx.root)) => {
            SavedRoot::Elsewhere(resolved.canonical)
        }
        Ok(resolved) if trust::is_trusted(&resolved.canonical) => {
            SavedRoot::Restore(resolved.canonical)
        }
        Ok(resolved) => SavedRoot::Unavailable(format!(
            "{} is not trusted on this machine — /cd {} then y trusts it, or launch from it in a terminal",
            display(&resolved.canonical),
            display(&resolved.canonical)
        )),
        Err(error) => SavedRoot::Unavailable(format!("{error:#}")),
    }
}

/// Directory names under the fragment's parent that start with its last
/// component — the candidate list for completing a `/cd` argument.
///
/// Pure listing, no resolution policy: the fragment expands lexically against
/// the session root (`~` and a leading env var included, `-` offered whole),
/// only its parent directory is read, names are prefix-filtered (case
/// insensitively) before any `is_dir` stat, and the result is capped so a
/// huge parent cannot turn a Tab press into a scan. Symlinked directories
/// count: following them is `resolve`'s decision at move time, and *policy*
/// still gates the hop then.
pub fn directory_candidates(ctx: &AppContext, fragment: &str) -> Vec<PathBuf> {
    let fragment = fragment.trim();
    if fragment == "-" {
        return ctx.previous_root.iter().cloned().collect();
    }
    if fragment.is_empty() {
        return list_subdirectories(ctx, &ctx.root, "");
    }
    if fragment == "~" {
        // Completing bare `~` means listing home's folders, not home's
        // siblings that share its name.
        return match expand(ctx, fragment) {
            Ok(home) => list_subdirectories(ctx, &home, ""),
            Err(_) => Vec::new(),
        };
    }
    let Ok(lexical) = expand(ctx, fragment) else {
        return Vec::new();
    };
    let ends_with_sep = fragment.ends_with('/') || fragment.ends_with('\\');
    let (parent, prefix) = if ends_with_sep {
        (lexical.clone(), String::new())
    } else {
        match (lexical.parent(), lexical.file_name()) {
            (Some(parent), Some(name)) => {
                (parent.to_path_buf(), name.to_string_lossy().into_owned())
            }
            _ => (lexical.clone(), String::new()),
        }
    };
    list_subdirectories(ctx, &parent, &prefix)
}

fn list_subdirectories(_ctx: &AppContext, parent: &Path, prefix: &str) -> Vec<PathBuf> {
    const MAX_CANDIDATES: usize = 50;
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let prefix_lower = prefix.to_lowercase();
    let mut out: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !prefix_lower.is_empty() && !name.to_lowercase().starts_with(&prefix_lower) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            out.push(path);
            if out.len() >= MAX_CANDIDATES {
                break;
            }
        }
    }
    out.sort();
    out
}

/// Complete a `/cd` argument fragment: the sole candidate in full (with a
/// trailing separator, ready for the next component), or the longest common
/// prefix of several — the same contract a shell's Tab completion offers.
/// Returns `None` when nothing under the fragment's parent matches.
pub fn complete_directory_fragment(ctx: &AppContext, fragment: &str) -> Option<String> {
    let candidates = directory_candidates(ctx, fragment);
    let [only] = candidates.as_slice() else {
        if candidates.is_empty() {
            return None;
        }
        // Longest common (case-insensitive) prefix of the candidate names.
        let mut common = display(&candidates[0]).to_lowercase();
        for candidate in &candidates[1..] {
            let name = display(candidate).to_lowercase();
            let keep = common
                .chars()
                .zip(name.chars())
                .take_while(|(a, b)| a == b)
                .count();
            common.truncate(
                common
                    .char_indices()
                    .nth(keep)
                    .map(|(i, _)| i)
                    .unwrap_or(common.len()),
            );
            if common.is_empty() {
                break;
            }
        }
        // A common prefix that is only the parent path completes nothing.
        let parent = display(candidates[0].parent().unwrap_or(Path::new("")));
        return if common.len() > parent.len() {
            Some(common)
        } else {
            None
        };
    };
    Some(format!("{}/", display(only)))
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
        for raw in [r"\\server\share", "//server/share", r"\\?\UNC\server\share"] {
            let message = err(resolve(&ctx, raw).unwrap_err());
            assert!(
                message.starts_with("Network (UNC) paths are not supported"),
                "{message}"
            );
            assert!(message.contains("/cd ~/repo"), "{message}");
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

    #[test]
    fn duplicate_and_trailing_separators_resolve_to_the_same_directory() {
        let (_tmp, root, _) = dirs();
        let ctx = ctx_with_root(&root);
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        for raw in ["a//b", "a/b/", "a///b//", "./a/./b"] {
            let resolved = resolve(&ctx, raw).unwrap();
            assert_eq!(
                resolved.canonical,
                fs::canonicalize(root.join("a/b")).unwrap(),
                "{raw}"
            );
        }
    }

    #[test]
    fn another_users_home_is_refused_by_name() {
        let (_tmp, root, _) = dirs();
        let ctx = ctx_with_root(&root);
        for raw in ["~someone", "~someone/repo", "~+"] {
            let message = err(resolve(&ctx, raw).unwrap_err());
            assert!(message.contains("not supported"), "{raw}: {message}");
            assert!(message.contains("~/"), "{raw}: {message}");
        }
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn a_leading_env_var_expands_and_an_unset_one_names_itself() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let (_tmp, root, other) = dirs();
        let ctx = ctx_with_root(&root);
        // SAFETY: the lock is held and the variable is unique to this test.
        unsafe { std::env::set_var("MN_CD_TEST_ROOT_X7", &other) };
        let r = resolve(&ctx, "%MN_CD_TEST_ROOT_X7%").unwrap();
        assert_eq!(r.canonical, fs::canonicalize(&other).unwrap());
        let r = resolve(&ctx, "$MN_CD_TEST_ROOT_X7").unwrap();
        assert_eq!(r.canonical, fs::canonicalize(&other).unwrap());
        let r = resolve(&ctx, "${MN_CD_TEST_ROOT_X7}").unwrap();
        assert_eq!(r.canonical, fs::canonicalize(&other).unwrap());
        // Only the leading component expands: a literal `%…%` deeper in the
        // path is a folder name, so this stays a missing relative directory.
        let literal = err(resolve(&ctx, "sub/%MN_CD_TEST_ROOT_X7%").unwrap_err());
        assert!(literal.starts_with("Directory does not exist"), "{literal}");
        unsafe {
            std::env::set_var("MN_CD_TEST_UNSET_X7", "");
            std::env::remove_var("MN_CD_TEST_UNSET_X7");
        }
        for raw in ["%MN_CD_TEST_UNSET_X7%/repo", "$MN_CD_TEST_UNSET_X7/repo"] {
            let message = err(resolve(&ctx, raw).unwrap_err());
            assert!(message.contains("MN_CD_TEST_UNSET_X7"), "{raw}: {message}");
            assert!(message.contains("not set"), "{raw}: {message}");
        }
    }

    #[cfg(windows)]
    fn drive_of(path: &Path) -> u8 {
        let text = path.to_string_lossy();
        let at = if text.starts_with("\\\\?\\") { 4 } else { 0 };
        text.as_bytes()[at].to_ascii_uppercase()
    }

    #[cfg(windows)]
    #[test]
    fn drive_relative_on_the_session_drive_resolves_against_the_session_root() {
        let (_tmp, root, _) = dirs();
        std::fs::create_dir_all(root.join("sub")).unwrap();
        let ctx = ctx_with_root(&root);
        let drive = drive_of(&root) as char;
        // `E:sub` used to discard the session root and resolve against the
        // process cwd on drive E: — a directory nobody named.
        let r = resolve(&ctx, &format!("{drive}:sub")).unwrap();
        assert_eq!(r.canonical, fs::canonicalize(root.join("sub")).unwrap());
        // Bare `E:` is the session root itself on that drive.
        let r = resolve(&ctx, &format!("{drive}:")).unwrap();
        assert_eq!(r.canonical, fs::canonicalize(&root).unwrap());
        // Rooted without a drive borrows the session root's drive.
        let r = resolve(&ctx, "\\").unwrap();
        assert_eq!(
            r.canonical,
            fs::canonicalize(format!("{drive}:\\")).unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn drive_relative_on_another_drive_is_refused_with_the_full_form() {
        let (_tmp, root, _) = dirs();
        let ctx = ctx_with_root(&root);
        let mine = drive_of(&root);
        let other_drive = if mine == b'C' { 'D' } else { 'C' };
        let message = err(resolve(&ctx, &format!("{other_drive}:repo")).unwrap_err());
        assert!(message.contains("Drive-relative"), "{message}");
        assert!(
            message.contains(&format!("type the full path, e.g. {other_drive}:")),
            "{message}"
        );
    }

    #[test]
    fn a_destination_deleted_between_preview_and_commit_leaves_everything_intact() {
        let (_tmp, root, other) = dirs();
        let mut ctx = ctx_with_root(&root);
        let previewed = preview(&ctx, other.to_str().unwrap()).unwrap();
        std::fs::remove_dir_all(&other).unwrap();
        let message = err(decide(&mut ctx, &previewed, MoveMode::Trusted, true).unwrap_err());
        assert!(message.contains("changed or disappeared"), "{message}");
        assert!(message.contains("run /cd again"), "{message}");
        assert_eq!(ctx.root, root, "a refused commit must not move the root");
        assert!(ctx.previous_root.is_none());
    }

    /// Symlink fixtures need a helper per platform; `None` means "cannot
    /// create one here" and the caller skips rather than fails.
    fn link_dir(target: &Path, link: &Path) -> Option<()> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).ok()?;
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_dir(target, link).ok()?;
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (target, link);
            return None;
        }
        Some(())
    }

    #[test]
    fn a_symlink_repointed_between_preview_and_commit_is_refused() {
        let (tmp, root, other) = dirs();
        let third = tmp.path().join("third");
        std::fs::create_dir_all(&third).unwrap();
        let link = root.join("via-link");
        if link_dir(&other, &link).is_none() {
            return;
        }
        let mut ctx = ctx_with_root(&root);
        let previewed = preview(&ctx, link.to_str().unwrap()).unwrap();
        // Repoint the link at a different folder: same typed path, new target.
        std::fs::remove_file(&link)
            .or_else(|_| std::fs::remove_dir(&link))
            .unwrap();
        link_dir(&third, &link).unwrap();
        let message = err(decide(&mut ctx, &previewed, MoveMode::Restricted, false).unwrap_err());
        assert!(message.contains("changed during the move"), "{message}");
        assert_eq!(ctx.root, root);
        assert!(ctx.previous_root.is_none());
    }

    #[test]
    fn preview_names_the_symlink_detour_it_would_take() {
        let (_tmp, root, outside) = dirs();
        let link = root.join("escape");
        if link_dir(&outside, &link).is_none() {
            return;
        }
        let ctx = ctx_with_root(&root);
        let previewed = preview(&ctx, link.to_str().unwrap()).unwrap();
        let text = previewed.text();
        assert!(text.contains("Via symlinks:"), "{text}");
        assert!(text.contains(&display(&link)), "{text}");
    }

    #[test]
    fn a_symlink_to_a_regular_file_is_not_a_directory() {
        let (_tmp, root, _) = dirs();
        let file = root.join("real-file");
        std::fs::write(&file, "x").unwrap();
        let link = root.join("file-link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&file, &link).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_file(&file, &link).is_err() {
            return;
        }
        #[cfg(not(any(unix, windows)))]
        return;
        let ctx = ctx_with_root(&root);
        let message = err(resolve(&ctx, "file-link").unwrap_err());
        assert!(message.starts_with("Not a directory"), "{message}");
    }

    #[test]
    fn previous_root_toggles_across_a_chain_and_noop_decide_preserves_it() {
        let (tmp, root, other) = dirs();
        let third = tmp.path().join("third");
        std::fs::create_dir_all(&third).unwrap();
        let mut ctx = ctx_with_root(&root);
        change(&mut ctx, other.to_str().unwrap(), MoveMode::Trusted, true).unwrap();
        change(&mut ctx, third.to_str().unwrap(), MoveMode::Trusted, true).unwrap();
        assert_eq!(ctx.previous_root, Some(fs::canonicalize(&other).unwrap()));
        // `/cd -` twice toggles back and forth.
        let back = change(&mut ctx, "-", MoveMode::Trusted, true).unwrap();
        assert_eq!(back.to, fs::canonicalize(&other).unwrap());
        assert_eq!(ctx.previous_root, Some(fs::canonicalize(&third).unwrap()));
        // A no-op decide (already here) must not clobber the toggle target.
        let previewed = preview(&ctx, other.to_str().unwrap()).unwrap();
        let noop = decide(&mut ctx, &previewed, MoveMode::Trusted, true).unwrap();
        assert!(!noop.changed);
        assert_eq!(ctx.previous_root, Some(fs::canonicalize(&third).unwrap()));
    }

    #[test]
    fn decide_after_an_intervening_move_makes_that_root_the_previous_one() {
        let (_tmp, root, other) = dirs();
        let mut ctx = ctx_with_root(&root);
        let previewed = preview(&ctx, other.to_str().unwrap()).unwrap();
        // Another move lands first (A -> other is the preview; go A -> root/sub
        // via a real change so `previous_root` semantics are the commit's own).
        std::fs::create_dir_all(root.join("sub")).unwrap();
        change(&mut ctx, "sub", MoveMode::Trusted, true).unwrap();
        let applied = decide(&mut ctx, &previewed, MoveMode::Trusted, true).unwrap();
        assert_eq!(applied.to, fs::canonicalize(&other).unwrap());
        assert_eq!(
            ctx.previous_root,
            Some(fs::canonicalize(root.join("sub")).unwrap()),
            "the root at commit time, not the root at preview time"
        );
    }

    #[test]
    fn an_added_root_policy_admits_a_hop_into_it_in_restricted_mode() {
        let (_tmp, root, outside) = dirs();
        let inner = outside.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        let link = root.join("to-added");
        if link_dir(&inner, &link).is_none() {
            return;
        }
        let mut ctx = ctx_with_root(&root);
        // Without the added root the same hop is an escape and is refused.
        assert!(
            change(
                &mut ctx,
                link.to_str().unwrap(),
                MoveMode::Restricted,
                false
            )
            .is_err()
        );
        ctx.added_roots.push(outside.clone());
        let moved = change(
            &mut ctx,
            link.to_str().unwrap(),
            MoveMode::Restricted,
            false,
        )
        .unwrap();
        assert_eq!(moved.to, fs::canonicalize(&inner).unwrap());
    }

    #[test]
    fn pwd_reports_the_root_its_trust_state_and_the_previous_directory() {
        let (_tmp, root, other) = dirs();
        let mut ctx = ctx_with_root(&root);
        change(&mut ctx, other.to_str().unwrap(), MoveMode::Trusted, true).unwrap();
        let outcome = pwd(&ctx);
        let first = outcome.text.lines().next().unwrap_or_default();
        assert_eq!(first, display(&fs::canonicalize(&other).unwrap()));
        assert!(outcome.text.contains("trust: no grant"), "{}", outcome.text);
        assert!(outcome.text.contains("previous:"), "{}", outcome.text);
        assert!(outcome.text.contains("/cd -"), "{}", outcome.text);
        assert_eq!(outcome.data["trusted"], serde_json::json!(false));
        assert_eq!(outcome.data["previous"], serde_json::json!(display(&root)));
    }

    #[test]
    fn saved_root_distinguishes_current_deleted_and_untrusted() {
        let (_tmp, root, other) = dirs();
        let ctx = ctx_with_root(&root);
        // Saved == launch root (canonical comparison): a quiet no-op, which
        // the old raw comparison warned about as "no longer available".
        assert_eq!(saved_root(&ctx, &root), SavedRoot::Current);
        assert_eq!(
            saved_root(&ctx, &fs::canonicalize(&root).unwrap()),
            SavedRoot::Current
        );
        // Deleted since it was saved.
        let gone = other.join("gone");
        match saved_root(&ctx, &gone) {
            SavedRoot::Unavailable(reason) => {
                assert!(reason.starts_with("Directory does not exist"), "{reason}")
            }
            other_outcome => panic!("deleted folder must be Unavailable, got {other_outcome:?}"),
        }
        // Present but in another project: the launch folder wins, silently,
        // whether or not the other folder is trusted. Opening it would ignore
        // the folder the terminal opened in (the reported workspace bug).
        match saved_root(&ctx, &other) {
            SavedRoot::Elsewhere(found) => {
                assert_eq!(found, fs::canonicalize(&other).unwrap())
            }
            other_outcome => panic!("another project must be Elsewhere, got {other_outcome:?}"),
        }
        // A folder inside the launch tree is the same project, so it is never
        // Elsewhere: it is restored, or refused when it is not trusted here.
        let inside = root.join("inside");
        std::fs::create_dir_all(&inside).unwrap();
        match saved_root(&ctx, &inside) {
            SavedRoot::Restore(restored) => {
                assert_eq!(restored, fs::canonicalize(&inside).unwrap())
            }
            SavedRoot::Unavailable(reason) => assert!(reason.contains("not trusted"), "{reason}"),
            other_outcome => panic!("a subfolder must stay in the project, got {other_outcome:?}"),
        }
        // A folder *above* the launch folder is not the same project either:
        // launching in `inside` must open `inside`, not the parent left behind
        // by an earlier `/cd ..`.
        let ctx_inside = ctx_with_root(&inside);
        match saved_root(&ctx_inside, &root) {
            SavedRoot::Elsewhere(_) => {}
            other_outcome => panic!("a parent folder must be Elsewhere, got {other_outcome:?}"),
        }
    }

    #[test]
    fn directory_candidates_and_fragment_completion_come_from_one_listing() {
        let (_tmp, root, _) = dirs();
        for name in ["sub-a", "sub-b", "other-dir"] {
            std::fs::create_dir_all(root.join(name)).unwrap();
        }
        std::fs::write(root.join("sub-file"), "x").unwrap();
        let ctx = ctx_with_root(&root);
        let candidates = directory_candidates(&ctx, "sub");
        let names: Vec<String> = candidates
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["sub-a", "sub-b"],
            "files never complete a directory"
        );
        // Several matches complete to their common prefix only.
        let completed = complete_directory_fragment(&ctx, "sub").unwrap();
        assert!(completed.ends_with("sub-"), "{completed}");
        // One match completes in full, ready for the next component.
        let completed = complete_directory_fragment(&ctx, "sub-a").unwrap();
        assert!(completed.ends_with("sub-a/"), "{completed}");
        // Nothing under a missing parent completes to nothing — no panic, no guess.
        assert!(directory_candidates(&ctx, "missing/child").is_empty());
        assert_eq!(complete_directory_fragment(&ctx, "missing/child"), None);
        // `-` offers the previous directory whole.
        let mut ctx = ctx_with_root(&root);
        ctx.previous_root = Some(root.clone());
        assert_eq!(directory_candidates(&ctx, "-"), vec![root]);
    }

    #[test]
    fn render_cd_result_text_is_one_line_with_exact_cases() {
        assert_eq!(render_cd_result_text("/a", "/b", true), "cd /a -> /b ok");
        assert_eq!(
            render_cd_result_text("/a", "/b", false),
            "cd /a -> /b failed"
        );
        // A blank side is kept verbatim, so its surrounding spaces remain.
        assert_eq!(render_cd_result_text("", "/b", true), "cd  -> /b ok");
        assert_eq!(render_cd_result_text("/a", "", false), "cd /a ->  failed");
        assert_eq!(render_cd_result_text("", "", true), "cd  ->  ok");
        assert_eq!(render_cd_result_text("", "", false), "cd  ->  failed");
        // One line only: no newline in either outcome.
        for text in [
            render_cd_result_text("/a", "/b", true),
            render_cd_result_text("", "", false),
        ] {
            assert!(!text.contains('\n'), "{text:?}");
        }
    }

    #[test]
    fn render_cd_history_is_one_cd_step_per_line_in_order() {
        let cases: &[(&str, &[&str], &str)] = &[
            ("empty", &[], "no cd history"),
            ("single", &["/a"], "cd /a"),
            (
                "mixed",
                &["/a", "relative/dir", "~/home"],
                "cd /a\ncd relative/dir\ncd ~/home",
            ),
            ("duplicate", &["/a", "/a", "/b"], "cd /a\ncd /a\ncd /b"),
            (
                "unicode",
                &["/café", "/日本語/ディレクトリ"],
                "cd /café\ncd /日本語/ディレクトリ",
            ),
        ];
        for (name, steps, expected) in cases {
            let owned: Vec<String> = steps.iter().map(|s| s.to_string()).collect();
            let rendered = render_cd_history(&owned);
            assert_eq!(rendered, *expected, "{name}");
            assert!(!rendered.ends_with('\n'), "{name}: trailing newline");
        }
    }
}
