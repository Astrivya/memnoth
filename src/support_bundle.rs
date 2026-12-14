//! Wave-6 MC-58 — sync support bundle core (`mn-mcp-diagnostics/1`).
//!
//! A bundle is the small, shareable diagnostic a person attaches to a sync
//! report: which probe steps ran and whether each passed ([`bundle`] `steps`),
//! the last few lines of log output, and the *names* of the environment
//! variables that were set. It is shaped to be safe to paste into a bug
//! report, so three rules hold without exception:
//!
//! * **The tail is capped.** [`bundle`] keeps at most the last
//!   [`MAX_TAIL_LINES`] (20) lines of the supplied tail — earlier lines are
//!   dropped before anything else happens, so a long log cannot bloat the
//!   bundle or smuggle old content past the cap.
//! * **Secret shapes are redacted, values never echoed.** Each kept line is
//!   scrubbed by shape (see [`redact`]): an authorization scheme value
//!   (`Bearer …` / `Basic …`), the `key=value` / `key: value` form under a
//!   sensitive key, a prefixed token shape, a JWT-shaped value, or a PEM
//!   block is replaced with [`REDACTED`]. The matched value appears neither
//!   in the bundle nor in any error `run` produces.
//! * **Environment variables are listed by name only.** [`bundle`] receives
//!   names and copies only the name part; [`run`] accepts an `env` object or
//!   `NAME=value` entries and emits the names, discarding every value.
//!
//! The module is pure over its arguments: no files, network, clock or model.
//! It is deliberately self-contained (only `anyhow` and `serde_json`) so it
//! can be included straight from a test with `#[path]`, before it is wired
//! into `lib.rs`.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag written into every bundle this module emits.
pub const SCHEMA: &str = "mn-mcp-diagnostics/1";

/// Maximum number of tail lines a bundle keeps: the last this many.
pub const MAX_TAIL_LINES: usize = 20;

/// The fixed replacement for every secret-shaped value.
pub const REDACTED: &str = "[REDACTED]";

/// Minimum characters after a known token prefix for the run to count as a
/// prefixed-token shape.
const MIN_PREFIXED_TAIL: usize = 8;

/// Minimum upper-case alphanumerics after the `AKIA` prefix.
const ACCESS_KEY_TAIL_LEN: usize = 16;

/// Build a support bundle from probe `steps`, a log `tail`, and env `env_keys`.
///
/// `steps` are `(name, ok)` pairs, emitted in input order as
/// `{"name": …, "ok": …}` objects. Only the last [`MAX_TAIL_LINES`] lines of
/// `tail` are kept, each redacted by [`redact`]. `env_keys` are listed by
/// name only: anything after an `=` (or whitespace, or a `:`) in an entry is
/// treated as a value and dropped, duplicates collapse to their first
/// occurrence, and blank entries are skipped.
#[must_use]
pub fn bundle(steps: &[(&str, bool)], tail: &[String], env_keys: &[String]) -> Value {
    let start = tail.len().saturating_sub(MAX_TAIL_LINES);
    let mut in_pem = false;
    let kept: Vec<String> = tail[start..]
        .iter()
        .map(|line| redact_line(line, &mut in_pem))
        .collect();
    json!({
        "schema": SCHEMA,
        "steps": steps
            .iter()
            .map(|(name, ok)| json!({ "name": *name, "ok": *ok }))
            .collect::<Vec<_>>(),
        "tail": kept,
        "env_keys": env_names(env_keys.iter().map(String::as_str)),
    })
}

