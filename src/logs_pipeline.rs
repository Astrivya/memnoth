//! Wave-6 HA-57 `mn-logs` pipeline core: one unified redacting pipeline for log
//! lines, applied in order, with corpus parity.
//!
//! [`redact_line`] is the whole contract. Shaped secrets are replaced with
//! the fixed placeholder [`REDACTED`] and absolute paths are relativized to
//! `<workspace>/<basename>`. Matching is by shape only: an authorization
//! scheme value (`Bearer …` / `Basic …`), a labelled token assignment
//! (`token=…`, `api_key: …`), a prefixed token, an `AKIA`-style access key,
//! or a PEM block. The matched secret text is never copied into the output
//! or into an error. Clean text is returned byte for byte, so the same
//! input line always yields the same output line regardless of where the
//! line came from — that determinism is the corpus-parity property.
//!
//! [`pipeline`] applies [`redact_line`] to each line in order. [`run`] is
//! the JSON receipt form. The module is pure: no files, no network, no
//! clock, and no randomness.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-logs-pipeline/1";

/// The fixed replacement for every shaped secret.
pub const REDACTED: &str = "[REDACTED]";

/// Placeholder prefix for a relativized absolute path: `<workspace>/main.rs`.
const WORKSPACE_PLACEHOLDER: &str = "<workspace>";

/// Minimum length of the value after an authorization scheme for it to
/// count as token-shaped. Short ordinary words after a scheme name are
/// prose, not credentials.
const MIN_SCHEME_TOKEN_LEN: usize = 8;

/// Minimum length of an unquoted labelled-token value.
const MIN_LABELLED_TOKEN_LEN: usize = 8;

/// Minimum tail length after a known token prefix.
const MIN_PREFIXED_TOKEN_TAIL: usize = 10;

/// Number of upper-case alphanumerics after an `AKIA`-style prefix.
const ACCESS_KEY_TAIL_LEN: usize = 16;

/// Labels whose assigned value is treated as a token when it is
/// token-shaped, longest first so `access_token` wins over `token`.
const TOKEN_LABELS: [&str; 14] = [
    "access_token",
    "refresh_token",
    "client_secret",
    "authorization",
    "auth_token",
    "id_token",
    "api-key",
    "api_key",
    "apikey",
    "passwd",
    "secret",
    "token",
    "password",
    "auth",
];

