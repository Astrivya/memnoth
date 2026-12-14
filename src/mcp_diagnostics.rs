//! Wave-6 MC-18 mcps logs diagnostics bundle: the last 20 redacted log lines, env
//! key names only, and the host-launch steps (`HostLaunch` probe steps passed
//! in by the caller as `(step name, ok)` pairs).
//!
//! This module does no I/O. It spawns no process, opens no socket, reads no
//! config or environment, and reads no clock. A caller supplies a [`Launch`]
//! — steps, tail lines, and env key names — and [`bundle`] renders the
//! shareable diagnostics receipt as a pure function of that input.
//!
//! Three rules, all load-bearing:
//!
//! * **The tail is capped and redacted by shape.** Only the last
//!   [`MAX_TAIL_LINES`] lines are kept, and every kept line has shaped
//!   secrets replaced with [`REDACTED`]: a `Bearer`/`Basic` authorization
//!   value, a credential assignment (`token=…`, `api_key: …`, …), a prefixed
//!   token, an access-key-shaped identifier, or a PEM block (including a
//!   block spanning several tail lines). Redaction matches shape, never a
//!   guessed value, and the matched text is never copied into the bundle.
//! * **Env values never appear; only names do.** [`bundle`] lists env keys
//!   and nothing else. A `KEY=value` entry handed in by mistake is cut at
//!   the `=`, and [`run`] reading an `env` object keeps its keys and drops
//!   its values unread into the receipt.
//! * **Steps carry their verdict.** Each step is emitted as
//!   `{step, ok}` with a failing step making the bundle `ok: false` instead
//!   of hiding behind a clean-looking receipt.
//!
//! Errors name the missing or mistyped field only — submitted log text and
//! env values are never echoed into an error.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every bundle and receipt this module emits.
pub const SCHEMA: &str = "mn-mcp-diagnostics/1";

/// Alias for [`SCHEMA`], matching the receipt naming used by sibling modules.
pub const RECEIPT_SCHEMA: &str = SCHEMA;

/// The fixed replacement for every shaped secret in a tail line.
pub const REDACTED: &str = "[REDACTED]";

/// Maximum number of tail lines a bundle keeps: the last this many.
pub const MAX_TAIL_LINES: usize = 20;

/// Minimum length of the value after an authorization scheme for it to
/// count as token-shaped. Short ordinary words after a scheme name are
/// prose, not credentials.
const MIN_SCHEME_TOKEN_LEN: usize = 8;

/// Minimum number of token characters after the `ghp_` prefix.
const MIN_PREFIXED_TOKEN_TAIL: usize = 10;

/// Minimum number of upper-case alphanumerics after the `AKIA` prefix.
const ACCESS_KEY_TAIL_LEN: usize = 16;

/// One host launch, as the diagnostics bundle needs it: the probe steps in
/// order, the log tail lines, and the env key names in effect.
///
/// `env_keys` holds names only. If a caller hands in a `KEY=value` entry by
/// mistake, [`bundle`] cuts it at the `=` before anything is emitted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    /// Host-launch steps as `(step name, ok)` pairs, in the order they ran.
    pub steps: Vec<(String, bool)>,
    /// Log tail lines, oldest first. Only the last [`MAX_TAIL_LINES`] are
    /// kept, each redacted by shape.
    pub tail: Vec<String>,
    /// Env key names only — never values.
    pub env_keys: Vec<String>,
}