/// Redact every secret-shaped value in `text`, line by line.
///
/// Recognised shapes, matched at token boundaries: a PEM block (each of its
/// lines, from the `-----BEGIN …-----` line through the `-----END …-----`
/// line, becomes [`REDACTED`]; an unterminated block is redacted to the end
/// of the text, fail-safe); a `Bearer`/`Basic` scheme value, where the
/// scheme word is kept and only the value is replaced; a value assigned
/// under a sensitive key (`token=…`, `api_key: …`, `"password": "…"`, …),
/// where the key and separator are kept; and prefixed/JWT token shapes
/// (`ghp_…`, `sk-…`, `AKIA…`, `eyJ…` with two separators). The scheme
/// position is treated as a credential position, so the word after a scheme
/// name is always replaced — over-redacting ordinary prose there is the
/// fail-safe direction for a shareable bundle. Anything else is returned
/// unchanged, and a trailing newline is preserved.
#[must_use]
pub fn redact(text: &str) -> String {
    let mut in_pem = false;
    let mut out = text
        .lines()
        .map(|line| redact_line(line, &mut in_pem))
        .collect::<Vec<_>>()
        .join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// CLI-shaped entry point: build a bundle from a JSON call and return it.
///
/// Accepted shape: `{"steps": …, "tail": …, "env_keys": …}` or, instead of
/// `env_keys`, `"env": …`.
///
/// * `steps` — an array of `{"name": …, "ok": …}` objects (`"step"` for the
///   name and `"passed"`/`"success"` for the flag are also accepted) or
///   `[name, ok]` pairs.
/// * `tail` — an array of strings, or one string split into lines. Missing
///   means empty.
/// * `env_keys` — an array of names; a `NAME=value` entry contributes only
///   `NAME`. `env` — an object whose *keys* are the names (values are
///   discarded unread) or an array like `env_keys`. Object keys are emitted
///   sorted so the bundle is deterministic.
///
/// # Errors
///
/// Returns an error naming the offending field and index only — submitted
/// values are never echoed — when the call is not an object, a step entry is
/// malformed, or a `tail`/`env_keys` entry is not a string.
pub fn run(args: &Value) -> Result<Value> {
    let Some(obj) = args.as_object() else {
        bail!("a support-bundle call needs an object with `steps`, `tail` and `env_keys`");
    };
    let owned_steps = parse_steps(obj.get("steps"))?;
    let step_refs: Vec<(&str, bool)> = owned_steps
        .iter()
        .map(|(name, ok)| (name.as_str(), *ok))
        .collect();
    let tail = parse_tail(obj.get("tail"))?;
    let env_keys = parse_env_names(obj)?;
    Ok(bundle(&step_refs, &tail, &env_keys))
}

/// Redact one line, carrying PEM-block state across lines in `in_pem`.
fn redact_line(line: &str, in_pem: &mut bool) -> String {
    if *in_pem {
        if line.contains("-----END") {
            *in_pem = false;
        }
        return REDACTED.to_string();
    }
    if let Some(begin) = line.find("-----BEGIN") {
        if !line[begin..].contains("-----END") {
            *in_pem = true;
        }
        return REDACTED.to_string();
    }
    scan_line(line)
}

/// Scan one non-PEM line, replacing each secret-shaped span with
/// [`REDACTED`] and copying everything else through unchanged.
fn scan_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if is_boundary(text, i) {
            if let Some((scheme_len, token_end)) = scheme_secret_end(text, i) {
                out.push_str(&text[i..i + scheme_len]);
                out.push(' ');
                out.push_str(REDACTED);
                i = token_end;
                continue;
            }
            if let Some(assignment) = assignment_at(text, i) {
                out.push_str(&text[i..assignment.emit_up_to]);
                out.push_str(&assignment.replacement);
                i = assignment.next;
                continue;
            }
            if let Some(end) = prefixed_token_end(&text[i..]) {
                out.push_str(REDACTED);
                i += end;
                continue;
            }
        }
        let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// A redacted `key = value` span: emit the input up to `emit_up_to`, then
/// `replacement`, then resume scanning at `next`.
struct Assignment {
    emit_up_to: usize,
    next: usize,
    replacement: String,
}

/// If a sensitive-key assignment starts at `start`, describe its redaction.
///
/// The key must be an identifier at a token boundary whose name names a
/// credential (see [`is_sensitive_key`]), followed by optional spaces, an
/// optional closing quote, optional spaces, and `=` or `:`. The value —
/// quoted or running to the next delimiter — is replaced in full; when the
/// value is itself a scheme value (`Authorization: Bearer …`) the scheme
/// word inside the value is kept and only its token is replaced.
fn assignment_at(text: &str, start: usize) -> Option<Assignment> {
    let bytes = text.as_bytes();
    let first = bytes[start];
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let mut key_end = start;
    while key_end < text.len()
        && (bytes[key_end].is_ascii_alphanumeric() || matches!(bytes[key_end], b'_' | b'-'))
    {
        key_end += 1;
    }
    if !is_sensitive_key(&text[start..key_end]) {
        return None;
    }
    let mut pos = key_end;
    if matches!(bytes.get(pos), Some(b'"' | b'\'')) {
        pos += 1;
    }
    pos += text[pos..].len() - text[pos..].trim_start_matches([' ', '\t']).len();
    if !matches!(bytes.get(pos), Some(b'=') | Some(b':')) {
        return None;
    }
    pos += 1;
    pos += text[pos..].len() - text[pos..].trim_start_matches([' ', '\t']).len();
    if pos >= text.len() {
        return None;
    }
    let (emit_up_to, value_start) = match bytes[pos] {
        b'"' | b'\'' => (pos + 1, pos + 1),
        _ => (pos, pos),
    };
    if let Some((scheme_len, token_end)) = scheme_secret_end(text, value_start) {
        let scheme = &text[value_start..value_start + scheme_len];
        return Some(Assignment {
            emit_up_to,
            next: token_end,
            replacement: format!("{scheme} {REDACTED}"),
        });
    }
    let value_end = value_run_end(text, value_start, bytes[pos]);
    if value_end == value_start {
        return None;
    }
    Some(Assignment {
        emit_up_to,
        next: value_end,
        replacement: REDACTED.to_string(),
    })
}

/// End offset of an assignment value starting at `start`: for a quoted value
/// (`quote` is `"` or `'`), the closing quote or the next delimiter; for an
/// unquoted value, the next delimiter (whitespace or `,;&]}` or `)`), with
/// trailing sentence periods left outside the value.
fn value_run_end(text: &str, start: usize, quote: u8) -> usize {
    let quoted = matches!(quote, b'"' | b'\'');
    let mut end = start;
    for (offset, ch) in text[start..].char_indices() {
        if ch.is_whitespace() || matches!(ch, ',' | ';' | '&' | ']' | '}' | ')') {
            break;
        }
        if quoted && ch as u32 == u32::from(quote) {
            break;
        }
        if !quoted && matches!(ch, '"' | '\'') {
            break;
        }
        end = start + offset + ch.len_utf8();
    }
    while end > start && text[..end].ends_with('.') {
        end -= 1;
    }
    end
}

/// Whether an identifier names a credential: a whole `_`/`-` segment is one
/// of the credential words, or the key contains a known compound shape. A
/// segment match keeps `author` (no `auth` segment) and `monkey` (no `key`
/// segment) out.
fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    const COMPOUNDS: [&str; 6] = [
        "api_key",
        "api-key",
        "apikey",
        "access_token",
        "refresh_token",
        "private_key",
    ];
    if COMPOUNDS.iter().any(|part| lower.contains(part)) {
        return true;
    }
    lower.split(['_', '-']).any(|segment| {
        matches!(
            segment,
            "token"
                | "secret"
                | "password"
                | "passwd"
                | "pwd"
                | "auth"
                | "authorization"
                | "credential"
                | "credentials"
                | "key"
        )
    })
}