/// Replace every shaped secret in one log `line` with [`REDACTED`] and
/// relativize every absolute path to `<workspace>/<basename>`.
///
/// Recognised secret shapes, matched at token boundaries:
///
/// - a PEM block on the line, from its `-----BEGIN …-----` through the
///   matching `-----END …-----` (an unterminated block is redacted to the
///   end of the line, fail-safe);
/// - `Bearer <token>` and `Basic <token>` values, where the scheme word
///   is kept and only the value is replaced;
/// - a labelled assignment such as `token=<value>` or `api_key: <value>`,
///   where the label and separator are kept;
/// - a prefixed token (`ghp_…`, `sk-…` and similar) with a long tail;
/// - an `AKIA`/`ASIA`-style access key (the prefix plus at least sixteen
///   upper-case alphanumerics).
///
/// Absolute paths (drive, UNC, home-relative and multi-segment Unix) keep
/// only their final component. Relative paths, bare filenames, ordinary
/// slashes in words such as `and/or`, and a lone `/word` are left alone.
/// Anything clean is returned unchanged.
pub fn redact_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = pem_block_end(&chars[i..]) {
            out.push_str(REDACTED);
            i += end;
            continue;
        }
        if let Some((scheme_len, token_end)) = scheme_secret_end(&chars, i) {
            out.extend(&chars[i..i + scheme_len]);
            out.push(' ');
            out.push_str(REDACTED);
            i = token_end;
            continue;
        }
        if let Some((value_start, token_end, quote)) = labelled_secret_end(&chars, i) {
            out.extend(&chars[i..i + value_start]);
            if let Some(quote) = quote {
                out.push(quote);
            }
            out.push_str(REDACTED);
            i = token_end;
            continue;
        }
        if is_boundary(&chars, i) {
            if let Some(end) = access_key_end(&chars[i..]) {
                out.push_str(REDACTED);
                i += end;
                continue;
            }
            if let Some(end) = prefixed_token_end(&chars[i..]) {
                out.push_str(REDACTED);
                i += end;
                continue;
            }
        }
        if is_absolute_path_start(&chars, i) {
            let end = path_end(&chars, i);
            if end > i && path_qualifies(&chars[i..end]) {
                out.push_str(&path_replacement(&chars[i..end]));
                i = end;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Apply [`redact_line`] to every line in `lines`, preserving order.
pub fn pipeline(lines: &[String]) -> Vec<String> {
    lines.iter().map(|line| redact_line(line)).collect()
}

/// Scrub a batch of log lines and return the receipt.
///
/// The input is a JSON object with a `lines` array of strings (a `line`
/// or `text` string, a bare array of strings, or a bare string are also
/// accepted as a one-line batch). The receipt is
/// `{schema, lines, line_count, redacted_line_count, changed}`, where
/// `lines` are the redacted lines in input order. Errors name the
/// missing or mistyped field only — submitted line text is never echoed.
pub fn run(input: &Value) -> Result<Value> {
    let lines = extract_lines(input)?;
    let redacted = pipeline(&lines);
    let redacted_line_count = lines
        .iter()
        .zip(redacted.iter())
        .filter(|(raw, shown)| raw != shown)
        .count();
    Ok(json!({
        "schema": SCHEMA,
        "lines": redacted,
        "line_count": lines.len(),
        "redacted_line_count": redacted_line_count,
        "changed": redacted_line_count > 0,
    }))
}

/// The batch of raw lines from a [`run`] input.
fn extract_lines(input: &Value) -> Result<Vec<String>> {
    match input {
        Value::String(line) => Ok(vec![line.clone()]),
        Value::Array(items) => string_entries(items),
        Value::Object(map) => {
            if let Some(value) = map.get("lines") {
                match value {
                    Value::Array(items) => string_entries(items),
                    _ => bail!("`lines` must be an array of strings"),
                }
            } else if let Some(line) = map.get("line").or_else(|| map.get("text")) {
                match line {
                    Value::String(line) => Ok(vec![line.clone()]),
                    _ => bail!("`line` must be a string"),
                }
            } else {
                bail!("a logs-pipeline call needs a `lines` array of strings")
            }
        }
        _ => bail!("a logs-pipeline call needs a `lines` array of strings"),
    }
}

/// Every entry of a JSON array as a string, or an error naming the field.
fn string_entries(items: &[Value]) -> Result<Vec<String>> {
    let mut lines = Vec::with_capacity(items.len());
    for item in items {
        match item {
            Value::String(line) => lines.push(line.clone()),
            _ => bail!("`lines` entries must be strings"),
        }
    }
    Ok(lines)
}

/// Whether `i` sits at a token boundary: the start of the text, or a
/// preceding character that cannot be part of the token being matched.
fn is_boundary(chars: &[char], i: usize) -> bool {
    if i == 0 {
        return true;
    }
    match chars.get(i - 1).copied() {
        Some(c) => !(c.is_ascii_alphanumeric() || c == '_'),
        None => true,
    }
}

/// End offset (relative to `rest`) of a PEM block starting at `rest`, if
/// `rest` opens one. Without a closing line the block runs to the end of
/// the line.
fn pem_block_end(rest: &[char]) -> Option<usize> {
    let text: String = rest.iter().collect();
    let after_begin = text.strip_prefix("-----BEGIN")?;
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
    let body = &text[header_end..];
    let Some(end_rel) = body.find("-----END") else {
        return Some(text.len());
    };
    let footer_after = &body[end_rel + "-----END".len()..];
    let footer_line_end = footer_after.find('\n').unwrap_or(footer_after.len());
    let footer_line = &footer_after[..footer_line_end];
    let Some(footer_label_end) = footer_line.find("-----") else {
        return Some(text.len());
    };
    Some(header_end + end_rel + "-----END".len() + footer_label_end + "-----".len())
}

/// If a `Bearer`/`Basic` scheme value starts at `start`, return the scheme
/// length (in chars) and the char offset just past the value. Trailing
/// sentence punctuation is not part of the value.
fn scheme_secret_end(chars: &[char], start: usize) -> Option<(usize, usize)> {
    if !is_boundary(chars, start) {
        return None;
    }
    let rest = &chars[start..];
    let scheme_len = if starts_with_word(rest, "bearer") {
        6
    } else if starts_with_word(rest, "basic") {
        5
    } else {
        return None;
    };
    let mut idx = scheme_len;
    let ws_start = idx;
    while idx < rest.len() && matches!(rest[idx], ' ' | '\t') {
        idx += 1;
    }
    if idx == ws_start {
        return None;
    }
    let run = token_run_len(&rest[idx..]);
    if run < MIN_SCHEME_TOKEN_LEN {
        return None;
    }
    let mut end = idx + run;
    while end > idx && matches!(rest[end - 1], '.' | ',' | ';' | ':') {
        end -= 1;
    }
    if end - idx < MIN_SCHEME_TOKEN_LEN {
        return None;
    }
    Some((scheme_len, start + end))
}

/// If a labelled token assignment starts at `start`, return the offset of
/// the value (relative to `start`), the offset just past the value, and
/// the quote character when the value was quoted.
fn labelled_secret_end(chars: &[char], start: usize) -> Option<(usize, usize, Option<char>)> {
    if !is_boundary(chars, start) || !chars[start].is_ascii_alphabetic() {
        return None;
    }
    let rest = &chars[start..];
    for label in TOKEN_LABELS {
        let label_chars: Vec<char> = label.chars().collect();
        if rest.len() <= label_chars.len()
            || !chars_eq_ignore_case(&rest[..label_chars.len()], label)
        {
            continue;
        }
        // The label must end at a separator, not inside a longer word.
        let mut idx = label_chars.len();
        if rest[idx].is_ascii_alphanumeric() || matches!(rest[idx], '_' | '-') {
            continue;
        }
        while idx < rest.len() && matches!(rest[idx], ' ' | '\t') {
            idx += 1;
        }
        if idx >= rest.len() || !matches!(rest[idx], '=' | ':') {
            continue;
        }
        idx += 1;
        while idx < rest.len() && matches!(rest[idx], ' ' | '\t') {
            idx += 1;
        }
        if idx >= rest.len() {
            return None;
        }
        if matches!(rest[idx], '"' | '\'') {
            let quote = rest[idx];
            let value_start = idx;
            idx += 1;
            let token_start = idx;
            while idx < rest.len() && rest[idx] != quote {
                idx += 1;
            }
            if idx - token_start < 6 {
                continue;
            }
            return Some((value_start, start + idx, Some(quote)));
        }
        let suggested_value_start = idx;
        let run = token_run_len(&rest[idx..]);
        if run < MIN_LABELLED_TOKEN_LEN {
            continue;
        }
        let mut end = idx + run;
        while end > idx && matches!(rest[end - 1], '.' | ',' | ';' | ':') {
            end -= 1;
        }
        if end - idx < MIN_LABELLED_TOKEN_LEN {
            continue;
        }
        return Some((suggested_value_start, start + end, None));
    }
    None
}

/// Whether `rest` starts with `word`, case-insensitively.
fn starts_with_word(rest: &[char], word: &str) -> bool {
    let word_chars: Vec<char> = word.chars().collect();
    rest.len() >= word_chars.len() && chars_eq_ignore_case(&rest[..word_chars.len()], word)
}

/// Whether two char slices are equal under ASCII case folding.
fn chars_eq_ignore_case(chars: &[char], word: &str) -> bool {
    chars.len() == word.len()
        && chars
            .iter()
            .zip(word.chars())
            .all(|(a, b)| a.eq_ignore_ascii_case(&b))
}

/// End offset of an `AKIA`/`ASIA`-style access key starting at `rest`, if
/// at least sixteen upper-case alphanumerics follow the prefix.
fn access_key_end(rest: &[char]) -> Option<usize> {
    let text: String = rest.iter().take(4).collect();
    if text != "AKIA" && text != "ASIA" {
        return None;
    }
    let run = rest[4..]
        .iter()
        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        .count();
    if run < ACCESS_KEY_TAIL_LEN {
        return None;
    }
    Some(4 + run)
}

/// End offset of a prefixed token starting at `rest`, if the tail after a
/// known prefix is long enough to be token-shaped.
fn prefixed_token_end(rest: &[char]) -> Option<usize> {
    const PREFIXES: [&str; 12] = [
        "github_pat_",
        "sk-proj-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "xoxb-",
        "xoxp-",
        "xoxa-",
        "sk-",
        "sk_",
    ];
    let text: String = rest.iter().collect();
    for prefix in PREFIXES {
        if let Some(tail) = text.strip_prefix(prefix) {
            let run_chars = tail
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .count();
            if run_chars >= MIN_PREFIXED_TOKEN_TAIL {
                return Some(prefix.chars().count() + run_chars);
            }
        }
    }
    None
}

/// Length of the token-shaped run at the start of `text`: ASCII
/// alphanumerics plus the punctuation token values use.
fn token_run_len(text: &[char]) -> usize {
    text.iter()
        .take_while(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '~' | '+' | '/' | '=')
        })
        .count()
}

