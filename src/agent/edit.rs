//! Reading and editing workspace files for the session's agent.
//!
//! A model that can change a file needs three things this module provides, in
//! this order:
//!
//! 1. **A path it cannot escape.** Every path is relative, is resolved under the
//!    workspace root, and is refused if any component is `..` or absolute. The
//!    parent is canonicalised before the check so a symlink cannot turn
//!    `src/link` into `/etc`.
//! 2. **A change it cannot misfire.** `edit_file` replaces one exact snippet
//!    that must occur exactly once, line endings aside (a CRLF file and an LF
//!    snippet are the same text). Zero matches means the model guessed the
//!    text and must read the file; two matches means the model has not said
//!    which one, and picking one is the change nobody reviewed.
//! 3. **A preview a person can read before it happens.** [`Preview`] carries both
//!    sides and a short diff; the TUI shows it and the write only happens after
//!    an explicit yes.
//!
//! The store also refuses to resize a file past [`MAX_FILE_BYTES`] and refuses
//! non-UTF-8, because a text edit it cannot show is not one a person can approve.
//! The state directories are off-limits: an agent editing `.memnoth/graph.db` or
//! `.git/` is not working on the code, it is damaging the tools that describe it.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

/// Largest file the agent will read or write. The same bound the harness uses
/// for a file edit, stated once here.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;

/// Lines a `read_file` returns when no range is asked for.
pub const MAX_READ_LINES: usize = 2000;

/// How much of a file a read will look at.
///
/// Larger than [`MAX_FILE_BYTES`] on purpose: the write cap exists so the
/// preview stays reviewable, and a read has no such cost. This is the ceiling
/// that keeps a stray 2 GB log from being read into memory.
pub const MAX_READ_BYTES: u64 = 8 * 1024 * 1024;

/// Lines of diff shown in a confirmation, per side.
pub const PREVIEW_LINES: usize = 14;

/// A change that has been worked out but not written.
#[derive(Debug, Clone)]
pub struct Preview {
    /// Where the write will land, absolute.
    pub path: PathBuf,
    /// The canonical directory `path` was resolved in, re-checked at write time
    /// so a parent swapped for a symlink after the preview cannot redirect it.
    pub parent: PathBuf,
    /// The same path relative to the workspace, for the screen.
    pub display: String,
    /// The file before the change (empty when it is being created).
    pub before: String,
    /// The file after it.
    pub after: String,
    /// Whether the file does not exist yet.
    pub created: bool,
    /// Lines the replaced snippet had.
    pub removed: usize,
    /// Lines it now has.
    pub added: usize,
}

impl Preview {
    /// The text a confirmation box shows: what, where, and the change.
    ///
    /// Both sides, not a line count. "1 line(s) → 1" is a change nobody can
    /// judge, and a person who cannot judge a prompt learns to press `y`.
    pub fn confirmation(&self) -> String {
        let verb = if self.created { "create" } else { "edit" };
        let mut out = format!(
            "{verb} {} ({} line(s) → {})\n",
            self.display, self.removed, self.added
        );
        if self.created {
            for line in clip_lines(&self.after, PREVIEW_LINES) {
                out.push_str(&format!("+ {line}\n"));
            }
            return out;
        }
        out.push_str(&hunk(&self.before, &self.after, PREVIEW_LINES).text());
        out
    }
}

/// The part of a change a person needs to see.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hunk {
    context_before: Vec<String>,
    removed: Vec<String>,
    added: Vec<String>,
    context_after: Vec<String>,
    removed_elided: usize,
    added_elided: usize,
}

impl Hunk {
    /// Render as a diff: `  ` for context, `-` and `+` for the change.
    fn text(&self) -> String {
        let mut out = String::new();
        for line in &self.context_before {
            out.push_str(&format!("  {line}\n"));
        }
        for line in &self.removed {
            out.push_str(&format!("- {line}\n"));
        }
        if self.removed_elided > 0 {
            out.push_str(&format!(
                "… ({} more line(s) removed)\n",
                self.removed_elided
            ));
        }
        for line in &self.added {
            out.push_str(&format!("+ {line}\n"));
        }
        if self.added_elided > 0 {
            out.push_str(&format!("… ({} more line(s) added)\n", self.added_elided));
        }
        for line in &self.context_after {
            out.push_str(&format!("  {line}\n"));
        }
        out
    }
}

/// The differing block of two texts, with a little context on each side.
///
/// A common prefix and suffix are trimmed first, so a one-line change in a
/// thousand-line file does not turn the confirmation into the file. Each side is
/// clipped to `limit` lines, and the remainder is counted rather than hidden.
fn hunk(before: &str, after: &str, limit: usize) -> Hunk {
    const CONTEXT: usize = 2;
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();

    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let start = prefix.saturating_sub(CONTEXT);
    let context_before = old[start..prefix]
        .iter()
        .take(CONTEXT)
        .map(|line| line.to_string())
        .collect();

    let old_change: Vec<String> = old[prefix..old.len() - suffix]
        .iter()
        .map(|line| line.to_string())
        .collect();
    let new_change: Vec<String> = new[prefix..new.len() - suffix]
        .iter()
        .map(|line| line.to_string())
        .collect();

    let context_after = old[old.len() - suffix..(old.len() - suffix + CONTEXT).min(old.len())]
        .iter()
        .map(|line| line.to_string())
        .collect();

    let (removed, removed_elided) = clip(old_change, limit);
    let (added, added_elided) = clip(new_change, limit);

    Hunk {
        context_before,
        removed,
        added,
        context_after,
        removed_elided,
        added_elided,
    }
}