/// If a `Bearer`/`Basic` scheme value starts at `start`, return the scheme
/// length and the byte offset just past the value. Any non-empty token run
/// after the scheme counts: in a diagnostics tail, a word in credential
/// position is treated as a credential, fail-safe.
fn scheme_secret_end(text: &str, start: usize) -> Option<(usize, usize)> {
    if !is_boundary(text, start) {
        return None;
    }
    let rest = &text[start..];
    let scheme_len = if rest
        .get(..6)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
    {
        6
    } else if rest
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("basic"))
    {
        5
    } else {
        return None;
    };
    let after = &rest[scheme_len..];
    let ws_len = after.len() - after.trim_start_matches([' ', '\t']).len();
    if ws_len == 0 {
        return None;
    }
    let token_start = scheme_len + ws_len;
    let run = token_run_len(&rest[token_start..]);
    let mut end = token_start + run;
    while end > token_start && matches!(rest[..end].chars().last(), Some('.' | ',' | ';' | ':')) {
        end -= 1;
    }
    if end == token_start {
        return None;
    }
    Some((scheme_len, start + end))
}

/// End offset (relative to `rest`) of a prefixed token or JWT-shaped value
/// starting at `rest`, if the tail after the prefix is long enough to be
/// token-shaped.
fn prefixed_token_end(rest: &str) -> Option<usize> {
    if let Some(end) = jwt_end(rest) {
        return Some(end);
    }
    if let Some(end) = access_key_end(rest) {
        return Some(end);
    }
    const PREFIXES: [(&str, usize); 14] = [
        ("ghp_", MIN_PREFIXED_TAIL),
        ("gho_", MIN_PREFIXED_TAIL),
        ("ghu_", MIN_PREFIXED_TAIL),
        ("ghs_", MIN_PREFIXED_TAIL),
        ("ghr_", MIN_PREFIXED_TAIL),
        ("github_pat_", MIN_PREFIXED_TAIL),
        ("glpat-", MIN_PREFIXED_TAIL),
        ("sk-", MIN_PREFIXED_TAIL),
        ("sk_", MIN_PREFIXED_TAIL),
        ("xoxb-", MIN_PREFIXED_TAIL),
        ("xoxp-", MIN_PREFIXED_TAIL),
        ("xoxa-", MIN_PREFIXED_TAIL),
        ("xoxr-", MIN_PREFIXED_TAIL),
        ("xoxs-", MIN_PREFIXED_TAIL),
    ];
    for (prefix, min_tail) in PREFIXES {
        if let Some(tail) = rest.strip_prefix(prefix) {
            let run = tail
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                .count();
            if run >= min_tail {
                return Some(prefix.len() + run);
            }
        }
    }
    None
}

