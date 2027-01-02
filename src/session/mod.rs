//! Named sessions on disk: the conversation that outlives a terminal.
//!
//! A session is a name and a JSONL file under `~/.memnoth/sessions/`. The
//! format belongs to `memnoth-session`; this module owns only the naming rule
//! and the directory, because a name typed by a person reaches a filename and
//! therefore has to be validated rather than trusted.
//!
//! `--resume payments` loads `payments.jsonl` if it exists and creates it
//! otherwise. Resuming carries decisions and corrections forward because the
//! graph is the memory and the session is only the conversation that reads it.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use memnoth_session::{Role, Session};

use crate::context::SessionMode;

/// The label recorded as the session's model.
///
/// No provider is wired in this build, so the label states that rather than
/// naming a model that never ran. `memnoth session` is still the transcript the
/// vault answers into, and the field is what a future runtime will overwrite.
pub const SESSION_MODEL: &str = "memnoth-local";

/// The conversation a bare `mn` opens.
///
/// It used to be filed as `session.jsonl`, which made the screen read
/// `session "session"`. The name is `main`: a conversation with a name, not the
/// word for the concept.
pub const DEFAULT_SESSION: &str = "main";

/// Longest accepted session name. A name becomes a filename, so it is capped
/// well inside every filesystem's limit.
const MAX_NAME: usize = 64;

/// Local journal of renames the cloud has not been told about yet.
///
/// Every rename appends `from -> to` here; the TUI reporter clears the entry
/// after moving the cloud row, and `mn sync` replaying a leftover entry is what
/// covers a rename that happened offline or before sign-in. Live outside the
/// `.jsonl` session files so session listing and collection never mistake it
/// for a conversation.
const PENDING_RENAMES_FILE: &str = ".session-renames";

/// The session directory, and the naming rule for what lives in it.
#[derive(Debug, Clone)]
pub struct SessionStore {
    dir: PathBuf,
    /// The mode resolved once for this invocation, via
    /// [`crate::context::resolve_incognito_mode`]. Carried on the store so
    /// every create path below constructs the right kind of session and
    /// every write path refuses under incognito, including the ones that
    /// never reach `Session::save`. [`SessionMode::Normal`] unless a caller
    /// sets it with [`SessionStore::with_session_mode`].
    session_mode: SessionMode,
    /// Last session bytes this store wrote (or loaded), per path, with the
    /// file length they produced. An unchanged prefix appends only the new
    /// JSONL rows; any other change falls back to an atomic rewrite.
    last_written: Arc<Mutex<HashMap<PathBuf, (Session, u64)>>>,
}

/// One row of the session list.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionSummary {
    /// The name the session is resumed by.
    pub name: String,
    /// Recorded model label.
    pub model: String,
    /// Created at (ms).
    pub created_ms: i64,
    /// Last activity (the file's mtime, ms).
    ///
    /// Created-at is when a conversation was born; this is when it was last
    /// used, which is the question a picker is actually asked. `0` when the
    /// file cannot be stat-ed.
    pub modified_ms: i64,
    /// Messages on disk.
    pub messages: usize,
    /// User turns in the recovered prefix of the file.
    ///
    /// Mirrors `LoadReport::recovered_turns`: for a file that parsed whole
    /// this is the session's turn count; for a torn one it is the turns
    /// before the first damaged line. `0` when the file could not be read
    /// at all (no trustworthy header), which `messages` also being `0`
    /// with an empty model distinguishes from a clean empty session.
    pub recovered_turns: usize,
    /// Non-empty lines dropped from the first damaged line to end of file.
    ///
    /// `0` for a file that parsed whole, and likewise `0` when the file
    /// could not be read at all.
    pub dropped_tail_lines: usize,
    /// 1-based physical line number of the first damaged body line, or
    /// `None` when the whole file parsed (or could not be read at all).
    pub first_error_line: Option<usize>,
    /// The first thing the person asked, flattened and shortened.
    ///
    /// A name is a filename, so it cannot be "fix the login redirect" without
    /// becoming one. The first prompt is the title a person recognises, and it
    /// is derived rather than stored: every session already on disk has one,
    /// including the ones written before this field existed.
    pub title: String,
    /// Where the file is.
    pub path: String,
}