fn clip(lines: Vec<String>, limit: usize) -> (Vec<String>, usize) {
    if lines.len() <= limit {
        return (lines, 0);
    }
    let elided = lines.len() - limit;
    (lines.into_iter().take(limit).collect(), elided)
}

fn clip_lines(text: &str, limit: usize) -> Vec<String> {
    let mut lines: Vec<String> = text.lines().take(limit).map(str::to_string).collect();
    if text.lines().count() > limit {
        lines.push("…".to_string());
    }
    lines
}

/// Render a one-line outcome for an edit that was applied or skipped.
///
/// Pure: no filesystem is touched, so a caller can record the result of a
/// decision that was never written. A blank path has no name to report, so
/// `none` stands in for it, and the path is trimmed to keep the line clean.
pub fn render_edit_result(path: &str, applied: bool) -> String {
    let outcome = if applied { "applied" } else { "skipped" };
    let name = match path.trim() {
        "" => "none",
        trimmed => trimmed,
    };
    format!("edit {name} {outcome}")
}

/// Resolve a model-supplied path under `root`, or refuse it by name.
///
/// A path may name a file whose parent directories do not exist yet: writing
/// `a/b/c.txt` creates them, because otherwise "make a folder" would need a
/// shell the agent does not have, and the person would be told to do the one
/// step the tool existed to do.
///
/// What is checked is where the path **lands**. The deepest part that already
/// exists is canonicalised — so a symlink on any component it passes through is
/// resolved — and it must sit inside the workspace. The names below it are
/// created afterwards and cannot point anywhere: they are plain components of a
/// path whose anchor is already known to be inside.
pub fn resolve(root: &Path, relative: &str) -> Result<PathBuf> {
    let trimmed = relative.trim();
    if trimmed.is_empty() {
        bail!("the path is empty");
    }
    let candidate = Path::new(trimmed);
    if !candidate.is_absolute() {
        for component in candidate.components() {
            match component {
                Component::ParentDir => {
                    bail!("{trimmed} contains `..`; the agent stays inside the workspace")
                }
                Component::RootDir | Component::Prefix(_) => {
                    bail!("{trimmed} is not a relative path")
                }
                _ => {}
            }
        }
    }

    let canonical_root = root
        .canonicalize()
        .with_context(|| format!("workspace {} is unreadable", root.display()))?;
    // An absolute path is accepted when it lands inside the workspace: people
    // and models name files that way, and refusing the spelling instead of the
    // location is a failure with no cause the reader can act on.
    let absolute = if candidate.is_absolute() {
        candidate.to_path_buf()
    } else {
        root.join(candidate)
    };

    let mut existing = absolute.clone();
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name().map(|name| name.to_os_string()) else {
            bail!("{trimmed} cannot be resolved inside the workspace");
        };
        missing.push(name);
        if !existing.pop() {
            bail!("{trimmed} cannot be resolved inside the workspace");
        }
    }
    missing.reverse();

    // `existing` is either the file itself or its deepest existing ancestor.
    // Canonicalising it is what refuses a symlink out of the workspace, and
    // what makes a drive letter's case stop mattering.
    let anchor = existing
        .canonicalize()
        .with_context(|| format!("cannot resolve {}", existing.display()))?;
    if !anchor.starts_with(&canonical_root) {
        // Name the root and the one flag that widens it. "Outside the workspace"
        // on its own left the model with no next step but telling the person to
        // move the file by hand, which is the one thing they asked it to do.
        bail!(
            "{trimmed} resolves outside this session's workspace ({}). A path outside the root \
             cannot be read or written. To work there, start the session from that directory or \
             pass `--root <dir>` to `memnoth`.",
            canonical_root.display()
        );
    }
    let mut resolved = anchor;
    for name in &missing {
        if name == ".." {
            bail!("{trimmed} is not a plain path");
        }
        resolved.push(name);
    }

    // Tool state is not work in progress: an agent editing `.memnoth/graph.db`
    // or `.git/` is damaging the tools that describe the code. The one
    // exemption is the plan artifact itself — `.memnoth/plans/*.md` — which
    // Plan mode exists to write; everything else under `.memnoth/` stays
    // refused here and is confined again by the caller.
    if let Ok(inside) = resolved.strip_prefix(&canonical_root)
        && let Some(Component::Normal(first)) = inside.components().next()
        && (first == ".git" || first == ".memnoth")
    {
        let mut components = inside.components();
        let _ = components.next();
        let plan_exempt = first == ".memnoth"
            && matches!(components.next(), Some(Component::Normal(second)) if second == "plans")
            && resolved.extension().is_some_and(|ext| ext == "md");
        if !plan_exempt {
            bail!("{trimmed} is inside tool state; the agent does not edit it");
        }
    }
    Ok(resolved)
}

