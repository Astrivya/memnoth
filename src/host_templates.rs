//! Wave-6 MC-31 — canonical host-client config type matrix: per-kind type emission.
//!
//! One supported kind identifier maps to the transport type emitted for a
//! local server and for a remote server. [`template`] returns that mapping
//! for a single kind and refuses an unknown kind by name; [`matrix`] lays
//! one row per requested kind side by side, with counts that reconcile
//! against the rows. [`run`] is the JSON receipt entry point over both.
//!
//! No literal secret is ever emitted. The only token-shaped value in a
//! receipt is an environment reference naming the variable a written
//! config should reference; no input to this module carries a token value
//! at all, so there is no path for one to reach an output.
//!
//! The kind identifiers are functional selectors for a config shape, not
//! descriptions of any product: the supported set lives in [`KINDS`] as
//! data, and this module's prose stays generic on purpose.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-host-templates/1";

/// The supported kind identifiers, in canonical matrix order.
pub const KINDS: [&str; 7] = [
    "claude", "cursor", "codex", "zed", "opencode", "vscode", "gemini",
];

/// Name of the environment variable a written config should reference for
/// its credential. Only the name is ever emitted.
#[allow(dead_code)]
pub const TOKEN_ENV_VAR: &str = "MEMNOTH_MCP_TOKEN";

/// The environment reference written in place of a credential value.
pub const TOKEN_ENV_REF: &str = "$MEMNOTH_MCP_TOKEN";

/// Canonical type emission for one kind: the type string written for a
/// local (stdio) server and for a remote (http) server.
struct Emission {
    kind: &'static str,
    stdio_type: &'static str,
    http_type: &'static str,
}

/// The canonical matrix, one entry per supported kind, in [`KINDS`] order.
const EMISSIONS: [Emission; 7] = [
    Emission {
        kind: "claude",
        stdio_type: "stdio",
        http_type: "http",
    },
    Emission {
        kind: "cursor",
        stdio_type: "stdio",
        http_type: "http",
    },
    Emission {
        kind: "codex",
        stdio_type: "stdio",
        http_type: "http",
    },
    Emission {
        kind: "zed",
        stdio_type: "stdio",
        http_type: "http",
    },
    Emission {
        kind: "opencode",
        stdio_type: "local",
        http_type: "remote",
    },
    Emission {
        kind: "vscode",
        stdio_type: "stdio",
        http_type: "http",
    },
    Emission {
        kind: "gemini",
        stdio_type: "stdio",
        http_type: "http",
    },
];

/// Look up a kind, ignoring surrounding whitespace and case. The canonical
/// spelling stored in the matrix is what callers get back.
fn lookup(kind: &str) -> Option<&'static Emission> {
    let wanted = kind.trim();
    EMISSIONS
        .iter()
        .find(|emission| emission.kind.eq_ignore_ascii_case(wanted))
}

/// The type-emission template for one supported kind.
///
/// Returns an object with exactly `kind` (the canonical identifier),
/// `stdio_type` (the type emitted for a local server) and `http_type`
/// (the type emitted for a remote server). An unknown kind is refused
/// with an error naming the kind as supplied, so a typo fails loudly
/// instead of silently falling back to some other kind's shape.
pub fn template(kind: &str) -> Result<Value> {
    let Some(emission) = lookup(kind) else {
        bail!(
            "unknown host kind `{kind}`; supported kinds: {}",
            KINDS.join(", ")
        );
    };
    Ok(json!({
        "kind": emission.kind,
        "stdio_type": emission.stdio_type,
        "http_type": emission.http_type,
    }))
}

