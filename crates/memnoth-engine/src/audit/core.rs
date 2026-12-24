/// The actor stamped on an audit line written before actors were sealed. Old
/// logs still parse; they simply cannot answer who did it.
fn default_actor() -> String {
    "memnoth".to_string()
}
/// Canonical encoding sealed by the chain.
///
/// Fields are length-prefixed so two different events cannot produce the same
/// preimage by moving a delimiter around (`a|b` vs `a|` + `b`).
fn preimage(
    seq: u64,
    at: i64,
    action: &str,
    target: &str,
    outcome: &str,
    detail: &str,
    prev: &str,
) -> String {
    let mut s = String::with_capacity(128);
    let mut field = |v: &str| {
        s.push_str(&v.len().to_string());
        s.push(':');
        s.push_str(v);
        s.push('|');
    };
    field(&seq.to_string());
    field(&at.to_string());
    field(action);
    field(target);
    field(outcome);
    field(detail);
    field(prev);
    s
}
/// SHA-256 of an event's canonical preimage, hex-encoded.
///
/// The audit chain also binds `actor`; see [`seal_hash_with_actor`]. This
/// seven-field seal stays the shared primitive for the in-database belief
/// ledger, which does not carry an audit actor column.
pub fn seal_hash(
    seq: u64,
    at: i64,
    action: &str,
    target: &str,
    outcome: &str,
    detail: &str,
    prev: &str,
) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(preimage(seq, at, action, target, outcome, detail, prev).as_bytes());
    hex::encode(h.finalize())
}
/// The audit seal: the same canonical encoding with the actor bound as another
/// length-prefixed field, so an edited "who" is tamper evidence, not a
/// different-looking but valid event.
#[allow(clippy::too_many_arguments)]
pub fn seal_hash_with_actor(
    seq: u64,
    at: i64,
    actor: &str,
    action: &str,
    target: &str,
    outcome: &str,
    detail: &str,
    prev: &str,
) -> String {
    use sha2::{Digest, Sha256};
    let mut s = String::with_capacity(160);
    let mut field = |v: &str| {
        s.push_str(&v.len().to_string());
        s.push(':');
        s.push_str(v);
        s.push('|');
    };
    field(&seq.to_string());
    field(&at.to_string());
    field(actor);
    field(action);
    field(target);
    field(outcome);
    field(detail);
    field(prev);
    let mut h = Sha256::new();
    h.update(s.as_bytes());
    hex::encode(h.finalize())
}
/// Mask anything secret-shaped in `text`.
///
/// Rules, deliberately narrow so ordinary audit text survives:
/// - the value of a `KEY=VALUE` pair whose key names a credential (`KEY`,
///   `TOKEN`, `SECRET`, `PASSWORD`, `PASSWD`, `AUTH`, `CREDENTIAL`, `DSN`)
///   becomes `***`, as does a JSON `"key": value` pair with a credential key
///   (quoted key, so an ordinary `token: none` log line is untouched) and a
///   `--token`/`--api-key`-style flag value in both `--flag value` and
///   `--flag=value` form;
/// - the userinfo half of a URL value (`scheme://user:pass@host`) becomes `***`
///   while the scheme and host are kept, so `DATABASE_URL` is auditable without
///   its password;
/// - a `Bearer <token>` credential becomes `***`;
/// - bare secret shapes anywhere — `sk-…`/`sk_live_…`, `mn_live_…`, and
///   JWT-shaped `eyJ….…​.…` runs — become `***` even with no credential key
///   nearby.
///
/// Splitting is on *all* whitespace (separators are preserved verbatim), so a
/// quoted value containing spaces is treated as several tokens — conservative
/// in the direction that matters (a longer masked region, never a shorter).
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut mask_next = false;
    while !rest.is_empty() {
        let trimmed = rest.trim_start();
        out.push_str(&rest[..rest.len() - trimmed.len()]);
        if trimmed.is_empty() {
            break;
        }
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let (masked, next) = redact_token(&trimmed[..end], mask_next);
        out.push_str(&masked);
        mask_next = next;
        rest = &trimmed[end..];
    }
    out
}
/// Redact one whitespace-delimited token; returns the token and whether the
/// *following* token is a flag/Bearer/JSON-key value to mask.
fn redact_token(token: &str, mask_next: bool) -> (String, bool) {
    if mask_next {
        return (mask_value_token(token), false);
    }
    let core = token.trim_end_matches([',', ';']);
    if core.eq_ignore_ascii_case("bearer") {
        return (token.to_string(), true);
    }
    if let Some((flag, value)) = token.split_once('=')
        && is_secret_flag(flag)
    {
        if value.is_empty() {
            return (token.to_string(), true);
        }
        return (format!("{flag}={}", mask_value_token(value)), false);
    }
    if is_secret_flag(token) {
        return (token.to_string(), true);
    }
    if let Some((key, value)) = token.split_once('=') {
        if value.is_empty() {
            return (token.to_string(), false);
        }
        if is_credential_key(key) {
            return (format!("{key}=***"), false);
        }
        return (
            format!("{key}={}", mask_secret_shapes(&mask_userinfo(value))),
            false,
        );
    }
    if let Some((key, value)) = token.split_once(':') {
        let key_trim = key.trim_start_matches(['{', '[', ',']);
        let quoted_key =
            key_trim.starts_with('"') && key_trim.ends_with('"') && key_trim.len() >= 2;
        if quoted_key && is_credential_key(key_trim) {
            if value.is_empty() {
                return (token.to_string(), true);
            }
            return (format!("{key}:{}", mask_value_token(value)), false);
        }
        if value.starts_with("//") {
            return (mask_secret_shapes(&mask_userinfo(token)), false);
        }
        if !value.is_empty() && is_credential_key(key) {
            return (format!("{key}:***"), false);
        }
    }
    (mask_secret_shapes(&mask_userinfo(token)), false)
}
/// `--token`, `--api-key`, `--password`, … (space or `=` form follows).
fn is_secret_flag(token: &str) -> bool {
    let Some(rest) = token.strip_prefix("--") else {
        return false;
    };
    let flag = rest.split('=').next().unwrap_or(rest);
    !flag.is_empty() && is_credential_key(flag)
}
/// Mask a whole value token, preserving a surrounding quote pair and trailing
/// `,;}]` punctuation so JSON-ish text keeps its shape: `"abc",` → `"***",`.
fn mask_value_token(token: &str) -> String {
    let suffix_len = token
        .char_indices()
        .rev()
        .take_while(|(_, c)| matches!(c, ',' | ';' | '}' | ']'))
        .last()
        .map(|(at, _)| token.len() - at)
        .unwrap_or(0);
    let (core, suffix) = token.split_at(token.len() - suffix_len);
    if core.len() >= 2 && core.starts_with('"') && core.ends_with('"') {
        format!("\"***\"{suffix}")
    } else if core.starts_with('"') {
        format!("\"***{suffix}")
    } else {
        format!("***{suffix}")
    }
}
/// Mask bare secret shapes (`sk-…`, `mn_live_…`, JWTs) wherever they start at
/// a token boundary. A shape must be followed by enough secret characters
/// that ordinary words (`task-list`, `risky-business`) are never matched.
fn mask_secret_shapes(token: &str) -> String {
    let mut out = String::with_capacity(token.len());
    let mut cursor = 0usize;
    while let Some((start, end)) = find_secret_shape(token, cursor) {
        out.push_str(&token[cursor..start]);
        out.push_str("***");
        cursor = end;
    }
    out.push_str(&token[cursor..]);
    out
}
fn shape_boundary(token: &str, start: usize) -> bool {
    token[..start]
        .chars()
        .last()
        .is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.'))
}
/// Does this `KEY` name a credential? Matches on the last path/tag segment so
/// `env.OPENAI_API_KEY` and `"api_key"` both match.
pub fn is_credential_key(key: &str) -> bool {
    let last = key
        .rsplit(|c: char| [':', ',', '|', '{', '[', ' '].contains(&c))
        .next()
        .unwrap_or(key);
    let upper = last
        .trim_matches(|c: char| c == '"' || c == '\'')
        .to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "AUTH",
        "CREDENTIAL",
        "DSN",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}
