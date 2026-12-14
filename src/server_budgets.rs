//! Wave-6 F111 — per-MCP-server token budgets.
//!
//! An MCP call costs tokens. A single global cap cannot answer the question a
//! person actually has: *which* server spent them? This module keeps one
//! [`ServerBudget`] per server and makes every charge pass through [`admit`],
//! which either admits the charge or refuses it with a [`Receipt`].
//!
//! # Fails closed
//!
//! There is no path on which a charge is admitted without a matching budget.
//! A server name that does not match the selected budget, an already spent
//! ceiling, and an arithmetic overflow are all refusals — never panics, never
//! silent zero-cost admits, never a fallback to some other server's budget. A
//! refusal leaves `spent` untouched, so a denied call cannot nibble at the cap
//! it was denied against.
//!
//! # Receipts
//!
//! Both outcomes carry a receipt: the requested server, the cost asked for,
//! the ceiling, the balance before and after, and the reason. The caller can
//! record it, show it, or replay it; the module never needs to be trusted to
//! remember what it decided. `run` reports the same fields for every server,
//! and refuses the whole report if any stored balance is inconsistent.
//!
//! This module is deliberately std-only so it can be compiled and tested on
//! its own; the crate wires it in with `mod server_budgets;` in `lib.rs`.

use std::fmt::Write as _;

/// Why an admission went the way it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The charge fit and `spent` was advanced.
    Admitted,
    /// The server's ceiling was already spent, or this charge would cross it.
    Exhausted,
    /// The requested server does not own the supplied budget.
    UnknownServer,
    /// `spent + cost` cannot be represented; treated as exhausted.
    Overflow,
}

impl Reason {
    /// Stable, machine-readable spelling of this reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Exhausted => "exhausted",
            Self::UnknownServer => "unknown-server",
            Self::Overflow => "overflow",
        }
    }
}

/// The record of one admission decision.
///
/// Every field is measured at the point of decision. `spent_after` equals
/// `spent_before` on a refusal, which is what makes a receipt auditable: a
/// reader can tell that a refused call did not consume budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    /// The server the caller asked to charge.
    pub server: String,
    /// Tokens the caller asked to spend.
    pub cost: u64,
    /// The ceiling of the budget that was checked.
    pub ceiling: u64,
    /// Balance before the decision.
    pub spent_before: u64,
    /// Balance after the decision; unchanged when `allowed` is false.
    pub spent_after: u64,
    /// Whether the charge was admitted.
    pub allowed: bool,
    /// The reason for the decision.
    pub reason: Reason,
}

impl Receipt {
    /// True when the decision was a refusal of any kind.
    pub fn is_fail_closed(&self) -> bool {
        !self.allowed
    }
}

/// The token budget of one MCP server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerBudget {
    /// The server this budget belongs to.
    pub server: String,
    /// Maximum tokens this server may spend.
    pub ceiling: u64,
    /// Tokens already charged to this server.
    pub spent: u64,
}

impl ServerBudget {
    /// A fresh, unspent budget for `server`.
    pub fn new(server: impl Into<String>, ceiling: u64) -> Self {
        Self {
            server: server.into(),
            ceiling,
            spent: 0,
        }
    }

    /// Tokens left before the ceiling, saturating at zero.
    pub fn remaining(&self) -> u64 {
        self.ceiling.saturating_sub(self.spent)
    }

    /// True when no further tokens may be charged.
    pub fn exhausted(&self) -> bool {
        self.spent >= self.ceiling
    }
}

/// The outcome of one call to [`admit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// The charge was admitted; the receipt records the new balance.
    Admitted(Receipt),
    /// The charge was refused; the receipt records why and the balance is
    /// unchanged.
    Refused(Receipt),
}

impl Decision {
    /// Whether the charge was admitted.
    pub fn allowed(&self) -> bool {
        matches!(self, Self::Admitted(_))
    }

    /// The receipt carried by either outcome.
    pub fn receipt(&self) -> &Receipt {
        match self {
            Self::Admitted(receipt) | Self::Refused(receipt) => receipt,
        }
    }

    /// The reason carried by the receipt.
    pub fn reason(&self) -> Reason {
        self.receipt().reason
    }
}

/// Admit a `cost` charge for `server` against `budget`.
///
/// The caller must select the budget whose `server` matches the call. If it
/// does not, the call is refused as [`Reason::UnknownServer`] — a charge is
/// never allowed to land on some other server's budget. An already exhausted
/// ceiling, a charge that would cross it, and an overflowing addition are all
/// refusals. On refusal `budget.spent` is left exactly as it was.
pub fn admit(server: &str, cost: u64, budget: &mut ServerBudget) -> Decision {
    let mut receipt = Receipt {
        server: server.to_owned(),
        cost,
        ceiling: budget.ceiling,
        spent_before: budget.spent,
        spent_after: budget.spent,
        allowed: false,
        reason: Reason::Admitted,
    };

    if server != budget.server {
        receipt.reason = Reason::UnknownServer;
        return Decision::Refused(receipt);
    }

    if budget.exhausted() {
        receipt.reason = Reason::Exhausted;
        return Decision::Refused(receipt);
    }

    let total = match budget.spent.checked_add(cost) {
        Some(total) => total,
        None => {
            receipt.reason = Reason::Overflow;
            return Decision::Refused(receipt);
        }
    };

    if total > budget.ceiling {
        receipt.reason = Reason::Exhausted;
        return Decision::Refused(receipt);
    }

    budget.spent = total;
    receipt.spent_after = total;
    receipt.allowed = true;
    Decision::Admitted(receipt)
}

/// Input to [`run`]: the budgets to report, in display order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// One budget per MCP server.
    pub budgets: Vec<ServerBudget>,
}

/// Error returned when a stored budget cannot be reported safely.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    message: String,
}

impl Error {
    /// An error with a human-readable cause.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The cause.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

/// Result alias used by this module.
pub type Result<T> = std::result::Result<T, Error>;

/// A small JSON-shaped value so a budget report can be rendered without a
/// dependency on a JSON crate. Maps to `serde_json::Value` at the crate edge.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// JSON null.
    Null,
    /// JSON boolean.
    Bool(bool),
    /// JSON unsigned integer.
    Num(u64),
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

/// Report one row per server with its ceiling, spend, remaining tokens and
/// exhaustion state.
///
/// Fails closed: if any stored `spent` exceeds its `ceiling`, the whole report
/// is an error rather than a plausible-looking set of negative balances.
pub fn run(args: &Args) -> Result<Value> {
    let mut rows = Vec::with_capacity(args.budgets.len());
    for budget in &args.budgets {
        if budget.spent > budget.ceiling {
            return Err(Error::new(format!(
                "corrupt budget for {}: spent {} exceeds ceiling {}",
                budget.server, budget.spent, budget.ceiling
            )));
        }
        rows.push(Value::Obj(vec![
            ("server".to_owned(), Value::Str(budget.server.clone())),
            ("ceiling".to_owned(), Value::Num(budget.ceiling)),
            ("spent".to_owned(), Value::Num(budget.spent)),
            ("remaining".to_owned(), Value::Num(budget.remaining())),
            ("exhausted".to_owned(), Value::Bool(budget.exhausted())),
        ]));
    }

    Ok(Value::Obj(vec![
        (
            "schema".to_owned(),
            Value::Str("mn-server-budgets/1".to_owned()),
        ),
        ("servers".to_owned(), Value::Arr(rows)),
    ]))
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(n) => {
            let _ = write!(out, "{n}");
        }
        Value::Str(s) => write_json_string(s, out),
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

fn write_json_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}
