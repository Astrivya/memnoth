//! Wave-6 MC-34 — host workspace root / cwd resolution.
//!
//! One root decides where a host session reads from, so the choice must be
//! deterministic however many hosts report one. [`resolve`] applies a fixed
//! precedence and the first present signal wins:
//!
//! `pin` > `project_dir` (project env) > `workspace_folder` > `roots` hint
//! (first entry only) > `cwd`.
//!
//! A blank or whitespace-only signal counts as absent, never as a root.
//! [`ancestors`] walks a resolved path up to its filesystem root, closest
//! (the path itself) first, so a caller scanning for the nearest marker
//! folder naturally gets the closest match.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-workspace-resolver/1";

/// Every signal a host can offer when naming the workspace root.
///
/// Each field is optional except `cwd`, which is the last-resort fallback a
/// host always knows. `roots` is a hint list; only its first present entry
/// is ever used.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Signals {
    /// An explicit pin: the strongest signal, set deliberately by the user.
    pub pin: Option<String>,
    /// The project directory from the project environment.
    pub project_dir: Option<String>,
    /// The workspace folder the host opened.
    pub workspace_folder: Option<String>,
    /// Host root hints, in host order; the first present entry wins.
    pub roots: Vec<String>,
    /// The host process working directory: the fallback of last resort.
    pub cwd: String,
}

/// Trimmed, non-empty form of a single signal, if it counts as present.
fn present_str(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Trimmed, non-empty form of an optional signal, if it counts as present.
fn present(value: &Option<String>) -> Option<String> {
    value.as_deref().and_then(present_str)
}

/// The resolved root and the name of the signal that supplied it.
fn resolve_with_source(signals: &Signals) -> (String, &'static str) {
    if let Some(root) = present(&signals.pin) {
        return (root, "pin");
    }
    if let Some(root) = present(&signals.project_dir) {
        return (root, "project_dir");
    }
    if let Some(root) = present(&signals.workspace_folder) {
        return (root, "workspace_folder");
    }
    for hint in &signals.roots {
        if let Some(root) = present_str(hint) {
            return (root, "roots");
        }
    }
    (signals.cwd.trim().to_owned(), "cwd")
}

/// Resolve the workspace root from `s` by fixed precedence: pin, then
/// project env, then workspace folder, then the first roots hint, then cwd.
/// The first present (non-blank) signal wins.
pub fn resolve(s: &Signals) -> String {
    resolve_with_source(s).0
}

/// Whether `path` is a drive root such as `C:\` or `C:/`.
fn is_drive_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() == 3 && bytes[1] == b':' && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// Whether `path` is the root of a `\\server\share` UNC path.
fn is_unc_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 4 || !(bytes[0] == b'\\' || bytes[0] == b'/') || bytes[1] != bytes[0] {
        return false;
    }
    path[2..]
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .count()
        == 2
}

/// Whether `path` has no parent worth walking to.
fn is_root(path: &str) -> bool {
    path == "/" || path == "\\" || is_drive_root(path) || is_unc_root(path)
}

/// Walk `path` up to its filesystem root, closest first.
///
/// The path itself is the first entry and the root (`/`, `C:\`, or a UNC
/// share root) is the last, so the closest ancestor satisfying a caller's
/// test is the first match. Trailing separators are dropped except on a
/// root itself. A relative path stops at its first component, and an empty
/// path yields no ancestors. Both `/` and `\` separators are honoured, and
/// the spelling the caller used is preserved.
pub fn ancestors(path: &str) -> Vec<String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cur = trimmed.to_owned();
    loop {
        while cur.len() > 1 && !is_drive_root(&cur) && (cur.ends_with('/') || cur.ends_with('\\')) {
            cur.pop();
        }
        out.push(cur.clone());
        if is_root(&cur) {
            break;
        }
        let Some(idx) = cur.rfind(['/', '\\']) else {
            break;
        };
        if idx == 0 {
            out.push(cur[..1].to_string());
            break;
        }
        let parent = &cur[..idx];
        if parent.is_empty() {
            out.push(cur[..1].to_string());
            break;
        }
        if parent.len() == 2 && parent.as_bytes()[1] == b':' {
            out.push(format!("{parent}{}", &cur[idx..=idx]));
            break;
        }
        cur = parent.to_owned();
    }
    out
}

/// Read the first present string among `keys` from a JSON object.
///
/// A missing or null key counts as absent; a present non-string value is an
/// error naming the key, never a silently ignored signal.
fn opt_string(args: &Value, keys: &[&str]) -> Result<Option<String>> {
    for key in keys {
        match args.get(*key) {
            None | Some(Value::Null) => continue,
            Some(Value::String(text)) => return Ok(Some(text.clone())),
            Some(_) => return Err(anyhow!("'{key}' must be a string")),
        }
    }
    Ok(None)
}

/// Read the `roots` hint list from a JSON object: an array of strings, or a
/// single string as a one-entry list. Missing or null means no hints.
fn parse_roots(args: &Value) -> Result<Vec<String>> {
    match args.get("roots") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(vec![text.clone()]),
        Some(Value::Array(items)) => {
            let mut roots = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::String(text) => roots.push(text.clone()),
                    Value::Null => {}
                    _ => return Err(anyhow!("'roots' entries must be strings")),
                }
            }
            Ok(roots)
        }
        Some(_) => Err(anyhow!("'roots' must be an array of strings")),
    }
}

/// CLI-shaped entry point: read the signals from a JSON object and return a
/// receipt naming the resolved root, the signal it came from, and the
/// root's ancestors (closest first).
///
/// Input keys are `pin`, `project_dir`, `workspace_folder`, `roots` and
/// `cwd`, following [`Signals`]; the camelCase spellings `projectDir` and
/// `workspaceFolder` are accepted as aliases. Errors only on malformed
/// input, or when no signal at all — cwd included — resolves to a root.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        return Err(anyhow!("input must be a JSON object"));
    }
    let signals = Signals {
        pin: opt_string(args, &["pin"])?,
        project_dir: opt_string(args, &["project_dir", "projectDir"])?,
        workspace_folder: opt_string(args, &["workspace_folder", "workspaceFolder"])?,
        roots: parse_roots(args)?,
        cwd: opt_string(args, &["cwd"])?.unwrap_or_default(),
    };
    let (root, source) = resolve_with_source(&signals);
    if root.is_empty() {
        return Err(anyhow!(
            "missing 'cwd' string: no pin, project_dir, workspace_folder, roots or cwd was set"
        ));
    }
    let chain = ancestors(&root);
    Ok(json!({
        "schema": SCHEMA,
        "root": root,
        "resolved": root,
        "source": source,
        "ancestors": chain,
    }))
}
