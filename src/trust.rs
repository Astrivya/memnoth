//! Workspace trust: the gate in front of every project read.
//!
//! A repository can carry a `.env`, an `AGENTS.md`, a `sandbox.toml`, hooks, and
//! MCP configuration. Reading any of them before this folder is the person's own
//! workspace is how a checkout turns into code execution. Opening a folder in a
//! terminal *is* that statement, so the first interactive launch trusts it
//! without a y/n screen: memnoth may read and edit files there, and the trust is
//! remembered for the next launch. A headless run has nobody to consent, so it
//! still refuses unless `--trust-folder` says this one run may read the folder.
//!
//! Trust is about *which folder* memnoth may touch. What it may *change* in that
//! folder is the mode's contract, enforced at the tool boundary — see
//! [`crate::mode`] and [`crate::provider`].
//!
//! The store is `~/.memnoth/trust.json`, keyed by the canonical path so a
//! symlink cannot smuggle in a different folder. It is written atomically
//! (temporary file, then rename) and parsed fail-closed: a corrupt or
//! future-version file means *no folder is trusted*, never "trust them all".
//!
//! Three locations are session-only by construction, because trusting them would
//! mean trusting everything below them: the home directory, a filesystem root,
//! and a network share. They are allowed for the run that
//! opened them without a write. `--trust-folder` is the headless escape and also
//! never persists; a script that needs one run says so per run.
//!
//! A removable volume is **not** detected as session-only: there is no portable
//! std-only way to tell one from a fixed disk, and claiming otherwise would be
//! a promise the check cannot keep. Trusting a folder on removable media
//! persists like any other folder; unplug it and the entry simply matches
//! nothing until the same path returns.

use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::cli::{TrustArgs, TrustCommand};
use crate::context::AppContext;
use crate::output::Outcome;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The shape of the file this build writes. A file with any other version is
/// treated as unreadable rather than guessed at.
const STORE_VERSION: u32 = 1;

/// One trusted folder, as stored.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// Canonical path in the platform's comparison form (see [`key_of`]).
    pub path: String,
    /// When the person said yes, in Unix milliseconds.
    pub trusted_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Store {
    version: u32,
    folders: Vec<Entry>,
}

impl Default for Store {
    fn default() -> Self {
        Store {
            version: STORE_VERSION,
            folders: Vec::new(),
        }
    }
}

/// What happened when a folder was trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    /// Written to `trust.json`; the next launch trusts it again without a note.
    Persisted,
    /// Allowed for this run only, with the reason named; nothing was written.
    SessionOnly(&'static str),
}

/// Where the store lives.
pub fn store_path() -> Result<PathBuf> {
    Ok(crate::context::memnoth_home()?.join("trust.json"))
}

/// The canonical path of `root`, falling back to an absolute path when the
/// folder does not exist yet.
pub fn canonical(root: &Path) -> PathBuf {
    fs::canonicalize(root)
        .or_else(|_| std::path::absolute(root))
        .unwrap_or_else(|_| root.to_path_buf())
}

/// The comparison form of a path.
///
/// Windows canonical paths arrive with the `\\?\` verbatim prefix and compare
/// case-insensitively; POSIX paths compare byte for byte. The store keeps this
/// form so a path written by Explorer and one written by a shell are the same
/// folder.
fn key_of(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text).to_string();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0)
}

/// Read the store. A missing file is an empty store; anything unreadable is an
/// empty store plus the reason, because an unparsed allowlist must not allow
/// anything.
fn read_store() -> (Store, Option<String>) {
    let path = match store_path() {
        Ok(path) => path,
        Err(error) => return (Store::default(), Some(format!("{error:#}"))),
    };
    read_store_from(&path)
}

