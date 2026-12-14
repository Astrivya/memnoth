//! Wave-6 HA-46 — shadow checkpoint over files: snapshot and byte-exact restore.
//!
//! A checkpoint here covers files, not just JSONL. The session checkpoint
//! copies one session's JSONL transcript; this core snapshots every file
//! the caller supplies, as a path-to-bytes map, and restores that exact
//! map. A JSONL file gets no special treatment: it is restored byte for
//! byte only if the caller included it among the files, exactly like a
//! binary file, a source file, or any other entry.
//!
//! This module is deliberately std-only and filesystem-free: a
//! `BTreeMap<String, Vec<u8>>` stands in for files, a key stands in for a
//! path, and the value is the file's raw bytes. [`snapshot`] deep-copies
//! that map into a [`Checkpoint`]; [`restore`] makes the live map
//! byte-identical to the checkpoint — files changed since the snapshot
//! are rewritten, files deleted since the snapshot are brought back, and
//! files added since the snapshot are removed. It returns how many paths
//! changed: one per added, removed, missing, or byte-different file, and
//! zero for a file already identical.
//!
//! Both directions deep-copy. Mutating the source after [`snapshot`]
//! cannot move the checkpoint, and mutating the live map after
//! [`restore`] cannot move it either.
//!
//! # Wiring status
//!
//! This module is deliberately not yet backed by a real directory. The
//! adoption step is to read a directory's files into the map, snapshot
//! it, and on restore write the checkpoint's map back (deleting paths
//! that were added since). The crate wires the module in with
//! `pub mod shadow_git;` in `lib.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Receipt schema emitted by [`run`].
pub const SCHEMA: &str = "mn-shadow-git/1";

/// A deep-copied snapshot of a set of files.
///
/// Covers files, not just JSONL: every entry supplied at snapshot time is
/// kept verbatim, binary bytes included.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkpoint {
    /// File paths mapped to their raw bytes at snapshot time.
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Checkpoint {
    /// Snapshot `files` into a new checkpoint, deep-copying every entry.
    ///
    /// Later mutation of `files` (or of any byte vector inside it) does
    /// not affect the checkpoint.
    pub fn snapshot(files: &BTreeMap<String, Vec<u8>>) -> Checkpoint {
        Checkpoint {
            files: files.clone(),
        }
    }

    /// Restore `live` to this checkpoint, byte for byte.
    ///
    /// After the call `live` equals the checkpoint's files: changed
    /// files hold their snapshot bytes again, deleted files are back,
    /// and added files are gone. Returns the number of paths that
    /// changed (added, removed, missing, or byte-different).
    pub fn restore(&self, live: &mut BTreeMap<String, Vec<u8>>) -> usize {
        let mut changed = 0usize;
        for (path, bytes) in &self.files {
            if live.get(path) != Some(bytes) {
                changed += 1;
            }
        }
        for path in live.keys() {
            if !self.files.contains_key(path) {
                changed += 1;
            }
        }
        *live = self.files.clone();
        changed
    }
}

/// Snapshot `files` into a checkpoint, deep-copying every entry.
pub fn snapshot(files: &BTreeMap<String, Vec<u8>>) -> Checkpoint {
    Checkpoint::snapshot(files)
}

/// Restore `live` from `cp`, byte for byte, returning the changed count.
///
/// See [`Checkpoint::restore`] for the exact semantics.
pub fn restore(cp: &Checkpoint, live: &mut BTreeMap<String, Vec<u8>>) -> usize {
    cp.restore(live)
}

/// Error returned when a call cannot be shaped into a snapshot or restore.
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

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, v)| v),
        _ => None,
    }
}

/// Read a file map from a JSON-shaped object.
///
/// Each value is either a string (its UTF-8 bytes) or an array of byte
/// integers in `0..=255` (raw bytes, for binary files). Anything else is
/// an error naming the path, so a malformed entry can never silently
/// become a file.
fn files_from(value: &Value, what: &str) -> Result<BTreeMap<String, Vec<u8>>> {
    let fields = match value {
        Value::Obj(fields) => fields,
        _ => {
            return Err(Error::new(format!(
                "`{what}` must be an object mapping paths to file bytes"
            )));
        }
    };
    let mut files = BTreeMap::new();
    for (path, entry) in fields {
        let bytes = match entry {
            Value::Str(text) => text.as_bytes().to_vec(),
            Value::Arr(items) => {
                let mut bytes = Vec::with_capacity(items.len());
                for item in items {
                    match item.as_num() {
                        Some(byte) if byte <= 0xff => bytes.push(byte as u8),
                        _ => {
                            return Err(Error::new(format!(
                                "`{what}.{path}` entries must be byte integers in 0..=255"
                            )));
                        }
                    }
                }
                bytes
            }
            _ => {
                return Err(Error::new(format!(
                    "`{what}.{path}` must be a string or an array of byte integers"
                )));
            }
        };
        files.insert(path.clone(), bytes);
    }
    Ok(files)
}

