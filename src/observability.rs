//! Wave-6 F121 observability: SLO error budgets and rate limits, redaction-first.
//!
//! A receipt reports an error rate only when the caller supplies the
//! denominator it was counted over. With no total — or a total of zero —
//! `error_rate`, `allowed_failures`, `budget_remaining` and the rate-limit
//! decision are `null` with status `unknown`: never a fabricated `0%`, never
//! an invented denominator. Counts that disagree (`failures > total`) are
//! reported as stated, flagged inconsistent, and never clamped into looking
//! plausible.
//!
//! The default service-level target is a 1% error rate
//! ([`DEFAULT_SLO_TARGET_ERROR_RATE`]); a caller may override it per call
//! through [`run`]. `allowed_failures` is the floor of `total * target`, so
//! the budget is never rounded up. Rate limiting states only what was
//! supplied: an explicit `requests`/`rate_limit` pair, or the advisory that
//! an exhausted error budget is a reason to shed load. No window length is
//! invented.
//!
//! Redaction comes first: [`run`] passes any caller message through
//! [`redact`] before it reaches a receipt, and only the redacted form is
//! echoed. [`redact`] scrubs absolute paths (drive, UNC, Unix and `~/…`) to
//! a `<workspace>/<basename>` id, and hostnames — dotted hosts, address
//! literals, `user@host` forms, URL authorities, and hyphenated host names
//! such as `build-server-01` — to `<redacted-host>`. Relative paths and file
//! names are kept. The module is pure: no files, no network, no clock.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-observability/1";

/// Default SLO target: at most 1% of requests may fail.
pub const DEFAULT_SLO_TARGET_ERROR_RATE: f64 = 0.01;

/// Placeholder prefix for a scrubbed absolute path: `<workspace>/main.rs`.
const WORKSPACE_PLACEHOLDER: &str = "<workspace>";

/// Placeholder for a scrubbed hostname or address literal.
const HOST_PLACEHOLDER: &str = "<redacted-host>";

/// File extensions whose dotted token is a file name, not a hostname.
const FILE_EXTENSIONS: [&str; 33] = [
    "css", "db", "dll", "exe", "gz", "html", "jpeg", "jpg", "js", "json", "jsx", "lock", "log",
    "md", "png", "ps1", "py", "rs", "sh", "sqlite", "svg", "tar", "toml", "ts", "tsx", "txt",
    "yaml", "yml", "zip", "bak", "csv", "htm", "wasm",
];

/// Error-budget receipt for `failures` failures counted over `total` requests.
///
/// `error_rate` is `failures / total` with `total` reported back as
/// `denominator`; `budget_remaining` is how many of the allowed failures are
/// left (`allowed_failures`, the floor of `total` times the default 1%
/// target). A `total` of zero is an unknown denominator: the rate and budget
/// fields are `null`, the status is `unknown`, and nothing is invented.
pub fn budget(total: u64, failures: u64) -> Value {
    budget_inner(Some(total), failures, DEFAULT_SLO_TARGET_ERROR_RATE)
}

