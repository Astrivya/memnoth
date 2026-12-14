//! Wave-6 F70 — air-gapped team vaults: zero outbound attempts.
//!
//! A team vault that runs air-gapped may not attempt a single outbound
//! network connection: no sync endpoint, no telemetry, no provider call,
//! no name looked up from the vault process. [`audit`] is the pure judge
//! over a recorded list of [`Attempt`]s: any attempt whose destination
//! is an outbound network address — or that is unnamed, so its locality
//! cannot be proved — is a violation, and the receipt names that
//! destination verbatim so the breach can be found and fixed.
//!
//! Locality is read from the destination string itself, with no DNS
//! lookup and no filesystem access. Loopback (`localhost`,
//! `*.localhost`, `127.0.0.0/8`, `::1`) is local. So are file paths,
//! local schemes (`file:`, `sqlite:`, `memory:`, `unix:`, `pipe:`),
//! Windows drive and device paths, and bare file names carrying a known
//! file extension. Everything else that names a host — a non-loopback
//! URL host, a network scheme, a `host:port` pair, an IP literal, a
//! dotted hostname, a UNC share, or a bare word read as a host name —
//! is outbound. Private and link-local addresses are outbound too: an
//! air gap is about leaving the machine, not about leaving the internet.
//! An attempt whose `kind` names a network transport is a violation
//! unless its destination is positively local in shape (a loopback
//! host, a local scheme or a path); a local-sounding `kind` never
//! overrides a destination that is clearly a network address.
//!
//! [`complete`] is the pilot gate over destination strings alone: it
//! holds only when the pilot observed at least one destination and
//! every one of them is local. An empty pilot has observed nothing, so
//! it fails closed — zero violations in zero attempts is the absence
//! of evidence, not proof of an air gap, and [`audit`] says so in its
//! receipt instead of reporting a clean vault.
//!
//! This module is deliberately std-only so it can be compiled and tested
//! on its own; the crate wires it in with `mod airgapped_vault;` in
//! `lib.rs`.

use std::fmt::Write as _;
use std::net::IpAddr;

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-airgapped-vault/1";

/// Schemes that name storage inside this machine, never a network host.
const LOCAL_SCHEMES: [&str; 6] = ["file", "sqlite", "sqlite3", "memory", "unix", "pipe"];

/// Schemes that name a network transport.
const NETWORK_SCHEMES: [&str; 24] = [
    "http",
    "https",
    "ws",
    "wss",
    "tcp",
    "udp",
    "dns",
    "ftp",
    "ftps",
    "sftp",
    "ssh",
    "smtp",
    "imap",
    "pop3",
    "ldap",
    "ldaps",
    "mqtt",
    "amqp",
    "redis",
    "rediss",
    "postgres",
    "postgresql",
    "mysql",
    "mongodb",
];

/// Attempt kinds that name a network transport rather than local work.
const NETWORK_KINDS: [&str; 16] = [
    "network", "remote", "outbound", "internet", "wan", "lan", "cloud", "sync", "http", "https",
    "tcp", "udp", "dns", "smb", "nfs", "mqtt",
];

/// Final labels that read as a file name, not a hostname.
const FILE_EXTENSIONS: [&str; 20] = [
    "db", "sqlite", "sqlite3", "wal", "shm", "log", "txt", "json", "toml", "yaml", "yml", "md",
    "sock", "socket", "pem", "crt", "cer", "key", "lock", "dat",
];

/// One recorded attempt by the vault: where it tried to go, and what
/// kind of attempt it was. Both are reported verbatim in receipts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attempt {
    /// The destination as recorded. Named verbatim in any violation.
    pub dest: String,
    /// The attempt kind as recorded, e.g. `file`, `local` or `https`.
    pub kind: String,
}

impl Attempt {
    /// An attempt recorded as going to `dest` with kind `kind`.
    pub fn new(dest: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            dest: dest.into(),
            kind: kind.into(),
        }
    }
}

