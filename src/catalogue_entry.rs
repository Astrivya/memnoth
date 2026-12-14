//! Wave-6 MC-20 catalogue entry translation core.
//!
//! A catalogue entry is translated to a receipt without any I/O: the entry
//! is pure data (`name`, `transport`, `pinned`) supplied by the caller, and
//! [`translate`] decides whether that entry may be used as-is.
//!
//! Only two transports are accepted:
//!
//! * `npm` — accepted only when the entry is pinned *and* the name carries
//!   an exact version after the final `@`, as in `name@1.2.3`. An unpinned
//!   npm entry is refused and the refusal names the entry, so a bare or
//!   range specifier such as `name`, `name@latest`, or `name@^1.2.3` can
//!   never slip through as if it were pinned.
//! * `http` — accepted as-is: the name is carried through unchanged and no
//!   pin is required.
//!
//! Every other transport is refused by name. The refusal names the
//! transport exactly as supplied, so the caller can see which transport
//! was rejected instead of guessing from a generic failure.
//!
//! [`translate`] returns the receipt as a [`Value`] (accepted or refused);
//! [`run`] is the JSON-shaped entry point over the same core and returns
//! an error only for malformed arguments.

use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-catalogue-entry/1";

/// One catalogue entry to translate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub transport: String,
    pub pinned: bool,
}

/// Split an npm name into its package and exact version, if it carries one.
///
/// The version is the part after the final `@`: using the last `@` keeps a
/// scoped name such as `@scope/pkg@1.2.3` intact, while a scoped name with
/// no version (`@scope/pkg`) yields no split. A version counts as exact
/// only when it starts with a digit and otherwise contains just digits,
/// letters, `.`, `-`, or `+` — so `latest`, `*`, `^1.2.3`, `~1.2`, and
/// `1.x` are ranges or tags, never pins.
fn pinned_version(name: &str) -> Option<(&str, &str)> {
    let (package, version) = name.rsplit_once('@')?;
    if package.is_empty()
        || package.ends_with('/')
        || version.is_empty()
        || !version.as_bytes()[0].is_ascii_digit()
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'))
    {
        return None;
    }
    Some((package, version))
}

/// Receipt for a refused entry: `status` is `refused` and `reason` names
/// the offender (the entry name for an unpinned npm entry, the transport
/// for every other refusal).
fn refused(e: &Entry, name: &str, transport: &str, reason: String) -> Value {
    json!({
        "schema": SCHEMA,
        "status": "refused",
        "ok": false,
        "accepted": false,
        "refused": true,
        "name": name,
        "transport": transport,
        "pinned": e.pinned,
        "package": null,
        "version": null,
        "entry": {
            "name": name,
            "transport": transport,
            "pinned": e.pinned,
        },
        "reason": reason,
    })
}

/// Translate one catalogue entry into a receipt.
///
/// `translate` never fails: a refusal is a receipt with `refused: true`,
/// not an error, so callers inspect the receipt exactly as emitted.
pub fn translate(e: &Entry) -> Value {
    let name = e.name.trim();
    let transport = e.transport.trim();
    match transport.to_ascii_lowercase().as_str() {
        "npm" => match pinned_version(name) {
            Some((package, version)) if e.pinned => json!({
                "schema": SCHEMA,
                "status": "accepted",
                "ok": true,
                "accepted": true,
                "refused": false,
                "name": name,
                "transport": transport,
                "pinned": e.pinned,
                "package": package,
                "version": version,
                "entry": {
                    "name": name,
                    "transport": transport,
                    "pinned": e.pinned,
                },
                "reason": format!(
                    "accepted npm entry '{name}': pinned to exact version {version}"
                ),
            }),
            _ => refused(
                e,
                name,
                transport,
                format!(
                    "refused npm entry '{name}': unpinned entries are not accepted; \
                     an npm entry must be pinned and its name must carry an exact \
                     version such as 'name@1.2.3'"
                ),
            ),
        },
        "http" => json!({
            "schema": SCHEMA,
            "status": "accepted",
            "ok": true,
            "accepted": true,
            "refused": false,
            "name": name,
            "transport": transport,
            "pinned": e.pinned,
            "package": null,
            "version": null,
            "entry": {
                "name": name,
                "transport": transport,
                "pinned": e.pinned,
            },
            "reason": format!("accepted http entry '{name}' as-is"),
        }),
        _ => refused(
            e,
            name,
            transport,
            format!(
                "refused transport '{transport}' for entry '{name}': \
                 only 'npm' and 'http' catalogue entries are accepted"
            ),
        ),
    }
}

/// CLI-shaped entry point: read `name`, `transport`, and `pinned` from a
/// JSON object and return the [`translate`] receipt for that entry.
///
/// `pinned` defaults to `false` — a missing flag is never read as a pin.
/// Malformed arguments (a non-object, a missing or non-string `name` or
/// `transport`, or a non-boolean `pinned`) are errors; a well-formed but
/// unacceptable entry is an `Ok` receipt with `refused: true`.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("catalogue entry args must be a JSON object");
    }
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'name' string"))?
        .to_string();
    let transport = args
        .get("transport")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing 'transport' string"))?
        .to_string();
    let pinned = match args.get("pinned") {
        Some(raw) => raw
            .as_bool()
            .ok_or_else(|| anyhow!("'pinned' must be a boolean"))?,
        None => false,
    };
    Ok(translate(&Entry {
        name,
        transport,
        pinned,
    }))
}