/// Render the diagnostics bundle for one launch.
///
/// The receipt carries the schema, an overall `ok`/`status` folded from the
/// steps, the steps as `{step, ok}`, the last [`MAX_TAIL_LINES`] tail lines
/// redacted by shape, how many lines the cap omitted, and the env key names
/// (values are never present, even if a `KEY=value` string was handed in as
/// a key). Blank step names are skipped; an empty step list folds to `ok`.
pub fn bundle(launch: &Launch) -> Value {
    let steps: Vec<(String, bool)> = launch
        .steps
        .iter()
        .filter_map(|(name, ok)| {
            let name = name.trim();
            if name.is_empty() {
                return None;
            }
            Some((redact(name), *ok))
        })
        .collect();
    let steps_ok = steps.iter().all(|(_, ok)| *ok);
    let status = if steps_ok { "ok" } else { "failed" };

    let lines = tail_lines(&launch.tail);
    let omitted = lines.len().saturating_sub(MAX_TAIL_LINES);
    let tail = redact_tail(&lines[omitted..]);
    let tail_count = tail.len();

    let env_keys = normalize_env_keys(&launch.env_keys);
    let env_key_count = env_keys.len();
    let step_count = steps.len();

    json!({
        "schema": SCHEMA,
        "ok": steps_ok,
        "status": status,
        "steps": steps
            .iter()
            .map(|(step, ok)| json!({ "step": step, "ok": ok }))
            .collect::<Vec<_>>(),
        "step_count": step_count,
        "tail": tail,
        "tail_count": tail_count,
        "tail_omitted": omitted,
        "tail_limit": MAX_TAIL_LINES,
        "env_keys": env_keys,
        "env_key_count": env_key_count,
    })
}

/// Assemble a diagnostics receipt from caller-supplied JSON. Pure and
/// offline.
///
/// `input` is a JSON object with optional keys:
///
/// * `steps` — array of `{step, ok}` objects (or `[name, ok]` pairs, or
///   bare step-name strings, which default to `ok: false`: a step that
///   arrives without a verdict is not claimed to have passed);
/// * `tail` (or `lines` / `log_tail` / `logs`) — array of log line strings,
///   or one string holding many lines;
/// * `env_keys` — array of env key names;
/// * `env` (or `environment`) — an object whose keys are taken and whose
///   values are never read into the receipt, or an array of key names /
///   `KEY=value` strings, of which only the key side survives.
///
/// The receipt is exactly [`bundle`] of the parsed [`Launch`]. Errors name
/// the mistyped field only; submitted log text and env values never appear
/// in an error either.
pub fn run(input: &Value) -> Result<Value> {
    if !input.is_object() {
        bail!("mcp diagnostics call needs a JSON object");
    }
    let launch = Launch {
        steps: steps_from(input)?,
        tail: tail_from(input)?,
        env_keys: env_keys_from(input)?,
    };
    Ok(bundle(&launch))
}

/// Replace every shaped secret in `text` with [`REDACTED`].
///
/// Recognised shapes, matched at token boundaries:
///
/// * a PEM block, from its `-----BEGIN …-----` line through the matching
///   `-----END …-----` line (an unterminated block is redacted to the end
///   of the text, fail-safe);
/// * `Bearer <token>` and `Basic <token>` authorization values, where the
///   scheme word is kept and only the value is replaced;
/// * a credential assignment — `token=…`, `api_key: …`, `password=…` and
///   kin, quoted or bare — where the key and separator are kept and the
///   value is replaced;
/// * a `ghp_`-prefixed token;
/// * an `AKIA`-prefixed access key (the prefix plus at least sixteen
///   upper-case alphanumerics).
///
/// Anything else — including clean prose and near-miss keys such as
/// `token_count=5` — is returned unchanged. The secret being replaced is
/// never echoed: not in the output, and not in any error this module makes.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(end) = pem_block_end(rest) {
            out.push_str(REDACTED);
            i += end;
            continue;
        }
        if let Some((scheme_len, token_end)) = scheme_secret_end(text, i) {
            out.push_str(&text[i..i + scheme_len]);
            out.push(' ');
            out.push_str(REDACTED);
            i = token_end;
            continue;
        }
        if is_boundary(text, i) {
            if let Some((prefix_end, end, quote)) = credential_assignment_end(text, i) {
                out.push_str(&text[i..i + prefix_end]);
                out.push_str(REDACTED);
                if let Some(quote) = quote {
                    out.push(quote);
                }
                i += end;
                continue;
            }
            if let Some(end) = prefixed_token_end(rest) {
                out.push_str(REDACTED);
                i += end;
                continue;
            }
            if let Some(end) = access_key_end(rest) {
                out.push_str(REDACTED);
                i += end;
                continue;
            }
        }
        let ch_len = rest.chars().next().map_or(1, char::len_utf8);
        out.push_str(&rest[..ch_len]);
        i += ch_len;
    }
    out
}