/// Whether `host` names loopback literally: `localhost`, a
/// `*.localhost` name, or a loopback IP literal (brackets optional).
fn is_loopback_host(host: &str) -> bool {
    let bare = host.trim().trim_start_matches('[').trim_end_matches(']');
    bare.eq_ignore_ascii_case("localhost")
        || bare.to_ascii_lowercase().ends_with(".localhost")
        || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The host part of a `host` or `host:port` token.
fn strip_port(token: &str) -> &str {
    if token.starts_with('[') {
        return match token.find(']') {
            Some(end) => &token[..=end],
            None => token,
        };
    }
    match token.split_once(':') {
        Some((host, _)) => host,
        None => token,
    }
}

/// The host named by the authority after a `scheme://` prefix.
fn host_of_authority(rest: &str) -> &str {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hostport = match authority.rsplit_once('@') {
        Some((_, hostport)) => hostport,
        None => authority,
    };
    strip_port(hostport)
}

/// Whether `dest` is a Windows drive path such as `C:\data` or `D:/data`.
fn is_windows_drive(dest: &str) -> bool {
    let bytes = dest.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// Whether an opaque `scheme:` prefix names a scheme at all: a letter
/// followed by letters, digits, `+`, `-` or `.`.
fn scheme_prefix(dest: &str) -> Option<&str> {
    let (prefix, _) = dest.split_once(':')?;
    let valid = !prefix.is_empty()
        && prefix.as_bytes()[0].is_ascii_alphabetic()
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.');
    valid.then_some(prefix)
}

/// Whether a destination string names somewhere off this machine.
///
/// Purely syntactic: no DNS, no filesystem. A blank destination is not
/// outbound by this measure — [`audit`] flags it separately, because an
/// unnamed destination cannot prove it is local. A bare word with no
/// path separator is read as a host name (a LAN or search-domain name),
/// not assumed to be a file; name files with a path or an extension.
pub fn is_outbound_dest(dest: &str) -> bool {
    let dest = dest.trim();
    if dest.is_empty() {
        return false;
    }
    let lower = dest.to_ascii_lowercase();

    // Windows device and extended paths stay on this machine; any other
    // `\\server\share` form is a UNC network share.
    if lower.starts_with(r"\\.\") || lower.starts_with(r"\\?\") {
        return false;
    }
    if dest.starts_with(r"\\") {
        return true;
    }
    if is_windows_drive(dest) {
        return false;
    }
    // A `//server/share` path names a network share host.
    if dest.starts_with("//") {
        return true;
    }

    if let Some((scheme, rest)) = dest.split_once("://") {
        let host = host_of_authority(rest);
        if LOCAL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) {
            return !(host.is_empty() || is_loopback_host(host));
        }
        if host.is_empty() {
            // A network URL with no host cannot prove it stays local.
            return true;
        }
        return !is_loopback_host(host);
    }

    // A local scheme without `//`, e.g. `sqlite:`, `memory:`, `file:`.
    if let Some(scheme) = scheme_prefix(dest)
        && LOCAL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str())
    {
        return false;
    }

    // A bare IP literal, v4 or v6.
    if let Ok(ip) = dest.parse::<IpAddr>() {
        return !ip.is_loopback();
    }

    // A bracketed host, with an optional port or path after it.
    if dest.starts_with('[') {
        return match dest.find(']') {
            Some(end) => !is_loopback_host(&dest[1..end]),
            None => true,
        };
    }

    // An opaque scheme. A numeric remainder is a `host:port` pair, not a
    // scheme, and falls through to the host reading below.
    if let Some(scheme) = scheme_prefix(dest) {
        let (_, rest) = dest.split_once(':').unwrap_or((scheme, ""));
        let is_host_port = !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
        if !is_host_port {
            if NETWORK_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str()) {
                let token = rest.split(['/', '\\']).next().unwrap_or(rest);
                return !is_loopback_host(strip_port(token));
            }
            // An unrecognised scheme fails closed for an air gap.
            return true;
        }
    }

    // Absolute and relative paths stay local.
    if dest.starts_with('/') || dest.starts_with('.') || dest.starts_with('~') {
        return false;
    }

    // Judge the first path segment as a possible host name.
    let first = dest.split(['/', '\\']).next().unwrap_or("");
    let host = strip_port(first);
    if host.is_empty() {
        return false;
    }
    if host.parse::<IpAddr>().is_ok() {
        return !is_loopback_host(host);
    }
    if is_loopback_host(host) {
        return false;
    }
    if host.contains('.') {
        let extension = host.rsplit('.').next().unwrap_or("");
        if FILE_EXTENSIONS.contains(&extension.to_ascii_lowercase().as_str()) {
            return false;
        }
        return true;
    }
    // A single-label first segment with a path after it is a relative
    // path (`data/vault.db`); a bare word on its own is a host name.
    !(dest.contains('/') || dest.contains('\\'))
}

