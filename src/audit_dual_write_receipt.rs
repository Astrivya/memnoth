//! Wave-6 P0-11 — single audit writer: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it grades caller-supplied mutation records
//! against a narrow dual-write rule and returns a receipt. It never opens a
//! transaction, inserts an audit row, reaches a sink, names a real actor or
//! proves a gate passed. The caller supplies the lanes, actors, row counts and
//! sink state.
//!
//! The narrow rule mirrors the recorded single-writer contract. Every changing
//! mutation must carry a database audit row written on the mutation's own
//! transaction and a routed export half: with a configured destination the
//! export is queued; with none, the drop is counted and the database row stays
//! the record rather than being lost silently. The actor must be the caller,
//! not the target; a no-op mutation earns no row; a second hand-rolled audit
//! path and secret material in metadata are both refused. Lane names, actor
//! ids and row counts are caller-supplied data; no secret is held here.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-audit-dual-write/1";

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

/// One caller-described mutation and its audit evidence.
#[derive(Debug, Clone, PartialEq)]
struct Mutation {
    lane: String,
    db_row_written: bool,
    in_tx: bool,
    export_queued: bool,
    actor_is_caller: bool,
    rows_affected: u64,
    sink_enabled: bool,
    drops_counted: bool,
    hand_rolled: bool,
    metadata_has_secret: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Grade {
    lane: String,
    outcome: &'static str,
    reason: Option<&'static str>,
}

/// Neutral receipt: no mutation was supplied, so no lane was graded.
fn no_mutations() -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s("no mutation evidence")),
        field("lanes_checked", n(0)),
        field("first_reason", Value::Null),
        field("refusals", Value::Arr(Vec::new())),
        field("outcomes", Value::Arr(Vec::new())),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

/// Grade the caller's mutation rows against the dual-write rule.
///
/// Fields: `mutations`, an array of objects. Each object carries `lane`
/// (string), `db_row_written`, `in_tx`, `export_queued`, `actor_is_caller`,
/// `sink_enabled`, `drops_counted`, `hand_rolled` and `metadata_has_secret`
/// (booleans), and `rows_affected` (a number). An absent, null or empty array
/// yields the honest-empty receipt; a malformed row is a named error with no
/// receipt.
///
/// A refusal is named as `missing_db_row`, `not_in_transaction`,
/// `actor_not_caller`, `no_actual_change`, `hand_rolled_path`,
/// `secret_in_metadata`, `missing_export` or `silent_drop`. A conforming row
/// ends in `dual_written` (destination configured) or `db_only_counted_drop`
/// (no destination, drop counted, database row intact). These words describe
/// the supplied evidence; nothing is written or attributed here.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("audit_dual_write_receipt: arguments must be an object".to_owned());
    }
    let items = match args.get("mutations") {
        None | Some(Value::Null) => return Ok(no_mutations()),
        Some(Value::Arr(items)) if items.is_empty() => return Ok(no_mutations()),
        Some(Value::Arr(items)) => items,
        Some(_) => {
            return Err("audit_dual_write_receipt: 'mutations' must be an array".to_owned());
        }
    };

    let mut grades = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        grades.push(grade(&parse_mutation(
            item,
            &format!("mutations[{index}]"),
        )?));
    }

    let first_reason = grades.iter().find_map(|grade| grade.reason.map(s));
    let ok = first_reason.is_none();
    let refusals = Value::Arr(
        grades
            .iter()
            .filter_map(|grade| {
                grade.reason.map(|reason| {
                    Value::Obj(vec![
                        field("lane", s(&grade.lane)),
                        field("reason", s(reason)),
                    ])
                })
            })
            .collect(),
    );
    let outcomes = Value::Arr(
        grades
            .iter()
            .map(|grade| {
                Value::Obj(vec![
                    field("lane", s(&grade.lane)),
                    field("outcome", s(grade.outcome)),
                ])
            })
            .collect(),
    );

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(ok)),
        field("status", s(if ok { "conforms" } else { "refused" })),
        field("lanes_checked", n(grades.len() as u64)),
        field("first_reason", first_reason.unwrap_or(Value::Null)),
        field("refusals", refusals),
        field("outcomes", outcomes),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ]))
}

/// Apply the rule in the same order a writer would: database row on the
/// mutation's transaction, correct actor, an actual change, no second path, no
/// secret in metadata, then a routed or counted export half.
fn grade(m: &Mutation) -> Grade {
    let g = |lane: &str, outcome, reason| Grade {
        lane: lane.to_owned(),
        outcome,
        reason,
    };
    if !m.db_row_written {
        return g(&m.lane, "refused", Some("missing_db_row"));
    }
    if !m.in_tx {
        return g(&m.lane, "refused", Some("not_in_transaction"));
    }
    if !m.actor_is_caller {
        return g(&m.lane, "refused", Some("actor_not_caller"));
    }
    if m.rows_affected == 0 {
        return g(&m.lane, "refused", Some("no_actual_change"));
    }
    if m.hand_rolled {
        return g(&m.lane, "refused", Some("hand_rolled_path"));
    }
    if m.metadata_has_secret {
        return g(&m.lane, "refused", Some("secret_in_metadata"));
    }
    if m.sink_enabled {
        if m.export_queued {
            g(&m.lane, "dual_written", None)
        } else {
            g(&m.lane, "refused", Some("missing_export"))
        }
    } else if m.drops_counted {
        g(&m.lane, "db_only_counted_drop", None)
    } else {
        g(&m.lane, "refused", Some("silent_drop"))
    }
}

fn parse_mutation(value: &Value, label: &str) -> Result<Mutation> {
    if !matches!(value, Value::Obj(_)) {
        return Err(format!(
            "audit_dual_write_receipt: {label} must be an object"
        ));
    }
    Ok(Mutation {
        lane: required_string(value, "lane", label)?,
        db_row_written: required_bool(value, "db_row_written", label)?,
        in_tx: required_bool(value, "in_tx", label)?,
        export_queued: required_bool(value, "export_queued", label)?,
        actor_is_caller: required_bool(value, "actor_is_caller", label)?,
        rows_affected: required_num(value, "rows_affected", label)?,
        sink_enabled: required_bool(value, "sink_enabled", label)?,
        drops_counted: required_bool(value, "drops_counted", label)?,
        hand_rolled: required_bool(value, "hand_rolled", label)?,
        metadata_has_secret: required_bool(value, "metadata_has_secret", label)?,
    })
}

fn required_string(object: &Value, key: &str, label: &str) -> Result<String> {
    match object.get(key) {
        Some(Value::Str(text)) if !text.is_empty() => Ok(text.clone()),
        Some(Value::Str(_)) => Err(format!(
            "audit_dual_write_receipt: {label}.{key} must not be empty"
        )),
        Some(_) => Err(format!(
            "audit_dual_write_receipt: {label}.{key} must be a string"
        )),
        None => Err(format!(
            "audit_dual_write_receipt: {label}.{key} is required"
        )),
    }
}

fn required_bool(object: &Value, key: &str, label: &str) -> Result<bool> {
    match object.get(key) {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!(
            "audit_dual_write_receipt: {label}.{key} must be a boolean"
        )),
        None => Err(format!(
            "audit_dual_write_receipt: {label}.{key} is required"
        )),
    }
}

fn required_num(object: &Value, key: &str, label: &str) -> Result<u64> {
    match object.get(key) {
        Some(Value::Num(value)) => Ok(*value),
        Some(_) => Err(format!(
            "audit_dual_write_receipt: {label}.{key} must be a number"
        )),
        None => Err(format!(
            "audit_dual_write_receipt: {label}.{key} is required"
        )),
    }
}