/// Build the budget object. `total: None` means the caller supplied no
/// denominator at all, which the receipt reports as `total: null`.
fn budget_inner(total: Option<u64>, failures: u64, target: f64) -> Value {
    let Some(total) = total.filter(|value| *value > 0) else {
        return json!({
            "schema": SCHEMA,
            "status": "unknown",
            "total": total,
            "denominator": total,
            "total_known": false,
            "failures": failures,
            "error_rate": Value::Null,
            "slo_target_error_rate": target,
            "allowed_failures": Value::Null,
            "budget_remaining": Value::Null,
            "budget_remaining_fraction": Value::Null,
            "budget_consumed_fraction": Value::Null,
            "budget_overrun": Value::Null,
            "budget_exhausted": Value::Null,
            "rate_limited": Value::Null,
            "counts_consistent": true,
            "reason": "unknown total: no denominator, so no error rate or budget is reported",
        });
    };

    let error_rate = failures as f64 / total as f64;
    let allowed_float = total as f64 * target;
    let allowed_failures = allowed_float.floor() as u64;
    let exhausted = failures > allowed_failures;
    let consumed_fraction = failures as f64 / allowed_float;
    let remaining_fraction = (1.0 - consumed_fraction).clamp(0.0, 1.0);
    let consistent = failures <= total;

    let mut reason = format!(
        "{failures} failures over {total} requests is an error rate of {error_rate:.6} against a {target} target"
    );
    if exhausted {
        reason.push_str("; error budget exhausted, shed load until the window resets");
    } else {
        reason.push_str("; within the error budget");
    }
    if !consistent {
        reason.push_str("; counts are inconsistent: failures exceed total, reported unclamped");
    }

    json!({
        "schema": SCHEMA,
        "status": if exhausted { "over_budget" } else { "within_budget" },
        "total": total,
        "denominator": total,
        "total_known": true,
        "failures": failures,
        "error_rate": error_rate,
        "slo_target_error_rate": target,
        "allowed_failures": allowed_failures,
        "budget_remaining": allowed_failures.saturating_sub(failures),
        "budget_remaining_fraction": remaining_fraction,
        "budget_consumed_fraction": consumed_fraction,
        "budget_overrun": failures.saturating_sub(allowed_failures),
        "budget_exhausted": exhausted,
        "rate_limited": exhausted,
        "counts_consistent": consistent,
        "reason": reason,
    })
}

/// Scrub absolute paths and hostnames from `text`.
///
/// Absolute paths become a workspace-relative id holding only the final
/// component (`<workspace>/main.rs`); the directory prefix — user names
/// included — never survives. Hostnames become `<redacted-host>`. Relative
/// paths and recognised file names (`src/main.rs`) are left alone, as is
/// ordinary prose.
pub fn redact(text: &str) -> String {
    let without_url_hosts = redact_url_hosts(text);
    let without_paths = redact_absolute_paths(&without_url_hosts);
    redact_host_tokens(&without_paths)
}

/// Replace the authority of every `scheme://…` URL with the host placeholder,
/// dropping any userinfo or port with it.
fn redact_url_hosts(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("://") {
        let bytes = &rest.as_bytes()[..pos];
        let mut scheme_start = pos;
        while scheme_start > 0
            && (bytes[scheme_start - 1].is_ascii_alphanumeric()
                || matches!(bytes[scheme_start - 1], b'+' | b'-' | b'.'))
        {
            scheme_start -= 1;
        }
        if pos - scheme_start < 2 {
            // A drive prefix such as `C://`, not a URL scheme.
            out.push_str(&rest[..pos + 3]);
            rest = &rest[pos + 3..];
            continue;
        }
        out.push_str(&rest[..pos + 3]);
        let after = &rest[pos + 3..];
        let authority_len = after
            .find(|c: char| {
                matches!(
                    c,
                    '/' | '?'
                        | '#'
                        | ' '
                        | '\t'
                        | '\n'
                        | '\r'
                        | '"'
                        | '\''
                        | '<'
                        | '>'
                        | '('
                        | '['
                        | '{'
                )
            })
            .unwrap_or(after.len());
        if authority_len == 0 {
            rest = after;
            continue;
        }
        out.push_str(HOST_PLACEHOLDER);
        rest = &after[authority_len..];
    }
    out.push_str(rest);
    out
}

