//! F111 — receipt tests for per-MCP-server token budgets.
//!
//! The module is included by path so these tests compile with a plain `rustc
//! --test` as well as under `cargo test`. No existing crate file is modified.

// The test exercises the admission path; the reporting path is compiled here
// too, so allow dead code for the parts this file does not call.
#[allow(dead_code)]
#[path = "../src/server_budgets.rs"]
mod server_budgets;

use server_budgets::{Decision, Reason, ServerBudget};

#[test]
fn admit_within_ceiling_increments_spent_and_returns_receipt() {
    let mut budget = ServerBudget::new("filesystem", 100);

    let decision = server_budgets::admit("filesystem", 40, &mut budget);

    assert!(decision.allowed());
    assert_eq!(decision.reason(), Reason::Admitted);
    let receipt = decision.receipt();
    assert_eq!(receipt.server, "filesystem");
    assert_eq!(receipt.cost, 40);
    assert_eq!(receipt.ceiling, 100);
    assert_eq!(receipt.spent_before, 0);
    assert_eq!(receipt.spent_after, 40);
    assert!(receipt.allowed);
    assert!(!receipt.is_fail_closed());
    assert!(matches!(decision, Decision::Admitted(_)));
    assert_eq!(budget.spent, 40);
    assert_eq!(budget.remaining(), 60);
}

#[test]
fn refusal_at_exhaustion_carries_receipt_and_does_not_spend() {
    let mut budget = ServerBudget::new("search", 50);
    budget.spent = 45;

    let decision = server_budgets::admit("search", 10, &mut budget);

    assert!(!decision.allowed());
    assert_eq!(decision.reason(), Reason::Exhausted);
    let receipt = decision.receipt();
    assert_eq!(receipt.server, "search");
    assert_eq!(receipt.cost, 10);
    assert_eq!(receipt.ceiling, 50);
    assert_eq!(receipt.spent_before, 45);
    assert_eq!(receipt.spent_after, 45, "a refused call must not spend");
    assert!(!receipt.allowed);
    assert!(receipt.is_fail_closed());
    assert!(matches!(decision, Decision::Refused(_)));
    assert_eq!(budget.spent, 45, "a refused call must not move the balance");
}

#[test]
fn unknown_server_fails_closed_with_receipt() {
    let mut budget = ServerBudget::new("filesystem", 100);

    let decision = server_budgets::admit("search", 1, &mut budget);

    assert!(!decision.allowed());
    assert_eq!(decision.reason(), Reason::UnknownServer);
    let receipt = decision.receipt();
    assert_eq!(receipt.server, "search");
    assert_eq!(receipt.cost, 1);
    assert_eq!(receipt.ceiling, 100);
    assert_eq!(receipt.spent_before, 0);
    assert_eq!(receipt.spent_after, 0);
    assert!(receipt.is_fail_closed());
    assert!(matches!(decision, Decision::Refused(_)));
    assert_eq!(budget.spent, 0, "a mismatched server must not spend");
}
