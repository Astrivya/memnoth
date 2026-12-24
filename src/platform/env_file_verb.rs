//! `mn env explain` — a value-free window onto config and the environment.
//!
//! [`crate::env_file`] is a pure loader: it reads a `.env`, keeps the names it
//! accepts, and never prints a thing. This module is the wired half. It walks
//! the real candidate paths, names the layer that supplies each key, and states
//! the precedence rules in the order the loader actually applies them.
//!
//! The safety property is the same one the loader guards: **only names reach
//! output**. Values are read where presence has to be decided and then dropped —
//! the structures built here hold names, paths and booleans, never a value. A
//! token in a file or in the environment cannot reach a terminal, a support
//! bundle, or this verb's JSON through this module.
//!
//! Precedence, stated honestly:
//!
//! 1. The process environment wins. The loader never overwrites an exported key,
//!    so a one-off `MEMNOTH_CLOUD_URL=… mn …` still says what it says.
//! 2. A `.env` file is next, working directory before binary directory; within
//!    one file the last assignment wins.
//! 3. A built-in default (or an unset key) is last.
//! 4. Steering keys are refused from a file even in a trusted folder, so they
//!    can only ever arrive through layer 1.
//!
//! One honesty caveat is printed with the answer: startup already ran the
//! loader, so a key copied from a `.env` into the environment is indistinguishable
//! from an exported one by the time this verb reads it. Such a key is reported
//! as `environment` — the layer that actually wins — with a `file_also_sets`
//! flag so the file's presence is not hidden.

use anyhow::Result;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::env_file;

/// Arguments for the env explain verb.
///
/// Both injections are for hermetic tests and explicit callers. With `dir`
/// unset the real candidate paths are used; with `env` unset the real process
/// environment is read. Neither injection changes the precedence rules: they
/// only choose which names are present, and values are never rendered.
#[derive(Debug, Default, Clone)]
pub struct EnvArgs {
    /// Render only key names. Provenance rows and precedence prose are omitted
    /// from both the text and the data envelope.
    pub names_only: bool,
    /// Look for `.env` only in this directory instead of the real candidates.
    /// A test fixture uses this to stay off the host's environment.
    pub dir: Option<PathBuf>,
    /// Environment pairs to explain instead of `std::env::vars()`. Values are
    /// consumed only to decide presence and are never stored or rendered.
    pub env: Option<BTreeMap<String, String>>,
}

/// Env keys this binary actually reads, in upper case.
///
/// This is a display allow-list, not a second source of truth: a key absent from
/// it is still shown when a file or the environment names it (`MEMNOTH_*` and
/// the denylisted steering keys are interesting by construction). It exists so
/// a plain run names the keys a developer can usefully change.
const KNOWN_KEYS: &[(&str, &str)] = &[
    ("MEMNOTH_HOME", "where state lives; file-denylisted"),
    ("MEMNOTH_VAULT", "vault file override"),
    ("MEMNOTH_GRAPH", "code graph file override"),
    ("MEMNOTH_MCP_PROFILE", "tool profile for the MCP server"),
    (
        "MEMNOTH_MCP_TOKEN",
        "hosted MCP token; file-denylisted by role",
    ),
    ("MEMNOTH_BIN", "binary used by benchmark harnesses"),
    ("MEMNOTH_LOG", "log filter"),
    ("MEMNOTH_LOG_FILTER", "log filter used by the .env loader"),
    ("MEMNOTH_DEBUG", "debug switch"),
    ("MEMNOTH_MODEL", "model override"),
    ("MEMNOTH_USER", "identity shown by the vault"),
    ("MEMNOTH_CONSOLE_URL", "console base URL"),
    ("MEMNOTH_CLOUD_URL", "control plane URL; file-denylisted"),
    ("MEMNOTH_API_KEY", "account credential; file-denylisted"),
    ("MEMNOTH_UPDATE_BASE", "update host; file-denylisted"),
    ("MEMNOTH_PROJECT_ID", "project identity for reports"),
    ("MEMNOTH_INCOGNITO", "suppress transcript storage"),
    ("MEMNOTH_PALETTE", "TUI palette override"),
    ("MEMNOTH_MCP_BIN", "MCP host binary override"),
    ("MEMNOTH_MCP_READ_ONLY", "refuse MCP writes"),
    (
        "MEMNOTH_MCP_STRICT_VERSION",
        "require matching host version",
    ),
    ("MEMNOTH_SERVE_TOKEN", "serve command token"),
    ("MEMNOTH_SYNC_PHRASE", "sync passphrase"),
    ("MEMNOTH_COMPLETION_HOME", "completion output directory"),
    ("MEMNOTH_INSTALL_DIR", "install directory override"),
    ("MEMNOTH_ERROR_ENVELOPE", "versioned error envelope switch"),
    ("MEMNOTH_STARTUP_TRACE", "startup trace switch"),
    ("HOME", "home directory; file-denylisted"),
    ("USERPROFILE", "Windows home; file-denylisted"),
];