impl SessionStore {
    /// Point the store at a directory (created on first save), in normal mode.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            session_mode: SessionMode::Normal,
            last_written: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Carry the mode resolved for this invocation (see
    /// [`crate::context::resolve_incognito_mode`]). Builder-style, so the
    /// many existing `SessionStore::new` call sites keep their default.
    pub fn with_session_mode(mut self, mode: SessionMode) -> Self {
        self.session_mode = mode;
        self
    }

    /// The mode this store was resolved with.
    pub fn session_mode(&self) -> SessionMode {
        self.session_mode
    }

    /// A fresh session in this store's mode.
    ///
    /// Both incognito presets go through `Session::new_incognito`: the
    /// session crate records a single boolean today, so the strict
    /// distinction lives only in [`SessionMode`] until that crate grows it.
    fn new_session(&self) -> Session {
        if self.session_mode.is_incognito() {
            Session::new_incognito(SESSION_MODEL)
        } else {
            Session::new(SESSION_MODEL)
        }
    }

    /// The directory sessions live in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file a name maps to.
    pub fn path(&self, name: &str) -> Result<PathBuf> {
        Ok(self.dir.join(format!("{}.jsonl", validate_name(name)?)))
    }

    /// Where the command history lives.
    ///
    /// It sits beside the sessions because it is read at the moment a session
    /// starts: the dropdown's ranking is the first thing on screen, and a
    /// second directory to look in would be one more thing to get wrong.
    /// [`crate::tui::slash::load_usage`] treats a missing file as no history.
    pub fn usage_path(&self) -> PathBuf {
        self.dir.join("commands.json")
    }

    /// Load `name`, or create it when it does not exist yet.
    ///
    /// The boolean says whether it was resumed, so the session header and the
    /// TUI can say "resumed payments" instead of pretending a fresh session is
    /// a continuation of one.
    pub fn load_or_create(&self, name: &str) -> Result<(Session, bool)> {
        let path = self.path(name)?;
        // The default conversation used to live at `session.jsonl`. Move it to
        // the new default rather than starting an empty one beside it: a
        // rename of the default must not read as lost history. Skipped under
        // incognito: the rename is a write, and an incognito store creates
        // nothing on disk — a legacy file found here is left untouched and
        // the incognito session starts in memory beside it.
        if validate_name(name)? == DEFAULT_SESSION
            && !path.exists()
            && !self.session_mode.is_incognito()
        {
            let legacy = self.dir.join("session.jsonl");
            if legacy.exists() {
                let _ = std::fs::rename(&legacy, &path);
            }
        }
        if path.exists() {
            let mut session = Session::load(&path)
                .with_context(|| format!("cannot resume {}", path.display()))?;
            // The file name is the identity a user types, so it wins over the
            // header id: renaming the file renames the session.
            session.id = validate_name(name)?.to_string();
            return Ok((session, true));
        }
        let mut session = self.new_session();
        session.id = validate_name(name)?.to_string();
        Ok((session, false))
    }

    /// Persist a session. Write-then-rename is `Session::save`'s job.
    ///
    /// An incognito-mode store refuses before delegating, whatever flag the
    /// session object carries: `Session::save` only checks the session's own
    /// flag, so a normal-flagged session handed to an incognito store would
    /// otherwise be written by this wiring. `record` funnels through here.
    pub fn save(&self, session: &Session) -> Result<PathBuf> {
        if self.session_mode.is_incognito() {
            bail!(
                "incognito session {} is not saved: this store resolved incognito, \
                 so nothing is written under {}",
                session.id,
                self.dir.display()
            );
        }
        let path = session.path(&self.dir);
        let mut cache = self
            .last_written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Append-only fast path: when this store wrote the file last and the
        // session only grew, the existing bytes stay untouched and one small
        // delta lands at the end. Rewind, compaction, a replaced row, or an
        // external editor trip the length/content check and rewrite atomically.
        if let Some((previous, written_len)) = cache.get(&path).cloned()
            && std::fs::metadata(&path)
                .map(|metadata| metadata.len() == written_len)
                .unwrap_or(false)
            && let Some(delta) = session.append_delta(&previous)?
        {
            if delta.is_empty() {
                return Ok(path);
            }
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .with_context(|| format!("cannot append {}", path.display()))?;
            file.write_all(delta.as_bytes())
                .with_context(|| format!("cannot append {}", path.display()))?;
            file.sync_all()
                .with_context(|| format!("cannot sync {}", path.display()))?;
            cache.insert(
                path.clone(),
                (session.clone(), written_len + delta.len() as u64),
            );
            return Ok(path);
        }
        drop(cache);
        let written = session
            .save(&self.dir)
            .with_context(|| format!("cannot write the session under {}", self.dir.display()))?;
        let len = std::fs::metadata(&written)
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        self.last_written
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(written.clone(), (session.clone(), len));
        Ok(written)
    }

    /// The sidecar that remembers a session's working directory.
    ///
    /// Kept beside the JSONL record rather than inside `memnoth-session`: a
    /// directory change is session state, and a malformed sidecar can be
    /// ignored without refusing to open a conversation.
    pub fn cwd_path(&self, name: &str) -> Result<PathBuf> {
        Ok(self.dir.join(format!("{}.cwd", validate_name(name)?)))
    }

    /// Remember where a session last worked.
    ///
    /// The sessions directory is created first: on a first-ever `/cd` it may
    /// not exist yet (nothing has saved a session), and a remembered directory
    /// that needs the directory to exist is a failure exactly when the feature
    /// is first used. The write is temp-then-rename with a pid-bearing temp
    /// name, so two processes moving the same session cannot clobber each
    /// other's temp file, and a failed rename leaves the old sidecar intact
    /// (and no temp litter behind).
    pub fn save_cwd(&self, name: &str, root: &Path) -> Result<()> {
        // The sidecar is a direct write that never passes through
        // `Session::save`, so the crate's incognito refusal cannot cover it:
        // an incognito-mode store refuses here instead of leaving a
        // per-session record behind.
        if self.session_mode.is_incognito() {
            bail!(
                "incognito session \"{}\": the working directory is kept in memory only, \
                 not written beside a session file that will never exist",
                validate_name(name)?
            );
        }
        let path = self.cwd_path(name)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("cannot create {}", parent.display()))?;
        }
        let temporary = path.with_extension(format!("cwd.tmp-{}", std::process::id()));
        // A canonical root arrives with the `\\?\` verbatim prefix (the form
        // `fs::canonicalize` returns on Windows). The sidecar stores the plain
        // spelling a person would type — `load_cwd`/`cd` still accept the
        // verbatim form from older sidecars, but new ones stay readable.
        let text = root.to_string_lossy();
        let plain = text
            .strip_prefix("\\\\?\\")
            .or_else(|| text.strip_prefix("//?/"))
            .unwrap_or(&text);
        let windows_spelling;
        let text = if cfg!(windows) {
            windows_spelling = plain.replace('/', "\\");
            windows_spelling.as_str()
        } else {
            plain
        };
        std::fs::write(&temporary, text.as_bytes())
            .with_context(|| format!("cannot write {}", temporary.display()))?;
        if let Err(error) = std::fs::rename(&temporary, &path) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error).with_context(|| format!("cannot replace {}", path.display()));
        }
        Ok(())
    }

    /// The last working directory, when the sidecar holds one.
    ///
    /// A sidecar holding anything but one trimmed path line (embedded
    /// newlines, a NUL, binary junk) reads as *no* saved directory rather
    /// than as a path a later resolve would misread: the fallback is the
    /// launch root, which is a sane place to start and never a corrupt one.
    pub fn load_cwd(&self, name: &str) -> Option<PathBuf> {
        let text = std::fs::read_to_string(self.cwd_path(name).ok()?).ok()?;
        let text = text.trim();
        if text.is_empty() || text.contains('\n') || text.contains('\r') || text.contains('\0') {
            None
        } else {
            Some(PathBuf::from(text))
        }
    }

    /// The newest `limit` conversations, newest first.
    ///
    /// `list` parses every file because the picker draws them all. The home
    /// screen's activity strip shows three, so this sorts by the file's mtime
    /// first — a stat per session instead of a parse per session — and reads
    /// only the files it is about to name.
    pub fn recent(&self, limit: usize) -> Vec<SessionSummary> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut files: Vec<(String, PathBuf, i64)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let modified_ms = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|since| since.as_millis().min(i64::MAX as u128) as i64)
                .unwrap_or(0);
            files.push((name.to_string(), path, modified_ms));
        }
        files.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
        files.truncate(limit);
        files
            .into_iter()
            .map(|(name, path, modified_ms)| {
                let (
                    model,
                    created_ms,
                    messages,
                    title,
                    recovered_turns,
                    dropped_tail_lines,
                    first_error_line,
                ) = match Session::load_tolerant(&path) {
                    Ok((session, report)) => {
                        let title = title_of(&session);
                        (
                            session.model,
                            session.created_ms,
                            session.messages.len(),
                            title,
                            report.recovered_turns,
                            report.dropped_tail_lines,
                            report.first_error_line,
                        )
                    }
                    Err(_) => (String::new(), 0, 0, String::new(), 0, 0, None),
                };
                SessionSummary {
                    name,
                    model,
                    created_ms,
                    modified_ms,
                    messages,
                    title,
                    recovered_turns,
                    dropped_tail_lines,
                    first_error_line,
                    path: path.display().to_string(),
                }
            })
            .collect()
    }

    /// Every session on disk, newest first.
    ///
    /// A torn file is listed with its recovered prefix and its drop counts
    /// rather than as empty: the header and the complete lines before the
    /// damage are what a person can still act on. A file that cannot be
    /// read at all (no trustworthy header) is listed with `messages: 0`
    /// rather than skipped: a corrupted session the user can see beats one
    /// that vanished from the picker without a word.
    pub fn list(&self) -> Vec<SessionSummary> {
        let mut out = Vec::new();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return out;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(name) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            let (
                model,
                created_ms,
                messages,
                title,
                recovered_turns,
                dropped_tail_lines,
                first_error_line,
            ) = match Session::load_tolerant(&path) {
                Ok((session, report)) => {
                    let title = title_of(&session);
                    (
                        session.model,
                        session.created_ms,
                        session.messages.len(),
                        title,
                        report.recovered_turns,
                        report.dropped_tail_lines,
                        report.first_error_line,
                    )
                }
                Err(_) => (String::new(), 0, 0, String::new(), 0, 0, None),
            };
            let modified_ms = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|when| when.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|since| since.as_millis().min(i64::MAX as u128) as i64)
                .unwrap_or(created_ms);
            out.push(SessionSummary {
                name: name.to_string(),
                model,
                created_ms,
                modified_ms,
                messages,
                title,
                recovered_turns,
                dropped_tail_lines,
                first_error_line,
                path: path.display().to_string(),
            });
        }
        // Most recently used first: a picker is the way back to what you were
        // doing, not an archive sorted by birthday.
        out.sort_by(|a, b| {
            b.modified_ms
                .cmp(&a.modified_ms)
                .then(b.created_ms.cmp(&a.created_ms))
                .then(a.name.cmp(&b.name))
        });
        out
    }

    /// A session that does not exist yet, under a free name.
    ///
    /// `/new` cannot reuse the default name: `session` is a real file that may
    /// already hold a conversation, and opening it would continue that one —
    /// the opposite of what was asked. The first free `chat-N` is readable,
    /// typeable as `--resume chat-2`, and needs no clock to stay unique.
    pub fn next_name(&self) -> String {
        for index in 1..=9999 {
            let candidate = format!("chat-{index}");
            let taken = self
                .path(&candidate)
                .map(|path| path.exists())
                .unwrap_or(true);
            if !taken {
                return candidate;
            }
        }
        "chat".to_string()
    }

    /// A fresh session under `name`, refusing to reuse one that exists.
    pub fn create(&self, name: &str) -> Result<Session> {
        let name = validate_name(name)?;
        let path = self.path(&name)?;
        if path.exists() {
            bail!("session \"{name}\" already exists — open it, or pick another name");
        }
        let mut session = self.new_session();
        session.id = name;
        Ok(session)
    }

    /// Load a session that must already exist.
    pub fn load(&self, name: &str) -> Result<Session> {
        let name = validate_name(name)?;
        let path = self.path(&name)?;
        if !path.exists() {
            bail!("no session named \"{name}\"");
        }
        let mut session =
            Session::load(&path).with_context(|| format!("cannot read {}", path.display()))?;
        // The file name is the identity a person types, so it wins over the
        // header id — the same rule `load_or_create` applies. Without it, a
        // session renamed on disk would be saved back under its old name.
        session.id = name;
        Ok(session)
    }

    /// Move a session to a new name, refusing to overwrite another one.
    ///
    /// The name is the identity here, so renaming is the only way to give a
    /// conversation a handle a person can remember — which is exactly what the
    /// picker's rename key exists for.
    pub fn rename(&self, from: &str, to: &str) -> Result<String> {
        let from = validate_name(from)?;
        let to = validate_name(to)?;
        if from == to {
            return Ok(to);
        }
        let source = self.path(&from)?;
        let target = self.path(&to)?;
        if !source.exists() {
            bail!("no session named \"{from}\"");
        }
        if target.exists() {
            bail!("session \"{to}\" already exists");
        }
        let checkpoints = self.checkpoint_root()?;
        let old = checkpoints.join(&from);
        let new = checkpoints.join(&to);
        if new.try_exists()? {
            bail!("checkpoint history already exists for {to}");
        }
        let move_history = old.try_exists()?;
        if move_history {
            std::fs::rename(&old, &new).context("cannot move checkpoint history")?;
        }
        if let Err(error) = std::fs::rename(&source, &target) {
            if move_history {
                std::fs::rename(&new, &old)
                    .context("cannot roll back checkpoint history rename")?;
            }
            return Err(error).with_context(|| format!("cannot rename {from} to {to}"));
        }
        // The file name is the session's identity, so the header id moves with
        // it. Without this an inactive session renamed in the picker kept the
        // old header id until it was opened and saved again, and a cloud sync
        // reading the header would report the old id as a second row.
        // Best-effort: the rename itself has already happened, and a malformed
        // header is left for the loader to report rather than turned into a
        // failed move with the file already at its new name.
        let _ = rewrite_header_id(&target, &to);
        // Remember the move until the cloud has been told; best-effort for the
        // same reason as the header rewrite.
        let _ = record_pending_rename(&self.dir, &from, &to);
        // The remembered working directory belongs to the conversation, not
        // to the name it happened to be saved under: a renamed session that
        // loses it resumes at the launch root for no reason the person gave.
        // Best-effort — the rename has already happened, and the old sidecar
        // is removed so it cannot be inherited by a future session that
        // reuses this name.
        if let (Ok(old_sidecar), Ok(new_sidecar)) = (self.cwd_path(&from), self.cwd_path(&to))
            && old_sidecar.exists()
            && std::fs::rename(&old_sidecar, &new_sidecar).is_err()
        {
            let _ = std::fs::remove_file(&old_sidecar);
        }
        Ok(to)
    }

    fn checkpoint_root(&self) -> Result<PathBuf> {
        let home = self
            .dir
            .parent()
            .context("session directory has no parent")?;
        Ok(checkpoint::CheckpointStore::new(home).dir().to_owned())
    }

    /// Delete a session file and its checkpoint history.
    ///
    /// The name is validated first, so a stray `..` can never become a path
    /// outside the sessions directory.
    pub fn delete(&self, name: &str) -> Result<()> {
        let name = validate_name(name)?;
        let path = self.path(&name)?;
        if !path.exists() {
            bail!("no session named \"{name}\"");
        }
        // Detach the history before releasing the session name. If removing
        // the transcript fails, put the history back with its conversation.
        let checkpoints = self.checkpoint_root()?;
        let history = checkpoints.join(&name);
        let detached = checkpoints.join(format!(".deleted-{}", uuid::Uuid::new_v4()));
        let has_history = match std::fs::rename(&history, &detached) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error).context("cannot detach checkpoint history"),
        };
        if let Err(error) = std::fs::remove_file(&path) {
            if has_history {
                std::fs::rename(&detached, &history)
                    .context("cannot restore checkpoint history after failed deletion")?;
            }
            return Err(error).with_context(|| format!("cannot delete {}", path.display()));
        }
        if has_history {
            std::fs::remove_dir_all(&detached).with_context(|| {
                format!(
                    "session deleted; cannot remove checkpoint files at {}",
                    detached.display()
                )
            })?;
        }
        // The sidecar goes with the session: an orphaned one would hand this
        // session's last working directory to the next session that reuses
        // the name. Best-effort — the conversation itself is already gone.
        if let Ok(sidecar) = self.cwd_path(&name)
            && sidecar.exists()
        {
            let _ = std::fs::remove_file(&sidecar);
        }
        Ok(())
    }

    /// Append one exchange and write the file.
    ///
    /// A prompt with no answer is still written: a session that crashed mid-turn
    /// should show the question that was asked, which is the half a person can
    /// act on.
    pub fn record(&self, session: &mut Session, prompt: &str, answer: &str) -> Result<PathBuf> {
        session.push(Role::User, prompt);
        if !answer.trim().is_empty() {
            session.push(Role::Assistant, answer);
        }
        self.save(session)
    }
}

