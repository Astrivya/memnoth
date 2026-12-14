//! Wave-6 F150 — cross-host namespace (F150): one committed binding, one vault in every host. | Wave-6 HA-36 — cross-host namespace: one committed binding, one vault in every host.
//!
//!
//! A repository commits `.memnoth/namespace.toml`. Every host's resolver reads
//! that binding from its trusted workspace and resolves the one local vault the
//! repo's agents share, so a fact written in one host is searchable in the next.
//! A binding carries the canonical repo root (`repo`), the namespace *name*
//! (`vault`, never a path) and a hash (`hash`) pinned by a machine-local trust
//! store. No host config freezes a path to a personal vault.
//!
//! # One algorithm, every host
//!
//! [`resolve`] walks from `cwd` up through its ancestors and returns the binding
//! whose `repo` is the closest ancestor. A nested checkout (a monorepo package
//! or submodule) may carry its own binding; the nearest one wins, so the same
//! repository resolves to the same vault from a subdirectory as from its root.
//! Resolution is pure and std-only: no network, no account, no token, no
//! filesystem access beyond the strings handed in.
//!
//! # Fails closed
//!
//! There is no fallback to a personal vault. When no binding is an ancestor of
//! `cwd`, [`resolve`] returns `None` and [`run`] emits a receipt with
//! `resolved: false`, `source: "none"`, `vault: null` and `fail_closed: true`.
//! A malformed binding (empty `repo` or `vault`) is an error, never a guess. A
//! host reading the receipt can refuse to proceed; it cannot mistake an absence
//! for consent to use some other vault.
//!
//! # Receipts
//!
//! [`run`] reports the resolved repo, vault and binding hash, the source
//! (`binding` or `none`), the number of ancestors walked and the fail-closed
//! state. The hash is the evidence a host compares against its trust pin; this
//! module never decides trust itself and never invents a hash.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own (`rustc --test tests/cross_host_namespace.rs`); the crate wires it in
//! with `mod cross_host_namespace;` in `lib.rs`.

use std::fmt::Write as _;

/// Schema tag on every receipt this module returns.
pub const SCHEMA: &str = "mn-cross-host-namespace/1";

/// A committed repo → vault binding.
///
/// `repo` is the canonical repository root, `vault` is the validated namespace
/// name (never a filesystem path — the vault path is derived elsewhere under
/// the Memnoth home) and `hash` is the binding hash used as the trust pin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// Canonical repository root this binding belongs to.
    pub repo: String,
    /// Namespace name — a validated name, never a path.
    pub vault: String,
    /// Hash of the binding bytes, pinned by the machine-local trust store.
    pub hash: String,
}

impl Binding {
    /// Construct a binding from owned or borrowed strings.
    pub fn new(repo: impl Into<String>, vault: impl Into<String>, hash: impl Into<String>) -> Self {
        Self {
            repo: repo.into(),
            vault: vault.into(),
            hash: hash.into(),
        }
    }

    /// True when this binding carries enough identity to be resolved.
    pub fn is_well_formed(&self) -> bool {
        !self.repo.trim().is_empty() && !self.vault.trim().is_empty()
    }
}

/// Normalize a path for comparison: separators become `/`, repeated `/` collapse
/// and a trailing `/` is dropped (root stays `/`). A drive prefix like `C:` is
/// kept. This lets a binding written with one host's separator style resolve a
/// cwd written with another's.
fn normalize(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let mut out = String::with_capacity(replaced.len());
    let mut previous_was_slash = false;
    for ch in replaced.chars() {
        if ch == '/' {
            if previous_was_slash {
                continue;
            }
            previous_was_slash = true;
        } else {
            previous_was_slash = false;
        }
        out.push(ch);
    }
    while out.len() > 1 && out.ends_with('/') {
        out.pop();
    }
    out
}

/// The parent directory of a normalized path, or `None` at the top of the walk.
fn parent(path: &str) -> Option<String> {
    if path.is_empty() || path == "/" {
        return None;
    }
    let split = path.rfind('/')?;
    if split == 0 {
        return Some("/".to_owned());
    }
    Some(path[..split].to_owned())
}

/// Resolve from `cwd`, also reporting how many ancestors were walked.
fn resolve_with_depth(bindings: &[Binding], cwd: &str) -> (Option<Binding>, u64) {
    let mut dir = normalize(cwd);
    let mut depth = 0u64;
    loop {
        for binding in bindings {
            if binding.is_well_formed() && normalize(&binding.repo) == dir {
                return (Some(binding.clone()), depth);
            }
        }
        match parent(&dir) {
            Some(next) => {
                dir = next;
                depth += 1;
            }
            None => return (None, depth),
        }
    }
}

/// Resolve the closest binding whose `repo` is `cwd` or an ancestor of it.
///
/// The walk moves upward from `cwd`, so the first binding found is the nearest
/// one: a nested checkout's own binding shadows its parent's. `None` means no
/// binding — the caller must fail closed rather than choose a personal vault.
/// When two bindings name the same `repo`, the first in `bindings` wins, making
/// the outcome deterministic.
pub fn resolve(bindings: &[Binding], cwd: &str) -> Option<Binding> {
    resolve_with_depth(bindings, cwd).0
}

/// Input to [`run`]: the committed bindings and the trusted workspace cwd.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// Bindings known to this resolver, in resolution order.
    pub bindings: Vec<Binding>,
    /// Directory to resolve from (the trusted workspace root or a path in it).
    pub cwd: String,
}

/// The only way reporting can fail: a stored binding is malformed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// A small JSON-shaped value so a resolution receipt can be rendered without a
/// dependency on a JSON crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

/// Report the resolution of `cwd` against `bindings` as a receipt.
///
/// A resolved receipt names the repo, vault and binding hash. An unresolved one
/// is explicitly fail-closed: `vault`/`repo`/`hash` are null and no vault name
/// is fabricated. A malformed stored binding is an error rather than a report
/// that could be read as a successful resolution.
pub fn run(args: &Args) -> Result<Value> {
    for binding in &args.bindings {
        if !binding.is_well_formed() {
            return Err(Error::new(format!(
                "malformed binding for repo {:?}: repo and vault must be non-empty",
                binding.repo
            )));
        }
    }

    let cwd = normalize(&args.cwd);
    let (found, depth) = resolve_with_depth(&args.bindings, &cwd);
    let resolved = found.is_some();
    let (repo, vault, hash) = match &found {
        Some(binding) => (
            Value::Str(normalize(&binding.repo)),
            Value::Str(binding.vault.clone()),
            Value::Str(binding.hash.clone()),
        ),
        None => (Value::Null, Value::Null, Value::Null),
    };
    let source = if resolved { "binding" } else { "none" };

    Ok(Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("cwd".to_owned(), Value::Str(cwd)),
        ("resolved".to_owned(), Value::Bool(resolved)),
        ("source".to_owned(), Value::Str(source.to_owned())),
        ("repo".to_owned(), repo),
        ("vault".to_owned(), vault),
        ("hash".to_owned(), hash),
        ("ancestors_walked".to_owned(), Value::Num(depth)),
        ("fail_closed".to_owned(), Value::Bool(!resolved)),
    ]))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Str(s) => write_json_string(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