/// End offset of a JWT-shaped value (`eyJ…` with at least two `.`
/// separators) starting at `rest`, if it is long enough to be token-shaped.
fn jwt_end(rest: &str) -> Option<usize> {
    if !rest.starts_with("eyJ") {
        return None;
    }
    let run = token_run_len(rest);
    let token = &rest[..run];
    if run < 10 || token.matches('.').count() < 2 {
        return None;
    }
    let mut end = run;
    while end > 0 && rest[..end].ends_with('.') {
        end -= 1;
    }
    (end > 0).then_some(end)
}

/// End offset of an `AKIA`-prefixed access key starting at `rest`, if at
/// least sixteen upper-case alphanumerics follow the prefix.
fn access_key_end(rest: &str) -> Option<usize> {
    let tail = rest.strip_prefix("AKIA")?;
    let run = tail
        .bytes()
        .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        .count();
    if run < ACCESS_KEY_TAIL_LEN {
        return None;
    }
    Some("AKIA".len() + run)
}

/// Length of the token-shaped run at the start of `text`: ASCII
/// alphanumerics plus the punctuation that bearer and encoded values use.
fn token_run_len(text: &str) -> usize {
    text.bytes()
        .take_while(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'~' | b'+' | b'/' | b'=')
        })
        .count()
}

/// Whether `i` sits at a token boundary: the start of the text, or a
/// preceding character that cannot be part of the token being matched.
fn is_boundary(text: &str, i: usize) -> bool {
    match text[..i].chars().last() {
        None => true,
        Some(c) => !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-')),
    }
}