fn pending_renames_path(dir: &Path) -> PathBuf {
    dir.join(PENDING_RENAMES_FILE)
}

/// Append one `from -> to` move to the local pending-rename journal.
fn record_pending_rename(dir: &Path, from: &str, to: &str) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let path = pending_renames_path(dir);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    writeln!(file, "{}", json!({"from": from, "to": to}))
        .with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

/// Every `from -> to` move still waiting to reach the control plane.
pub(crate) fn pending_renames(dir: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(pending_renames_path(dir)) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let value: Value = serde_json::from_str(line).ok()?;
            let from = value.get("from")?.as_str()?.to_string();
            let to = value.get("to")?.as_str()?.to_string();
            (!from.is_empty() && !to.is_empty() && from != to).then_some((from, to))
        })
        .collect()
}

/// Replace the journal with exactly `entries`; an empty journal is removed
/// rather than left as an empty file.
pub(crate) fn write_pending_renames(dir: &Path, entries: &[(String, String)]) -> Result<()> {
    let path = pending_renames_path(dir);
    if entries.is_empty() {
        match std::fs::remove_file(&path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => {
                return Err(error).with_context(|| format!("cannot remove {}", path.display()));
            }
        }
    }
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut out = String::new();
    for (from, to) in entries {
        out.push_str(&serde_json::to_string(&json!({"from": from, "to": to}))?);
        out.push('\n');
    }
    let temporary = dir.join(format!("{PENDING_RENAMES_FILE}.tmp"));
    std::fs::write(&temporary, out.as_bytes())
        .with_context(|| format!("cannot write {}", temporary.display()))?;
    std::fs::rename(&temporary, &path)
        .with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

/// Drop the `from -> to` journal entries a reporter has just delivered.
pub(crate) fn forget_pending_rename(dir: &Path, from: &str, to: &str) {
    let entries = pending_renames(dir);
    let remaining: Vec<(String, String)> = entries
        .into_iter()
        .filter(|(entry_from, entry_to)| entry_from != from || entry_to != to)
        .collect();
    let _ = write_pending_renames(dir, &remaining);
}

/// Rewrite only the `id` field of a session file's header line, preserving
/// every body row byte-for-byte. Used by [`SessionStore::rename`] so the header
/// agrees with the file's new name before any loader opens it.
fn rewrite_header_id(path: &Path, id: &str) -> Result<()> {
    let text = std::fs::read_to_string(path)?;
    let (header_line, rest) = match text.split_once('\n') {
        Some((header, body)) => (header, Some(body)),
        None => (text.as_str(), None),
    };
    let mut header: Value = serde_json::from_str(header_line.trim_start_matches('\u{feff}').trim())
        .context("session header is not valid JSON")?;
    let object = header
        .as_object_mut()
        .context("session header is not a JSON object")?;
    object.insert("id".to_string(), Value::String(id.to_string()));
    let mut out = serde_json::to_string(&header)?;
    if let Some(rest) = rest {
        out.push('\n');
        out.push_str(rest);
    }
    let temporary = path.with_extension("jsonl.tmp");
    std::fs::write(&temporary, out.as_bytes())
        .with_context(|| format!("cannot write {}", temporary.display()))?;
    std::fs::rename(&temporary, path)
        .with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

/// A generated conversation name (`chat-12`, or the exhausted fallback `chat`)
/// is a filename, not an identity a person chose. UI surfaces show the
/// auto-generated title instead; the name stays on disk for `--resume`.
pub(crate) fn is_generated_chat_name(name: &str) -> bool {
    if name == "chat" {
        return true;
    }
    name.strip_prefix("chat-")
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit()))
}

