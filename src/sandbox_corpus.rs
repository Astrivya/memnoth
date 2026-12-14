//! Wave-6 HA-37 — sandboxing corpus checker core.
//!
//! The claim "zero unconfined spawn paths" is only worth making when
//! something checks it. [`audit`] is that check, kept pure: given a corpus
//! of recorded [`Spawn`]s (a path, whether it ran confined, and the
//! `KEY=value` environment it ran with), it flags every spawn that was not
//! confined — named by index and path, so the offender can be found — and
//! every spawn whose environment values carry a secret-shaped string.
//!
//! Secret detection is by shape only: a PEM marker, a `Bearer`/`Basic`
//! scheme value, a recognised prefixed token, a three-segment encoded
//! token, or a long mixed letter-and-digit token. A value that merely sits
//! under a suggestive key name is not flagged; the shape is the evidence.
//!
//! The leak guard is the point of the exercise: an environment value is
//! never copied into a receipt or an error. Findings name the spawn index,
//! its path, and the environment key only. No files, no network, no clock,
//! no spawning — this module inspects records, it does not create them.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-sandbox-corpus/1";

/// Key reported when an environment entry has no usable key name.
const UNNAMED_KEY: &str = "<unnamed>";

/// Minimum token length after a `Bearer`/`Basic` scheme for the value to
/// count as token-shaped rather than prose.
const MIN_SCHEME_TOKEN_LEN: usize = 8;

/// Minimum tail length after a token prefix for the token to count as
/// shaped rather than a short ordinary word.
const MIN_PREFIXED_TAIL_LEN: usize = 10;

/// Minimum number of upper-case alphanumerics after the `AKIA` prefix.
const ACCESS_KEY_TAIL_LEN: usize = 16;

/// Minimum length of an unprefixed token for the generic long-token shape,
/// which also requires at least one letter and one digit.
const MIN_GENERIC_TOKEN_LEN: usize = 32;

/// One recorded spawn under audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spawn {
    /// The program that was spawned, as recorded.
    pub path: String,
    /// Whether the spawn ran inside the sandbox confinement.
    pub confined: bool,
    /// The environment it ran with, as `KEY=value` entries.
    pub env: Vec<String>,
}

/// Audit a corpus of spawns and return the receipt.
///
/// The receipt is `{schema, checked, clean, unconfined, secret_env}`:
///
/// - `checked` — how many spawns were inspected;
/// - `clean` — true only when both finding lists are empty;
/// - `unconfined` — one `{index, path}` per spawn with `confined == false`;
/// - `secret_env` — one `{index, path, key}` per environment entry whose
///   value is secret-shaped. The value itself never appears.
///
/// A spawn can appear in both lists. This function never spawns anything
/// and never reads the environment of this process.
pub fn audit(spawns: &[Spawn]) -> Value {
    let mut unconfined = Vec::new();
    let mut secret_env = Vec::new();
    for (index, spawn) in spawns.iter().enumerate() {
        if !spawn.confined {
            unconfined.push(json!({
                "index": index,
                "path": spawn.path,
            }));
        }
        for entry in &spawn.env {
            let (key, value) = split_env(entry);
            if is_secret_shaped(value) {
                secret_env.push(json!({
                    "index": index,
                    "path": spawn.path,
                    "key": reported_key(key, entry),
                }));
            }
        }
    }
    let clean = unconfined.is_empty() && secret_env.is_empty();
    json!({
        "schema": SCHEMA,
        "checked": spawns.len(),
        "clean": clean,
        "unconfined": unconfined,
        "secret_env": secret_env,
    })
}

/// Run the audit over a JSON corpus and return its receipt.
///
/// The input is either an object with a `spawns` array or the array itself.
/// Each spawn is an object with a string `path`, a boolean `confined`, and
/// an optional `env` array of `KEY=value` strings; a missing or null `env`
/// is an empty environment, but a missing `confined` is an error — an
/// audit that silently assumed confinement would guard nothing. Errors
/// name the spawn index and the offending field only; submitted values are
/// never echoed into an error.
pub fn run(args: &Value) -> Result<Value> {
    let spawns = match args {
        Value::Array(items) => parse_spawns(items)?,
        Value::Object(_) => match args.get("spawns") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => parse_spawns(items)?,
            Some(_) => bail!("`spawns` must be an array"),
        },
        _ => bail!("a sandbox-corpus call needs an object with `spawns` or a bare array"),
    };
    Ok(audit(&spawns))
}

/// Parse every spawn row, failing on the first malformed one.
fn parse_spawns(items: &[Value]) -> Result<Vec<Spawn>> {
    items
        .iter()
        .enumerate()
        .map(|(index, item)| parse_spawn(item, index))
        .collect()
}

