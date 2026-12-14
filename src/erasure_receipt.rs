//! Wave-6 P0-16 — erasure and retention foundation: CLI-side receipt checker.
//!
//! This is a CLI-side receipt checker over caller-supplied evidence. It is not
//! the cloud enforcement path: it grades a caller-supplied purge plan against
//! a narrow honesty rule and returns a receipt. It never deletes a record,
//! anonymises a link, hangs a tombstone, hashes an identifier or proves an
//! erasure drill passed. The caller measures lane counts, names lanes and
//! supplies the boundary text and certificate digest.
//!
//! The narrow rule mirrors the recorded erasure-plan contract. Backups are
//! always labelled last and expire by retention, never purged now; a retained,
//! anonymised or backup lane may not claim a purge. Raw identifiers and the
//! free-text request reason never appear in the plan, which may carry only a
//! subject hash and a certificate digest. A lane the caller did not measure
//! may not be printed as zero, and a tombstone plus digest must stand beside
//! the plan so a restore cannot silently resurrect the subject. All lane
//! names, counts and digests are caller-supplied data.
//!
//! Std-only, with its own `Value` and `Result`, so it compiles and tests with
//! plain `rustc`; no workspace crate is read.

/// Schema tag carried by every receipt this module emits.
pub const SCHEMA: &str = "mn-erasure-receipt/1";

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

/// One caller-described purge lane. Counts and labels are supplied, not
/// measured or produced here.
#[derive(Debug, Clone, PartialEq)]
struct Lane {
    name: String,
    action: String,
    records_estimate: u64,
    measured: bool,
    label_claims_purged: bool,
}

/// Neutral receipt: no plan was supplied, so nothing was graded.
fn no_plan() -> Value {
    Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(false)),
        field("status", s("no plan evidence")),
        field("outcome", Value::Null),
        field("reason", Value::Null),
        field("lanes_checked", n(0)),
        field("purge_now_records", n(0)),
        field("backups_expire_only", b(false)),
        field("checked", b(false)),
        field("receipt_only", b(true)),
    ])
}

/// Grade a caller-supplied purge plan against the erasure-honesty rule.
///
/// Fields: `plan`, an object with `subject_hash`, `certificate_digest` and
/// `backup_boundary` (strings), `has_raw_identifier`, `has_reason_text` and
/// `tombstone_present` (booleans), and `lanes` (an array of objects with
/// `lane` and `action` strings, `records_estimate` a number, and `measured`
/// and `label_claims_purged` booleans). An absent or null `plan` yields the
/// honest-empty receipt; a malformed field or unknown action is a named error
/// with no receipt.
///
/// A refusal is named as `raw_identifier_in_plan`, `reason_in_plan`,
/// `missing_subject_hash`, `missing_backup_boundary`, `missing_certificate_digest`,
/// `missing_tombstone`, `no_lanes`, `unmeasured_lane_zero_claim`,
/// `false_purge_claim`, `backup_purge_claim`, `missing_backups_lane` or
/// `backup_not_last`. A conforming plan ends in `plan_conforms`. These words
/// describe the supplied evidence; nothing is erased or retained here.
pub fn run(args: &Value) -> Result<Value> {
    if !matches!(args, Value::Obj(_)) {
        return Err("erasure_receipt: arguments must be an object".to_owned());
    }
    let plan = match args.get("plan") {
        None | Some(Value::Null) => return Ok(no_plan()),
        Some(Value::Obj(_)) => args.get("plan").expect("plan was checked above"),
        Some(_) => return Err("erasure_receipt: 'plan' must be an object".to_owned()),
    };

    let subject_hash = required_string(plan, "subject_hash", "plan")?;
    let certificate_digest = required_string(plan, "certificate_digest", "plan")?;
    let backup_boundary = required_string(plan, "backup_boundary", "plan")?;
    let has_raw_identifier = required_bool(plan, "has_raw_identifier", "plan")?;
    let has_reason_text = required_bool(plan, "has_reason_text", "plan")?;
    let tombstone_present = required_bool(plan, "tombstone_present", "plan")?;
    let lanes = parse_lanes(plan)?;

    let reason = if has_raw_identifier {
        Some("raw_identifier_in_plan")
    } else if has_reason_text {
        Some("reason_in_plan")
    } else if subject_hash.is_empty() {
        Some("missing_subject_hash")
    } else if backup_boundary.is_empty() {
        Some("missing_backup_boundary")
    } else if certificate_digest.is_empty() {
        Some("missing_certificate_digest")
    } else if !tombstone_present {
        Some("missing_tombstone")
    } else if lanes.is_empty() {
        Some("no_lanes")
    } else {
        grade_lanes(&lanes)
    };

    let purge_now_records = lanes
        .iter()
        .filter(|lane| lane.action == "purge_now")
        .fold(0u64, |sum, lane| sum.saturating_add(lane.records_estimate));
    let backups_expire_only = lanes
        .iter()
        .find(|lane| lane.name == "backups")
        .is_some_and(|lane| lane.action == "expire_by_retention");

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("ok", b(reason.is_none())),
        field(
            "status",
            s(if reason.is_none() {
                "conforms"
            } else {
                "refused"
            }),
        ),
        field(
            "outcome",
            s(if reason.is_none() {
                "plan_conforms"
            } else {
                "plan_refused"
            }),
        ),
        field("reason", reason.map(s).unwrap_or(Value::Null)),
        field("subject_hash", s(&subject_hash)),
        field("lanes_checked", n(lanes.len() as u64)),
        field("purge_now_records", n(purge_now_records)),
        field("backups_expire_only", b(backups_expire_only)),
        field("checked", b(true)),
        field("receipt_only", b(true)),
    ]))
}