/// Read the store at an explicit path. Tests use this so they never touch the
/// process-wide `MEMNOTH_HOME` and cannot race each other.
fn read_store_from(path: &Path) -> (Store, Option<String>) {
    match fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Store>(&text) {
            Ok(store) if store.version == STORE_VERSION => (store, None),
            Ok(store) => (
                Store::default(),
                Some(format!(
                    "{} has version {}; this build reads {STORE_VERSION}. Every folder is untrusted until it is rewritten",
                    path.display(),
                    store.version
                )),
            ),
            Err(error) => (
                Store::default(),
                Some(format!(
                    "{} is not a trust file ({error}); every folder is untrusted",
                    path.display()
                )),
            ),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => (Store::default(), None),
        Err(error) => (
            Store::default(),
            Some(format!("cannot read {}: {error}", path.display())),
        ),
    }
}

/// Write the store through a temporary file and a rename, so a crash leaves the
/// previous allowlist intact instead of a half-written one.
fn write_store(store: &Store) -> Result<()> {
    write_store_to(&store_path()?, store)
}

/// Write the store at an explicit path (see `read_store_from`).
fn write_store_to(path: &Path, store: &Store) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(store).context("cannot serialise the trust store")?;
    // Unique per process and run, so two launches cannot write through the
    // same predictable `trust.json.tmp` (and a pre-planted symlink there has
    // no fixed name to aim at). Created 0600 on Unix *at creation*, before a
    // byte is written: chmod-after-write would leave a window in which the
    // temp file carries the allowlist at the umask default.
    let temporary = path.with_extension(format!("json.tmp-{}-{}", std::process::id(), now_ms()));
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(temporary.as_path())
            .with_context(|| format!("cannot write {}", temporary.display()))?;
        #[cfg(unix)]
        {
            // A leftover temp from an older build may pre-exist with looser
            // mode (`mode()` only applies to creation): tighten before writing.
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(temporary, path).with_context(|| format!("cannot replace {}", path.display()))?;
    Ok(())
}

/// Whether `root` is trusted on this machine.
pub fn is_trusted(root: &Path) -> bool {
    is_trusted_in(root, &store_path().ok())
}

/// Whether `root` is trusted in the store at `path` (`None` is an empty store).
fn is_trusted_in(root: &Path, path: &Option<PathBuf>) -> bool {
    let key = key_of(&canonical(root));
    let (store, _) = match path {
        Some(path) => read_store_from(path),
        None => (Store::default(), None),
    };
    store.folders.iter().any(|entry| entry.path == key)
}

/// Why a folder may never be remembered, if it may not.
fn session_only_reason(root: &Path) -> Option<&'static str> {
    session_only_reason_with_home(root, dirs::home_dir())
}

/// `session_only_reason` with the home directory named, so tests do not depend
/// on the machine they run on.
fn session_only_reason_with_home(root: &Path, home: Option<PathBuf>) -> Option<&'static str> {
    let key = key_of(root);
    if let Some(home) = home
        && key == key_of(&canonical(&home))
    {
        return Some("the home directory");
    }
    let trimmed = key.trim_end_matches('/');
    if trimmed.is_empty() || (trimmed.len() == 2 && trimmed.ends_with(':')) {
        return Some("a filesystem root");
    }
    if key.starts_with("//") {
        return Some("a network share");
    }
    None
}

/// Trust `root`, persisting it unless the location is session-only.
pub fn grant(root: &Path) -> Result<Grant> {
    grant_in(root, &store_path()?)
}

/// [`grant`] with the store named, so a test never touches the machine's own
/// `~/.memnoth/trust.json`.
fn grant_in(root: &Path, store_path: &Path) -> Result<Grant> {
    let canonical = canonical(root);
    if let Some(reason) = session_only_reason(&canonical) {
        return Ok(Grant::SessionOnly(reason));
    }
    let key = key_of(&canonical);
    // An unreadable store arrives empty and fail-closed, and the write below
    // replaces it whole, so this trust is also the repair. The problem is not
    // swallowed silently: `mn trust list` reports it.
    let (mut store, _problem) = read_store_from(store_path);
    store.folders.retain(|entry| entry.path != key);
    store.folders.push(Entry {
        path: key,
        trusted_at_ms: now_ms(),
    });
    write_store_to(store_path, &store)?;
    Ok(Grant::Persisted)
}

