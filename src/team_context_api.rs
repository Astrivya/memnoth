//! Wave-6 F144 — team context API: an external tool consumes team context under
//! policy, and the eval suite that guards the answers is reported honestly.
//!
//! The gate is a [`Policy`]: a plain list of scopes an external caller may
//! use. [`admit`] is the whole decision — exact match against the listed
//! scopes, nothing more. An unlisted, empty or padded scope is refused; there
//! is no prefix expansion, no case folding and no default allow.
//!
//! The eval suite is [`run_evals`]: every [`EvalCase`] is compared
//! (`expected` vs `actual`) and reported with its denominator. A mismatch is
//! named by [`EvalCase::id`] with both values kept on the receipt — never
//! hidden, never averaged away. "2/3 passed" is the report, not "mostly
//! passing".
//!
//! [`run`] is the JSON entry point: it reads a policy, one requested scope
//! and an optional eval suite, and returns a receipt carrying the admission
//! decision plus the full eval report. A refusal and an eval mismatch are
//! data on that receipt, not errors; errors are reserved for malformed input
//! (a missing scope, a policy without `allowed_scopes`, an eval case without
//! string `id`/`expected`/`actual`).
//!
//! Pure over its arguments: no files, network, clock or model. This module is
//! self-contained (only `anyhow` and `serde_json`) so it can be included
//! straight from a test with `#[path]` before it is wired into `lib.rs`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Receipt schema tag for the JSON this module emits.
pub const SCHEMA: &str = "mn-team-context-api/1";

/// The scopes an external caller is allowed to use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policy {
    /// Scopes granted to the caller. Only these admit; see [`admit`].
    pub allowed_scopes: Vec<String>,
}

impl Policy {
    /// Read a [`Policy`] from a JSON object with an `allowed_scopes` array of
    /// strings. A missing or wrongly typed field is an error, not an empty
    /// policy: a caller that meant to grant nothing still has to say so.
    pub fn from_value(value: &Value) -> Result<Self> {
        let scopes = value
            .get("allowed_scopes")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("policy.allowed_scopes must be an array of strings"))?;
        let mut allowed_scopes = Vec::with_capacity(scopes.len());
        for (index, scope) in scopes.iter().enumerate() {
            allowed_scopes.push(
                scope
                    .as_str()
                    .ok_or_else(|| anyhow!("policy.allowed_scopes[{index}] must be a string"))?
                    .to_string(),
            );
        }
        Ok(Self { allowed_scopes })
    }
}

/// One eval case: the answer a caller expected and the answer it actually
/// got. A case passes only when the two are exactly equal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EvalCase {
    /// Stable name of the case. A mismatch is reported under this id.
    pub id: String,
    /// The answer the case expected.
    pub expected: String,
    /// The answer the case actually produced.
    pub actual: String,
}

/// Read one eval case from a JSON object, naming the field that is missing
/// or wrongly typed so a malformed suite fails loudly instead of silently
/// dropping a case.
fn eval_case_from_value(value: &Value, index: usize) -> Result<EvalCase> {
    let field = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("evals[{index}].{name} must be a string"))
            .map(str::to_string)
    };
    Ok(EvalCase {
        id: field("id")?,
        expected: field("expected")?,
        actual: field("actual")?,
    })
}

/// Whether `policy` admits `scope`.
///
/// Exact match only: `scope` must be one of the policy's listed scopes,
/// byte for byte. An empty scope never admits, and a padded or mis-cased
/// lookalike of a listed scope does not admit either.
#[must_use]
pub fn admit(p: &Policy, scope: &str) -> bool {
    !scope.is_empty() && p.allowed_scopes.iter().any(|allowed| allowed == scope)
}

/// Run the eval suite and report it with its denominator.
///
/// The receipt carries `passed` beside `total` (also named `denominator`),
/// a `failed` count, a `summary` of the form `"2/3 passed"`, one result per
/// case in input order, and a `mismatches` list. Every mismatch names its
/// case by `id` and keeps both the expected and the actual answer: a failing
/// case is reported, never hidden behind the pass count.
#[must_use]
pub fn run_evals(cases: &[EvalCase]) -> Value {
    let mut passed = 0usize;
    let mut results = Vec::with_capacity(cases.len());
    let mut mismatches = Vec::new();
    for case in cases {
        let ok = case.expected == case.actual;
        if ok {
            passed += 1;
        } else {
            mismatches.push(json!({
                "id": case.id,
                "expected": case.expected,
                "actual": case.actual,
            }));
        }
        results.push(json!({
            "id": case.id,
            "passed": ok,
            "expected": case.expected,
            "actual": case.actual,
        }));
    }
    json!({
        "passed": passed,
        "total": cases.len(),
        "denominator": cases.len(),
        "failed": cases.len() - passed,
        "summary": format!("{passed}/{} passed", cases.len()),
        "results": results,
        "mismatches": mismatches,
    })
}

/// JSON entry point: decide admission for one external call and report the
/// eval suite beside the decision.
///
/// Accepted input is an object with a `scope` string, a `policy` object
/// holding `allowed_scopes` (or `allowed_scopes` at the top level), and an
/// optional `evals` array of `{id, expected, actual}` cases (`cases` is
/// accepted as an alias). A suite that is absent is reported as `0/0`, not
/// invented. The receipt echoes the requested scope and the granted scopes,
/// states `admitted`/`refused`, and carries the full [`run_evals`] report
/// under `evals` — a refused caller still sees its eval results, and an
/// admitted caller still sees its mismatches named.
///
/// # Errors
///
/// Returns an error for malformed input only: a missing or non-string
/// `scope`, a missing or non-string-list `allowed_scopes`, a non-array
/// `evals`, or an eval case with a missing or non-string field.
pub fn run(args: &Value) -> Result<Value> {
    let scope = args
        .get("scope")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing string 'scope'"))?;
    let policy = Policy::from_value(args.get("policy").unwrap_or(args))?;

    let mut cases = Vec::new();
    if let Some(evals) = args.get("evals").or_else(|| args.get("cases")) {
        let evals = evals
            .as_array()
            .ok_or_else(|| anyhow!("'evals' must be an array of cases"))?;
        for (index, case) in evals.iter().enumerate() {
            cases.push(eval_case_from_value(case, index)?);
        }
    }

    let admitted = admit(&policy, scope);
    Ok(json!({
        "schema": SCHEMA,
        "admitted": admitted,
        "status": if admitted { "admitted" } else { "refused" },
        "scope": scope,
        "allowed_scopes": policy.allowed_scopes,
        "evals": run_evals(&cases),
    }))
}
