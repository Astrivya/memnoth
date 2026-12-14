//! Wave-6 F144 — receipt tests for the team context API.
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands (another agent owns `lib.rs`). Once the module is
//! exported from the library, this file can switch to
//! `use memnoth::team_context_api::…` without changing any test body.
//!
//! Three receipts are checked: a listed scope is admitted, an unlisted scope
//! is refused, and an eval mismatch is named with its denominator.

#[path = "../src/team_context_api.rs"]
mod team_context_api;

use serde_json::json;
use team_context_api::{EvalCase, Policy, admit, run, run_evals};

fn policy() -> Policy {
    Policy {
        allowed_scopes: vec!["context:read".to_string(), "context:search".to_string()],
    }
}

fn evals() -> Vec<EvalCase> {
    vec![
        EvalCase {
            id: "rotation-note".to_string(),
            expected: "rotation uses a 90 day window".to_string(),
            actual: "rotation uses a 90 day window".to_string(),
        },
        EvalCase {
            id: "retry-note".to_string(),
            expected: "retry uses exponential backoff".to_string(),
            actual: "retry uses exponential backoff".to_string(),
        },
    ]
}

/// A scope the policy lists is admitted — directly through [`admit`] and on
/// the [`run`] receipt, which also carries the eval report beside the
/// decision.
#[test]
fn listed_scope_admitted() {
    assert!(admit(&policy(), "context:read"));
    assert!(admit(&policy(), "context:search"));

    let value = run(&json!({
        "policy": {"allowed_scopes": ["context:read", "context:search"]},
        "scope": "context:read",
        "evals": [
            {"id": "rotation-note",
             "expected": "rotation uses a 90 day window",
             "actual": "rotation uses a 90 day window"},
            {"id": "retry-note",
             "expected": "retry uses exponential backoff",
             "actual": "retry uses exponential backoff"},
        ],
    }))
    .expect("a listed scope with a well-formed suite answers");
    assert_eq!(value["schema"], "mn-team-context-api/1");
    assert_eq!(value["admitted"], true);
    assert_eq!(value["status"], "admitted");
    assert_eq!(value["scope"], "context:read");
    assert_eq!(value["evals"]["passed"], 2);
    assert_eq!(value["evals"]["total"], 2);
    assert_eq!(value["evals"]["summary"], "2/2 passed");
}

/// A scope the policy does not list is refused — including an empty scope and
/// a padded lookalike of a listed one. The refusal is a receipt, not an
/// error, and the eval report is still carried on it.
#[test]
fn unlisted_scope_refused() {
    assert!(!admit(&policy(), "context:admin"));
    assert!(!admit(&policy(), ""));
    assert!(!admit(&policy(), " context:read"), "matching is exact");
    assert!(!admit(
        &Policy {
            allowed_scopes: Vec::new()
        },
        "context:read"
    ));

    let value = run(&json!({
        "policy": {"allowed_scopes": ["context:read", "context:search"]},
        "scope": "context:admin",
        "evals": [
            {"id": "rotation-note",
             "expected": "rotation uses a 90 day window",
             "actual": "rotation uses a 90 day window"},
        ],
    }))
    .expect("a refusal is a receipt, not an error");
    assert_eq!(value["admitted"], false);
    assert_eq!(value["status"], "refused");
    assert_eq!(value["scope"], "context:admin");
    assert_eq!(
        value["allowed_scopes"],
        json!(["context:read", "context:search"])
    );
    assert_eq!(value["evals"]["passed"], 1);
    assert_eq!(value["evals"]["total"], 1);
}

/// An eval mismatch is named with its denominator: the pass count is always
/// reported against the total, the failing case appears by id with both
/// answers kept, and the mismatch stays visible through [`run`] too.
#[test]
fn eval_mismatch_named_with_denominator() {
    let mut cases = evals();
    cases.push(EvalCase {
        id: "greeting-note".to_string(),
        expected: "hello".to_string(),
        actual: "goodbye".to_string(),
    });

    let report = run_evals(&cases);
    assert_eq!(report["passed"], 2);
    assert_eq!(report["total"], 3);
    assert_eq!(report["denominator"], 3);
    assert_eq!(report["failed"], 1);
    assert_eq!(report["summary"], "2/3 passed");

    let mismatches = report["mismatches"].as_array().expect("mismatches list");
    assert_eq!(mismatches.len(), 1);
    assert_eq!(mismatches[0]["id"], "greeting-note");
    assert_eq!(mismatches[0]["expected"], "hello");
    assert_eq!(mismatches[0]["actual"], "goodbye");

    let results = report["results"].as_array().expect("results list");
    assert_eq!(results.len(), 3, "every case is reported, pass or fail");
    assert_eq!(results[2]["id"], "greeting-note");
    assert_eq!(results[2]["passed"], false);
    assert!(
        report.to_string().contains("greeting-note"),
        "the mismatch is named on the wire, never hidden"
    );

    let value = run(&json!({
        "allowed_scopes": ["context:read"],
        "scope": "context:read",
        "evals": [
            {"id": "greeting-note", "expected": "hello", "actual": "goodbye"},
        ],
    }))
    .expect("an admitted call with a failing eval still answers");
    assert_eq!(value["admitted"], true);
    assert_eq!(value["evals"]["passed"], 0);
    assert_eq!(value["evals"]["denominator"], 1);
    assert_eq!(value["evals"]["mismatches"][0]["id"], "greeting-note");
}
