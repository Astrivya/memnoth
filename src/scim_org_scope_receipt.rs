//! Wave-6 P0-07 — per-org provisioning tokens: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it compares a presented digest with token rows
//! and organisation ids supplied by the caller and returns a receipt. It never
//! hashes, stores, revokes or accepts a token, reads a directory, or proves a
//! gate passed. Digest computation and token custody belong to the caller.
//!
//! The narrow rule mirrors the enforcement contract: a digest that matches a
//! per-org row authenticates as that organisation, which is authoritative over
//! deployment settings; a deployment token resolves through the named
//! deployment organisation, else a single-organisation instance, else a
//! refusal rather than a guess. Only after resolution is the target of the
//! caller's operation compared: an organisation mismatch is reported by name
//! on every operation. Revoked rows never authenticate.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-scim-org-scope/1";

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

fn n(value: u64) -> Value {
    Value::Num(value)
}

/// One stored token row as described by the caller. The digest is data; no
/// hashing or comparison against a secret is performed here.
#[derive(Debug, Clone, PartialEq)]
struct TokenRow {
    org: String,
    digest: String,
    revoked: bool,
}

/// Operations the caller may ask about. Both the words and the organisation
/// ids are caller-supplied data, not claims about a shipped surface.
const OPERATIONS: [&str; 3] = ["list", "get", "deactivate"];

/// The honest-empty receipt: no token rows were supplied, so nothing was
/// authenticated and no scope claim is made.
fn no_tokens() -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s("no token evidence")),
        field("reason", Value::Null),
        field("rows_checked", n(0)),
        field("operation", Value::Null),
        field("token_org", Value::Null),
        field("resolved_org", Value::Null),
        field("target_org", Value::Null),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

/// Check one operation against the caller's token and organisation evidence.
///
/// Fields: `presented_digest` (non-empty string), `token_rows` (array of
/// objects with `org`, `digest` and `revoked`), `deployment_digest` and
/// `deployment_org` (each string or null), `org_ids` (array of strings),
/// `operation` (one of `list`, `get`, `deactivate`) and `target_org`
/// (non-empty string). An absent, null or empty `token_rows` array yields the
/// honest-empty receipt; malformed fields are named errors with no receipt.
///
/// `reason` is `invalid_token`, `revoked_token`, `token_ambiguous`, `no_org`,
/// `org_ambiguous`, `org_mismatch` or `allowed`. It describes the supplied
/// evidence only; it is not an authentication decision and this receipt does
/// not expose or verify any real token.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("scim_org_scope_receipt: arguments must be an object".to_owned());
    }
    match args.get("token_rows") {
        None | Some(Value::Null) => return Ok(no_tokens()),
        Some(Value::Arr(items)) if items.is_empty() => return Ok(no_tokens()),
        Some(Value::Arr(_)) => {}
        Some(_) => {
            return Err("scim_org_scope_receipt: 'token_rows' must be an array".to_owned());
        }
    }

    let presented = required_arg(args, "presented_digest")?;
    let rows = parse_rows(args.get("token_rows").expect("rows were checked above"))?;
    let deployment_digest = nullable_string(args, "deployment_digest")?;
    let deployment_org = nullable_string(args, "deployment_org")?;
    let org_ids = string_array(args, "org_ids")?;
    let operation = operation(args)?;
    let target_org = required_arg(args, "target_org")?;

    let matched: Vec<&TokenRow> = rows.iter().filter(|row| row.digest == presented).collect();
    let token_org: Option<&str> =
        if matched.len() > 1 && matched.iter().any(|row| row.org != matched[0].org) {
            return Ok(receipt(
                "token_ambiguous",
                &operation,
                None,
                None,
                Some(&target_org),
                rows.len(),
            ));
        } else if let Some(row) = matched.first() {
            if row.revoked {
                return Ok(receipt(
                    "revoked_token",
                    &operation,
                    Some(&row.org),
                    None,
                    Some(&target_org),
                    rows.len(),
                ));
            }
            Some(&row.org)
        } else if deployment_digest.as_deref() == Some(presented.as_str()) {
            None
        } else {
            return Ok(receipt(
                "invalid_token",
                &operation,
                None,
                None,
                Some(&target_org),
                rows.len(),
            ));
        };

    let resolved = if let Some(org) = token_org {
        org.to_owned()
    } else if let Some(org) = deployment_org {
        org
    } else if org_ids.len() == 1 {
        org_ids[0].clone()
    } else if org_ids.is_empty() {
        return Ok(receipt(
            "no_org",
            &operation,
            token_org,
            None,
            Some(&target_org),
            rows.len(),
        ));
    } else {
        return Ok(receipt(
            "org_ambiguous",
            &operation,
            token_org,
            None,
            Some(&target_org),
            rows.len(),
        ));
    };

    let reason = if resolved == target_org {
        "allowed"
    } else {
        "org_mismatch"
    };
    Ok(receipt(
        reason,
        &operation,
        token_org,
        Some(&resolved),
        Some(&target_org),
        rows.len(),
    ))
}

