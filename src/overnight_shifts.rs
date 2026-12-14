//! Wave-6 F33 — overnight agent shifts: a brief gates the morning decision, and no
//! merge is ever performed overnight.
//!
//! A shift is one human-approved night of work whose single deliverable is a
//! morning brief. This module is the pure decision core: it answers two narrow
//! questions and nothing else —
//!
//! * given a morning brief, does a shift decision act ([`run_shift`])?
//! * is an overnight merge from a source allowed ([`merge_allowed`])?
//!
//! It is deliberately self-contained: it depends only on `anyhow` and
//! `serde_json`, reads no files, opens no vault, touches no network, and keeps
//! no state between calls. It can be compiled on its own or pulled into a test
//! directly with `#[path]`.
//!
//! # Rules
//!
//! * [`run_shift`] is fail-closed: with no brief it returns
//!   [`Decision::NoBrief`], so no action is taken. Nothing is inferred or
//!   defaulted in place of a brief. A present, non-empty brief yields
//!   [`Decision::Act`], meaning a morning decision *may* be considered — the
//!   caller still decides what that act is.
//! * [`merge_allowed`] is always `false`: there are zero overnight merges.
//!   Candidate branches produced by a shift are never merged by the shift.
//!   Accepting a candidate stays a separate human act in the morning. The
//!   source is accepted for call-site stability but never changes the answer.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-overnight-shifts/1";

/// What an overnight shift decides once its morning brief is reviewed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// A morning brief is present; the shift may act on it.
    Act,
    /// No brief exists; nothing may be done.
    NoBrief,
}

impl Decision {
    /// Stable string form of the decision, for receipts.
    pub fn as_str(&self) -> &'static str {
        match self {
            Decision::Act => "act",
            Decision::NoBrief => "no_brief",
        }
    }

    /// Whether this decision authorizes an action.
    pub fn acts(&self) -> bool {
        matches!(self, Decision::Act)
    }
}

/// Decide a shift's action from its morning brief.
///
/// No brief means no action — [`Decision::NoBrief`] — never an inferred or
/// default action. A present, non-empty brief yields [`Decision::Act`], which
/// only says a morning decision may be considered. This core does not itself
/// merge, publish, or accept any candidate.
pub fn run_shift(brief: Option<&str>) -> Decision {
    match brief {
        Some(brief) if !brief.trim().is_empty() => Decision::Act,
        _ => Decision::NoBrief,
    }
}

/// Whether an overnight merge from `src` is allowed.
///
/// Always `false`: there are zero overnight merges. `src` is accepted so a
/// call site can name the candidate it considered, but no source is ever
/// approved overnight — accepting a candidate is a separate human morning act.
pub fn merge_allowed(_src: &str) -> bool {
    false
}

/// CLI-shaped entry point: read `action` from a JSON object and return one
/// receipt.
///
/// Supported actions:
///
/// * `shift` — takes an optional `brief` string and returns the decision from
///   [`run_shift`]. A missing or `null` brief produces a `no_brief` receipt.
/// * `merge` — takes a `src` string and returns a refused receipt, because
///   [`merge_allowed`] is always false.
///
/// An unknown or missing action is a named error, so a bad call cannot be
/// mistaken for a healthy, acted shift.
pub fn run(args: &Value) -> Result<Value> {
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("overnight_shifts.run needs an 'action' string"))?;
    match action {
        "shift" => {
            let brief = args.get("brief").and_then(Value::as_str);
            let decision = run_shift(brief);
            Ok(json!({
                "kind": "overnight_shifts",
                "schema": SCHEMA,
                "action": "shift",
                "decision": decision.as_str(),
                "acted": decision.acts(),
            }))
        }
        "merge" => {
            let src = args
                .get("src")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("overnight_shifts.run merge needs a 'src' string"))?;
            let allowed = merge_allowed(src);
            Ok(json!({
                "kind": "overnight_shifts",
                "schema": SCHEMA,
                "action": "merge",
                "src": src,
                "allowed": allowed,
                "refused": !allowed,
                "reason": "overnight merges are never allowed",
            }))
        }
        other => Err(anyhow!("unknown overnight_shifts action: {other}")),
    }
}