/// Resolve a directory argument (a command's `cwd`) inside the workspace.
///
/// Like [`resolve`], but requires an existing directory and repairs one common
/// model mistake: repeating the workspace's own trailing components, e.g.
/// passing `ashoes-eweb/backend` when the root is already `.../ashoes-eweb`.
/// Missing directories list the immediate choices instead of surfacing a raw
/// shell "cannot find" error later.
pub fn resolve_dir(root: &Path, relative: &str) -> Result<PathBuf> {
    let trimmed = relative.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == "./" || trimmed == ".\\" {
        let canonical = root
            .canonicalize()
            .with_context(|| format!("workspace {} is unreadable", root.display()))?;
        if canonical.is_dir() {
            return Ok(canonical);
        }
        bail!("workspace {} is not a directory", canonical.display());
    }
    let canonical_root = root
        .canonicalize()
        .with_context(|| format!("workspace {} is unreadable", root.display()))?;
    if trimmed.contains("..") || Path::new(&relative.replace('\\', "/")).is_absolute() {
        bail!("{trimmed} is not a plain relative directory");
    }
    let ordered_text = relative.replace('\\', "/");
    let ordered = Path::new(&ordered_text);
    if ordered.components().any(|part| {
        matches!(
            part,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        bail!("{trimmed} is not a plain relative directory");
    }
    let mut candidates = vec![trimmed.to_string()];
    if let Some(repaired) = strip_repeated_root_prefix(&canonical_root, trimmed) {
        candidates.push(repaired);
    }
    let mut last_error = None;
    for candidate in &candidates {
        match resolve(root, candidate) {
            Ok(path) if path.is_dir() => return Ok(path),
            Ok(path) => last_error = Some(format!("{} is a file, not a directory", path.display())),
            Err(error) => last_error = Some(format!("{error:#}")),
        }
    }
    let available = immediate_subdirectories(&canonical_root);
    let choices = if available.is_empty() {
        "(none)".to_string()
    } else {
        available.join(", ")
    };
    bail!(
        "cwd `{trimmed}` is not a directory under workspace {}. Available folders: {choices}. {}",
        canonical_root.display(),
        last_error.unwrap_or_default()
    )
}

/// Strip leading components of `relative` that merely repeat the tail of the
/// workspace root, e.g. root `.../trail-mem/ashoes-eweb` + `ashoes-eweb/backend`.
fn strip_repeated_root_prefix(root: &Path, relative: &str) -> Option<String> {
    let root_parts: Vec<String> = root
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let input_parts: Vec<String> = Path::new(&relative.replace('\\', "/"))
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    if input_parts.len() <= 1 || root_parts.is_empty() {
        return None;
    }
    for count in (1..input_parts.len()).rev() {
        if count <= root_parts.len()
            && root_parts[root_parts.len() - count..] == input_parts[..count]
        {
            let original: Vec<String> = Path::new(&relative.replace('\\', "/"))
                .components()
                .filter_map(|part| match part {
                    Component::Normal(name) => Some(name.to_string_lossy().to_string()),
                    _ => None,
                })
                .collect();
            return Some(original[count..].join("/"));
        }
    }
    None
}

fn immediate_subdirectories(root: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            !matches!(
                name.as_str(),
                "node_modules" | ".git" | ".memnoth" | "target" | "dist" | "build"
            )
        })
        .collect();
    names.sort();
    names.truncate(16);
    names
}

/// Whether `relative` resolves — canonically, symlinks included — to a plan
/// document: a `.md` file under the workspace's `plans/` or
/// `.memnoth/plans/`.
///
/// Judged on where the path *lands*, not how it is spelled: `plans/link`
/// symlinked at `src` resolves to `src/…` and is not a plan document, and
/// `plans/../src/x.md` never reaches here (resolution refuses `..`).
/// Plan-mode confinement checks this before any edit is previewed, so a
/// spelling that passes a string test cannot smuggle a source write past
/// the mode gate.
pub fn resolved_is_plan_doc(root: &Path, relative: &str) -> Result<bool> {
    let resolved = resolve(root, relative)?;
    if !resolved.extension().is_some_and(|ext| ext == "md") {
        return Ok(false);
    }
    let canonical_root = root
        .canonicalize()
        .with_context(|| format!("workspace {} is unreadable", root.display()))?;
    Ok(resolved.starts_with(canonical_root.join("plans"))
        || resolved.starts_with(canonical_root.join(".memnoth").join("plans")))
}

/// List a workspace directory for `read_file` when the path names a folder.
///
/// Models regularly try to "read" a directory before discovering whether it is
/// a file. Returning a sorted inventory with a hint for the right next tool is
/// more useful than a hard error and keeps the call a success.
pub fn list_directory(root: &Path, relative: &str, limit: usize) -> Result<String> {
    let dir = resolve(root, relative)?;
    if !dir.is_dir() {
        bail!("{} is not a directory", relative.trim());
    }
    let mut entries: Vec<(String, bool)> = std::fs::read_dir(&dir)
        .with_context(|| format!("cannot list {}", dir.display()))?
        .filter_map(Result::ok)
        .map(|entry| {
            let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            (entry.file_name().to_string_lossy().to_string(), is_dir)
        })
        .collect();
    entries.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase()))
    });
    let total = entries.len();
    let shown = total.min(limit.max(1));
    let mut out = format!(
        "{} is a directory ({total} entries). Pass a file path to `read_file`, or use `search_text` with `path` set to this directory.\n",
        relative.trim()
    );
    for (name, is_dir) in entries.iter().take(shown) {
        out.push_str("  ");
        out.push_str(name);
        if *is_dir {
            out.push('/');
        }
        out.push('\n');
    }
    if shown < total {
        out.push_str(&format!("  … {} more entries\n", total - shown));
    }
    Ok(out)
}