/// Build a receipt for one named reason, echoing only caller-supplied values.
fn receipt(
    reason: &str,
    operation: &str,
    token_org: Option<&str>,
    resolved: Option<&str>,
    target: Option<&str>,
    rows_checked: usize,
) -> Value {
    let ok = reason == "allowed";
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(ok)),
        field("status", s(if ok { "conforms" } else { "refused" })),
        field("reason", s(reason)),
        field("rows_checked", n(rows_checked as u64)),
        field("operation", s(operation)),
        field("token_org", token_org.map(s).unwrap_or(Value::Null)),
        field("resolved_org", resolved.map(s).unwrap_or(Value::Null)),
        field("target_org", target.map(s).unwrap_or(Value::Null)),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ])
}

fn parse_rows(value: &Value) -> Result<Vec<TokenRow>> {
    let Value::Arr(items) = value else {
        return Err("scim_org_scope_receipt: 'token_rows' must be an array".to_owned());
    };
    let mut rows = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let label = format!("token_rows[{index}]");
        let org = required_string(item, "org", &label)?;
        let digest = required_string(item, "digest", &label)?;
        let revoked = match item.get("revoked") {
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(format!(
                    "scim_org_scope_receipt: {label}.revoked must be a boolean"
                ));
            }
            None => {
                return Err(format!(
                    "scim_org_scope_receipt: {label}.revoked is required"
                ));
            }
        };
        rows.push(TokenRow {
            org,
            digest,
            revoked,
        });
    }
    Ok(rows)
}

fn operation(args: &Value) -> Result<String> {
    match args.get("operation") {
        Some(Value::Str(name)) if OPERATIONS.contains(&name.as_str()) => Ok(name.clone()),
        Some(Value::Str(name)) => Err(format!(
            "scim_org_scope_receipt: unknown operation '{name}'"
        )),
        Some(_) => Err("scim_org_scope_receipt: 'operation' must be a string".to_owned()),
        None => Err("scim_org_scope_receipt: 'operation' is required".to_owned()),
    }
}

/// A required top-level string, with the field named in any error.
fn required_arg(args: &Value, key: &str) -> Result<String> {
    match args.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Str(_)) => Err(format!("scim_org_scope_receipt: '{key}' must not be empty")),
        Some(_) => Err(format!("scim_org_scope_receipt: '{key}' must be a string")),
        None => Err(format!("scim_org_scope_receipt: '{key}' is required")),
    }
}

fn required_string(object: &Value, key: &str, label: &str) -> Result<String> {
    match object.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Str(_)) => Err(format!(
            "scim_org_scope_receipt: {label}.{key} must not be empty"
        )),
        Some(_) => Err(format!(
            "scim_org_scope_receipt: {label}.{key} must be a string"
        )),
        None => Err(format!("scim_org_scope_receipt: {label}.{key} is required")),
    }
}

fn nullable_string(args: &Value, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::Str(text)) if !text.is_empty() => Ok(Some(text.clone())),
        Some(Value::Str(_)) => Err(format!("scim_org_scope_receipt: '{key}' must not be empty")),
        Some(_) => Err(format!(
            "scim_org_scope_receipt: '{key}' must be a string or null"
        )),
        None => Err(format!("scim_org_scope_receipt: '{key}' is required")),
    }
}

fn string_array(args: &Value, key: &str) -> Result<Vec<String>> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                match item {
                    Value::Str(text) if !text.is_empty() => out.push(text.clone()),
                    Value::Str(_) => {
                        return Err(format!(
                            "scim_org_scope_receipt: {key}[{index}] must not be empty"
                        ));
                    }
                    _ => {
                        return Err(format!(
                            "scim_org_scope_receipt: {key}[{index}] must be a string"
                        ));
                    }
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!("scim_org_scope_receipt: '{key}' must be an array")),
    }
}