/// The canonical type-emission matrix for `kinds`, one row per kind, in
/// request order.
///
/// A supported kind yields its [`template`] row plus `supported: true`.
/// An unknown kind yields a row with null types, `supported: false` and
/// an `error` naming the kind as supplied: it stays visible in the
/// matrix rather than being dropped, so the counts still reconcile —
/// `requested` equals the row count and `supported + unsupported`, and
/// `stdio_count` / `http_count` equal the number of rows carrying a
/// string type of that transport, which is exactly `supported`.
pub fn matrix(kinds: &[&str]) -> Value {
    let mut rows = Vec::with_capacity(kinds.len());
    let mut supported = 0usize;
    for kind in kinds {
        match lookup(kind) {
            Some(emission) => {
                supported += 1;
                rows.push(json!({
                    "kind": emission.kind,
                    "stdio_type": emission.stdio_type,
                    "http_type": emission.http_type,
                    "supported": true,
                }));
            }
            None => {
                rows.push(json!({
                    "kind": kind.trim(),
                    "stdio_type": Value::Null,
                    "http_type": Value::Null,
                    "supported": false,
                    "error": format!("unknown host kind `{kind}`"),
                }));
            }
        }
    }
    let unsupported = kinds.len() - supported;
    json!({
        "schema": SCHEMA,
        "rows": rows,
        "requested": kinds.len(),
        "supported": supported,
        "unsupported": unsupported,
        "stdio_count": supported,
        "http_count": supported,
    })
}

/// JSON-shaped receipt entry point over [`template`] and [`matrix`].
///
/// Input is a JSON object:
///
/// - `action`: `template` or `matrix`. When absent, a `kind` field selects
///   `template`; anything else, including no fields at all, selects
///   `matrix` over [`KINDS`]. Any other action is refused by name.
/// - `kind`: a string naming one supported kind, for `template`.
/// - `kinds`: an array of strings naming kinds, for `matrix`. Absent
///   means every supported kind in canonical order.
///
/// Nothing is coerced: a non-string `kind`, a non-array `kinds`, or a
/// non-string entry is an error. The `template` action propagates
/// [`template`]'s refusal of an unknown kind, naming it. Both receipts
/// carry `env_refs` holding only [`TOKEN_ENV_REF`]; no credential value
/// is accepted or emitted.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("a host-templates call needs a JSON object");
    }
    let action = match args.get("action") {
        None | Some(Value::Null) => {
            if args.get("kind").is_some_and(|kind| !kind.is_null()) {
                "template"
            } else {
                "matrix"
            }
        }
        Some(Value::String(label)) => label.as_str(),
        Some(_) => bail!("`action` must be a string"),
    };
    match action {
        "template" => {
            let kind = match args.get("kind") {
                None | Some(Value::Null) => {
                    bail!("`kind` must be a string naming a supported kind")
                }
                Some(Value::String(kind)) => kind.as_str(),
                Some(_) => bail!("`kind` must be a string naming a supported kind"),
            };
            let row = template(kind)?;
            Ok(json!({
                "schema": SCHEMA,
                "action": "template",
                "kind": row["kind"],
                "stdio_type": row["stdio_type"],
                "http_type": row["http_type"],
                "env_refs": [TOKEN_ENV_REF],
            }))
        }
        "matrix" => {
            let owned = parse_kinds(args)?;
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            let mut receipt = matrix(&refs);
            if let Value::Object(map) = &mut receipt {
                map.insert("action".to_string(), json!("matrix"));
                map.insert("env_refs".to_string(), json!([TOKEN_ENV_REF]));
            }
            Ok(receipt)
        }
        other => bail!("unknown host-templates action `{other}`"),
    }
}

/// Read `kinds` as owned strings. Absent or null means the full canonical
/// set; a malformed entry fails the call rather than being skipped.
fn parse_kinds(args: &Value) -> Result<Vec<String>> {
    match args.get("kinds") {
        None | Some(Value::Null) => Ok(KINDS.iter().map(|kind| kind.to_string()).collect()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| match entry {
                Value::String(kind) => Ok(kind.clone()),
                _ => bail!("`kinds` must be an array of strings"),
            })
            .collect(),
        Some(_) => bail!("`kinds` must be an array of strings"),
    }
}