/// Read a file for the model, optionally a line range.
///
/// Raw text, not numbered lines: an edit is a byte-exact replacement, and line
/// numbers in the output would be copied into `old` and never match.
pub fn read(
    root: &Path,
    relative: &str,
    start: Option<usize>,
    end: Option<usize>,
) -> Result<String> {
    let path = resolve(root, relative)?;
    // A read is not an edit: a file too large to rewrite is still a file the
    // model may need a hundred lines of. Reading its beginning, and saying that
    // it did, beats refusing the whole thing — the old cap turned every large
    // generated file into a tool failure.
    let (text, truncated) = read_prefix(&path, MAX_READ_BYTES, relative)?;
    if text.trim().is_empty() && !truncated {
        return Ok(format!(
            "({relative} is empty. To fill it, call edit_file with `old` set to \"\" and the content in `new`.)"
        ));
    }
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let more = if truncated { "+" } else { "" };
    // `lines()` drops the final newline; a read that reaches the end of the file
    // should end the way the file does, or an `old` snippet copied from it will
    // not match on the last line.
    let join = |from: usize, to: usize| {
        let mut out = lines[from..to].join("\n");
        if to == total && text.ends_with('\n') {
            out.push('\n');
        }
        out
    };

    if start.is_none() && end.is_none() {
        let shown = total.min(MAX_READ_LINES);
        let mut out = join(0, shown);
        if shown < total || truncated {
            out.push_str(&format!(
                "\n… ({shown} line(s) shown{})",
                if shown < total {
                    format!(" of {total}{more}; ask for a range to read further")
                } else if truncated {
                    "; the file is larger than the part that was read".to_string()
                } else {
                    String::new()
                }
            ));
        }
        return Ok(out);
    }

    let first = start.unwrap_or(1).max(1);
    if first > total {
        bail!("{relative} has {total}{more} line(s); line {first} does not exist");
    }
    let last = end.unwrap_or(total).max(first).min(total);
    let mut out = join(first - 1, last);
    if last < total || truncated {
        out.push_str(&format!("\n… (lines {first}–{last} of {total}{more})"));
    }
    Ok(out)
}

/// Work out an edit without writing it.
///
/// `old` must occur exactly once. An empty `old` creates a new file and is
/// refused when the file already exists: the difference between "create" and
/// "replace this file entirely" is too large to infer from an empty string.
pub fn preview_edit(root: &Path, relative: &str, old: &str, new: &str) -> Result<Preview> {
    let path = resolve(root, relative)?;
    let parent = path
        .parent()
        .map(Path::to_path_buf)
        .with_context(|| format!("{relative} does not name a file in a directory"))?;

    if new.len() as u64 > MAX_FILE_BYTES {
        bail!("the new content is larger than {MAX_FILE_BYTES} bytes");
    }

    let exists = path.exists();
    if old.is_empty() {
        if exists {
            bail!("{relative} already exists; give the text to replace as `old`");
        }
        // An empty file is a real request: `.keep`, a placeholder module, a
        // lock file a tool will fill later. Refusing it made the model reach
        // for a workaround, and there was nothing to reach for.
        return Ok(Preview {
            path,
            parent,
            display: relative.trim().to_string(),
            before: String::new(),
            after: new.to_string(),
            created: true,
            removed: 0,
            added: new.lines().count(),
        });
    }

    if !exists {
        bail!("{relative} does not exist; read the file or create it with an empty `old`");
    }
    let before = read_utf8(&path)?;
    let range = locate(&before, old, relative)?;
    // The replacement is written in the file's own ending, so a CRLF file stays
    // CRLF instead of growing a second convention.
    let replacement = with_ending(new, ending_for(&before));
    let after = format!(
        "{}{replacement}{}",
        &before[..range.start],
        &before[range.end..]
    );
    if after == before {
        bail!("`new` is identical to `old`, so there is nothing to change");
    }
    if after.len() as u64 > MAX_FILE_BYTES {
        bail!("the result would be larger than {MAX_FILE_BYTES} bytes");
    }

    Ok(Preview {
        path,
        parent,
        display: relative.trim().to_string(),
        before,
        after,
        created: false,
        removed: old.lines().count().max(1),
        added: new.lines().count(),
    })
}

/// Work out a whole-file write without writing it.
///
/// Unlike `edit_file` (which replaces one snippet and refuses to overwrite an
/// existing file with an empty `old`), `write_file` is the explicit full-file
/// operation: it creates a missing file or replaces an existing one with
/// `content`. The same size bound, UTF-8 requirement, workspace confinement
/// and write-time re-checks as an edit apply.
pub fn preview_write(root: &Path, relative: &str, content: &str) -> Result<Preview> {
    let path = resolve(root, relative)?;
    let parent = path
        .parent()
        .map(Path::to_path_buf)
        .with_context(|| format!("{relative} does not name a file in a directory"))?;
    if content.len() as u64 > MAX_FILE_BYTES {
        bail!("the content is larger than {MAX_FILE_BYTES} bytes");
    }
    let exists = path.exists();
    let before = if exists {
        let meta = std::fs::metadata(&path)
            .with_context(|| format!("cannot inspect {}", path.display()))?;
        if !meta.is_file() {
            bail!(
                "{} is not a file; write_file writes files, not directories",
                relative.trim()
            );
        }
        read_utf8(&path)?
    } else {
        String::new()
    };
    Ok(Preview {
        path,
        parent,
        display: relative.trim().to_string(),
        before: before.clone(),
        after: content.to_string(),
        created: !exists,
        removed: if exists { before.lines().count() } else { 0 },
        added: content.lines().count(),
    })
}