/// Whether `chars[idx]` begins an absolute path at a token boundary.
fn is_absolute_path_start(chars: &[char], idx: usize) -> bool {
    if !is_path_boundary(chars, idx) {
        return false;
    }
    let c = chars[idx];
    let next = chars.get(idx + 1).copied();
    let after_next = chars.get(idx + 2).copied();
    match c {
        // Drive path: `C:\…` or `C:/…`.
        c if c.is_ascii_alphabetic() => {
            next == Some(':') && matches!(after_next, Some('\\') | Some('/'))
        }
        // UNC path: `\\server\share\…`.
        '\\' => next == Some('\\') && chars.get(idx + 2).is_some_and(|c| is_path_segment_char(*c)),
        // Home-relative path: `~/…`.
        '~' => matches!(next, Some('/') | Some('\\')),
        // Unix path: `/segment/…`.
        '/' => next.is_some_and(is_path_segment_char),
        _ => false,
    }
}

fn is_path_boundary(chars: &[char], idx: usize) -> bool {
    // `>` is excluded so a `/path` left after a placeholder is not
    // mistaken for a Unix path.
    idx == 0
        || !(chars[idx - 1].is_alphanumeric()
            || matches!(chars[idx - 1], '_' | '.' | '-' | '/' | '\\' | '>'))
}