/// Replace every absolute path with `<workspace>/<basename>`.
fn redact_absolute_paths(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    while idx < chars.len() {
        if is_absolute_path_start(&chars, idx) {
            let end = path_end(&chars, idx);
            if end > idx {
                out.push_str(&path_replacement(&chars[idx..end]));
                idx = end;
                continue;
            }
        }
        out.push(chars[idx]);
        idx += 1;
    }
    out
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
    // `>` is excluded so the `/path` left after a redacted URL authority
    // (`https://<redacted-host>/path`) is not mistaken for a Unix path.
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
/// (`Jakku Amruth\main.rs`, `my file.txt`) rather than ending it
/// (`main.rs failed on …`).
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

/// Replace hostname-shaped tokens with the host placeholder. Tokens already
/// behind a `/` (path segments) or inside `<…>` (our own placeholders) are
/// not candidates.
fn redact_host_tokens(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    while idx < chars.len() {
        let c = chars[idx];
        let token_start = (c.is_ascii_alphanumeric() || c == '@')
            && (idx == 0
                || !(is_host_token_char(chars[idx - 1])
                    || chars[idx - 1] == '/'
                    || chars[idx - 1] == '<'));
        if !token_start {
            out.push(c);
            idx += 1;
            continue;
        }
        let mut end = idx;
        while end < chars.len() && is_host_token_char(chars[end]) {
            end += 1;
        }
        let mut core_end = end;
        while core_end > idx && matches!(chars[core_end - 1], '.' | '-') {
            core_end -= 1;
        }
        let core: String = chars[idx..core_end].iter().collect();
        if is_hostname(&core, &chars, idx) {
            out.push_str(HOST_PLACEHOLDER);
        } else {
            out.push_str(&core);
        }
        out.extend(&chars[core_end..end]);
        idx = end;
    }
    out
}

fn is_host_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '@')
}

/// Whether one token is a hostname, an address literal, or a `user@host`
/// form. Dotted tokens count as hosts unless their final label is a known
/// file extension; context (`host=…`) and hyphenated names carrying a digit
/// (`build-server-01`) count without a dot.
fn is_hostname(core: &str, chars: &[char], start: usize) -> bool {
    if core.is_empty() {
        return false;
    }
    if let Some(at) = core.rfind('@') {
        return at + 1 < core.len();
    }
    if core.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if core.contains('.') {
        let labels: Vec<&str> = core.split('.').collect();
        if labels.iter().any(|label| label.is_empty()) {
            return false;
        }
        if labels
            .iter()
            .all(|label| label.chars().all(|c| c.is_ascii_digit()))
        {
            return labels.len() == 4;
        }
        let Some(final_label) = labels.last() else {
            return false;
        };
        if final_label.len() < 2 || !final_label.chars().all(|c| c.is_ascii_alphabetic()) {
            return false;
        }
        let lowered = final_label.to_ascii_lowercase();
        return !FILE_EXTENSIONS.contains(&lowered.as_str());
    }
    if has_host_context(chars, start) {
        return true;
    }
    core.contains('-')
        && core.chars().any(|c| c.is_ascii_digit())
        && core.chars().any(|c| c.is_ascii_alphabetic())
}

/// Whether the text immediately before a token names it as a host.
fn has_host_context(chars: &[char], start: usize) -> bool {
    let from = start.saturating_sub(16);
    let prefix: String = chars[from..start].iter().collect();
    let prefix = prefix.to_lowercase();
    let prefix = prefix.trim_end();
    ["hostname=", "hostname:", "host=", "host:", "host ", "@"]
        .iter()
        .any(|marker| prefix.ends_with(marker))
}

