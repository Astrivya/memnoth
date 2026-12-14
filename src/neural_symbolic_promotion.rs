//! Wave-6 F82 — neural-symbolic graph: the bounded promotion gate.
//!
//! The item's proof gate is "zero confidence-laundered promotions". This
//! module is the I/O-free core of that gate. It decides, from caller-supplied
//! verifier verdicts, whether a proposed claim may become a graph edge and at
//! which tier — never from its proposal score.
//!
//! The contract enforced here:
//!
//! - a claim with no PROVEN verdict stays at tier `proposed` / resolution
//!   `candidate` whatever its score, including the highest one;
//! - promotion requires a named verifier's PROVEN verdict carrying a tier and
//!   a resolution; the promoted edge is stamped at the verifier's tier;
//! - conflicting PROVEN and REFUTED verdicts abstain with `needs-human`
//!   rather than promote by vote count;
//! - a REFUTED claim is tombstoned by its id and counted under `refuted`;
//! - the receipt reconciles `offered = proven + refuted + abstained +
//!   pending` and reports any promotion lacking a verifier proof.
//!
//! [`run`] reads `{"claims": [{"claim_id", "score", "tombstoned",
//! "verdicts": [{"verifier", "verdict", "tier", "resolution"}]}]}` and
//! returns one named receipt, or an error and no receipt on malformed input.
//!
//! Pure over its arguments: no files, network, clock, model or verifier runs.
//! Self-contained (standard library only) so a test can include it by path
//! before any `lib.rs` wiring is applied.

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-neural-symbolic-promotion/1";

/// Result type local to this module so [`run`] also compiles on its own with
/// plain `rustc`, without any workspace crate on the extern path.
pub type Result<T> = std::result::Result<T, String>;

/// A single verifier's disposal of a claim.
struct Verdict {
    verifier: String,
    verdict: String,
    tier: String,
    resolution: String,
}

/// The decided state of one claim, with the stamp it earns.
struct Decision {
    state: &'static str,
    tier: String,
    resolution: String,
    verifier: Option<String>,
    reason: &'static str,
}

/// Dispose one claim using only its verdicts. The score is deliberately not
/// read here: it cannot reach the tier, the resolution or the state.
fn decide(tombstoned: bool, verdicts: &[Verdict]) -> Decision {
    if tombstoned {
        return Decision {
            state: "refuted",
            tier: "proposed".to_owned(),
            resolution: "candidate".to_owned(),
            verifier: None,
            reason: "tombstoned",
        };
    }

    let mut proven: Option<&Verdict> = None;
    let mut refuted = false;
    for verdict in verdicts {
        match verdict.verdict.as_str() {
            "PROVEN" => {
                if proven.is_none() {
                    proven = Some(verdict);
                }
            }
            "REFUTED" => refuted = true,
            "ABSTAIN" => {}
            _ => unreachable!("verdicts are validated before decide"),
        }
    }

    if proven.is_some() && refuted {
        return Decision {
            state: "abstained",
            tier: "proposed".to_owned(),
            resolution: "candidate".to_owned(),
            verifier: None,
            reason: "conflicting-verdicts",
        };
    }
    if refuted {
        return Decision {
            state: "refuted",
            tier: "proposed".to_owned(),
            resolution: "candidate".to_owned(),
            verifier: None,
            reason: "definitive-negative",
        };
    }
    if let Some(proof) = proven {
        return Decision {
            state: "proven",
            tier: proof.tier.clone(),
            resolution: proof.resolution.clone(),
            verifier: Some(proof.verifier.clone()),
            reason: "verifier-proof",
        };
    }
    Decision {
        state: "pending",
        tier: "proposed".to_owned(),
        resolution: "candidate".to_owned(),
        verifier: None,
        reason: "no-prover",
    }
}

