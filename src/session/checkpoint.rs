//! Checkpoints: a snapshot of one session on disk, and a cursor over them.
//!
//! A checkpoint is not a promise held in memory: it is a copy of the session's
//! JSONL taken at a known point, plus the commit the working tree was on, so
//! `/undo` can say what it went back to. `/undo` and `/redo` move a cursor over
//! that list and restore the chosen snapshot into a *separate* session file
//! (`<session>-rewind.jsonl`). Restoring over the live session would fight the
//! transcript the process is already appending to, so the live conversation is
//! left alone and the rewound one is opened by name.
//!
//! Everything here is on disk under `$MEMNOTH_HOME/checkpoints/<session>/`:
//! `<seq>.jsonl` (the snapshot), `<seq>.json` (its metadata), `cursor.json`
//! (the sequence `/undo` would go back to before it ran).

use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use memnoth_session::Session;

use crate::session::{SessionStore, now_ms};

/// One snapshot of a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// 1-based position in the session's checkpoint list.
    pub seq: usize,
    /// The label the person gave it, or `checkpoint`.
    pub name: String,
    /// When it was taken (ms since the epoch).
    pub created_ms: i64,
    /// Messages in the conversation at this point.
    pub messages: usize,
    /// The snapshot file this row points at.
    pub snapshot: String,
    /// `git rev-parse HEAD` in the workspace at the time, when it was a repo.
    pub git_head: Option<String>,
}

/// The checkpoint directory for every session on this machine.
#[derive(Debug, Clone)]
pub struct CheckpointStore {
    dir: PathBuf,
}

impl CheckpointStore {
    /// Point the store at `$MEMNOTH_HOME/checkpoints`.
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("checkpoints"),
        }
    }

    /// The directory this store owns.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn session_dir(&self, session: &str) -> PathBuf {
        self.dir.join(session)
    }

    /// Snapshot `session` from `sessions_dir` under `label`.
    ///
    /// The conversation must already exist on disk: a checkpoint of a session
    /// nothing has written is an empty file, which restores to nothing.
    pub fn create(
        &self,
        sessions_dir: &Path,
        session: &str,
        label: &str,
        root: Option<&Path>,
    ) -> Result<Checkpoint> {
        let source = sessions_dir.join(format!("{session}.jsonl"));
        if !source.is_file() {
            bail!(
                "no session file at {} — /checkpoint snapshots a conversation that is on disk",
                source.display()
            );
        }
        let loaded = Session::load(&source)
            .with_context(|| format!("cannot read session {}", source.display()))?;

        let dir = self.session_dir(session);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("cannot create {}", dir.display()))?;

        let mut highest = 0usize;
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("json" | "jsonl")
            ) && let Some(seq) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<usize>().ok())
            {
                highest = highest.max(seq);
            }
        }
        let seq = highest
            .checked_add(1)
            .context("checkpoint sequence exhausted")?;
        let snapshot = dir.join(format!("{seq}.jsonl"));
        let mut input = std::fs::File::open(&source)?;
        let mut output = std::fs::File::create_new(&snapshot)
            .context("cannot reserve checkpoint; retry /checkpoint")?;
        if let Err(error) = std::io::copy(&mut input, &mut output) {
            drop(output);
            let _ = std::fs::remove_file(&snapshot);
            return Err(error).context("cannot copy session into checkpoint");
        }
        drop(output);
        let checkpoint = Checkpoint {
            seq,
            name: label.trim().chars().take(80).collect::<String>(),
            created_ms: now_ms(),
            messages: loaded.messages.len(),
            snapshot: snapshot.display().to_string(),
            git_head: git_head(root),
        };
        std::fs::write(
            dir.join(format!("{seq}.json")),
            serde_json::to_string_pretty(&checkpoint)?,
        )?;
        // Cursor names the next checkpoint `/undo` will restore (one past the
        // newest just written), so the first undo lands on this checkpoint.
        self.set_cursor(session, seq + 1)?;
        Ok(checkpoint)
    }

    /// Every checkpoint for `session`, oldest first.
    pub fn list(&self, session: &str) -> Result<Vec<Checkpoint>> {
        let dir = self.session_dir(session);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut rows = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            // `cursor.json` is the position, not a checkpoint.
            if path.file_name().and_then(|n| n.to_str()) == Some("cursor.json") {
                continue;
            }
            let text = std::fs::read_to_string(&path)?;
            if let Ok(mut row) = serde_json::from_str::<Checkpoint>(&text) {
                row.snapshot = path.with_extension("jsonl").display().to_string();
                rows.push(row);
            }
        }
        rows.sort_by_key(|row| row.seq);
        Ok(rows)
    }

    /// The sequence the last `/checkpoint` or `/undo` left the cursor on.
    pub fn cursor(&self, session: &str) -> Option<usize> {
        let text = std::fs::read_to_string(self.session_dir(session).join("cursor.json")).ok()?;
        serde_json::from_str::<Cursor>(&text)
            .ok()
            .map(|row| row.seq)
    }

    /// Move the cursor to `seq`.
    pub fn set_cursor(&self, session: &str, seq: usize) -> Result<()> {
        let dir = self.session_dir(session);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join("cursor.json"),
            serde_json::to_string(&Cursor { seq })?,
        )?;
        Ok(())
    }

    /// Write `checkpoint`'s snapshot into `<session>-rewind.jsonl`.
    ///
    /// The live session file is never touched: a process appending to it would
    /// overwrite the restore on its next turn.
    pub fn restore(
        &self,
        sessions_dir: &Path,
        session: &str,
        checkpoint: &Checkpoint,
    ) -> Result<PathBuf> {
        std::fs::create_dir_all(sessions_dir)
            .with_context(|| format!("cannot create {}", sessions_dir.display()))?;
        for index in 1usize.. {
            let suffix = if index == 1 {
                "-rewind".to_owned()
            } else {
                format!("-rewind-{index}")
            };
            let prefix: String = session
                .chars()
                .take(super::MAX_NAME - suffix.len())
                .collect();
            let target = sessions_dir.join(format!("{prefix}{suffix}.jsonl"));
            match copy_new(Path::new(&checkpoint.snapshot), &target) {
                Ok(()) => return Ok(target),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error).context("cannot restore checkpoint"),
            }
        }
        bail!("rewind names exhausted")
    }
}

