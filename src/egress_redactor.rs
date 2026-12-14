//! Wave-6 HA-39 egress redaction: one shared scrubber for text that is about to
//! leave this machine — a log line, a receipt, a support bundle, a verbatim
//! error.
//!
//! [`redact`] replaces shaped secrets with the fixed placeholder
//! [`REDACTED`] and copies everything else through unchanged. Matching is by
//! shape only: a prefixed token, an access-key shaped identifier, an
//! authorization scheme value (`Bearer …` / `Basic …`), or a PEM block. The
//! matched text is never copied into the output, never into an error, and
//! never into a [`run`] receipt — the placeholder is the whole result.
//!
//! Clean text is returned byte for byte: a word that merely resembles a
//! scheme name, with no token-shaped value after it, is left alone. The
//! module is pure apart from the JSON receipt type: no files, no network,
//! no clock, and no randomness.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-egress-redactor/1";

/// The fixed replacement for every shaped secret.
pub const REDACTED: &str = "[REDACTED]";

/// Minimum length of the value after an authorization scheme for it to
/// count as token-shaped. Short ordinary words after a scheme name are
/// prose, not credentials.
const MIN_SCHEME_TOKEN_LEN: usize = 8;

/// Minimum number of token characters after the `ghp_` prefix.
const MIN_PREFIXED_TOKEN_TAIL: usize = 10;

/// Minimum number of upper-case alphanumerics after the `AKIA` prefix.
const ACCESS_KEY_TAIL_LEN: usize = 16;

/// Replace every shaped secret in `text` with [`REDACTED`].
///
/// Recognised shapes, matched at token boundaries:
///
/// - a PEM block, from its `-----BEGIN …-----` line through the matching
///   `-----END …-----` line (an unterminated block is redacted to the end
///   of the text, fail-safe);
/// - `Bearer <token>` and `Basic <token>` authorization values, where the
///   scheme word is kept and only the value is replaced;
/// - a `ghp_`-prefixed token;
/// - an `AKIA`-prefixed access key (the prefix plus at least sixteen
///   upper-case alphanumerics).
///
/// Anything else — including clean prose — is returned unchanged. The
/// secret being replaced is never echoed: not in the output, and not in
/// any error this module produces.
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

/// Scrub one payload and return the receipt.
///
/// The input is a JSON object with a `text` string (a bare JSON string is
/// also accepted and treated as the text). The receipt carries the
/// redacted text and whether anything was replaced:
/// `{schema, text, redacted}`. Errors name the missing or mistyped field
/// only — the submitted text is never echoed into an error.
pub fn run(input: &Value) -> Result<Value> {
    let text = match input {
        Value::String(text) => text.as_str(),
        Value::Object(map) => match map.get("text") {
            Some(Value::String(text)) => text.as_str(),
            Some(_) => bail!("`text` must be a string"),
            None => bail!("an egress-redactor call needs a `text` string"),
        },
        _ => bail!("an egress-redactor call needs a `text` string"),
    };
    let redacted = redact(text);
    let changed = redacted != text;
    Ok(json!({
        "schema": SCHEMA,
        "text": redacted,
        "redacted": changed,
    }))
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