/// Write a previewed change. The caller must have confirmed it first.
///
/// The confirmation is the last word, so what is written has to still be what
/// was confirmed. Three things are re-checked here rather than trusted from the
/// preview, because a prompt gives another process time to move things:
///
/// 1. the directory still resolves inside the workspace — a parent swapped for a
///    symlink after the preview would otherwise redirect the write;
/// 2. the target is not a symlink — writing through one leaves the workspace;
/// 3. the file still holds the text the preview was computed from — a second
///    writer would otherwise be silently overwritten by a change that was
///    approved against the old file.
pub fn apply(preview: &Preview) -> Result<String> {
    let parent_path = preview
        .path
        .parent()
        .with_context(|| format!("{} has no directory", preview.path.display()))?;
    // A create may name directories that do not exist yet. This is the tool that
    // makes them: after the approval, and below the anchor `resolve` already
    // proved was inside the workspace.
    if !parent_path.exists() {
        std::fs::create_dir_all(parent_path)
            .with_context(|| format!("cannot create {}", parent_path.display()))?;
    }
    let parent = parent_path
        .canonicalize()
        .with_context(|| format!("{} does not exist", preview.path.display()))?;
    if parent != preview.parent {
        bail!(
            "{} resolved to {} while the change was being confirmed; nothing was written",
            preview.display,
            parent.display()
        );
    }
    // Checked even when the path does not resolve, because a *broken* symlink
    // reports "does not exist" and a write through it would land wherever it
    // points.
    if std::fs::symlink_metadata(&preview.path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        bail!(
            "{} is a symlink, and a write through it would land outside the workspace; \
             nothing was written",
            preview.display
        );
    }
    if !preview.created {
        let current = read_utf8(&preview.path)?;
        if current != preview.before {
            bail!(
                "{} changed while the change was being confirmed; nothing was written",
                preview.display
            );
        }
    }

    std::fs::write(&preview.path, &preview.after)
        .with_context(|| format!("cannot write {}", preview.path.display()))?;
    if preview.created {
        Ok(format!(
            "created {} ({}). The code graph is stale for this path until `memnoth kg index`.",
            preview.display,
            if preview.after.is_empty() {
                "empty file".to_string()
            } else {
                format!("{} lines", preview.after.lines().count())
            }
        ))
    } else {
        Ok(format!(
            "edited {} ({} lines → {}). The code graph is stale for this path until `memnoth kg index`.",
            preview.display, preview.removed, preview.added
        ))
    }
}

/// Read up to `limit` bytes of a UTF-8 file, reporting whether it was cut.
///
/// A cut may land mid-character and mid-line. The partial character is dropped
/// (a valid prefix stays lossless) and so is the partial line, because a line
/// the model only half saw is not a line it can quote back as `old`.
fn read_prefix(path: &Path, limit: u64, label: &str) -> Result<(String, bool)> {
    use std::io::Read;

    // Every message names the path as the caller gave it. The filesystem's own
    // spelling is `\\?\D:\...`, and an agent reading that has to parse a UNC
    // prefix to learn what it already asked for.
    let meta = std::fs::metadata(path)
        .with_context(|| format!("cannot read {label}; check the path, or list the directory"))?;
    if !meta.is_file() {
        bail!("{label} is not a file; list the directory or ask the code graph about it instead");
    }
    let file = std::fs::File::open(path).with_context(|| format!("cannot read {label}"))?;
    let truncated = meta.len() > limit;
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read {label}"))?;
    if bytes.is_empty() {
        return Ok((String::new(), false));
    }
    let valid = match std::str::from_utf8(&bytes) {
        Ok(_) => bytes.len(),
        Err(error) => error.valid_up_to(),
    };
    if valid == 0 {
        bail!("{label} is binary, not UTF-8 text");
    }
    if !truncated && valid < bytes.len() {
        bail!("{label} is not UTF-8 text, so it cannot be read here");
    }
    let mut text = String::from_utf8_lossy(&bytes[..valid]).into_owned();
    if truncated && let Some(at) = text.rfind('\n') {
        text.truncate(at + 1);
    }
    Ok((text, truncated))
}

/// The line ending a file actually uses.
///
/// A file is one document. Inserting LF lines into a CRLF file makes every
/// later diff noisy and every later exact match harder, and this workspace is
/// CRLF throughout, so the dominant ending decides.
fn ending_for(text: &str) -> &'static str {
    let crlf = text.matches("\r\n").count();
    let lf = text.matches('\n').count();
    if crlf > 0 && crlf * 2 >= lf {
        "\r\n"
    } else {
        "\n"
    }
}

/// `text` with every line ending rewritten to `ending`.
fn with_ending(text: &str, ending: &str) -> String {
    let bare = text.replace("\r\n", "\n");
    if ending == "\n" {
        bare
    } else {
        bare.replace('\n', "\r\n")
    }
}

/// The same text with CRLF folded to LF, plus a map from a byte index in it
/// back to the byte index in the original.
fn lf_view(text: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut chars = text.char_indices().peekable();
    while let Some((at, ch)) = chars.next() {
        if ch == '\r' && chars.peek().is_some_and(|(_, next)| *next == '\n') {
            continue;
        }
        map.push(at);
        out.push(ch);
    }
    map.push(text.len());
    (out, map)
}