/// Lane-order and action checks. The backups lane must be present, last and
/// expiring by retention; no lane the caller did not measure may read zero,
/// and no retained, anonymised or backup lane may claim a purge.
fn grade_lanes(lanes: &[Lane]) -> Option<&'static str> {
    for lane in lanes {
        if !lane.measured && lane.records_estimate == 0 {
            return Some("unmeasured_lane_zero_claim");
        }
        let not_purgeable = lane.action == "anonymise"
            || lane.action == "retain_under_legal_obligation"
            || lane.action == "expire_by_retention";
        if not_purgeable && lane.label_claims_purged {
            return Some("false_purge_claim");
        }
    }
    let Some(backups_index) = lanes.iter().position(|lane| lane.name == "backups") else {
        return Some("missing_backups_lane");
    };
    let backups = &lanes[backups_index];
    if backups.action == "purge_now" {
        return Some("backup_purge_claim");
    }
    if backups_index + 1 != lanes.len() {
        return Some("backup_not_last");
    }
    None
}

fn parse_lanes(plan: &Value) -> Result<Vec<Lane>> {
    let items = match plan.get("lanes") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Arr(items)) => items,
        Some(_) => return Err("erasure_receipt: 'lanes' must be an array".to_owned()),
    };
    let mut lanes = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let label = format!("lanes[{index}]");
        if !matches!(item, Value::Obj(_)) {
            return Err(format!("erasure_receipt: {label} must be an object"));
        }
        let action = required_string(item, "action", &label)?;
        if ![
            "purge_now",
            "anonymise",
            "retain_under_legal_obligation",
            "expire_by_retention",
        ]
        .contains(&action.as_str())
        {
            return Err(format!(
                "erasure_receipt: {label} has unknown action '{action}'"
            ));
        }
        lanes.push(Lane {
            name: required_string(item, "lane", &label)?,
            action,
            records_estimate: required_num(item, "records_estimate", &label)?,
            measured: required_bool(item, "measured", &label)?,
            label_claims_purged: required_bool(item, "label_claims_purged", &label)?,
        });
    }
    Ok(lanes)
}

fn required_string(object: &Value, key: &str, label: &str) -> Result<String> {
    match object.get(key) {
        Some(Value::Str(text)) => Ok(text.clone()),
        Some(_) => Err(format!("erasure_receipt: {label}.{key} must be a string")),
        None => Err(format!("erasure_receipt: {label}.{key} is required")),
    }
}

fn required_bool(object: &Value, key: &str, label: &str) -> Result<bool> {
    match object.get(key) {
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("erasure_receipt: {label}.{key} must be a boolean")),
        None => Err(format!("erasure_receipt: {label}.{key} is required")),
    }
}

fn required_num(object: &Value, key: &str, label: &str) -> Result<u64> {
    match object.get(key) {
        Some(Value::Num(value)) => Ok(*value),
        Some(_) => Err(format!("erasure_receipt: {label}.{key} must be a number")),
        None => Err(format!("erasure_receipt: {label}.{key} is required")),
    }
}