/// Render a file map in canonical form: paths in sorted order (the map
/// is a `BTreeMap`), every file as an array of byte integers, so binary
/// bytes survive the receipt exactly.
fn files_to_value(files: &BTreeMap<String, Vec<u8>>) -> Value {
    Value::Obj(
        files
            .iter()
            .map(|(path, bytes)| {
                (
                    path.clone(),
                    Value::Arr(
                        bytes
                            .iter()
                            .map(|byte| Value::Num(u64::from(*byte)))
                            .collect(),
                    ),
                )
            })
            .collect(),
    )
}

fn total_bytes(files: &BTreeMap<String, Vec<u8>>) -> u64 {
    files
        .values()
        .fold(0u64, |sum, bytes| sum.saturating_add(bytes.len() as u64))
}

fn paths_value(files: &BTreeMap<String, Vec<u8>>) -> Value {
    Value::Arr(files.keys().map(|path| Value::Str(path.clone())).collect())
}

fn receipt(op: &str, changed: usize, files: &BTreeMap<String, Vec<u8>>) -> Value {
    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("op".to_owned(), Value::Str(op.to_owned())),
        ("ok".to_owned(), Value::Bool(true)),
        ("changed".to_owned(), Value::Num(changed as u64)),
        ("file_count".to_owned(), Value::Num(files.len() as u64)),
        ("total_bytes".to_owned(), Value::Num(total_bytes(files))),
        ("paths".to_owned(), paths_value(files)),
        ("files".to_owned(), files_to_value(files)),
    ])
}

/// CLI-shaped entry point: snapshot or restore a file map from JSON.
///
/// Accepted shapes (file bytes are a string for UTF-8 contents or an
/// array of byte integers `0..=255` for raw bytes; receipts always use
/// the canonical array form):
///
/// * `{"op": "snapshot", "files": {...}}` — snapshot `files` and return
///   the checkpoint in `files`, with `changed: 0`.
/// * `{"op": "restore", "checkpoint": {...}, "live": {...}}` — snapshot
///   `checkpoint`, restore it over `live`, and return the restored map
///   in `files` with the number of `changed` paths. `files` is accepted
///   in place of `checkpoint` for the snapshot source.
///
/// `op` defaults to `"restore"` when a `live` field is present and to
/// `"snapshot"` otherwise. A missing map, a non-object call, or a
/// malformed file entry is an error rather than a fabricated receipt.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err(Error::new("a shadow-git call needs a JSON object"));
    }
    let op = match field(args, "op") {
        Some(Value::Str(text)) => text.clone(),
        Some(_) => return Err(Error::new("`op` must be a string")),
        None if field(args, "live").is_some() => "restore".to_owned(),
        None => "snapshot".to_owned(),
    };

    match op.as_str() {
        "snapshot" => {
            let source = field(args, "files").ok_or_else(|| {
                Error::new(
                    "`files` is required to snapshot; a checkpoint covers files, not just JSONL",
                )
            })?;
            let files = files_from(source, "files")?;
            let checkpoint = snapshot(&files);
            Ok(receipt("snapshot", 0, &checkpoint.files))
        }
        "restore" => {
            let source = field(args, "checkpoint")
                .or_else(|| field(args, "files"))
                .ok_or_else(|| {
                    Error::new(
                        "`checkpoint` is required to restore; a checkpoint covers files, not just JSONL",
                    )
                })?;
            let checkpoint_files = files_from(source, "checkpoint")?;
            let live_value =
                field(args, "live").ok_or_else(|| Error::new("`live` is required to restore"))?;
            let mut live = files_from(live_value, "live")?;
            let checkpoint = snapshot(&checkpoint_files);
            let changed = restore(&checkpoint, &mut live);
            Ok(receipt("restore", changed, &live))
        }
        other => Err(Error::new(format!(
            "`op` must be `snapshot` or `restore` (got '{other}')"
        ))),
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a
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
    /// Look up a field by key on an object value.
    pub fn get(&self, key: &str) -> Option<&Value> {
        field(self, key)
    }

    /// Borrow the string of a string value.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// Borrow the boolean of a boolean value.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    /// Borrow the number of a numeric value.
    pub fn as_num(&self) -> Option<u64> {
        match self {
            Value::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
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
