//! `mn commit-msg` — clean one commit message file before Git records it.
//!
//! Git's `commit-msg` hook runs with the path to the message file as `$1`.
//! This verb reads that file, removes AI attribution through
//! [`memnoth_worktree::commit_policy`], and writes it back atomically. It never
//! touches the index, the author, the committer, or the repository config.
//!
//! Default behaviour rewrites the file and exits 0: a commit is never blocked
//! because a tool noticed a footer. `--strict` is the opt-in gate that refuses
//! instead of rewriting. Conventional Commits are reported as an advisory and
//! never fail a commit.

use std::io::Write;
use std::path::{Path, PathBuf};

use memnoth_worktree::commit_policy;
use serde_json::json;

use crate::cli::CommitMsgArgs;
use crate::context::AppContext;
use crate::output::{ErrorOutcome, ExitCode, Outcome};

/// Render a commit message preview from a subject and an optional body.
///
/// The subject is the first line, or `no subject` when it is blank. A non-empty
/// body follows after exactly one blank line. This is a pure helper: it does no
/// I/O and never adds attribution text.
pub fn render_commit_msg_preview(subject: &str, body: Option<&str>) -> String {
    let headline = if subject.trim().is_empty() {
        "no subject"
    } else {
        subject
    };

    match body.map(str::trim).filter(|body| !body.is_empty()) {
        Some(body) => format!("{headline}\n\n{body}"),
        None => headline.to_string(),
    }
}

/// Split a commit-message body into trimmed, non-empty lines.
///
/// Both LF and CRLF endings are accepted: `str::lines` drops the terminator and
/// normalises the two forms, then each line is trimmed before the empties are
/// dropped. Order is preserved and a blank body yields no lines. This is a pure
/// helper: it borrows from `body`, does no I/O, and never adds attribution text.
pub fn render_commit_body_lines(body: &str) -> Vec<&str> {
    body.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// Run `mn commit-msg`.
pub fn run(_ctx: &AppContext, args: &CommitMsgArgs) -> Result<Outcome, ErrorOutcome> {
    let raw = std::fs::read_to_string(&args.file).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ErrorOutcome::not_found(format!(
                "commit message file {} does not exist",
                args.file.display()
            ))
            .with_fix("run this verb from the commit-msg hook Git invokes")
        } else {
            ErrorOutcome::new(
                ExitCode::Unexpected,
                format!("cannot read {}: {error}", args.file.display()),
            )
        }
    })?;

    let sanitized = commit_policy::sanitize_message(&raw);
    let subject = sanitized.message.lines().next().unwrap_or("").to_string();

    if sanitized.changed() && args.strict {
        let first = &sanitized.removed[0];
        return Err(ErrorOutcome::new(
            ExitCode::Unexpected,
            format!(
                "refusing the commit: {} AI attribution line(s) in the message ({}: {})",
                sanitized.removed.len(),
                first.reason,
                first.line
            ),
        )
        .with_fix("remove the attribution from the message, or run without --strict to strip it"));
    }

    if sanitized.changed() {
        write_atomically(&args.file, &sanitized.message).map_err(|error| {
            ErrorOutcome::new(
                ExitCode::Unexpected,
                format!("cannot write {}: {error}", args.file.display()),
            )
        })?;
    }

    let mut lines: Vec<String> = Vec::new();
    if sanitized.changed() {
        lines.push(format!(
            "commit-msg: removed {} AI attribution line(s) from {}",
            sanitized.removed.len(),
            args.file.display()
        ));
    } else {
        lines.push(format!(
            "commit-msg: {} carries no AI attribution",
            args.file.display()
        ));
    }
    if let Some(advisory) = sanitized.conventional.advisory() {
        lines.push(format!("note: {advisory}"));
    }

    let removed: Vec<_> = sanitized
        .removed
        .iter()
        .map(|item| json!({ "line": item.line, "reason": item.reason }))
        .collect();

    Ok(Outcome::new(
        "commit-msg",
        lines.join("\n"),
        json!({
            "file": args.file.display().to_string(),
            "changed": sanitized.changed(),
            "removed": removed.len(),
            "removed_lines": removed,
            "conventional": sanitized.conventional.as_str(),
            "subject": subject,
            "strict": args.strict,
        }),
    ))
}

/// Replace `path` with `contents` through a sibling temp file.
///
/// A half-written message file would be worse than no cleanup at all, so the
/// new text only becomes visible under the original name once it is complete.
fn write_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "message".to_string());
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let temporary: PathBuf = parent.join(format!(".{name}.memnoth-tmp"));
    // Renaming a file replaces its inode, so the new one must carry the old
    // permissions: a message file the person made private must stay private.
    let permissions = std::fs::metadata(path).ok().map(|meta| meta.permissions());

    {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
    }
    if let Some(permissions) = permissions {
        std::fs::set_permissions(&temporary, permissions)?;
    }

    let renamed = replace(&temporary, path);
    if renamed.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    renamed
}

/// Move `temporary` over `path`.
///
/// Windows refuses to rename onto an existing file; removing the destination
/// first is the only portable sequence there. Unix keeps the atomic rename so
/// a reader never sees a half-written message.
fn replace(temporary: &Path, path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        if path.exists() {
            std::fs::remove_file(path)?;
        }
    }
    std::fs::rename(temporary, path)
}

#[cfg(test)]
mod tests {
    use super::{render_commit_body_lines, render_commit_msg_preview};

    #[test]
    fn preview_subject_only() {
        assert_eq!(
            render_commit_msg_preview("Fix the parser", None),
            "Fix the parser"
        );
    }

    #[test]
    fn preview_with_body() {
        assert_eq!(
            render_commit_msg_preview(
                "Fix the parser",
                Some("Handle empty input.\nKeep line breaks.")
            ),
            "Fix the parser\n\nHandle empty input.\nKeep line breaks."
        );
    }

    #[test]
    fn preview_blank_subject() {
        assert_eq!(render_commit_msg_preview("", None), "no subject");
        assert_eq!(
            render_commit_msg_preview("   ", Some("body")),
            "no subject\n\nbody"
        );
    }

    #[test]
    fn body_lines_table_driven() {
        let cases: &[(&str, &str, &[&str])] = &[
            ("LF", "first\nsecond\nthird", &["first", "second", "third"]),
            (
                "CRLF",
                "first\r\nsecond\r\nthird",
                &["first", "second", "third"],
            ),
            (
                "leading and trailing blank lines",
                "\n\nfirst\n\nsecond\n\n",
                &["first", "second"],
            ),
            ("whitespace only", "  \n\t\n  \r\n", &[]),
            ("blank body", "", &[]),
            (
                "unicode",
                "café ☕\n日本語 — naïve\n",
                &["café ☕", "日本語 — naïve"],
            ),
        ];

        for (name, input, expected) in cases {
            let got = render_commit_body_lines(input);
            assert_eq!(got.as_slice(), *expected, "case: {name}");
        }
    }
}