/// What a session list should print for one conversation.
///
/// The auto-generated title wins. An empty conversation is named for what it
/// is rather than for its internal `chat-N` filename; a conversation with
/// messages but no usable prompt falls back to a name a person chose.
pub(crate) fn display_title(title: &str, name: &str, messages: usize) -> String {
    let title = title.trim();
    if !title.is_empty() {
        return title.to_string();
    }
    if messages == 0 {
        if name == DEFAULT_SESSION || is_generated_chat_name(name) {
            return "New conversation".to_string();
        }
        return format!("{name} (no messages yet)");
    }
    if name == DEFAULT_SESSION || is_generated_chat_name(name) {
        "Untitled conversation".to_string()
    } else {
        name.to_string()
    }
}

fn flatten_title(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn shorten_title(flat: &str) -> String {
    let mut out = String::with_capacity(flat.len().min(80));
    for (index, ch) in flat.chars().enumerate() {
        if index >= 72 {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// A greeting that opens a conversation without naming the task. Such a
/// prompt is only used as the title when nothing more descriptive follows.
fn is_trivial_prompt(flat: &str) -> bool {
    let lower: String = flat
        .trim_matches(|ch: char| !ch.is_alphanumeric() && !ch.is_whitespace())
        .to_lowercase();
    matches!(
        lower.as_str(),
        "hi" | "hello"
            | "hey"
            | "yo"
            | "hi there"
            | "hello there"
            | "thanks"
            | "thank you"
            | "ok"
            | "okay"
            | "test"
            | "ping"
    )
}

/// An auto-generated conversation title from the prompts a person sent.
///
/// Slash commands are skipped (they issue an instruction, not a topic) and a
/// bare greeting yields to the first substantive prompt that follows it. The
/// first prompt is still the fallback when a session only contains a greeting.
pub(crate) fn title_from_prompts<'a>(prompts: impl IntoIterator<Item = &'a str>) -> String {
    let mut first = None;
    for raw in prompts {
        let flat = flatten_title(raw);
        if flat.is_empty() || flat.starts_with('/') {
            continue;
        }
        if first.is_none() {
            first = Some(flat.clone());
        }
        if !is_trivial_prompt(&flat) {
            return shorten_title(&flat);
        }
    }
    first.map(|flat| shorten_title(&flat)).unwrap_or_default()
}

/// The first question asked, flattened to one line and shortened.
///
/// Empty for a session with no user turn yet, which the picker reads as "name
/// it, or ask something": a title invented from nothing would be a lie in the
/// one column people scan.
pub(crate) fn title_of(session: &Session) -> String {
    title_from_prompts(
        session
            .messages
            .iter()
            .filter(|message| matches!(message.role, Role::User))
            .map(|message| message.content.as_str()),
    )
}

/// A session name as a safe filename.
///
/// Refuses empty, `.`/`..`, path separators and control characters; replaces
/// anything else exotic with `-` so a pasted title still works. The result is
/// what `--resume` accepts, which is why it is also what the banner prints.
pub fn validate_name(name: &str) -> Result<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        bail!("session name is empty");
    }
    if trimmed == "." || trimmed == ".." {
        bail!("session name must not be a path segment");
    }
    if trimmed.chars().count() > MAX_NAME {
        bail!("session name is longer than {MAX_NAME} characters");
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        bail!("session name must not contain a path separator");
    }
    let mut out = String::with_capacity(trimmed.len());
    for ch in trimmed.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' || ch == '-' {
            out.push(ch);
        } else if ch.is_control() {
            // Checked before whitespace: `\n` and `\t` are both, and a control
            // character in a filename is refused rather than replaced.
            bail!("session name contains a control character");
        } else if ch.is_whitespace() || ch == ':' {
            out.push('-');
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() {
        bail!("session name has no usable characters");
    }
    Ok(out)
}

/// The transcript as JSON, for `--json` and for the TUI's export.
pub fn transcript(session: &Session) -> Value {
    json!({
        "name": session.id,
        "model": session.model,
        "created_ms": session.created_ms,
        "messages": session.messages.iter().map(|message| json!({
            "role": match message.role {
                Role::User => "user",
                Role::Assistant => "assistant",
                Role::System => "system",
                Role::Tool => "tool",
            },
            "content": message.content,
            "at_ms": message.at_ms,
        })).collect::<Vec<_>>(),
        "count": session.messages.len(),
    })
}

/// Milliseconds since the Unix epoch. Time is recorded, never inferred: a
/// receipt that cannot be dated is worse than one that is slightly wrong.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// A one-line summary of a session's size, for status lines and logs.
///
/// Pure: the counts are handed in by the caller, not measured here, so the
/// same string can be rendered from a store, a recovered prefix, or a test
/// without touching disk.
pub fn render_session_summary(turns: usize, bytes: usize) -> String {
    format!("session turns={turns} bytes={bytes}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_session_summary_is_one_exact_line() {
        assert_eq!(render_session_summary(0, 0), "session turns=0 bytes=0");
        assert_eq!(render_session_summary(1, 42), "session turns=1 bytes=42");
        assert_eq!(
            render_session_summary(12, 4096),
            "session turns=12 bytes=4096"
        );
        // No embedded newline or trailing whitespace, whatever the counts.
        let rendered = render_session_summary(usize::MAX, usize::MAX);
        assert!(!rendered.contains('\n'));
        assert_eq!(
            rendered,
            format!("session turns={} bytes={}", usize::MAX, usize::MAX)
        );
    }

    #[test]
    fn generated_chat_names_are_filenames_never_display_titles() {
        assert!(is_generated_chat_name("chat-44"));
        assert!(is_generated_chat_name("chat"));
        assert!(!is_generated_chat_name("chat-notes"));
        assert!(!is_generated_chat_name("payments"));
        assert_eq!(display_title("", "chat-44", 0), "New conversation");
        assert_eq!(display_title("", "empty", 0), "empty (no messages yet)");
        assert_eq!(display_title("", "chat-44", 2), "Untitled conversation");
        assert_eq!(display_title("fix login", "chat-44", 2), "fix login");
        assert_eq!(display_title("", "payments", 2), "payments");
    }

    #[test]
    fn title_skips_slash_commands_and_greetings_when_a_topic_follows() {
        let session = Session::from_rows(
            "chat-48",
            "m",
            [
                (Role::User, "/cd somewhere".to_string()),
                (Role::User, "hi".to_string()),
                (Role::User, "fix the login redirect".to_string()),
            ],
        );
        assert_eq!(title_of(&session), "fix the login redirect");
        // With only a greeting, that greeting is still the derived title.
        assert_eq!(title_from_prompts(["/cd somewhere", "hi"]), "hi");
        assert_eq!(title_of(&Session::new("m")), "");
    }

    #[test]
    fn names_reach_the_filesystem_only_after_validation() {
        assert_eq!(validate_name("payments").unwrap(), "payments");
        assert_eq!(validate_name("team one").unwrap(), "team-one");
        for bad in ["", "  ", ".", "..", "a/b", "a\\b", "a\nb"] {
            assert!(validate_name(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(validate_name(&"x".repeat(MAX_NAME + 1)).is_err());
    }

    #[test]
    fn a_session_is_created_then_resumed_with_the_name_it_was_given() {
        let dir = std::env::temp_dir().join(format!("memnoth-sess-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);

        let (mut session, resumed) = store.load_or_create("payments").unwrap();
        assert!(!resumed);
        store
            .record(&mut session, "what changed?", "a fact")
            .unwrap();

        let (loaded, resumed) = store.load_or_create("payments").unwrap();
        assert!(resumed);
        assert_eq!(loaded.id, "payments");
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.list()[0].messages, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_corrupt_session_stays_visible_in_the_list() {
        let dir = std::env::temp_dir().join(format!("memnoth-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("broken.jsonl"), "not json").unwrap();
        let rows = SessionStore::new(&dir).list();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "broken");
        assert_eq!(rows[0].messages, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_torn_tail_is_listed_with_its_recovered_prefix_and_drop_count() {
        let dir = std::env::temp_dir().join(format!("memnoth-torn-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let (mut session, _) = store.load_or_create("torn").unwrap();
        store.record(&mut session, "hello", "hi").unwrap();
        // A write cut off mid-line at end of file: the strict load refuses
        // the whole file, the listing keeps the complete prefix instead.
        let path = store.path("torn").unwrap();
        assert!(Session::load(&path).is_ok());
        {
            use std::io::Write as _;
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(b"{\"role\":\"user\",\"content\":\"hel")
                .unwrap();
        }
        assert!(
            Session::load(&path).is_err(),
            "the strict load refuses a torn tail"
        );

        let rows = store.list();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "torn");
        assert_eq!(
            rows[0].model, SESSION_MODEL,
            "the header survives the torn tail"
        );
        assert_eq!(rows[0].messages, 2, "the recovered prefix, not zero");
        assert_eq!(rows[0].title, "hello");
        assert_eq!(rows[0].recovered_turns, 1);
        assert_eq!(rows[0].dropped_tail_lines, 1);
        assert_eq!(rows[0].first_error_line, Some(4));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_cwd_creates_the_sessions_directory_and_round_trips() {
        // Note the un-created nested directory: on a first-ever `/cd` nothing
        // has saved a session yet, and the sidecar write used to fail there.
        let base = std::env::temp_dir().join(format!("memnoth-cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("sessions");
        let store = SessionStore::new(&dir);
        let root = base.join("work");
        store.save_cwd("main", &root).unwrap();
        assert_eq!(store.load_cwd("main"), Some(root));
        // A second save replaces, it does not append or fail on the rename.
        let other = base.join("elsewhere");
        store.save_cwd("main", &other).unwrap();
        assert_eq!(store.load_cwd("main"), Some(other));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_malformed_sidecar_reads_as_no_saved_directory() {
        let dir = std::env::temp_dir().join(format!("memnoth-cwd-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for junk in ["", "   \n", "one\ntwo", "a\0b"] {
            std::fs::write(store.cwd_path("main").unwrap(), junk).unwrap();
            assert_eq!(store.load_cwd("main"), None, "{junk:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn save_cwd_writes_the_plain_spelling_of_a_verbatim_path() {
        let dir = std::env::temp_dir().join(format!("memnoth-cwd-verbatim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        store
            .save_cwd("main", Path::new(r"\\?\C:\some\work"))
            .unwrap();
        let raw = std::fs::read_to_string(store.cwd_path("main").unwrap()).unwrap();
        assert_eq!(raw, r"C:\some\work");
        assert_eq!(store.load_cwd("main"), Some(PathBuf::from(r"C:\some\work")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_and_delete_carry_or_discard_the_cwd_sidecar() {
        let dir = std::env::temp_dir().join(format!("memnoth-cwd-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let (mut session, _) = store.load_or_create("before").unwrap();
        store.record(&mut session, "hi", "hello").unwrap();
        let root = dir.join("work");
        store.save_cwd("before", &root).unwrap();

        store.rename("before", "after").unwrap();
        assert_eq!(store.load_cwd("before"), None);
        assert_eq!(store.load_cwd("after"), Some(root));

        store.delete("after").unwrap();
        assert!(!store.cwd_path("after").unwrap().exists());
        // A session reusing the name starts with no inherited directory.
        assert_eq!(store.load_cwd("after"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_rewrites_the_header_id_and_preserves_the_body() {
        let dir =
            std::env::temp_dir().join(format!("memnoth-rename-header-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let (mut session, _) = store.load_or_create("before").unwrap();
        store.record(&mut session, "hi", "hello").unwrap();

        let renamed = store.rename("before", "after").unwrap();
        assert_eq!(renamed, "after");
        let text = std::fs::read_to_string(store.path("after").unwrap()).unwrap();
        let header: Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(header["id"], "after");
        assert!(
            text.contains("\"hello\""),
            "the transcript body survives the header rewrite"
        );
        // Loading through the store keeps the new identity and messages.
        let loaded = store.load("after").unwrap();
        assert_eq!(loaded.id, "after");
        assert_eq!(loaded.messages.len(), 2);
        // The rename is journaled until the cloud is told, and forgetting it
        // removes only the matching move.
        assert_eq!(
            pending_renames(&dir),
            vec![("before".to_string(), "after".to_string())]
        );
        forget_pending_rename(&dir, "other", "after");
        assert_eq!(pending_renames(&dir).len(), 1);
        forget_pending_rename(&dir, "before", "after");
        assert!(pending_renames(&dir).is_empty());
        assert!(!dir.join(PENDING_RENAMES_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_incognito_store_creates_sessions_that_refuse_to_save() {
        let dir = std::env::temp_dir().join(format!("memnoth-incog-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir).with_session_mode(SessionMode::Incognito);
        assert_eq!(store.session_mode(), SessionMode::Incognito);

        // `load_or_create` on a fresh name constructs an incognito session.
        let (mut session, resumed) = store.load_or_create("scratch").unwrap();
        assert!(!resumed);
        assert!(session.is_incognito());
        let error = store.save(&session).unwrap_err();
        assert!(format!("{error:#}").contains("incognito"), "{error:#}");
        assert!(!store.path("scratch").unwrap().exists());
        // The crate guard agrees, and `record` (which funnels through
        // `save`) leaves no file behind either.
        assert!(session.save(&dir).is_err());
        assert!(store.record(&mut session, "hi", "hello").is_err());
        assert!(!store.path("scratch").unwrap().exists());

        // `create` takes the same path.
        let created = store.create("scratch2").unwrap();
        assert!(created.is_incognito());
        assert!(store.save(&created).is_err());
        assert!(!store.path("scratch2").unwrap().exists());

        // The wiring guard, not just the crate's: a normal-flagged session
        // handed to an incognito store is refused too, so no caller can
        // persist one by constructing it outside the store.
        let mut plain = Session::new(SESSION_MODEL);
        plain.id = "plain".to_string();
        assert!(!plain.is_incognito());
        assert!(store.save(&plain).is_err());
        assert!(!store.path("plain").unwrap().exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_incognito_strict_store_also_creates_unpersisted_sessions() {
        let dir = std::env::temp_dir().join(format!("memnoth-incog-strict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir).with_session_mode(SessionMode::IncognitoStrict);
        assert!(store.session_mode().is_strict());
        // The session crate records one boolean today, so strict constructs
        // incognito and inherits the same save refusal.
        let session = store.create("strict-one").unwrap();
        assert!(session.is_incognito());
        assert!(store.save(&session).is_err());
        assert!(!store.path("strict-one").unwrap().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn growing_session_appends_only_new_rows_and_loads_back() {
        let dir =
            std::env::temp_dir().join(format!("memnoth-append-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir);
        let (mut session, _) = store.load_or_create("append").unwrap();
        session.push(Role::User, "first");
        let path = store.save(&session).unwrap();
        let first = std::fs::read(&path).unwrap();

        session.push(Role::Assistant, "second");
        store.save(&session).unwrap();
        let second = std::fs::read(&path).unwrap();
        assert!(
            second.starts_with(&first),
            "the existing file bytes must stay untouched on an append"
        );
        assert!(second.len() > first.len());
        let loaded = Session::load(&path).unwrap();
        assert_eq!(loaded.messages.len(), 2);
        assert_eq!(loaded.messages[1].content, "second");

        // A non-append change (removing the last message) trips the prefix
        // check and falls back to a full atomic rewrite.
        session.messages.pop();
        store.save(&session).unwrap();
        let rewritten = Session::load(&path).unwrap();
        assert_eq!(rewritten.messages.len(), 1);
        assert_eq!(rewritten.messages[0].content, "first");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_incognito_store_refuses_the_cwd_sidecar_write() {
        // `save_cwd` writes directly and never passes through
        // `Session::save`, so the store's own guard is the only thing
        // between incognito and a per-session file on disk.
        let dir = std::env::temp_dir().join(format!("memnoth-incog-cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = SessionStore::new(&dir).with_session_mode(SessionMode::Incognito);
        let error = store.save_cwd("main", &dir.join("work")).unwrap_err();
        assert!(format!("{error:#}").contains("incognito"), "{error:#}");
        assert!(!store.cwd_path("main").unwrap().exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// Grouped submodules.
pub mod checkpoint;
pub mod session_cmd;
pub mod staged_restore;
pub mod startup_budget;