/// Find `old` in `before` exactly once, tolerating a line-ending difference.
///
/// A CRLF file and an LF snippet describe the same text, so the edit either side
/// would land is identical; refusing it over an invisible `\r` is a failure with
/// no cause the reader can act on. The exact match is tried first, so a snippet
/// that already matches never moves.
fn locate(before: &str, old: &str, relative: &str) -> Result<std::ops::Range<usize>> {
    let direct: Vec<usize> = before.match_indices(old).map(|(at, _)| at).collect();
    match direct.len() {
        1 => return Ok(direct[0]..direct[0] + old.len()),
        0 => {}
        many => bail!(
            "the text in `old` appears {many} times in {relative}; include enough surrounding text to make it unique"
        ),
    }

    let (normalised, map) = lf_view(before);
    let needle = old.replace("\r\n", "\n");
    let hits: Vec<usize> = normalised
        .match_indices(&needle)
        .map(|(at, _)| at)
        .collect();
    match hits.len() {
        0 => bail!(
            "the text in `old` does not appear in {relative}; read the file and copy the exact snippet"
        ),
        1 => {
            let at = hits[0];
            let (start, end) = (map[at], map[at + needle.len()]);
            // The mapping skips the carriage returns, so a boundary that lands
            // between `\r` and `\n` has to move back onto the pair: otherwise
            // the splice leaves a bare CR in the file.
            let bytes = before.as_bytes();
            let start = if start > 0 && bytes[start] == b'\n' && bytes[start - 1] == b'\r' {
                start - 1
            } else {
                start
            };
            let end =
                if end > 0 && end < bytes.len() && bytes[end] == b'\n' && bytes[end - 1] == b'\r' {
                    end - 1
                } else {
                    end
                };
            Ok(start..end)
        }
        many => bail!(
            "the text in `old` appears {many} times in {relative}; include enough surrounding text to make it unique"
        ),
    }
}

/// Create a directory, making every missing parent on the way.
///
/// Approval for this is the caller's: the tool asks before it is called.
pub fn create_dir(root: &Path, relative: &str) -> Result<String> {
    let path = resolve(root, relative)?;
    if path.is_dir() {
        return Ok(format!("{} already exists", relative.trim()));
    }
    if path.exists() {
        bail!(
            "{} exists and is not a directory; nothing was created",
            relative.trim()
        );
    }
    std::fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;
    Ok(format!(
        "created {}/",
        relative.trim().trim_end_matches('/')
    ))
}

