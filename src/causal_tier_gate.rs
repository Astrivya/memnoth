//! Wave-6 F85 — causal discovery engine: the bounded tier-and-backtest gate.
//!
//! The item's proof gate is "blind backtest top path equals the accepted fix
//! at the bar". This module is the I/O-free core of that gate. It stamps each
//! supplied candidate with a text tier from evidence flags, refuses to fuse
//! a confidence value into a tier, and reports blind-backtest top-path
//! agreement with its denominator. It never claims the bar is met.
//!
//! The contract enforced here:
//!
//! - temporal association alone earns `CORRELATED`; a typed path plus a run
//!   confounder checklist earns `PLAUSIBLE-PATH`; a named flip under a
//!   non-flipping placebo earns `CAUSATION-SUPPORTED`; a run that does not
//!   flip earns `REFUTED-BY-INTERVENTION`; no association is `INSUFFICIENT`;
//! - tier upgrades are monotonic in evidence and never inferred from a
//!   confidence value, so no scalar is fused into the order;
//! - the ranking is by tier, then by fewer open confounders, then by id;
//! - the receipt reconciles the tier counts with the candidate count.
//!
//! [`run`] reads `{"candidates": [{"id", "in_window", "cochange",
//! "typed_path", "confounders_run", "open_confounders", "intervention_run",
//! "flipped", "placebo_nonflip", "confidence"}], "backtest": [{"case",
//! "top_path", "accepted_fix"}]}` and returns one named receipt, or an error
//! and no receipt on malformed input.
//!
//! Pure over its arguments: no repository, git, test runs, clock or network.
//! Self-contained (standard library only) so a test can include it by path
//! before any `lib.rs` wiring is applied.

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-causal-tier-gate/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// A tier and the evidence rule that earned it. Tiers are text, never icons.
struct Stamp {
    tier: &'static str,
    rank: u8,
    reason: &'static str,
}

/// Assign a tier from evidence flags only. The caller's confidence value is
/// deliberately not passed in: it cannot influence the tier.
fn stamp(
    in_window: bool,
    cochange: bool,
    typed_path: bool,
    confounders_run: bool,
    intervention_run: bool,
    flipped: bool,
    placebo_nonflip: bool,
) -> Stamp {
    if !in_window && !cochange {
        return Stamp {
            tier: "INSUFFICIENT",
            rank: 4,
            reason: "no-temporal-association",
        };
    }

    let (mut tier, mut rank, mut reason) = ("CORRELATED", 2_u8, "temporal-association");
    if typed_path && confounders_run {
        tier = "PLAUSIBLE-PATH";
        rank = 1;
        reason = "mechanism-path";
    }
    if intervention_run {
        if !flipped {
            tier = "REFUTED-BY-INTERVENTION";
            rank = 3;
            reason = "intervention-no-flip";
        } else if rank == 1 && placebo_nonflip {
            tier = "CAUSATION-SUPPORTED";
            rank = 0;
            reason = "intervention-flip";
        } else if !placebo_nonflip {
            reason = "placebo-flipped";
        }
    }
    Stamp { tier, rank, reason }
}

