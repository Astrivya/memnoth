//! Wave-6 HA-23 — hooks-extensibility matcher core.
//!
//! One matcher, timeout and payload dialect for every hook surface: this
//! module owns only the matcher and the verdict. Timeout enforcement stays
//! with the runner (the `hook_contract` receipt states that obligation); no
//! second timeout or payload dialect is introduced here, and no process is
//! ever started by deciding.
//!
//! # Matching
//!
//! Hooks are tried in order. The first hook whose `event` equals the event
//! being decided and whose `matcher` is `"*"` or a substring of the payload
//! decides. An empty matcher never matches: it names nothing, so it must not
//! silently act as a wildcard. If no hook matches, the decision is `allow`
//! with reason `"no-hook"`, `matched: false`.
//!
//! # Verdict dialect
//!
//! `Hook::verdict` is one structured string, lowercase kind first:
//!
//! * `allow[:<reason>]` — let the payload through unchanged;
//! * `deny[:<reason>]` — refuse the payload;
//! * `modify:<modified-payload>[|<reason>]` — replace the payload; the part
//!   after the first `|` is the reason, otherwise the reason is `modified`.
//!
//! A verdict outside this dialect — empty, an unknown or mis-cased kind, an
//! empty reason after `:`, or a `modify` with an empty replacement or an
//! empty reason after `|` — is malformed. Malformed is refused fail-closed:
//! the receipt verdict is `deny`, the reason is `malformed-verdict`, and the
//! original verdict string is recorded verbatim in `original_verdict`.
//!
//! # Receipt
//!
//! [`decide`] always returns a receipt: `schema`, `event`, `verdict`,
//! `reason`, `matched`, `matcher` (null when nothing matched), `payload`
//! (the payload as decided on), `modified_payload` (the effective payload:
//! the replacement for `modify`, the original otherwise),
//! `fail_closed` (true only for a malformed verdict) and
//! `original_verdict` (the winning hook's verdict verbatim, null on
//! no-match).
//!
//! The module is dependency-free (std only) so it compiles and can be
//! exercised on its own with plain `rustc`.

/// Receipt schema tag emitted on every value this module returns.
pub const SCHEMA: &str = "mn-hook-matcher/1";

/// The reason recorded when no hook matches.
pub const NO_HOOK_REASON: &str = "no-hook";

/// The reason recorded when a verdict is outside the dialect.
pub const MALFORMED_REASON: &str = "malformed-verdict";

/// Minimal JSON-shaped value, kept dependency-free so the module compiles on
/// its own with plain `rustc`. Object keys keep declaration order so a
/// receipt renders identically on every run.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(u64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Build an object from key/value pairs, preserving their order.
    pub fn obj<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Self {
        Self::Obj(
            pairs
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }

    /// Look up a field by key. Non-objects have no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Borrow the string of a [`Value::Str`].
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Borrow the boolean of a [`Value::Bool`].
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Render a compact, deterministic JSON string for logs and receipts.
    pub fn to_json(&self) -> String {
        match self {
            Self::Null => "null".to_string(),
            Self::Bool(b) => b.to_string(),
            Self::Num(n) => n.to_string(),
            Self::Str(s) => quote(s),
            Self::Arr(items) => {
                let body: Vec<String> = items.iter().map(Self::to_json).collect();
                format!("[{}]", body.join(","))
            }
            Self::Obj(pairs) => {
                let body: Vec<String> = pairs
                    .iter()
                    .map(|(key, value)| format!("{}:{}", quote(key), value.to_json()))
                    .collect();
                format!("{{{}}}", body.join(","))
            }
        }
    }
}

/// Quote and escape a string for [`Value::to_json`].
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Errors are plain strings: the module has no dependency on any error crate.
pub type Result<T> = std::result::Result<T, String>;

/// One hook rule: when `event` is decided and `matcher` is `"*"` or a
/// substring of the payload, `verdict` decides (see the module docs for the
/// verdict dialect). The first matching hook wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    pub event: String,
    pub matcher: String,
    pub verdict: String,
}

impl Hook {
    pub fn new(
        event: impl Into<String>,
        matcher: impl Into<String>,
        verdict: impl Into<String>,
    ) -> Self {
        Self {
            event: event.into(),
            matcher: matcher.into(),
            verdict: verdict.into(),
        }
    }
}

/// The parsed form of one [`Hook::verdict`].
struct Parsed {
    verdict: &'static str,
    reason: String,
    modified: Option<String>,
}