fn read_utf8(path: &Path) -> Result<String> {
    let meta =
        std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
    if !meta.is_file() {
        bail!("{} is not a file", path.display());
    }
    if meta.len() > MAX_FILE_BYTES {
        bail!(
            "{} is {} bytes; the agent edits files up to {MAX_FILE_BYTES}",
            path.display(),
            meta.len()
        );
    }
    let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    String::from_utf8(bytes).with_context(|| {
        format!(
            "{} is not UTF-8 text, so it cannot be edited here",
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> (PathBuf, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        (root, dir)
    }

    #[test]
    fn render_edit_result_reports_a_named_path_and_its_outcome() {
        assert_eq!(
            render_edit_result("src/a.rs", true),
            "edit src/a.rs applied"
        );
        assert_eq!(
            render_edit_result("src/a.rs", false),
            "edit src/a.rs skipped"
        );
    }

    #[test]
    fn render_edit_result_names_a_blank_path_none() {
        assert_eq!(render_edit_result("", true), "edit none applied");
        assert_eq!(render_edit_result("", false), "edit none skipped");
        // Whitespace-only paths are blank too, and a named path is trimmed.
        assert_eq!(render_edit_result("   ", false), "edit none skipped");
        assert_eq!(render_edit_result("  a.rs  ", true), "edit a.rs applied");
    }

    #[test]
    fn render_edit_result_is_a_single_line_without_a_trailing_newline() {
        for (path, applied) in [("a.rs", true), ("a.rs", false), ("", true), ("", false)] {
            let rendered = render_edit_result(path, applied);
            assert!(!rendered.contains('\n'), "{rendered:?}");
            assert!(!rendered.ends_with('\n'), "{rendered:?}");
        }
    }

    #[test]
    fn an_edit_replaces_one_unique_snippet_and_keeps_the_rest_verbatim() {
        let (root, _guard) = workspace();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/a.rs"), "fn a() {}\r\nfn b() {}\r\n").unwrap();

        let preview = preview_edit(&root, "src/a.rs", "fn b() {}", "fn b() { todo!() }").unwrap();
        assert!(!preview.created);
        assert_eq!(preview.removed, 1);
        assert_eq!(preview.added, 1);
        assert!(preview.confirmation().contains("edit src/a.rs"));

        let message = apply(&preview).unwrap();
        assert!(message.contains("kg index"), "a stale graph must be named");
        let written = std::fs::read_to_string(root.join("src/a.rs")).unwrap();
        assert_eq!(written, "fn a() {}\r\nfn b() { todo!() }\r\n");
    }

    #[test]
    fn a_create_makes_its_missing_parent_directories() {
        // The reported failure: `edit_file` on `mem-temp/.keep` with no
        // `mem-temp` answered "does not exist" and there was no tool that could
        // create it, so the model could only tell the person to do it.
        let (root, _guard) = workspace();
        let preview = preview_edit(&root, "mem-temp/.keep", "", "").unwrap();
        assert!(preview.created);
        assert!(!root.join("mem-temp").exists());

        apply(&preview).unwrap();
        assert!(root.join("mem-temp").is_dir(), "the parent was created");
        assert!(root.join("mem-temp/.keep").is_file());

        let deep = preview_edit(&root, "a/b/c/d.txt", "", "body\n").unwrap();
        apply(&deep).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("a/b/c/d.txt")).unwrap(),
            "body\n"
        );
    }

    #[test]
    fn an_edit_tolerates_a_crlf_file_and_keeps_its_line_endings() {
        // A model reads a CRLF file and quotes it back with LF. The text is the
        // same text; refusing it over an invisible `\r` was a failure with no
        // cause the reader could act on, on a workspace that is CRLF throughout.
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.rs"), "fn a() {}\r\nfn b() {}\r\n").unwrap();

        let preview = preview_edit(
            &root,
            "a.rs",
            "fn a() {}\nfn b() {}",
            "fn a() {}\nfn z() {}",
        )
        .unwrap();
        apply(&preview).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("a.rs")).unwrap(),
            "fn a() {}\r\nfn z() {}\r\n",
            "the replacement is written in the file's own ending"
        );
    }

    #[test]
    fn an_absolute_path_inside_the_workspace_is_accepted() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        let absolute = root.join("a.txt");
        assert_eq!(
            read(&root, absolute.to_str().unwrap(), None, None).unwrap(),
            "one\n"
        );

        let outside = root.parent().unwrap().join("elsewhere.txt");
        let refused = read(&root, outside.to_str().unwrap(), None, None).unwrap_err();
        let message = refused.to_string();
        assert!(
            message.contains("outside this session's workspace"),
            "{message}"
        );
        assert!(
            message.contains("--root"),
            "the refusal must name the way to widen the root: {message}"
        );
    }

    #[test]
    fn a_long_file_reads_its_first_lines_instead_of_failing() {
        let (root, _guard) = workspace();
        let body: String = (1..=2500).map(|line| format!("line {line}\n")).collect();
        std::fs::write(root.join("big.txt"), body).unwrap();

        let text = read(&root, "big.txt", None, None).unwrap();
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("line "))
                .count(),
            MAX_READ_LINES
        );
        assert!(
            text.ends_with("… (2000 line(s) shown of 2500; ask for a range to read further)"),
            "{}…",
            &text[text.len().saturating_sub(80)..]
        );

        // A range past the front is still reachable.
        let tail = read(&root, "big.txt", Some(2490), Some(2495)).unwrap();
        assert!(tail.starts_with("line 2490\nline 2491"), "{tail}");
    }

    #[test]
    fn a_truncated_read_drops_the_half_line_it_cut() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "first line\nsecond line\n").unwrap();
        let (text, truncated) = read_prefix(&root.join("a.txt"), 12, "a.txt").unwrap();
        assert!(truncated);
        assert_eq!(text, "first line\n", "a cut line is not a line it read");
    }

    #[test]
    fn an_empty_file_read_names_the_way_to_fill_it() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "").unwrap();
        let text = read(&root, "a.txt", None, None).unwrap();
        assert!(text.contains("is empty"), "{text}");
        assert!(text.contains("edit_file"), "{text}");
    }

    #[test]
    fn create_dir_makes_the_directory_once_and_refuses_a_file_in_its_place() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        assert_eq!(create_dir(&root, "mem-temp").unwrap(), "created mem-temp/");
        assert!(root.join("mem-temp").is_dir());
        assert!(
            create_dir(&root, "mem-temp")
                .unwrap()
                .contains("already exists")
        );
        let refused = create_dir(&root, "a.txt").unwrap_err();
        assert!(refused.to_string().contains("not a directory"), "{refused}");
    }

    #[test]
    fn the_confirmation_shows_both_sides_of_the_change() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\n").unwrap();

        let preview = preview_edit(&root, "a.txt", "two", "TWO").unwrap();
        let box_text = preview.confirmation();
        assert!(box_text.contains("- two"), "{box_text}");
        assert!(box_text.contains("+ TWO"), "{box_text}");
        // Context, so a person can see where the change lands.
        assert!(box_text.contains("  one"), "{box_text}");
        assert!(box_text.contains("  three"), "{box_text}");
    }

    #[test]
    fn a_long_change_is_clipped_and_says_how_much_it_left_out() {
        let before = (0..40)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let after = (0..40)
            .map(|i| format!("changed {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let hunk = hunk(&before, &after, PREVIEW_LINES);
        assert_eq!(hunk.removed.len(), PREVIEW_LINES);
        assert_eq!(hunk.removed_elided, 40 - PREVIEW_LINES);

        let text = hunk.text();
        assert!(text.contains("more line(s) removed"), "{text}");
        assert!(text.contains("more line(s) added"), "{text}");
    }

    #[test]
    fn a_file_that_changed_after_the_preview_is_not_overwritten() {
        let (root, _guard) = workspace();
        let path = root.join("a.txt");
        std::fs::write(&path, "before\n").unwrap();

        let preview = preview_edit(&root, "a.txt", "before", "after").unwrap();
        // Something else writes between the confirmation and the write.
        std::fs::write(&path, "someone else\n").unwrap();

        let error = apply(&preview).unwrap_err().to_string();
        assert!(
            error.contains("changed while the change was being confirmed"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "someone else\n");
    }

    #[test]
    fn an_ambiguous_snippet_is_refused_rather_than_guessed() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "same\nsame\n").unwrap();
        let error = preview_edit(&root, "a.txt", "same", "other")
            .unwrap_err()
            .to_string();
        assert!(error.contains("2 times"), "{error}");
        assert_eq!(
            std::fs::read_to_string(root.join("a.txt")).unwrap(),
            "same\nsame\n",
            "a refused preview must not touch the file"
        );
    }

    #[test]
    fn a_snippet_that_is_not_there_says_to_read_the_file_first() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "real text\n").unwrap();
        let error = preview_edit(&root, "a.txt", "imagined text", "x")
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not appear"), "{error}");
        assert!(error.contains("read the file"), "{error}");
    }

    #[test]
    fn an_empty_old_creates_a_file_but_never_overwrites_one() {
        let (root, _guard) = workspace();
        let preview = preview_edit(&root, "new.txt", "", "hello\n").unwrap();
        assert!(preview.created);
        assert!(preview.confirmation().starts_with("create new.txt"));
        apply(&preview).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("new.txt")).unwrap(),
            "hello\n"
        );

        let error = preview_edit(&root, "new.txt", "", "again")
            .unwrap_err()
            .to_string();
        assert!(error.contains("already exists"), "{error}");
    }

    #[test]
    fn a_path_that_leaves_the_workspace_is_refused() {
        let (root, _guard) = workspace();
        for bad in ["../outside.txt", "a/../../outside.txt", "/etc/passwd"] {
            let error = resolve(&root, bad).unwrap_err().to_string();
            // A path is refused by where it lands, not by its spelling: an
            // absolute path is fine inside the root and refused outside it.
            // Name the way to widen the root rather than the rejected syntax.
            assert!(
                error.contains("outside this session's workspace")
                    || error.contains("..")
                    || error.contains("relative"),
                "{bad}: {error}"
            );
        }
        let error = resolve(&root, ".git/config").unwrap_err().to_string();
        assert!(error.contains("tool state"), "{error}");
        let error = resolve(&root, ".memnoth/graph.db").unwrap_err().to_string();
        assert!(error.contains("tool state"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_file_cannot_be_read_out_of_the_workspace() {
        // The parent canonicalises to the workspace, so only the target check
        // stands between the agent and a file that is not in the tree.
        let (root, _guard) = workspace();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.txt");
        std::fs::write(&secret, "not yours\n").unwrap();
        std::os::unix::fs::symlink(&secret, root.join("link.txt")).unwrap();

        let error = read(&root, "link.txt", None, None).unwrap_err().to_string();
        assert!(
            error.contains("outside this session's workspace"),
            "{error}"
        );
        assert!(resolve(&root, "link.txt").is_err());
    }

    #[test]
    fn plan_documents_are_judged_by_where_they_resolve() {
        let (root, _guard) = workspace();
        std::fs::create_dir_all(root.join("plans")).unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("plans/01-x.md"), "# plan\n").unwrap();
        std::fs::write(root.join("src/a.md"), "# not a plan\n").unwrap();

        assert!(resolved_is_plan_doc(&root, "plans/01-x.md").unwrap());
        assert!(resolved_is_plan_doc(&root, "plans/new-plan.md").unwrap());
        assert!(!resolved_is_plan_doc(&root, "src/a.md").unwrap());
        assert!(!resolved_is_plan_doc(&root, "plans/notes.txt").unwrap());
        // The hidden plans directory is the second legal home, and the one
        // place tool state may be edited.
        assert!(resolved_is_plan_doc(&root, ".memnoth/plans/01-x.md").unwrap());
        assert!(resolve(&root, ".memnoth/plans/01-x.md").is_ok());
        // Everything else under .memnoth/ stays tool state.
        let error = resolve(&root, ".memnoth/graph.db").unwrap_err().to_string();
        assert!(error.contains("tool state"), "{error}");
        // `..` spellings never resolve to a plan document.
        assert!(resolved_is_plan_doc(&root, "plans/../src/a.md").is_err());
        assert!(resolved_is_plan_doc(&root, "src/../src/a.md").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_plan_path_symlinked_into_source_is_not_a_plan_document() {
        let (root, _guard) = workspace();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(root.join("plans")).unwrap();
        std::os::unix::fs::symlink(root.join("src"), root.join("plans/link")).unwrap();
        assert!(!resolved_is_plan_doc(&root, "plans/link/evil.md").unwrap());
        assert!(resolved_is_plan_doc(&root, "plans/real.md").unwrap());
    }

    #[test]
    fn reading_a_range_counts_lines_from_one_and_names_what_it_left_out() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        assert_eq!(
            read(&root, "a.txt", None, None).unwrap(),
            "one\ntwo\nthree\nfour\n"
        );
        let ranged = read(&root, "a.txt", Some(2), Some(3)).unwrap();
        assert!(ranged.starts_with("two\nthree"));
        assert!(ranged.contains("lines 2–3 of 4"), "{ranged}");
        assert!(read(&root, "a.txt", Some(9), None).is_err());
    }

    #[test]
    fn a_binary_or_oversized_file_is_refused_instead_of_mangled() {
        let (root, _guard) = workspace();
        std::fs::write(root.join("blob.bin"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
        let error = read(&root, "blob.bin", None, None).unwrap_err().to_string();
        assert!(error.contains("UTF-8"), "{error}");

        std::fs::write(
            root.join("big.txt"),
            "x".repeat(MAX_READ_BYTES as usize + 1),
        )
        .unwrap();
        // A read is not an edit: a file too large to rewrite is still readable,
        // and it says how much it gave.
        let text = read(&root, "big.txt", None, None).unwrap();
        assert!(
            text.contains("the file is larger than the part that was read"),
            "{text:.200}"
        );
        // The write path still refuses, because a preview nobody can review is
        // not an approval.
        let error = preview_edit(&root, "big.txt", "x", "y")
            .unwrap_err()
            .to_string();
        assert!(error.contains("bytes"), "{error}");
    }
}