/// Whether `dest` is positively local in shape: a loopback host, a
/// local scheme, a device or drive path, or a filesystem path. A bare
/// file name such as `vault.db` is not positive proof of locality when
/// the attempt kind claims otherwise.
fn is_explicit_local_dest(dest: &str) -> bool {
    let dest = dest.trim();
    if dest.is_empty() || is_outbound_dest(dest) {
        return false;
    }
    let lower = dest.to_ascii_lowercase();
    if lower.starts_with(r"\\.\") || lower.starts_with(r"\\?\") || is_windows_drive(dest) {
        return true;
    }
    if let Some(scheme) = scheme_prefix(dest)
        && LOCAL_SCHEMES.contains(&scheme.to_ascii_lowercase().as_str())
    {
        return true;
    }
    if dest.starts_with('/') || dest.starts_with('.') || dest.starts_with('~') {
        return true;
    }
    let first = dest.split(['/', '\\']).next().unwrap_or("");
    if is_loopback_host(strip_port(first)) {
        return true;
    }
    if let Some((_, rest)) = dest.split_once("://")
        && is_loopback_host(host_of_authority(rest))
    {
        return true;
    }
    // A relative path whose first segment is no host name.
    dest.contains('/') || dest.contains('\\')
}

/// Why `attempt` violates the air gap, if it does.
fn violation_reason(attempt: &Attempt) -> Option<String> {
    let dest = attempt.dest.trim();
    if dest.is_empty() {
        return Some("unnamed destination cannot prove it is local".to_string());
    }
    let kind = attempt.kind.trim().to_ascii_lowercase();
    if NETWORK_KINDS.contains(&kind.as_str()) && !is_explicit_local_dest(dest) {
        return Some(format!(
            "attempt kind '{}' is a network transport",
            attempt.kind.trim()
        ));
    }
    if is_outbound_dest(dest) {
        return Some("destination is an outbound network address".to_string());
    }
    None
}

/// Audit recorded `attempts` against the air gap.
///
/// Every violation names its destination verbatim in the `violations`
/// rows. `clean` and `complete` hold only when at least one attempt was
/// observed and none violated: an empty attempt list reports
/// `evidence: false` and a note saying the air gap is unproved, never a
/// clean vault.
pub fn audit(attempts: &[Attempt]) -> Value {
    let mut rows: Vec<Value> = Vec::with_capacity(attempts.len());
    let mut violations: Vec<Value> = Vec::new();
    for attempt in attempts {
        let reason = violation_reason(attempt);
        rows.push(Value::Obj(vec![
            ("dest".to_owned(), Value::Str(attempt.dest.clone())),
            ("kind".to_owned(), Value::Str(attempt.kind.clone())),
            ("outbound".to_owned(), Value::Bool(reason.is_some())),
            (
                "reason".to_owned(),
                match &reason {
                    Some(text) => Value::Str(text.clone()),
                    None => Value::Null,
                },
            ),
        ]));
        if let Some(text) = reason {
            violations.push(Value::Obj(vec![
                ("dest".to_owned(), Value::Str(attempt.dest.clone())),
                ("kind".to_owned(), Value::Str(attempt.kind.clone())),
                ("reason".to_owned(), Value::Str(text)),
            ]));
        }
    }

    let clean = !attempts.is_empty() && violations.is_empty();
    let note = if attempts.is_empty() {
        "no attempts observed; air-gap unproved"
    } else if clean {
        "zero outbound attempts observed"
    } else {
        "outbound attempts present; air-gap violated"
    };

    Value::Obj(vec![
        ("schema".to_owned(), Value::Str(SCHEMA.to_owned())),
        ("attempts".to_owned(), Value::Num(attempts.len() as u64)),
        (
            "outbound_count".to_owned(),
            Value::Num(violations.len() as u64),
        ),
        ("violations".to_owned(), Value::Arr(violations)),
        ("rows".to_owned(), Value::Arr(rows)),
        ("evidence".to_owned(), Value::Bool(!attempts.is_empty())),
        ("clean".to_owned(), Value::Bool(clean)),
        ("complete".to_owned(), Value::Bool(clean)),
        ("note".to_owned(), Value::Str(note.to_owned())),
    ])
}