/// Strip credentials from a URL value, keeping scheme and host.
fn mask_userinfo(value: &str) -> String {
    let Some(scheme_end) = value.find("://") else {
        return value.to_string();
    };
    let authority_start = scheme_end + 3;
    let Some(at_rel) = value[authority_start..].find('@') else {
        return value.to_string();
    };
    let at = authority_start + at_rel;
    if at == authority_start {
        return value.to_string();
    }
    format!("{}***{}", &value[..authority_start], &value[at..])
}
/// Whether a JSON object key names a credential strongly enough that its
/// string value is masked even when it has no secret shape: `api_key`,
/// `access_token`, `password`, … A bare `key` (whose value is often another
/// key's *name*) stays on the ordinary [`redact`] path.
fn is_strong_credential_key(key: &str) -> bool {
    // Segment match, not substring: `AUTHOR` contains `AUTH` as a substring,
    // and masking an author name in sealed detail while the binding column
    // keeps it makes a verified chain read as tampered. Splitting on
    // non-alphanumeric boundaries keeps `access_token`/`api_key` strong
    // without catching ordinary words that merely contain a needle.
    let upper = key.to_ascii_uppercase();
    let segments: Vec<&str> = upper
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    let api_key_pair = segments
        .windows(2)
        .any(|pair| pair[0] == "API" && pair[1] == "KEY");
    api_key_pair
        || segments.iter().any(|segment| {
            matches!(
                *segment,
                "APIKEY"
                    | "TOKEN"
                    | "SECRET"
                    | "PASSWORD"
                    | "PASSWD"
                    | "CREDENTIAL"
                    | "AUTH"
                    | "DSN"
            )
        })
}
/// Redact every string inside a JSON value, recursively.
///
/// A string under a strongly credential-named key (`api_key`, `token`, …) is
/// masked outright — `{"api_key":"plainvalue"}` carries a secret no shape
/// rule can recognise. Other strings go through [`redact`].
pub fn redact_value(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact(s)),
        Value::Array(items) => Value::Array(items.iter().map(redact_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    if is_strong_credential_key(k)
                        && let Value::String(s) = v
                        && !s.is_empty()
                    {
                        return (k.clone(), Value::String("***".to_string()));
                    }
                    (k.clone(), redact_value(v))
                })
                .collect(),
        ),
        other => other.clone(),
    }
}