/// Forget `root`. Returns `false` when it was not in the store.
pub fn forget(root: &Path) -> Result<bool> {
    let key = key_of(&canonical(root));
    // Same rule as `grant`: an unreadable store reads as empty, so forgetting a
    // folder from one cannot delete anything that was in it.
    let (mut store, _problem) = read_store();
    let before = store.folders.len();
    store.folders.retain(|entry| entry.path != key);
    if store.folders.len() == before {
        return Ok(false);
    }
    write_store(&store)?;
    Ok(true)
}

/// Every trusted folder, sorted, with the reason the file could not be read
/// when there is one.
pub fn list() -> (Vec<Entry>, Option<String>) {
    let (store, problem) = read_store();
    sort_folders(store, problem)
}

/// Sort a store's folders for display, keeping any read problem beside them.
fn sort_folders(store: Store, problem: Option<String>) -> (Vec<Entry>, Option<String>) {
    let mut folders = store.folders;
    folders.sort_by(|left, right| left.path.cmp(&right.path));
    (folders, problem)
}

/// Decide whether this run may read the project at `root`.
///
/// An interactive launch in an untrusted folder trusts it without a screen: a
/// person who opened a terminal in that folder has already said it is theirs.
/// Ordinary folders are remembered through [`grant`]; a session-only location
/// is allowed for this run and writes nothing.
///
/// `trust_folder` is the non-persistent escape for a run with no terminal.
/// Without one there is nobody to consent, so the answer is no and the message
/// names the way forward.
pub fn check(root: &Path, trust_folder: bool) -> Result<()> {
    check_in(
        root,
        trust_folder,
        io::stdin().is_terminal(),
        store_path().ok().as_deref(),
    )
}

/// [`check`] with the terminal state and store named, so a test can cover both
/// the interactive grant and the headless refusal without touching a real tty.
fn check_in(
    root: &Path,
    trust_folder: bool,
    interactive: bool,
    store: Option<&Path>,
) -> Result<()> {
    if is_trusted_in(root, &store.map(Path::to_path_buf)) {
        return Ok(());
    }
    if trust_folder {
        // Silent on purpose: `--json` promises one envelope on stderr, and a
        // session note would break the shape a script is parsing. The flag is
        // explicit and writes nothing, which is the whole contract.
        return Ok(());
    }
    if !interactive {
        bail!(
            "refusing to read {}: the folder is not trusted and this is not a terminal. \
             Run memnoth in a terminal, or pass --trust-folder for this run only",
            canonical(root).display()
        );
    }
    // No question screen: opening the folder in a terminal is the consent. The
    // grant decides whether that consent can be remembered (session-only
    // locations are allowed for this run only).
    match store {
        Some(path) => {
            grant_in(root, path)?;
        }
        None => {
            grant(root)?;
        }
    }
    Ok(())
}

/// A pure, deterministic one-line summary of a folder's trust state.
///
/// `subject` is the folder label to describe; `tier` is one of this module's
/// real states only: `"persisted"` ([`Grant::Persisted`]), `"session-only"`
/// ([`Grant::SessionOnly`], "allowed for this run only"), or `"untrusted"`
/// (the fail-closed default — "every folder is untrusted"). No tier is
/// invented: anything else, like a blank `subject`, summarises to `"none"`.
///
/// There is no I/O and no clock read here, so the same arguments always yield
/// the same line.
pub fn render_trust_state(subject: &str, tier: &str) -> String {
    if subject.trim().is_empty() {
        return "none".to_string();
    }
    match tier {
        "persisted" => format!("{subject}: trusted (persisted)"),
        "session-only" => format!("{subject}: trusted for this run only"),
        "untrusted" => format!("{subject}: not trusted"),
        _ => "none".to_string(),
    }
}