/// Flatten the tail into lines: an entry holding several newline-separated
/// lines counts as several lines, so the cap is a cap on lines, not on
/// entries.
fn tail_lines(tail: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    for entry in tail {
        for line in entry.lines() {
            lines.push(line.to_string());
        }
    }
    lines
}

/// Redact tail lines, tracking a PEM block that spans lines: every line
/// from `-----BEGIN` through `-----END` is replaced whole, fail-safe.
fn redact_tail(lines: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(lines.len());
    let mut in_pem = false;
    for line in lines {
        if in_pem {
            out.push(REDACTED.to_string());
            if line.contains("-----END") {
                in_pem = false;
            }
            continue;
        }
        let begin = line.find("-----BEGIN");
        out.push(redact(line));
        if let Some(begin) = begin
            && !line[begin..].contains("-----END")
        {
            in_pem = true;
        }
    }
    out
}

/// Env key names only: trim, cut any `=value` at the `=`, drop blanks,
/// de-duplicate in first-seen order, and redact anything secret-shaped
/// that somehow sits in the name itself. A value side is discarded here
/// and never reaches the bundle.
fn normalize_env_keys(raw: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for entry in raw {
        let Some(key) = env_key_from(entry) else {
            continue;
        };
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

fn env_key_from(entry: &str) -> Option<String> {
    let head = entry.trim().split('=').next().unwrap_or("");
    let head = head.trim().trim_matches(['"', '\'']);
    let first = head.split_whitespace().next().unwrap_or("");
    let first = first.trim().trim_matches(['"', '\'']);
    if first.is_empty() {
        None
    } else {
        Some(redact(first))
    }
}

/// Parse `steps` from the call object. Object rows take their name from
/// `step` (or `name` / `title`) and their verdict from `ok` (or `success` /
/// `passed`), defaulting to `false` — a missing flag is never read as a
/// pass. `[name, ok]` pairs and bare strings are accepted too; rows with
/// no usable name are skipped.
fn steps_from(input: &Value) -> Result<Vec<(String, bool)>> {
    let Some(raw) = input.get("steps") else {
        return Ok(Vec::new());
    };
    let Some(array) = raw.as_array() else {
        bail!("`steps` must be an array");
    };
    let mut steps = Vec::new();
    for item in array {
        if let Some(object) = item.as_object() {
            let name = ["step", "name", "title"]
                .iter()
                .find_map(|key| object.get(*key).and_then(Value::as_str));
            let Some(name) = name else {
                continue;
            };
            let ok = ["ok", "success", "passed"]
                .iter()
                .find_map(|key| object.get(*key).and_then(Value::as_bool))
                .unwrap_or(false);
            if !name.trim().is_empty() {
                steps.push((name.to_string(), ok));
            }
        } else if let Some(pair) = item.as_array() {
            let Some(name) = pair.first().and_then(Value::as_str) else {
                continue;
            };
            let ok = pair.get(1).and_then(Value::as_bool).unwrap_or(false);
            if !name.trim().is_empty() {
                steps.push((name.to_string(), ok));
            }
        } else if let Some(name) = item.as_str()
            && !name.trim().is_empty()
        {
            steps.push((name.to_string(), false));
        }
    }
    Ok(steps)
}

/// Parse the log tail from `tail` (or its aliases): an array of line
/// strings, or one string holding many lines.
fn tail_from(input: &Value) -> Result<Vec<String>> {
    for key in ["tail", "lines", "log_tail", "logs"] {
        if let Some(raw) = input.get(key) {
            return match raw {
                Value::String(text) => Ok(text.lines().map(str::to_string).collect()),
                Value::Array(items) => Ok(items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()),
                _ => bail!("`tail` must be an array of strings"),
            };
        }
    }
    Ok(Vec::new())
}

/// Parse env key names from `env_keys` and `env`. An object contributes
/// its keys only — its values are never copied anywhere near the receipt.
fn env_keys_from(input: &Value) -> Result<Vec<String>> {
    let mut keys: Vec<String> = Vec::new();
    if let Some(raw) = input.get("env_keys") {
        match raw {
            Value::Array(items) => {
                keys.extend(items.iter().filter_map(Value::as_str).map(str::to_string));
            }
            Value::Object(map) => keys.extend(map.keys().cloned()),
            Value::String(text) => keys.push(text.clone()),
            _ => bail!("`env_keys` must be an array of strings"),
        }
    }
    for field in ["env", "environment"] {
        if let Some(raw) = input.get(field) {
            match raw {
                Value::Object(map) => keys.extend(map.keys().cloned()),
                Value::Array(items) => {
                    keys.extend(items.iter().filter_map(Value::as_str).map(str::to_string));
                }
                Value::String(text) => keys.push(text.clone()),
                _ => bail!("`env` must be an object or an array of key names"),
            }
        }
    }
    Ok(keys)
}

/// Whether `i` sits at a token boundary: the start of the text, or a
/// preceding character that cannot be part of the token being matched.
/// This keeps a shape that happens to occur inside an ordinary word from
/// being treated as a secret.
fn is_boundary(text: &str, i: usize) -> bool {
    match text[..i].chars().last() {
        None => true,
        Some(c) => !(c.is_ascii_alphanumeric() || c == '_'),
    }
}

/// Key names whose `=`/`:` value is a credential by shape. Exact match
/// only: `token_count` is a count, not a credential, and stays readable.
fn is_credential_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "auth_token"
            | "authtoken"
            | "api_key"
            | "apikey"
            | "api-key"
            | "access_key"
            | "accesskey"
            | "secret"
            | "client_secret"
            | "password"
            | "passwd"
            | "pwd"
            | "private_key"
    )
}