/// Decode one spawn object. Error messages name the index and field only.
fn parse_spawn(value: &Value, index: usize) -> Result<Spawn> {
    let path = value
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("spawn {index} is missing a string 'path'"))?
        .to_owned();
    let confined = value
        .get("confined")
        .and_then(Value::as_bool)
        .ok_or_else(|| anyhow::anyhow!("spawn {index} is missing a boolean 'confined'"))?;
    let env = match value.get("env") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| {
                entry
                    .as_str()
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| anyhow::anyhow!("spawn {index} has a non-string `env` entry"))
            })
            .collect::<Result<Vec<_>>>()?,
        Some(_) => bail!("spawn {index} `env` must be an array of strings"),
    };
    Ok(Spawn {
        path,
        confined,
        env,
    })
}

/// Split one `KEY=value` entry at the first `=`. An entry without `=`
/// has no key: the whole entry is the value side.
fn split_env(entry: &str) -> (&str, &str) {
    match entry.split_once('=') {
        Some((key, value)) => (key, value),
        None => ("", entry),
    }
}

/// The key safe to name in a finding. An entry without `=`, an empty key,
/// or a key that is itself secret-shaped is reported as [`UNNAMED_KEY`]
/// so the finding can never become the leak it describes.
fn reported_key<'a>(key: &'a str, entry: &str) -> &'a str {
    if entry.contains('=') && !key.is_empty() && !is_secret_shaped(key) {
        key
    } else {
        UNNAMED_KEY
    }
}

/// Whether `value` contains a secret-shaped string.
///
/// Shapes, matched on token boundaries inside the value:
///
/// - a PEM marker (`-----BEGIN`);
/// - a `Bearer`/`Basic` scheme followed by a token-shaped value;
/// - a recognised prefixed token (`ghp_`-family, `AKIA`, `sk-`/`sk_`,
///   chat-token prefixes) with a long enough tail;
/// - a three-segment encoded token starting `eyJ`;
/// - a long token mixing letters and digits.
///
/// This is a heuristic corpus check, not a verdict on real entropy: it is
/// deliberately tuned so ordinary values (`release`, a PATH entry, a home
/// directory) do not fire.
fn is_secret_shaped(value: &str) -> bool {
    if value.contains("-----BEGIN") {
        return true;
    }
    let tokens: Vec<&str> = value.split_whitespace().collect();
    for (position, token) in tokens.iter().enumerate() {
        if (token.eq_ignore_ascii_case("bearer") || token.eq_ignore_ascii_case("basic"))
            && tokens
                .get(position + 1)
                .is_some_and(|next| token_run_len(next) >= MIN_SCHEME_TOKEN_LEN)
        {
            return true;
        }
        if tokens_contain_secret_token(token) {
            return true;
        }
    }
    false
}

/// Whether one whitespace-delimited token is itself secret-shaped, either
/// by a known prefix, by the encoded three-segment form, or by being a
/// long mixed letter-and-digit run.
fn tokens_contain_secret_token(token: &str) -> bool {
    // A token may carry trailing punctuation or a `key:`-style prefix;
    // scan each colon-free chunk separately.
    for chunk in token.split(':') {
        let chunk = chunk.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')'));
        if is_prefixed_secret(chunk) || is_encoded_token(chunk) || is_generic_token(chunk) {
            return true;
        }
    }
    false
}

/// Prefixed-token shapes: the prefix plus a tail long enough to be a
/// credential rather than a word.
fn is_prefixed_secret(token: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "ghp_", "gho_", "ghu_", "ghs_", "ghr_", "sk-", "sk_", "xoxb-", "xoxp-", "xoxa-",
    ];
    for prefix in PREFIXES {
        if let Some(tail) = token.strip_prefix(prefix) {
            if tail.bytes().take_while(|b| is_token_byte(*b)).count() >= MIN_PREFIXED_TAIL_LEN {
                return true;
            }
        }
    }
    if let Some(tail) = token.strip_prefix("AKIA") {
        let run = tail
            .bytes()
            .take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            .count();
        if run >= ACCESS_KEY_TAIL_LEN {
            return true;
        }
    }
    false
}

/// Three-segment encoded tokens begin with `eyJ`; the full token must be
/// long enough and carry both separators.
fn is_encoded_token(token: &str) -> bool {
    token.starts_with("eyJ")
        && token.len() >= 20
        && token.matches('.').count() >= 2
        && token.split('.').all(|part| !part.is_empty())
}

/// The generic shape: a long token run with at least one letter and one
/// digit. Punctuation breaks the run, so paths and sentences stay clean.
fn is_generic_token(token: &str) -> bool {
    token.len() >= MIN_GENERIC_TOKEN_LEN
        && token.bytes().take_while(|b| is_token_byte(*b)).count() == token.len()
        && token.bytes().any(|b| b.is_ascii_alphabetic())
        && token.bytes().any(|b| b.is_ascii_digit())
}

/// Length of the token-shaped run at the start of `text`.
fn token_run_len(text: &str) -> usize {
    text.bytes().take_while(|b| is_token_byte(*b)).count()
}

/// Bytes that can appear inside a credential-shaped token.
fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'~' | b'+' | b'/' | b'=')
}
