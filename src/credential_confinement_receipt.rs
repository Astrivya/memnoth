//! Wave-6 P0-06 — credential confinement sweep: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it evaluates a credential description and a set
//! of lane descriptions supplied by the caller and returns a receipt. It does
//! not resolve a principal, open a project, serve a request, or prove a gate.
//!
//! The narrow rule mirrors the enforcement contract's order: per lane, a
//! project-bound credential reaching another project is reported as
//! `project_not_found` before any scope check, so the binding is not leaked as
//! a scope answer; only then is a read-only credential on a write lane
//! reported as `read_only_scope`. An unbound credential is unaffected by the
//! binding rule. Each cited lane id is caller-supplied data, not a claim that
//! the lane exists or is wired.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-credential-confinement/1";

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

/// One lane as described by the caller. The id and project are data.
#[derive(Debug, Clone, PartialEq)]
struct Lane {
    id: String,
    project_id: String,
    write: bool,
}

/// The first refusal reason for one lane, in enforcement order.
fn lane_reason(bound: Option<&str>, read_only: bool, lane: &Lane) -> &'static str {
    if bound.is_some_and(|bound| bound != lane.project_id) {
        "project_not_found"
    } else if read_only && lane.write {
        "read_only_scope"
    } else {
        "allowed"
    }
}

/// The honest-empty receipt: no lanes were supplied, so no coverage is claimed.
fn no_lanes() -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s("no lanes")),
        field("reason", Value::Null),
        field("lanes_checked", n(0)),
        field("rows", Value::Arr(Vec::new())),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

/// Evaluate caller-supplied lanes against one caller-supplied credential.
///
/// Fields: `key_project` (string or null; null means unbound), `key_scope`
/// (`read`, `write`, or null; `read` is the only read-only shape), and `lanes`
/// (an array of objects with `id`, `project_id` and `write`). An absent, null
/// or empty `lanes` array yields the honest-empty receipt; a present but
/// malformed lane or credential field is a named error with no receipt.
///
/// Each row carries a `reason` of `allowed`, `project_not_found` or
/// `read_only_scope`. `ok` is true only when every supplied lane conforms.
/// The words describe the supplied evidence; they are not HTTP answers and
/// this receipt is not an enforcement decision.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("credential_confinement_receipt: arguments must be an object".to_owned());
    }
    match args.get("lanes") {
        None | Some(Value::Null) => return Ok(no_lanes()),
        Some(Value::Arr(items)) if items.is_empty() => return Ok(no_lanes()),
        Some(Value::Arr(_)) => {}
        Some(_) => {
            return Err("credential_confinement_receipt: 'lanes' must be an array".to_owned());
        }
    }

    let bound = nullable_string(args, "key_project")?;
    let key_scope = nullable_scope(args, "key_scope")?;
    let read_only = key_scope.as_deref() == Some("read");
    let lanes = parse_lanes(args.get("lanes").expect("lanes was checked above"))?;

    let rows: Vec<Value> = lanes
        .iter()
        .map(|lane| {
            Value::Obj(vec![
                field("lane", s(&lane.id)),
                field("project_id", s(&lane.project_id)),
                field("write", b(lane.write)),
                field("reason", s(lane_reason(bound.as_deref(), read_only, lane))),
            ])
        })
        .collect();

    let first_refusal = rows.iter().find_map(|row| match row.get("reason") {
        Some(Value::Str(reason)) if reason != "allowed" => Some(reason.clone()),
        _ => None,
    });
    let ok = first_refusal.is_none();

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(ok)),
        field("status", s(if ok { "conforms" } else { "refused" })),
        field(
            "reason",
            match first_refusal {
                Some(reason) => s(&reason),
                None => Value::Null,
            },
        ),
        field("lanes_checked", n(rows.len() as u64)),
        field("rows", Value::Arr(rows)),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ]))
}

fn parse_lanes(value: &Value) -> Result<Vec<Lane>> {
    let Value::Arr(items) = value else {
        return Err("credential_confinement_receipt: 'lanes' must be an array".to_owned());
    };
    let mut lanes = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let id = required_string(item, "id", &format!("lanes[{index}]"))?;
        let project_id = required_string(item, "project_id", &format!("lanes[{index}]"))?;
        let write = match item.get("write") {
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(format!(
                    "credential_confinement_receipt: lanes[{index}].write must be a boolean"
                ));
            }
            None => {
                return Err(format!(
                    "credential_confinement_receipt: lanes[{index}].write is required"
                ));
            }
        };
        lanes.push(Lane {
            id,
            project_id,
            write,
        });
    }
    Ok(lanes)
}

fn nullable_string(args: &Value, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err(format!(
            "credential_confinement_receipt: '{key}' must be a string or null"
        )),
        None => Err(format!(
            "credential_confinement_receipt: '{key}' is required"
        )),
    }
}

fn nullable_scope(args: &Value, key: &str) -> Result<Option<String>> {
    match args.get(key) {
        Some(Value::Null) => Ok(None),
        Some(Value::Str(text)) if text == "read" || text == "write" => Ok(Some(text.clone())),
        Some(Value::Str(text)) => Err(format!(
            "credential_confinement_receipt: '{key}' has unknown scope '{text}'"
        )),
        Some(_) => Err(format!(
            "credential_confinement_receipt: '{key}' must be \"read\" or \"write\" or null"
        )),
        None => Err(format!(
            "credential_confinement_receipt: '{key}' is required"
        )),
    }
}

fn required_string(object: &Value, key: &str, label: &str) -> Result<String> {
    match object.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Str(_)) => Err(format!(
            "credential_confinement_receipt: {label}.{key} must not be empty"
        )),
        Some(_) => Err(format!(
            "credential_confinement_receipt: {label}.{key} must be a string"
        )),
        None => Err(format!(
            "credential_confinement_receipt: {label}.{key} is required"
        )),
    }
}