/// Parse one claim row, naming the offending field on any refusal.
fn parse_claim(value: &Value, where_: &str) -> Result<(String, f64, bool, Vec<Verdict>)> {
    if !matches!(value, Value::Obj(_)) {
        return Err(format!("{where_} must be an object"));
    }
    let claim_id = nonblank_str(get(value, "claim_id"), &format!("{where_}.claim_id"))?;
    let score = match get(value, "score") {
        None => 0.0,
        Some(number) => number_in_unit(number, &format!("{where_}.score"))?,
    };
    let tombstoned = match get(value, "tombstoned") {
        None => false,
        Some(flag) => bool_field(flag, &format!("{where_}.tombstoned"))?,
    };

    let mut verdicts = Vec::new();
    if let Some(rows) = get(value, "verdicts") {
        let rows = array_field(rows, &format!("{where_}.verdicts"))?;
        for (index, row) in rows.iter().enumerate() {
            let at = format!("{where_}.verdicts[{index}]");
            let verifier =
                nonblank_str(get(row, "verifier"), &format!("{at}.verifier"))?.to_owned();
            let verdict = nonblank_str(get(row, "verdict"), &format!("{at}.verdict"))?;
            if !matches!(verdict, "PROVEN" | "REFUTED" | "ABSTAIN") {
                return Err(format!("{at}.verdict must be PROVEN, REFUTED or ABSTAIN"));
            }
            let tier = nonblank_str(get(row, "tier"), &format!("{at}.tier"))?.to_owned();
            let resolution =
                nonblank_str(get(row, "resolution"), &format!("{at}.resolution"))?.to_owned();
            verdicts.push(Verdict {
                verifier,
                verdict: verdict.to_owned(),
                tier,
                resolution,
            });
        }
    }

    Ok((claim_id.to_owned(), score, tombstoned, verdicts))
}

/// Decide every supplied claim and return the reconciliation receipt.
///
/// Accepted shape: `{"claims": [{"claim_id": string, "score": number in
/// [0, 1] (optional), "tombstoned": bool (optional), "verdicts":
/// [{"verifier", "verdict", "tier", "resolution"}] (optional)}]}`.
///
/// `confidence_laundered` counts promotions stamped without a named verifier;
/// this gate never produces one, so a high score with no PROVEN verdict still
/// leaves the claim at `candidate`. With no claims the counts are all zero and
/// the receipt is explicitly empty — no promotion is claimed.
///
/// # Errors
///
/// Returns an error and emits no receipt when `claims` is missing or not an
/// array, or when a claim or verdict field is missing or malformed. Each
/// error names the offending row and field.
pub fn run(args: &Value) -> Result<Value> {
    let claims = match get(args, "claims") {
        Some(value) => array_field(value, "claims")?,
        None => return Err("missing 'claims' array".to_owned()),
    };
    let mut rows = Vec::with_capacity(claims.len());
    let (mut proven, mut refuted, mut abstained, mut pending) = (0_u64, 0_u64, 0_u64, 0_u64);
    for (index, claim) in claims.iter().enumerate() {
        let (claim_id, score, tombstoned, verdicts) =
            parse_claim(claim, &format!("claims[{index}]"))?;
        let decision = decide(tombstoned, &verdicts);
        match decision.state {
            "proven" => proven += 1,
            "refuted" => refuted += 1,
            "abstained" => abstained += 1,
            _ => pending += 1,
        }
        rows.push(Value::Obj(vec![
            field("claim_id", s(&claim_id)),
            field("score", f(score)),
            field("state", s(decision.state)),
            field("tier", s(&decision.tier)),
            field("resolution", s(&decision.resolution)),
            field(
                "verifier",
                match decision.verifier {
                    Some(verifier) => s(&verifier),
                    None => Value::Null,
                },
            ),
            field("reason", s(decision.reason)),
        ]));
    }

    let offered = claims.len() as u64;
    // A promotion is legitimate only when it carries a named verifier. The
    // decided rows are re-read here so the guard is a check on the emitted
    // receipt, not merely a claim about the decision function.
    let confidence_laundered = count_laundered(&rows) as u64;
    let reconciled = offered == proven + refuted + abstained + pending;

    Ok(Value::Obj(vec![
        field("schema", s(SCHEMA)),
        field("empty", b(claims.is_empty())),
        field("offered", n(offered)),
        field("proven", n(proven)),
        field("refuted", n(refuted)),
        field("abstained", n(abstained)),
        field("pending", n(pending)),
        field("confidence_laundered", n(confidence_laundered)),
        field("reconciled", b(reconciled)),
        field("claims", Value::Arr(rows)),
    ]))
}

/// Count emitted promotions that lack a named verifier.
fn count_laundered(rows: &[Value]) -> usize {
    rows.iter()
        .filter(|row| {
            let state = get(row, "state");
            let verifier = get(row, "verifier");
            matches!(state, Some(Value::Str(text)) if text == "proven")
                && !matches!(verifier, Some(Value::Str(text)) if !text.is_empty())
        })
        .count()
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

fn f(value: f64) -> Value {
    Value::Float(value)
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

fn bool_field(value: &Value, what: &str) -> Result<bool> {
    match value {
        Value::Bool(flag) => Ok(*flag),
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
