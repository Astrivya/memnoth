//! Wave-6 P0-05 — device-approval hardening: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it judges an approver description and an
//! approved scope cap supplied by the caller and returns a receipt. It never
//! approves a device, mints a credential, reads a session, or proves a gate.
//!
//! The narrow rule mirrors the enforcement contract's order: a guest, a
//! project-bound credential, a read-only scope, a machine-issued token, and a
//! replayable key are refused by name, with the first matching reason winning.
//! A cookie-shaped approver conforms. The poll cap mints the lesser of the
//! requested and approver scopes and echoes the caller's expiry; this checker
//! reads no clock and invents no deadline.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-device-approval-receipt/1";

/// Result type local to this module so [`run`] compiles on its own with plain
/// `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// A small JSON-shaped value, insertion ordered so receipts render identically
/// on every run. Maps to `serde_json::Value` at the crate edge.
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
    /// Read an object field by name; non-objects have no fields.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Self::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }
}

fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

/// An approver as described by the caller. No credential is inspected here.
#[derive(Debug, Clone, PartialEq)]
struct Approver {
    guest: bool,
    key_project: Option<String>,
    key_scope: Option<String>,
    mcp_scope: bool,
}

/// The first refusal reason for one approver, in enforcement order.
fn refusal(approver: &Approver) -> Option<&'static str> {
    if approver.guest {
        return Some("guest_role");
    }
    if approver.key_project.is_some() {
        return Some("project_bound");
    }
    if approver.key_scope.as_deref() == Some("read") {
        return Some("read_only_scope");
    }
    if approver.mcp_scope {
        return Some("mcp_token");
    }
    if approver.key_scope.is_some() {
        return Some("api_key");
    }
    None
}

/// The lesser of a requested and an approver scope; no third value is invented.
fn lesser_scope(requested: &str, approver: &str) -> &'static str {
    if requested == "read" || approver == "read" {
        "read"
    } else {
        "write"
    }
}

/// The honest-empty receipt: no approver evidence, therefore no decision.
fn no_evidence(status: &str) -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s(status)),
        field("eligibility", s("not_evaluated")),
        field("refusal", Value::Null),
        field("minted_scope", Value::Null),
        field("expires_at", Value::Null),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

/// Judge one approval description from a JSON object and return its receipt.
///
/// Fields: `approver` (an object with `guest` boolean, `key_project`
/// string-or-null, `key_scope` string-or-null of `read`/`write`, and
/// `mcp_scope` boolean), `requested_scope` and `approver_scope` (each
/// `read` or `write`), and `expires_at` (a non-empty string, echoed only).
/// An absent, null or empty approver yields the honest-empty receipt; a
/// present but malformed approver or scope is a named error with no receipt.
/// A refused approver is still an `Ok` receipt with `ok: false` and a named
/// `refusal`: the word is a report on the supplied evidence, not an enforced
/// denial.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("device_approval_receipt: arguments must be an object".to_owned());
    }
    match args.get("approver") {
        None | Some(Value::Null) => return Ok(no_evidence("no approver evidence")),
        Some(Value::Obj(fields)) if fields.is_empty() => {
            return Ok(no_evidence("no approver evidence"));
        }
        Some(Value::Obj(_)) => {}
        Some(_) => return Err("device_approval_receipt: 'approver' must be an object".to_owned()),
    }

    let source = args.get("approver").expect("approver was checked above");
    let guest = required_bool(source, "guest")?;
    let key_project = nullable_string(source, "key_project")?;
    let key_scope = nullable_scope(source, "key_scope")?;
    let mcp_scope = required_bool(source, "mcp_scope")?;
    let approver = Approver {
        guest,
        key_project,
        key_scope,
        mcp_scope,
    };

    let requested = scope(required(args, "requested_scope")?, "requested_scope")?;
    let held = scope(required(args, "approver_scope")?, "approver_scope")?;
    let expires_at = required_string(args, "expires_at")?;

    let refusal = refusal(&approver);
    let eligible = refusal.is_none();
    let minted = if eligible {
        s(lesser_scope(&requested, &held))
    } else {
        Value::Null
    };
    let echoed_expiry = if eligible {
        s(&expires_at)
    } else {
        Value::Null
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(eligible)),
        field(
            "status",
            s(if eligible {
                "evidence_conforms"
            } else {
                "refused"
            }),
        ),
        field(
            "eligibility",
            s(if eligible { "eligible" } else { "refused" }),
        ),
        field(
            "refusal",
            match refusal {
                Some(reason) => s(reason),
                None => Value::Null,
            },
        ),
        field("minted_scope", minted),
        field("expires_at", echoed_expiry),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ]))
}

fn required<'a>(args: &'a Value, key: &str) -> Result<&'a Value> {
    args.get(key)
        .ok_or_else(|| format!("device_approval_receipt: '{key}' is required"))
}

fn required_string(args: &Value, key: &str) -> Result<String> {
    match required(args, key)? {
        Value::Str(text) if !text.is_empty() => Ok(text.clone()),
        Value::Str(_) => Err(format!(
            "device_approval_receipt: '{key}' must not be empty"
        )),
        _ => Err(format!("device_approval_receipt: '{key}' must be a string")),
    }
}

fn required_bool(source: &Value, key: &str) -> Result<bool> {
    match source.get(key) {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!(
            "device_approval_receipt: 'approver.{key}' must be a boolean"
        )),
        None => Err(format!(
            "device_approval_receipt: 'approver.{key}' is required"
        )),
    }
}

fn nullable_string(source: &Value, key: &str) -> Result<Option<String>> {
    match source.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!(
            "device_approval_receipt: 'approver.{key}' must be a string or null"
        )),
        None => Err(format!(
            "device_approval_receipt: 'approver.{key}' is required"
        )),
    }
}

fn nullable_scope(source: &Value, key: &str) -> Result<Option<String>> {
    match source.get(key) {
        Some(Value::Null) => Ok(None),
        Some(value) => scope(value, &format!("approver.{key}")).map(Some),
        None => Err(format!(
            "device_approval_receipt: 'approver.{key}' is required"
        )),
    }
}

fn scope(value: &Value, label: &str) -> Result<String> {
    match value {
        Value::Str(text) if text == "read" || text == "write" => Ok(text.clone()),
        Value::Str(text) => Err(format!(
            "device_approval_receipt: {label} has unknown scope '{text}'"
        )),
        _ => Err(format!(
            "device_approval_receipt: {label} must be \"read\" or \"write\""
        )),
    }
}