/// If a credential assignment starts at `start`, return the prefix length
/// (key, separator, spacing, and an opening quote if present), the offset
/// just past the value, and the quote character to re-emit, if any. The
/// value must be non-empty; quoted values keep their quotes around the
/// placeholder, and trailing sentence punctuation is not part of a bare
/// value.
fn credential_assignment_end(text: &str, start: usize) -> Option<(usize, usize, Option<char>)> {
    let rest = &text[start..];
    let first = rest.chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut key_len = first.len_utf8();
    for (idx, ch) in rest.char_indices().skip(1) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.') {
            key_len = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    if !is_credential_key(&rest[..key_len]) {
        return None;
    }
    let after_key = &rest[key_len..];
    let ws_before_sep = after_key.len() - after_key.trim_start_matches([' ', '\t']).len();
    let sep = after_key[ws_before_sep..].chars().next()?;
    if sep != '=' && sep != ':' {
        return None;
    }
    let after_sep = &after_key[ws_before_sep + sep.len_utf8()..];
    let ws_after_sep = after_sep.len() - after_sep.trim_start_matches([' ', '\t']).len();
    let value_start = key_len + ws_before_sep + sep.len_utf8() + ws_after_sep;
    let value = &rest[value_start..];
    if value.is_empty() {
        return None;
    }
    if let Some(quote) = value.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let content = &value[quote.len_utf8()..];
        let close = content.find(quote)?;
        if close == 0 {
            return None;
        }
        let prefix_end = value_start + quote.len_utf8();
        return Some((
            prefix_end,
            prefix_end + close + quote.len_utf8(),
            Some(quote),
        ));
    }
    let mut run = bare_value_len(value);
    while run > 0 && value[..run].ends_with('.') {
        run -= 1;
    }
    if run == 0 {
        return None;
    }
    let mut end = value_start + run;
    // `token=Bearer <value>`: the scheme word alone is not the secret, so
    // extend the redaction through the token that follows it.
    let word = &value[..run];
    if word.eq_ignore_ascii_case("bearer") || word.eq_ignore_ascii_case("basic") {
        let after_word = &value[run..];
        let ws = after_word.len() - after_word.trim_start_matches([' ', '\t']).len();
        if ws > 0 {
            let token = &after_word[ws..];
            let mut token_run = bare_value_len(token);
            while token_run > 0 && token[..token_run].ends_with('.') {
                token_run -= 1;
            }
            if token_run >= MIN_SCHEME_TOKEN_LEN {
                end = value_start + run + ws + token_run;
            }
        }
    }
    Some((value_start, end, None))
}