fn is_path_segment_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '~')
}

/// The end of the absolute path starting at `start`, trailing sentence
/// punctuation (`/`, `\`, `.`) excluded so it can be emitted verbatim.
fn path_end(chars: &[char], start: usize) -> usize {
    let mut idx = start;
    while idx < chars.len() {
        let c = chars[idx];
        if c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '\\' | '+' | '~') {
            idx += 1;
            continue;
        }
        if c == ' ' && space_is_internal(chars, idx) {
            idx += 1;
            continue;
        }
        // The drive colon in `C:\…`: consumed here, and only here, so a
        // `file.rs:42` line reference keeps its colon outside the path.
        if c == ':' && idx == start + 1 && chars[start].is_ascii_alphabetic() {
            idx += 1;
            continue;
        }
        break;
    }
    while idx > start && matches!(chars[idx - 1], '.' | '/' | '\\') {
        idx -= 1;
    }
    idx
}

/// Whether a space inside a path run separates two segments of one path
/// rather than ending it.
fn space_is_internal(chars: &[char], space_idx: usize) -> bool {
    let mut idx = space_idx + 1;
    while idx < chars.len() && chars[idx] == ' ' {
        idx += 1;
    }
    let word_start = idx;
    while idx < chars.len()
        && (chars[idx].is_alphanumeric() || matches!(chars[idx], '_' | '-' | '.'))
    {
        idx += 1;
    }
    if word_start == idx {
        return false;
    }
    if idx < chars.len() && matches!(chars[idx], '/' | '\\') {
        return true;
    }
    let word: String = chars[word_start..idx].iter().collect();
    match word.rsplit_once('.') {
        Some((_, ext)) => {
            !ext.is_empty() && ext.len() <= 8 && ext.chars().all(|c| c.is_ascii_alphabetic())
        }
        None => false,
    }
}

/// Whether one matched absolute-path candidate is path-like enough to
/// relativize. A Unix candidate needs a second component or a dotted
/// final segment, so a lone `/word` in prose survives.
fn path_qualifies(path: &[char]) -> bool {
    let token: String = path.iter().collect();
    if token.starts_with("\\\\") || token.starts_with("~/") || token.starts_with("~\\") {
        return token
            .split(['\\', '/'])
            .filter(|segment| !segment.is_empty())
            .count()
            >= 2;
    }
    if token.len() >= 3
        && token.as_bytes()[1] == b':'
        && matches!(token.as_bytes()[2], b'\\' | b'/')
    {
        return true;
    }
    // Unix path.
    let segments: Vec<&str> = token
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    segments.len() >= 2
        || segments
            .first()
            .is_some_and(|segment| segment.contains('.') && !segment.starts_with('.'))
}

/// The workspace-relative id for one absolute path: placeholder plus the
/// final component only, or the bare placeholder for a bare root.
// The last non-empty segment is taken from a DoubleEndedIterator so the
// result is identical for inputs with repeated or trailing separators;
// clippy's `filter_next` and `double_ended_iterator_last` lints conflict here.
#[allow(clippy::filter_next)]
fn path_replacement(path: &[char]) -> String {
    let token: String = path.iter().collect();
    let basename = token
        .split(['\\', '/'])
        .filter(|segment| !segment.is_empty())
        .next_back()
        .filter(|segment| *segment != "." && *segment != ".." && !segment.ends_with(':'));
    match basename {
        Some(name) if name != "~" => format!("{WORKSPACE_PLACEHOLDER}/{name}"),
        _ => WORKSPACE_PLACEHOLDER.to_string(),
    }
}
