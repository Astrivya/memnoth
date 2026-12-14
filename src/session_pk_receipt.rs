//! Wave-6 P0-08 — session primary key: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it evaluates stored rows and one report
//! supplied by the caller and returns a receipt. It never writes a database,
//! runs a migration, generates an identifier, or proves a gate passed.
//!
//! The narrow rule mirrors the recorded-session contract. A row is keyed by
//! the pair of organisation and id, so the same id under two organisations is
//! two rows and a report aimed at one cannot change the other. A repeat report
//! for the exact pair is allowed only when it does not assert a different
//! owner: both sides carrying an owner and those owners differing is reported
//! as `owner_mismatch`. An absent owner on either side asserts no contradiction.
//! No merge fields or deadlines are computed here.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-session-pk/1";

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

/// One stored row or one report, as described by the caller.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    org: String,
    id: String,
    owner: Option<String>,
}

fn parse_row(value: &Value, label: &str) -> Result<Row> {
    if !matches!(value, Value::Obj(_)) {
        return Err(format!("session_pk_receipt: {label} must be an object"));
    }
    let org = required_string(value, "org", label)?;
    let id = required_string(value, "id", label)?;
    let owner = match value.get("owner") {
        Some(Value::Null) => None,
        Some(Value::Str(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Str(_)) => {
            return Err(format!(
                "session_pk_receipt: {label}.owner must not be empty"
            ));
        }
        Some(_) => {
            return Err(format!(
                "session_pk_receipt: {label}.owner must be a string or null"
            ));
        }
        None => return Err(format!("session_pk_receipt: {label}.owner is required")),
    };
    Ok(Row { org, id, owner })
}

/// The honest-empty receipt: no rows were supplied, so no pair is judged.
fn no_rows() -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s("no session evidence")),
        field("outcome", Value::Null),
        field("reason", Value::Null),
        field("rows_checked", n(0)),
        field("applied_org", Value::Null),
        field("applied_id", Value::Null),
        field("cross_org_inert", b(false)),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

/// Evaluate one report against the caller's stored rows.
///
/// Fields: `rows` (an array of objects with `org`, `id` and `owner`) and
/// `report` (one object with the same three fields). Owner is a string or
/// null. An absent or empty `rows` array with no report yields the
/// honest-empty receipt; a malformed row or report is a named error with no
/// receipt.
///
/// `outcome` is `created`, `created_cross_org_distinct`, `updated` or
/// `owner_mismatch`, and `reason` is `owner_mismatch` only for a refused
/// repeat report. `cross_org_inert` reports whether an identical id existed
/// only under a different organisation, so the report cannot reach that row.
/// `applied_org` and `applied_id` echo the report's own pair. These words
/// describe the supplied evidence; nothing here is persisted.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("session_pk_receipt: arguments must be an object".to_owned());
    }
    let rows_value = match args.get("rows") {
        None | Some(Value::Null) => return Ok(no_rows()),
        Some(Value::Arr(items)) if items.is_empty() && args.get("report").is_none() => {
            return Ok(no_rows());
        }
        Some(value) => value,
    };
    if matches!(args.get("report"), None | Some(Value::Null)) {
        return Ok(no_rows());
    }

    let Value::Arr(items) = rows_value else {
        return Err("session_pk_receipt: 'rows' must be an array".to_owned());
    };
    let mut rows = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        rows.push(parse_row(item, &format!("rows[{index}]"))?);
    }
    let report = parse_row(
        args.get("report").expect("report was checked above"),
        "report",
    )?;

    let exact = rows
        .iter()
        .find(|row| row.org == report.org && row.id == report.id);
    let same_id_elsewhere = rows
        .iter()
        .any(|row| row.id == report.id && row.org != report.org);

    let (outcome, reason, ok) = match exact {
        Some(stored) => {
            let contradictory = matches!(
                (&stored.owner, &report.owner),
                (Some(stored), Some(incoming)) if stored != incoming
            );
            if contradictory {
                ("owner_mismatch", Some("owner_mismatch"), false)
            } else {
                ("updated", None, true)
            }
        }
        None if same_id_elsewhere => ("created_cross_org_distinct", None, true),
        None => ("created", None, true),
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(ok)),
        field("status", s(if ok { "conforms" } else { "refused" })),
        field("outcome", s(outcome)),
        field(
            "reason",
            match reason {
                Some(reason) => s(reason),
                None => Value::Null,
            },
        ),
        field("rows_checked", n(rows.len() as u64)),
        field("applied_org", s(&report.org)),
        field("applied_id", s(&report.id)),
        field("cross_org_inert", b(same_id_elsewhere)),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ]))
}

fn required_string(object: &Value, key: &str, label: &str) -> Result<String> {
    match object.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Str(_)) => Err(format!(
            "session_pk_receipt: {label}.{key} must not be empty"
        )),
        Some(_) => Err(format!(
            "session_pk_receipt: {label}.{key} must be a string"
        )),
        None => Err(format!("session_pk_receipt: {label}.{key} is required")),
    }
}