/// Length of a bare credential value at the start of `text`: everything up
/// to whitespace or a delimiter that cannot be part of the value.
fn bare_value_len(text: &str) -> usize {
    let mut len = 0;
    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace()
            || matches!(
                ch,
                ',' | ';' | '&' | '"' | '\'' | '<' | '>' | ')' | ']' | '}'
            )
        {
            break;
        }
        len = idx + ch.len_utf8();
    }
    len
}

/// End offset (relative to `rest`) of a PEM block starting at `rest`, if
/// `rest` opens one. The block runs from the `-----BEGIN …-----` line
/// through the `-----END …-----` line; without a closing line it runs to
/// the end of the text.
fn pem_block_end(rest: &str) -> Option<usize> {
    let after_begin = rest.strip_prefix("-----BEGIN")?;
    let header_line_end = after_begin.find('\n').unwrap_or(after_begin.len());
    let header_line = &after_begin[..header_line_end];
    let label_end = header_line.find("-----")?;
    let label = &header_line[..label_end];
    if !label
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ')
    {
        return None;
    }
    let header_end = "-----BEGIN".len() + label_end + "-----".len();
    let body = &rest[header_end..];
    let Some(end_rel) = body.find("-----END") else {
        return Some(rest.len());
    };
    let footer = &body[end_rel..];
    let footer_after = &footer["-----END".len()..];
    let footer_line_end = footer_after.find('\n').unwrap_or(footer_after.len());
    let footer_line = &footer_after[..footer_line_end];
    let Some(footer_label_end) = footer_line.find("-----") else {
        return Some(rest.len());
    };
    Some(header_end + end_rel + "-----END".len() + footer_label_end + "-----".len())
}

/// If a `Bearer`/`Basic` scheme value starts at `start`, return the scheme
/// length and the byte offset just past the value. The value must be
/// token-shaped (see [`MIN_SCHEME_TOKEN_LEN`]); sentence punctuation
/// trailing the value is not part of it.
fn scheme_secret_end(text: &str, start: usize) -> Option<(usize, usize)> {
    if !is_boundary(text, start) {
        return None;
    }
    let rest = &text[start..];
    let scheme_len = if rest
        .get(..6)
        .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
    {
        6
    } else if rest
        .get(..5)
        .is_some_and(|s| s.eq_ignore_ascii_case("basic"))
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
    let token = &rest[token_start..];
    let run = token_run_len(token);
    if run < MIN_SCHEME_TOKEN_LEN {
        return None;
    }
    let mut end = token_start + run;
    while end > token_start && matches!(rest[..end].chars().last(), Some('.' | ',' | ';' | ':')) {
        end -= 1;
    }
    if end - token_start < MIN_SCHEME_TOKEN_LEN {
        return None;
    }
    Some((scheme_len, start + end))
}

/// End offset of a `ghp_`-prefixed token starting at `rest`, if the tail
/// after the prefix is long enough to be token-shaped.
fn prefixed_token_end(rest: &str) -> Option<usize> {
    let tail = rest.strip_prefix("ghp_")?;
    let run = tail
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    if run < MIN_PREFIXED_TOKEN_TAIL {
        return None;
    }
    Some("ghp_".len() + run)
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