/// The precedence rules, ordered as the loader applies them. Keeping them as
/// data means a test can assert the order instead of trusting prose.
const PRECEDENCE: &[&str] = &[
    "1. process environment wins: an exported key is never overwritten by a .env file",
    "2. .env file is next: working directory before binary directory",
    "3. within one file the last assignment wins; comments and malformed lines are ignored",
    "4. built-in default is last; a key absent from both layers stays unset",
    "5. steering keys are refused from a .env file even in a trusted folder; export them instead",
];

/// Whether a name belongs on the explain surface.
fn is_interesting(upper: &str) -> bool {
    KNOWN_KEYS.iter().any(|(key, _)| *key == upper)
        || upper.starts_with("MEMNOTH_")
        || env_file::is_file_denylisted(upper)
}

/// Where to look for `.env`. An explicit `dir` is the whole search: a fixture
/// must never pick up a `.env` beside the test binary.
fn candidate_dirs(dir: &Option<PathBuf>) -> Result<Vec<PathBuf>> {
    if let Some(dir) = dir {
        return Ok(vec![dir.clone()]);
    }
    let mut paths = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        paths.push(cwd);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
        && !paths.iter().any(|path| path == parent)
    {
        paths.push(parent.to_path_buf());
    }
    Ok(paths)
}

/// What a candidate path holds. Distinguishing the states keeps the answer
/// honest: an absent file and an unreadable one are not the same claim.
enum FileState {
    Absent,
    Unreadable,
    TooLarge,
    Loaded(BTreeMap<String, String>),
}

fn read_state(path: &Path) -> FileState {
    let Ok(meta) = std::fs::metadata(path) else {
        return FileState::Absent;
    };
    if !meta.is_file() {
        return FileState::Absent;
    }
    if meta.len() > 64 * 1024 {
        return FileState::TooLarge;
    }
    match std::fs::read_to_string(path) {
        Ok(text) => FileState::Loaded(env_file::parse(&text)),
        Err(_) => FileState::Unreadable,
    }
}

impl FileState {
    fn label(&self) -> &'static str {
        match self {
            Self::Absent => "absent",
            Self::Unreadable => "unreadable",
            Self::TooLarge => "too large",
            Self::Loaded(_) => "loaded",
        }
    }

    /// Names carried by this file. Values are deliberately never returned.
    fn names(&self) -> Vec<String> {
        match self {
            Self::Loaded(values) => values.keys().cloned().collect(),
            _ => Vec::new(),
        }
    }
}

/// Only the names of the environment are kept; each value is dropped on sight.
fn env_names(env: &BTreeMap<String, String>) -> BTreeSet<String> {
    env.keys().map(|key| key.to_ascii_uppercase()).collect()
}