/// Parse `raw` under the one verdict dialect. `None` means malformed; the
/// caller refuses that fail-closed rather than guessing a kind.
fn parse_verdict(raw: &str) -> Option<Parsed> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (kind, rest) = match raw.split_once(':') {
        Some((kind, rest)) => (kind, Some(rest)),
        None => (raw, None),
    };
    match kind {
        "allow" | "deny" => {
            let reason = match rest {
                None => kind.to_string(),
                Some(reason) if reason.trim().is_empty() => return None,
                Some(reason) => reason.to_string(),
            };
            Some(Parsed {
                verdict: if kind == "allow" { "allow" } else { "deny" },
                reason,
                modified: None,
            })
        }
        "modify" => {
            let rest = rest?;
            let (replacement, reason) = match rest.split_once('|') {
                Some((replacement, reason)) if !reason.trim().is_empty() => {
                    (replacement, reason.to_string())
                }
                Some(_) => return None,
                None => (rest, "modified".to_string()),
            };
            if replacement.is_empty() {
                return None;
            }
            Some(Parsed {
                verdict: "modify",
                reason,
                modified: Some(replacement.to_string()),
            })
        }
        _ => None,
    }
}

/// Whether `hook` matches `event`/`payload` under the one matcher dialect:
/// exact event, and a matcher that is `"*"` or a substring of the payload.
/// An empty matcher never matches.
fn matches(hook: &Hook, event: &str, payload: &str) -> bool {
    hook.event == event
        && (hook.matcher == "*" || (!hook.matcher.is_empty() && payload.contains(&hook.matcher)))
}

/// Decide `event`/`payload` against `hooks` and return the receipt.
///
/// The first matching hook decides with its verdict and reason. A matching
/// hook whose verdict is malformed decides `deny` fail-closed (reason
/// [`MALFORMED_REASON`], `fail_closed: true`). When nothing matches, the
/// decision is `allow` with reason [`NO_HOOK_REASON`].
pub fn decide(hooks: &[Hook], event: &str, payload: &str) -> Value {
    let Some(hook) = hooks.iter().find(|hook| matches(hook, event, payload)) else {
        return Value::obj([
            ("schema", Value::Str(SCHEMA.to_string())),
            ("event", Value::Str(event.to_string())),
            ("verdict", Value::Str("allow".to_string())),
            ("reason", Value::Str(NO_HOOK_REASON.to_string())),
            ("matched", Value::Bool(false)),
            ("matcher", Value::Null),
            ("payload", Value::Str(payload.to_string())),
            ("modified_payload", Value::Str(payload.to_string())),
            ("fail_closed", Value::Bool(false)),
            ("original_verdict", Value::Null),
        ]);
    };

    let (verdict, reason, modified_payload, fail_closed) = match parse_verdict(&hook.verdict) {
        Some(parsed) => (
            parsed.verdict.to_string(),
            parsed.reason,
            parsed.modified.unwrap_or_else(|| payload.to_string()),
            false,
        ),
        None => (
            "deny".to_string(),
            MALFORMED_REASON.to_string(),
            payload.to_string(),
            true,
        ),
    };

    Value::obj([
        ("schema", Value::Str(SCHEMA.to_string())),
        ("event", Value::Str(event.to_string())),
        ("verdict", Value::Str(verdict)),
        ("reason", Value::Str(reason)),
        ("matched", Value::Bool(true)),
        ("matcher", Value::Str(hook.matcher.clone())),
        ("payload", Value::Str(payload.to_string())),
        ("modified_payload", Value::Str(modified_payload)),
        ("fail_closed", Value::Bool(fail_closed)),
        ("original_verdict", Value::Str(hook.verdict.clone())),
    ])
}

/// CLI-shaped entry point: decide one event from a JSON object and return
/// the same receipt as [`decide`].
///
/// Accepted fields: `event` (string, required), `payload` (string,
/// required) and `hooks` (array of `{event, matcher, verdict}` objects,
/// optional — missing or null means none). Missing or wrongly typed fields
/// are errors, not defaults. A hook with a malformed *verdict* is not an
/// error here: it is an `Ok` receipt decided `deny` fail-closed.
pub fn run(args: &Value) -> Result<Value> {
    let event = args
        .get("event")
        .and_then(Value::as_str)
        .ok_or_else(|| "hook_matcher.run: 'event' must be a string".to_string())?;
    let payload = args
        .get("payload")
        .and_then(Value::as_str)
        .ok_or_else(|| "hook_matcher.run: 'payload' must be a string".to_string())?;

    let hooks = match args.get("hooks") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let field = |name: &str| {
                    item.get(name)
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            format!("hook_matcher.run: hooks[{index}].{name} must be a string")
                        })
                        .map(str::to_string)
                };
                out.push(Hook {
                    event: field("event")?,
                    matcher: field("matcher")?,
                    verdict: field("verdict")?,
                });
            }
            out
        }
        Some(_) => return Err("hook_matcher.run: 'hooks' must be an array".to_string()),
    };

    Ok(decide(&hooks, event, payload))
}