/// The name part of one env entry: everything before the first `=`, `:`, or
/// whitespace, stripped of surrounding quotes. Anything after those is a
/// value and is dropped here, at the only place values could enter.
fn env_name(raw: &str) -> Option<String> {
    let head = raw.split(['=', ':']).next().unwrap_or("");
    let head = head.split_whitespace().next().unwrap_or("");
    let name = head.trim().trim_matches(['"', '\'']);
    (!name.is_empty()).then(|| name.to_string())
}

/// Env names from raw entries, in first-seen order with duplicates and
/// blanks removed.
fn env_names<'a>(entries: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for entry in entries {
        if let Some(name) = env_name(entry)
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    names
}

/// Parse the `steps` field: `{"name": …, "ok": …}` objects or `[name, ok]`
/// pairs. Errors name the index only.
fn parse_steps(field: Option<&Value>) -> Result<Vec<(String, bool)>> {
    let Some(Value::Array(entries)) = field else {
        if field.is_some() {
            bail!("`steps` must be an array");
        }
        return Ok(Vec::new());
    };
    let mut steps = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        if let Some(pair) = entry.as_array() {
            let (Some(name), Some(ok)) = (
                pair.first().and_then(Value::as_str),
                pair.get(1).and_then(Value::as_bool),
            ) else {
                bail!("steps[{index}] must be a [name, ok] pair");
            };
            if pair.len() != 2 {
                bail!("steps[{index}] must be a [name, ok] pair");
            }
            steps.push((name.to_string(), ok));
            continue;
        }
        let Some(object) = entry.as_object() else {
            bail!("steps[{index}] must be an object or a [name, ok] pair");
        };
        let name = object
            .get("name")
            .or_else(|| object.get("step"))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("steps[{index}] needs a `name` string"))?;
        let ok = object
            .get("ok")
            .or_else(|| object.get("passed"))
            .or_else(|| object.get("success"))
            .and_then(Value::as_bool)
            .ok_or_else(|| anyhow::anyhow!("steps[{index}] needs an `ok` boolean"))?;
        steps.push((name.to_string(), ok));
    }
    Ok(steps)
}

/// Parse the `tail` field: an array of strings, or one string split into
/// lines. Errors name the index only.
fn parse_tail(field: Option<&Value>) -> Result<Vec<String>> {
    match field {
        None => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(text.lines().map(str::to_string).collect()),
        Some(Value::Array(lines)) => {
            let mut tail = Vec::with_capacity(lines.len());
            for (index, line) in lines.iter().enumerate() {
                let Some(line) = line.as_str() else {
                    bail!("tail[{index}] must be a string");
                };
                tail.push(line.to_string());
            }
            Ok(tail)
        }
        Some(_) => bail!("`tail` must be an array of strings"),
    }
}

/// Parse env names from `env_keys` (preferred) or `env`. An `env` object's
/// values are never read; its keys are emitted sorted.
fn parse_env_names(obj: &serde_json::Map<String, Value>) -> Result<Vec<String>> {
    if let Some(field) = obj.get("env_keys") {
        let Some(entries) = field.as_array() else {
            bail!("`env_keys` must be an array of strings");
        };
        let mut raw: Vec<String> = Vec::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            let Some(entry) = entry.as_str() else {
                bail!("env_keys[{index}] must be a string");
            };
            raw.push(entry.to_string());
        }
        return Ok(env_names(raw.iter().map(String::as_str)));
    }
    match obj.get("env") {
        None => Ok(Vec::new()),
        Some(Value::Object(map)) => {
            let mut names: Vec<String> = map.keys().cloned().collect();
            names.sort();
            Ok(env_names(names.iter().map(String::as_str)))
        }
        Some(Value::Array(entries)) => {
            let mut raw: Vec<String> = Vec::with_capacity(entries.len());
            for (index, entry) in entries.iter().enumerate() {
                let Some(entry) = entry.as_str() else {
                    bail!("env[{index}] must be a string");
                };
                raw.push(entry.to_string());
            }
            Ok(env_names(raw.iter().map(String::as_str)))
        }
        Some(_) => bail!("`env` must be an object or an array"),
    }
}