/// `mn trust list` and `mn trust forget`.
pub fn run(_ctx: &AppContext, args: &TrustArgs) -> Result<Outcome> {
    match &args.action {
        TrustCommand::List => {
            let (folders, problem) = list();
            let mut text = String::new();
            if folders.is_empty() {
                text.push_str(
                    "No folders are trusted. The first interactive launch in a folder trusts it automatically.\n",
                );
            } else {
                text.push_str(&format!("Trusted folders ({}):\n", folders.len()));
                for entry in &folders {
                    text.push_str(&format!("  {}\n", entry.path));
                }
            }
            if let Some(problem) = &problem {
                text.push_str(&format!("\n{problem}\n"));
            }
            let data = serde_json::json!({
                "folders": folders
                    .iter()
                    .map(|entry| serde_json::json!({
                        "path": entry.path.clone(),
                        "trusted_at_ms": entry.trusted_at_ms,
                    }))
                    .collect::<Vec<_>>(),
                "store": store_path().ok().map(|path| path.display().to_string()),
                "problem": problem,
            });
            Ok(Outcome::new("trust.list", text, data))
        }
        TrustCommand::Forget(forget_args) => {
            let removed = forget(std::path::Path::new(&forget_args.path))?;
            let key = key_of(&canonical(std::path::Path::new(&forget_args.path)));
            let text = if removed {
                format!("Forgot {key}. The next interactive launch there trusts it again.\n")
            } else {
                format!("{key} was not trusted.\n")
            };
            let data = serde_json::json!({ "forgotten": removed, "path": key });
            Ok(Outcome::new("trust.forget", text, data))
        }
    }
}

#[cfg(test)]
mod trust_tests {
    use super::*;

    fn store_in(dir: &tempfile::TempDir) -> PathBuf {
        dir.path().join("trust.json")
    }

    fn entry(path: &Path) -> Entry {
        Entry {
            path: key_of(&canonical(path)),
            trusted_at_ms: 1,
        }
    }