fn copy_new(source: &Path, target: &Path) -> std::io::Result<()> {
    let mut input = std::fs::File::open(source)?;
    let mut output = std::fs::File::create_new(target)?;
    if let Err(error) = std::io::copy(&mut input, &mut output) {
        drop(output);
        let _ = std::fs::remove_file(target);
        return Err(error);
    }
    Ok(())
}

#[derive(Debug, Serialize, Deserialize)]
struct Cursor {
    seq: usize,
}

fn git_head(root: Option<&Path>) -> Option<String> {
    let root = root?;
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!head.is_empty()).then_some(head)
}

/// The session most recently written to in `sessions_dir`.
///
/// A slash command is typed at a prompt that already belongs to a session, but
/// the handler only sees the context. The newest file is that session: the TUI
/// writes it every turn, and the name is reported back so a wrong guess is
/// visible rather than silent.
pub fn latest_session(sessions_dir: &Path) -> Result<String> {
    let mut rows = SessionStore::new(sessions_dir).list();
    rows.sort_by_key(|row| Reverse(row.modified_ms));
    // `-rewind` files are derived restore snapshots, not the live conversation
    // the prompt is appending to. Skipping them keeps commands like `/undo`
    // on the original session across repeated runs.
    rows.retain(|row| !row.name.ends_with("-rewind"));
    rows.first().map(|row| row.name.clone()).ok_or_else(|| {
        anyhow::anyhow!(
            "no conversations in {} yet — say something first, then /checkpoint",
            sessions_dir.display()
        )
    })
}

/// Render the one-line summary shown for a checkpoint.
///
/// Pure: no clock, no filesystem, no I/O. Every value is supplied by the caller
/// so identical inputs always produce an identical line. No trailing newline is
/// appended — the caller decides where the line ends.
pub fn render_checkpoint_summary(name: &str, files: usize, at_ms: i64) -> String {
    format!("checkpoint {name} files={files} at_ms={at_ms}")
}