/// Whether a pilot run stayed air-gapped, judged on destination
/// strings alone: the pilot must have observed at least one
/// destination, every observed destination must be named, and none of
/// them may be outbound. An empty pilot fails closed.
pub fn complete(pilot: &[String]) -> bool {
    !pilot.is_empty()
        && pilot
            .iter()
            .all(|dest| !dest.trim().is_empty() && !is_outbound_dest(dest))
}

/// Error returned when a call cannot be shaped into an audit.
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

/// Audit the attempts described by one JSON-shaped call.
///
/// Input is an object holding exactly one observed list:
///
/// - `attempts`: an array of `{dest, kind}` objects (`kind` optional),
///   or plain destination strings, or
/// - `pilot`: an array of destination strings.
///
/// An empty array is honest evidence of nothing and audits as
/// unproved. A missing list, both lists at once, or a malformed entry
/// is an error rather than a fabricated clean receipt.
pub fn run(input: &Value) -> Result<Value> {
    let fields = match input {
        Value::Obj(fields) => fields,
        _ => {
            return Err(Error::new("an air-gapped-vault call needs a JSON object"));
        }
    };
    let attempts_field = field(fields, "attempts");
    let pilot_field = field(fields, "pilot");
    if attempts_field.is_some() && pilot_field.is_some() {
        return Err(Error::new(
            "`attempts` and `pilot` are mutually exclusive; pass one observed list",
        ));
    }
    let attempts = match (attempts_field, pilot_field) {
        (Some(value), None) => parse_attempts(value)?,
        (None, Some(value)) => parse_pilot(value)?,
        (Some(_), Some(_)) => {
            return Err(Error::new(
                "`attempts` and `pilot` are mutually exclusive; pass one observed list",
            ));
        }
        (None, None) => {
            return Err(Error::new(
                "missing 'attempts' array; an audit needs the observed attempts",
            ));
        }
    };
    Ok(audit(&attempts))
}

fn field<'a>(fields: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    fields
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value)
}

/// Read the `attempts` array: objects with a `dest` string and an
/// optional `kind` string, or plain destination strings.
fn parse_attempts(value: &Value) -> Result<Vec<Attempt>> {
    let entries = match value {
        Value::Arr(entries) => entries,
        _ => return Err(Error::new("`attempts` must be an array")),
    };
    let mut attempts = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            Value::Str(dest) => attempts.push(Attempt::new(dest.clone(), "")),
            Value::Obj(fields) => {
                let dest = match field(fields, "dest") {
                    Some(Value::Str(dest)) => dest.clone(),
                    _ => {
                        return Err(Error::new("an attempt entry needs a `dest` string"));
                    }
                };
                let kind = match field(fields, "kind") {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::Str(kind)) => kind.clone(),
                    Some(_) => {
                        return Err(Error::new("an attempt `kind` must be a string"));
                    }
                };
                attempts.push(Attempt { dest, kind });
            }
            _ => {
                return Err(Error::new(
                    "`attempts` entries must be objects or destination strings",
                ));
            }
        }
    }
    Ok(attempts)
}

/// Read the `pilot` array: destination strings with no recorded kind.
fn parse_pilot(value: &Value) -> Result<Vec<Attempt>> {
    let entries = match value {
        Value::Arr(entries) => entries,
        _ => return Err(Error::new("`pilot` must be an array")),
    };
    let mut attempts = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            Value::Str(dest) => attempts.push(Attempt::new(dest.clone(), "")),
            _ => {
                return Err(Error::new("`pilot` entries must be destination strings"));
            }
        }
    }
    Ok(attempts)
}

/// A small JSON-shaped value so an audit receipt can be rendered without
/// a dependency on a JSON crate. Maps to `serde_json::Value` at the
/// crate edge.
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