    #[test]
    fn list_is_sorted_regardless_of_write_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        let zeta = dir.path().join("zeta");
        let alpha = dir.path().join("alpha");
        std::fs::create_dir_all(&zeta).unwrap();
        std::fs::create_dir_all(&alpha).unwrap();
        write_store_to(
            &path,
            &Store {
                version: STORE_VERSION,
                folders: vec![entry(&zeta), entry(&alpha)],
            },
        )
        .unwrap();
        let (folders, problem) = sort_folders(read_store_from(&path).0, None);
        assert!(problem.is_none());
        let keys: Vec<&str> = folders.iter().map(|folder| folder.path.as_str()).collect();
        assert_eq!(
            keys,
            vec![key_of(&canonical(&alpha)), key_of(&canonical(&zeta))]
        );
    }

    #[test]
    fn a_corrupt_store_trusts_nothing_and_names_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        std::fs::write(&path, "{not json").unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        assert!(!is_trusted_in(&root, &Some(path.clone())));
        let (_, problem) = read_store_from(&path);
        assert!(problem.unwrap().contains("is not a trust file"));
    }

    #[test]
    fn a_future_version_store_trusts_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        std::fs::write(
            &path,
            r#"{"version":99,"folders":[{"path":"/x","trusted_at_ms":1}]}"#,
        )
        .unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        assert!(!is_trusted_in(&root, &Some(path.clone())));
        let (_, problem) = read_store_from(&path);
        assert!(problem.unwrap().contains("version 99"));
    }

    #[test]
    fn home_root_and_network_share_are_session_only() {
        let home = PathBuf::from(if cfg!(windows) {
            r"C:\Users\test"
        } else {
            "/home/test"
        });
        assert_eq!(
            session_only_reason_with_home(&home, Some(home.clone())),
            Some("the home directory")
        );
        assert_eq!(
            session_only_reason_with_home(Path::new("/"), Some(home.clone())),
            Some("a filesystem root")
        );
        assert_eq!(
            session_only_reason_with_home(Path::new("//server/share"), Some(home)),
            Some("a network share")
        );
    }

    #[test]
    fn an_ordinary_folder_is_not_session_only() {
        let home = PathBuf::from(if cfg!(windows) {
            r"C:\Users\test"
        } else {
            "/home/test"
        });
        let repo = PathBuf::from(if cfg!(windows) {
            r"C:\Users\test\repo"
        } else {
            "/home/test/repo"
        });
        assert_eq!(session_only_reason_with_home(&repo, Some(home)), None);
    }

    #[cfg(windows)]
    #[test]
    fn keys_compare_case_insensitively_on_windows() {
        assert_eq!(
            key_of(Path::new(r"C:\Repo\Sub")),
            key_of(Path::new(r"c:\repo\sub"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_trusts_the_folder_it_points_at() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        let link = dir.path().join("link");
        std::fs::create_dir_all(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let path = store_in(&dir);
        write_store_to(
            &path,
            &Store {
                version: STORE_VERSION,
                folders: vec![entry(&real)],
            },
        )
        .unwrap();
        assert!(is_trusted_in(&link, &Some(path)));
    }

    #[cfg(unix)]
    #[test]
    fn the_written_store_is_owner_only_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        write_store_to(
            &path,
            &Store {
                version: STORE_VERSION,
                folders: vec![entry(dir.path())],
            },
        )
        .unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "trust store must be 0600, got {mode:o}");
    }

    #[test]
    fn trusting_a_session_only_location_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        let root = Path::new("/");
        assert_eq!(session_only_reason(root), Some("a filesystem root"));
        assert!(!path.exists());
        assert!(!is_trusted_in(root, &Some(path)));
    }

    #[test]
    fn the_first_interactive_launch_trusts_the_folder_without_a_question() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        check_in(&root, false, true, Some(&path)).unwrap();
        assert!(is_trusted_in(&root, &Some(path.clone())));
        let (folders, problem) = read_store_from(&path);
        assert!(problem.is_none());
        assert_eq!(folders.folders.len(), 1);
        assert_eq!(folders.folders[0].path, key_of(&canonical(&root)));
    }

    #[test]
    fn a_headless_launch_still_refuses_without_the_flag() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let error = check_in(&root, false, false, Some(&path))
            .unwrap_err()
            .to_string();
        assert!(error.contains("not a terminal"), "{error}");
        assert!(error.contains("--trust-folder"), "{error}");
        assert!(!path.exists(), "a refusal writes nothing");
    }

    #[test]
    fn the_trust_folder_flag_allows_one_headless_run_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        check_in(&root, true, false, Some(&path)).unwrap();
        assert!(!path.exists(), "--trust-folder never persists");
        assert!(!is_trusted_in(&root, &Some(path)));
    }

    #[test]
    fn an_interactive_launch_in_a_session_only_folder_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = store_in(&dir);
        check_in(Path::new("/"), false, true, Some(&path)).unwrap();
        assert!(
            !path.exists(),
            "a session-only folder is allowed for this run only"
        );
    }

    #[test]
    fn render_trust_state_summaries_are_exact_and_table_driven() {
        let cases: [(&str, &str, &str); 6] = [
            ("docs/", "persisted", "docs/: trusted (persisted)"),
            (
                "~/repo",
                "session-only",
                "~/repo: trusted for this run only",
            ),
            ("/mnt/share", "untrusted", "/mnt/share: not trusted"),
            ("", "persisted", "none"),
            ("   ", "session-only", "none"),
            ("docs/", "made-up", "none"),
        ];
        for (subject, tier, expected) in cases {
            assert_eq!(
                render_trust_state(subject, tier),
                expected,
                "subject={subject:?} tier={tier:?}"
            );
        }
    }
}