/// `mn env explain` — list env keys with provenance, render names only, and
/// explain precedence. The returned `Value` is the data half of the verb; the
/// caller wraps it in an `Outcome` and prints its `text` field.
pub fn run(args: &EnvArgs) -> Result<Value> {
    let cwd = match &args.dir {
        Some(dir) => dir.clone(),
        None => std::env::current_dir()?,
    };
    let env_pairs = match &args.env {
        Some(env) => env.clone(),
        None => std::env::vars().collect(),
    };
    let in_env = env_names(&env_pairs);

    let mut files = Vec::new();
    // upper name -> (display name, file path). No value is kept.
    let mut file_origin: BTreeMap<String, (String, String)> = BTreeMap::new();

    for dir in candidate_dirs(&args.dir)? {
        let path = dir.join(".env");
        let shown = path.to_string_lossy().to_string();
        let state = read_state(&path);
        let names = state.names();
        let count = names.len();
        // The loader sets a key from the first file that carries it; later
        // files are skipped because the environment already has the name.
        for name in names {
            let upper = name.to_ascii_uppercase();
            file_origin
                .entry(upper)
                .or_insert_with(|| (name, shown.clone()));
        }
        files.push(json!({
            "path": shown,
            "state": state.label(),
            "keys": count,
        }));
    }

    let mut interesting: BTreeSet<String> = BTreeSet::new();
    for (key, _) in KNOWN_KEYS {
        interesting.insert((*key).to_string());
    }
    for key in file_origin.keys() {
        interesting.insert(key.clone());
    }
    for key in &in_env {
        if is_interesting(key) {
            interesting.insert(key.clone());
        }
    }

    let mut rows = Vec::new();
    let mut display_names = Vec::new();
    for upper in &interesting {
        let display = file_origin
            .get(upper)
            .map(|(name, _)| name.clone())
            .or_else(|| {
                KNOWN_KEYS
                    .iter()
                    .find(|(key, _)| *key == upper)
                    .map(|(key, _)| (*key).to_string())
            })
            .unwrap_or_else(|| upper.clone());
        display_names.push(display.clone());

        let from_env = in_env.contains(upper);
        let from_file = file_origin.get(upper);
        let provenance = if from_env {
            "environment"
        } else if from_file.is_some() {
            "env-file"
        } else {
            "unset"
        };
        let source_path = from_file.map(|(_, path)| path.clone());
        let file_also_sets = from_env && from_file.is_some();
        let denylisted = env_file::is_file_denylisted(upper);

        rows.push(json!({
            "name": display,
            "provenance": provenance,
            "source_path": source_path,
            "denylisted": denylisted,
            "file_also_sets": file_also_sets,
        }));
    }

    // The one renderer for names. It accepts `&[String]`, so a value cannot
    // reach this call even by accident.
    let names = env_file::render_env_key_names(&display_names);

    let text = if args.names_only {
        names.clone()
    } else {
        let mut lines = vec![format!("env explain · {}", cwd.to_string_lossy())];
        lines.push("files:".to_string());
        for file in &files {
            lines.push(format!(
                "  {}  {}  keys {}",
                file["path"].as_str().unwrap_or(""),
                file["state"].as_str().unwrap_or(""),
                file["keys"]
            ));
        }
        lines.push("keys (names only; values never shown):".to_string());
        for row in &rows {
            let name = row["name"].as_str().unwrap_or("");
            let provenance = row["provenance"].as_str().unwrap_or("");
            let mut note = String::new();
            if row["file_also_sets"].as_bool() == Some(true) {
                note.push_str("  (file also sets this; environment wins)");
            } else if let Some(path) = row["source_path"].as_str() {
                note.push_str(&format!("  (from {path})"));
            }
            if row["denylisted"].as_bool() == Some(true) {
                note.push_str("  (file-denylisted)");
            }
            lines.push(format!("  {name}  [{provenance}]{note}"));
        }
        lines.push("precedence:".to_string());
        for rule in PRECEDENCE {
            lines.push(format!("  {rule}"));
        }
        lines.push(
            "note: startup may copy .env keys into the environment; a key in both \
             layers is reported as environment because that layer wins. No values are rendered."
                .to_string(),
        );
        lines.join("\n")
    };

    if args.names_only {
        Ok(json!({
            "schema": "mn-env-explain/1",
            "names": names,
            "values_rendered": false,
            "text": text,
        }))
    } else {
        Ok(json!({
            "schema": "mn-env-explain/1",
            "working_dir": cwd.to_string_lossy(),
            "files": files,
            "keys": rows,
            "names": names,
            "precedence": PRECEDENCE,
            "values_rendered": false,
            "text": text,
        }))
    }
}