/// Decide all candidates and the blind backtest, returning the receipt.
///
/// Accepted shape: `{"candidates": [{"id", "in_window", "cochange",
/// "typed_path", "confounders_run", "open_confounders", "intervention_run",
/// "flipped", "placebo_nonflip", "confidence"}], "backtest": [{"case",
/// "top_path", "accepted_fix"}]}`.
///
/// `confidence` is validated but never read by [`stamp`]; `confidence_fused`
/// is always false. `top_path_num` / `top_path_den` count backtest cases whose
/// top path equals the accepted fix, and are null when no case was supplied.
///
/// # Errors
///
/// Returns an error and emits no receipt when a required field is missing or
/// malformed, when a flag is not a boolean, when `open_confounders` is not a
/// non-negative integer, when `confidence` is outside `[0, 1]`, or when a
/// backtest field is blank. Each error names the offending row and field.
pub fn run(args: &Value) -> Result<Value> {
    let candidates = match get(args, "candidates") {
        Some(value) => array_field(value, "candidates")?,
        None => return Err("missing 'candidates' array".to_owned()),
    };
    let backtest = match get(args, "backtest") {
        Some(value) => array_field(value, "backtest")?,
        None => return Err("missing 'backtest' array".to_owned()),
    };

    let mut decided: Vec<(String, Stamp, u64)> = Vec::with_capacity(candidates.len());
    let (mut correlated, mut plausible, mut supported, mut refuted, mut insufficient) =
        (0_u64, 0_u64, 0_u64, 0_u64, 0_u64);
    for (index, candidate) in candidates.iter().enumerate() {
        let at = format!("candidates[{index}]");
        if !matches!(candidate, Value::Obj(_)) {
            return Err(format!("{at} must be an object"));
        }
        let id = nonblank_str(get(candidate, "id"), &format!("{at}.id"))?.to_owned();
        let flag = |name: &str| -> Result<bool> {
            bool_field(get(candidate, name), &format!("{at}.{name}"))
        };
        let in_window = flag("in_window")?;
        let cochange = flag("cochange")?;
        let typed_path = flag("typed_path")?;
        let confounders_run = flag("confounders_run")?;
        let intervention_run = flag("intervention_run")?;
        let flipped = flag("flipped")?;
        let placebo_nonflip = flag("placebo_nonflip")?;
        let open_confounders = match get(candidate, "open_confounders") {
            Some(Value::Num(number)) => *number,
            _ => {
                return Err(format!(
                    "{at}.open_confounders must be a non-negative integer"
                ));
            }
        };
        if let Some(value) = get(candidate, "confidence") {
            number_in_unit(value, &format!("{at}.confidence"))?;
        }

        let result = stamp(
            in_window,
            cochange,
            typed_path,
            confounders_run,
            intervention_run,
            flipped,
            placebo_nonflip,
        );
        match result.tier {
            "CORRELATED" => correlated += 1,
            "PLAUSIBLE-PATH" => plausible += 1,
            "CAUSATION-SUPPORTED" => supported += 1,
            "REFUTED-BY-INTERVENTION" => refuted += 1,
            _ => insufficient += 1,
        }
        decided.push((id, result, open_confounders));
    }

    decided.sort_by(|(a_id, a_stamp, a_open), (b_id, b_stamp, b_open)| {
        a_stamp
            .rank
            .cmp(&b_stamp.rank)
            .then_with(|| a_open.cmp(b_open))
            .then_with(|| a_id.cmp(b_id))
    });

    let mut rows = Vec::with_capacity(decided.len());
    for (index, (id, result, open_confounders)) in decided.iter().enumerate() {
        rows.push(Value::Obj(vec![
            field("id", s(id)),
            field("rank", n(index as u64 + 1)),
            field("tier", s(result.tier)),
            field("reason", s(result.reason)),
            field("open_confounders", n(*open_confounders)),
        ]));
    }

    let mut agreement = 0_u64;
    for (index, case) in backtest.iter().enumerate() {
        let at = format!("backtest[{index}]");
        if !matches!(case, Value::Obj(_)) {
            return Err(format!("{at} must be an object"));
        }
        let top = nonblank_str(get(case, "top_path"), &format!("{at}.top_path"))?;
        let accepted = nonblank_str(get(case, "accepted_fix"), &format!("{at}.accepted_fix"))?;
        // The case name is recorded for readability but is not part of the
        // comparison.
        nonblank_str(get(case, "case"), &format!("{at}.case"))?;
        if top == accepted {
            agreement += 1;
        }
    }

    let count = candidates.len() as u64;
    let reconciled = count == correlated + plausible + supported + refuted + insufficient;
    let (top_num, top_den) = if backtest.is_empty() {
        (Value::Null, Value::Null)
    } else {
        (n(agreement), n(backtest.len() as u64))
    };

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("empty", b(candidates.is_empty() && backtest.is_empty())),
        field("count", n(count)),
        field("correlated", n(correlated)),
        field("plausible_path", n(plausible)),
        field("causation_supported", n(supported)),
        field("refuted_by_intervention", n(refuted)),
        field("insufficient", n(insufficient)),
        field("confidence_fused", b(false)),
        field("reconciled", b(reconciled)),
        field("top_path_num", top_num),
        field("top_path_den", top_den),
        field("candidates", Value::Arr(rows)),
    ]))
}

/// One field of a JSON object, kept in insertion order.
fn field(name: &str, value: Value) -> (String, Value) {
    (name.to_owned(), value)
}

fn s(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn n(value: u64) -> Value {
    Value::Num(value)
}

fn b(value: bool) -> Value {
    Value::Bool(value)
}

/// Read an object field by name.
fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Obj(fields) => fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}

fn nonblank_str<'a>(value: Option<&'a Value>, what: &str) -> Result<&'a str> {
    match value {
        Some(Value::Str(text)) if !text.trim().is_empty() => Ok(text),
        _ => Err(format!("{what} must be a non-empty string")),
    }
}

fn bool_field(value: Option<&Value>, what: &str) -> Result<bool> {
    match value {
        Some(Value::Bool(flag)) => Ok(*flag),
        _ => Err(format!("{what} must be a boolean")),
    }
}

fn number_in_unit(value: &Value, what: &str) -> Result<f64> {
    let number = match value {
        Value::Num(number) => *number as f64,
        Value::Float(number) => *number,
        _ => return Err(format!("{what} must be a number")),
    };
    if !number.is_finite() || !(0.0..=1.0).contains(&number) {
        return Err(format!("{what} must be a finite number in [0, 1]"));
    }
    Ok(number)
}

fn array_field<'a>(value: &'a Value, what: &str) -> Result<&'a [Value]> {
    match value {
        Value::Arr(items) => Ok(items),
        _ => Err(format!("{what} must be an array")),
    }
}

/// A small JSON-shaped value so a receipt can be rendered without a JSON
/// crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
    /// JSON floating-point number.
    Float(f64),
    /// JSON string.
    Str(String),
    /// JSON array.
    Arr(Vec<Value>),
    /// JSON object, insertion ordered.
    Obj(Vec<(String, Value)>),
}

impl Value {
    /// Render this value as compact JSON.
    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        write_json(self, &mut out);
        out
    }
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(number) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{number}");
        }
        Value::Float(number) => {
            use std::fmt::Write as _;
            let _ = write!(out, "{number}");
        }
        Value::Str(text) => write_json_string(text, out),
        Value::Arr(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Obj(fields) => {
            out.push('{');
            for (index, (key, val)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json_string(key, out);
                out.push(':');
                write_json(val, out);
            }
            out.push('}');
        }
    }
}

fn write_json_string(text: &str, out: &mut String) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