/// CLI-shaped entry point: read counts, an optional SLO target, an optional
/// explicit rate-limit pair and an optional message from a JSON object, and
/// return the observability receipt.
///
/// Accepted fields: `total` (aliases `denominator`, `total_requests`; absent
/// or null means unknown), `failures` (alias `failure_count`),
/// `slo_target_error_rate` (alias `target_error_rate`, `slo_target`),
/// `requests` together with `rate_limit` (alias `max_requests`), and
/// `message` (aliases `text`, `log`, `log_line`, `line`). Any supplied
/// message is echoed only after [`redact`].
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("an observability call needs a JSON object");
    }
    let failures = optional_u64(args, &["failures", "failure_count"])?.unwrap_or(0);
    let total = optional_u64(args, &["total", "denominator", "total_requests"])?;
    let target = optional_target(args)?;
    let message = optional_message(args)?;

    let requests = optional_u64(args, &["requests"])?;
    let rate_limit = optional_u64(args, &["rate_limit", "max_requests"])?;
    if requests.is_some() != rate_limit.is_some() {
        bail!("`requests` and `rate_limit` must be supplied together");
    }

    let mut receipt = budget_inner(total, failures, target);
    let object = receipt
        .as_object_mut()
        .ok_or_else(|| anyhow!("internal error: budget receipt is not an object"))?;

    object.insert(
        "message_redacted".to_string(),
        match &message {
            Some(text) => json!(redact(text)),
            None => Value::Null,
        },
    );

    match (requests, rate_limit) {
        (Some(requests), Some(limit)) => {
            let limited = requests > limit;
            object.insert("requests".to_string(), json!(requests));
            object.insert("rate_limit".to_string(), json!(limit));
            object.insert(
                "requests_remaining".to_string(),
                json!(limit.saturating_sub(requests)),
            );
            object.insert(
                "rate_limit_overrun".to_string(),
                json!(requests.saturating_sub(limit)),
            );
            object.insert("rate_limited".to_string(), json!(limited));
            object.insert(
                "rate_limit_reason".to_string(),
                json!(if limited {
                    "requests exceed the supplied rate limit"
                } else {
                    "requests are within the supplied rate limit"
                }),
            );
        }
        _ => {
            object.insert("requests".to_string(), Value::Null);
            object.insert("rate_limit".to_string(), Value::Null);
            object.insert("requests_remaining".to_string(), Value::Null);
            object.insert("rate_limit_overrun".to_string(), Value::Null);
            object.insert(
                "rate_limit_reason".to_string(),
                json!(match object.get("status").and_then(Value::as_str) {
                    Some("over_budget") => "error budget exhausted: shed load",
                    Some("within_budget") => {
                        "within the error budget; no explicit rate limit supplied"
                    }
                    _ => "unknown: no denominator and no explicit rate-limit pair supplied",
                }),
            );
        }
    }

    Ok(receipt)
}

/// An optional unsigned-integer field under any of `keys`; null and absent
/// both mean "not supplied".
fn optional_u64(args: &Value, keys: &[&str]) -> Result<Option<u64>> {
    for key in keys {
        match args.get(*key) {
            None | Some(Value::Null) => {}
            Some(value) => {
                return value
                    .as_u64()
                    .map(Some)
                    .ok_or_else(|| anyhow!("`{key}` must be an unsigned integer"));
            }
        }
    }
    Ok(None)
}

/// The SLO target error rate: the caller's value when supplied and valid,
/// otherwise the default. A non-positive, over-1 or non-finite target is an
/// error rather than a guess.
fn optional_target(args: &Value) -> Result<f64> {
    for key in ["slo_target_error_rate", "target_error_rate", "slo_target"] {
        match args.get(key) {
            None | Some(Value::Null) => {}
            Some(value) => {
                let parsed = value
                    .as_f64()
                    .ok_or_else(|| anyhow!("`{key}` must be a number"))?;
                if !parsed.is_finite() || parsed <= 0.0 || parsed > 1.0 {
                    bail!("`{key}` must be in the range (0, 1]");
                }
                return Ok(parsed);
            }
        }
    }
    Ok(DEFAULT_SLO_TARGET_ERROR_RATE)
}

/// An optional free-text message under any of its aliases.
fn optional_message(args: &Value) -> Result<Option<String>> {
    for key in ["message", "text", "log", "log_line", "line"] {
        match args.get(key) {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) => return Ok(Some(text.clone())),
            Some(_) => bail!("`{key}` must be a string"),
        }
    }
    Ok(None)
}