/// Render the file list shown for a checkpoint, one `file <path>` line each.
///
/// Pure: no clock, no filesystem, no I/O. Paths are emitted verbatim and in the
/// order supplied, duplicates included; the caller owns any sorting or dedup.
/// An empty list renders the single line `no files`. No trailing newline is
/// appended — the caller decides where the output ends.
pub fn render_checkpoint_files(files: &[String]) -> String {
    if files.is_empty() {
        return "no files".to_string();
    }
    files
        .iter()
        .map(|path| format!("file {path}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use memnoth_session::Role;

    fn write_session(dir: &Path, name: &str, turns: usize) -> PathBuf {
        let mut session = Session::new("memnoth-local");
        session.id = name.to_string();
        for index in 0..turns {
            session.push(Role::User, format!("question {index}"));
            session.push(Role::Assistant, format!("answer {index}"));
        }
        session.save(dir).expect("save session")
    }

    #[test]
    fn a_checkpoint_copies_the_conversation_and_remembers_the_commit() {
        let home = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        write_session(sessions.path(), "payments", 2);

        let store = CheckpointStore::new(home.path());
        let checkpoint = store
            .create(sessions.path(), "payments", "before the rename", None)
            .unwrap();

        assert_eq!(checkpoint.seq, 1);
        assert_eq!(checkpoint.messages, 4);
        assert_eq!(checkpoint.name, "before the rename");
        assert!(Path::new(&checkpoint.snapshot).is_file());
        assert_eq!(store.cursor("payments"), Some(2));
    }

    #[test]
    fn damaged_metadata_does_not_release_a_snapshot_slot() {
        let home = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        write_session(sessions.path(), "demo", 1);
        let store = CheckpointStore::new(home.path());
        let first = store
            .create(sessions.path(), "demo", "first", None)
            .unwrap();
        let metadata = Path::new(&first.snapshot).with_extension("json");
        std::fs::write(&metadata, b"bad metadata").unwrap();
        let second = store
            .create(sessions.path(), "demo", "second", None)
            .unwrap();
        assert_eq!(second.seq, 2);
        assert_eq!(std::fs::read(metadata).unwrap(), b"bad metadata");
    }

    #[test]
    fn checkpoints_are_numbered_and_listed_in_order() {
        let home = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        write_session(sessions.path(), "payments", 1);

        let store = CheckpointStore::new(home.path());
        store
            .create(sessions.path(), "payments", "one", None)
            .unwrap();
        store
            .create(sessions.path(), "payments", "two", None)
            .unwrap();

        let rows = store.list("payments").unwrap();
        let seqs: Vec<usize> = rows.iter().map(|row| row.seq).collect();
        assert_eq!(seqs, vec![1, 2]);
        assert_eq!(store.cursor("payments"), Some(3));
    }

    #[test]
    fn a_missing_session_is_refused_by_name() {
        let home = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        let store = CheckpointStore::new(home.path());
        let error = store
            .create(sessions.path(), "ghost", "x", None)
            .unwrap_err();
        assert!(error.to_string().contains("no session file"), "{error}");
    }

    #[test]
    fn restore_preserves_an_existing_rewind_session() {
        let home = tempfile::tempdir().unwrap();
        let sessions = home.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        write_session(&sessions, "demo", 1);
        let store = CheckpointStore::new(home.path());
        let row = store.create(&sessions, "demo", "first", None).unwrap();
        let existing = sessions.join("demo-rewind.jsonl");
        std::fs::write(&existing, b"keep this").unwrap();
        let restored = store.restore(&sessions, "demo", &row).unwrap();
        assert_eq!(restored, sessions.join("demo-rewind-2.jsonl"));
        assert_eq!(std::fs::read(existing).unwrap(), b"keep this");
    }

    #[test]
    fn restoring_writes_a_second_session_and_leaves_the_live_one_alone() {
        let home = tempfile::tempdir().unwrap();
        let sessions = tempfile::tempdir().unwrap();
        write_session(sessions.path(), "payments", 1);
        let store = CheckpointStore::new(home.path());
        let checkpoint = store
            .create(sessions.path(), "payments", "one", None)
            .unwrap();

        // The conversation moves on after the checkpoint.
        write_session(sessions.path(), "payments", 4);
        let live_before = std::fs::read_to_string(sessions.path().join("payments.jsonl")).unwrap();

        let restored = store
            .restore(sessions.path(), "payments", &checkpoint)
            .unwrap();
        assert_eq!(restored.file_name().unwrap(), "payments-rewind.jsonl");

        let rewound = Session::load(&restored).unwrap();
        assert_eq!(rewound.messages.len(), 2, "the snapshot's messages");
        let live_after = std::fs::read_to_string(sessions.path().join("payments.jsonl")).unwrap();
        assert_eq!(live_before, live_after, "the live session is untouched");
    }

    #[test]
    fn deleting_a_session_frees_its_checkpoint_history_for_name_reuse() {
        let home = tempfile::tempdir().unwrap();
        let sessions = home.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let checkpoints = CheckpointStore::new(home.path());
        for name in ["demo", "other"] {
            write_session(&sessions, name, 1);
            checkpoints
                .create(&sessions, name, "original", None)
                .unwrap();
        }

        SessionStore::new(&sessions).delete("demo").unwrap();
        write_session(&sessions, "demo", 0);
        assert!(checkpoints.list("demo").unwrap().is_empty());
        assert_eq!(checkpoints.cursor("demo"), None);
        let fresh = checkpoints
            .create(&sessions, "demo", "fresh", None)
            .unwrap();
        assert_eq!(fresh.seq, 1);
        assert_eq!(fresh.messages, 0);
        assert_eq!(checkpoints.list("other").unwrap()[0].name, "original");
    }

    #[test]
    fn renamed_session_can_restore_its_existing_checkpoint() {
        let home = tempfile::tempdir().unwrap();
        let sessions = home.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        write_session(&sessions, "demo", 1);
        let store = CheckpointStore::new(home.path());
        store.create(&sessions, "demo", "first", None).unwrap();
        store.create(&sessions, "demo", "second", None).unwrap();
        let cursor = store.cursor("demo");
        SessionStore::new(&sessions)
            .rename("demo", "renamed")
            .unwrap();
        assert!(store.list("demo").unwrap().is_empty());
        assert_eq!(store.cursor("renamed"), cursor);
        assert_eq!(
            store
                .create(&sessions, "renamed", "third", None)
                .unwrap()
                .seq,
            3
        );
        let rows = store.list("renamed").unwrap();
        let restored = store.restore(&sessions, "renamed", &rows[0]).unwrap();
        assert_eq!(Session::load(&restored).unwrap().messages.len(), 2);
    }

    #[test]
    fn latest_session_is_the_newest_file() {
        let sessions = tempfile::tempdir().unwrap();
        write_session(sessions.path(), "older", 1);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write_session(sessions.path(), "newer", 1);
        assert_eq!(latest_session(sessions.path()).unwrap(), "newer");
    }

    #[test]
    fn render_checkpoint_summary_is_exact() {
        assert_eq!(
            render_checkpoint_summary("payments", 4, 1_700_000_000_000),
            "checkpoint payments files=4 at_ms=1700000000000"
        );
        assert_eq!(
            render_checkpoint_summary("before the rename", 0, -1),
            "checkpoint before the rename files=0 at_ms=-1"
        );
        assert_eq!(
            render_checkpoint_summary("", 1, 0),
            "checkpoint  files=1 at_ms=0"
        );
    }

    #[test]
    fn render_checkpoint_summary_adds_no_trailing_newline() {
        let line = render_checkpoint_summary("x", 1, 2);
        assert_eq!(line, "checkpoint x files=1 at_ms=2");
        assert!(!line.contains('\n'), "one line, no newline added");
    }

    #[test]
    fn render_checkpoint_files_is_exact() {
        let cases: &[(&[&str], &str)] = &[
            // Empty renders the single fallback line.
            (&[], "no files"),
            // One file is a single `file <path>` line.
            (&["src/main.rs"], "file src/main.rs"),
            // Mixed paths keep their input order, one per line.
            (
                &["src/main.rs", "docs/guide.md", "CLI/Cargo.toml"],
                "file src/main.rs\nfile docs/guide.md\nfile CLI/Cargo.toml",
            ),
            // Duplicates are preserved verbatim, not deduplicated.
            (&["a.rs", "a.rs", "b.rs"], "file a.rs\nfile a.rs\nfile b.rs"),
            // Unicode paths pass through unchanged.
            (
                &["日本語/ファイル.rs", "café/naïve.txt", "🚀/ship.rs"],
                "file 日本語/ファイル.rs\nfile café/naïve.txt\nfile 🚀/ship.rs",
            ),
        ];
        for (files, expected) in cases {
            let owned: Vec<String> = files.iter().map(|s| s.to_string()).collect();
            assert_eq!(
                render_checkpoint_files(&owned),
                *expected,
                "input {files:?}"
            );
        }
    }

    #[test]
    fn render_checkpoint_files_adds_no_trailing_newline() {
        let lines = render_checkpoint_files(&["a".to_string(), "b".to_string()]);
        assert_eq!(lines, "file a\nfile b");
        assert!(!lines.ends_with('\n'), "no trailing newline added");
    }
}
