//! Receipt tests for F137 — team MCP registry.
//!
//! The module is included by path because another change owns the
//! `pub mod team_mcp_registry;` line in `src/lib.rs`. Once that line lands,
//! switch to `use memnoth::team_mcp_registry::…` without changing any test body.
//!
//! The three cases pin the contract that matters: an approved server is
//! admitted, an unapproved server is refused at call time, and a principal's
//! install approval never grants a call.

#[path = "../src/team_mcp_registry.rs"]
mod team_mcp_registry;

use team_mcp_registry::{RefusalReason, Registry, SCHEMA, Verdict, admit};

fn team_registry() -> Registry {
    Registry::new(["github", "linear"])
}

#[test]
fn approved_server_admitted_with_receipt() {
    let reg = team_registry();

    let decision = admit(&reg, "github", false);

    assert_eq!(decision.verdict, Verdict::Admitted);
    assert_eq!(decision.verdict.as_str(), "admitted");
    assert!(decision.is_admitted());
    let receipt = decision.receipt;
    assert_eq!(receipt.schema, SCHEMA);
    assert_eq!(receipt.server, "github");
    assert_eq!(receipt.verdict, Verdict::Admitted);
    assert!(receipt.is_admitted());
    assert!(receipt.team_approved);
    assert!(!receipt.principal_approved);
    assert_eq!(receipt.reason, None);
    assert_eq!(receipt.reason_str(), None);
}

#[test]
fn unapproved_server_refused_at_call_with_receipt() {
    let reg = team_registry();

    // The server is absent from the team catalog, so the call is refused even
    // though nobody is claiming the principal approved it.
    let decision = admit(&reg, "random-tool", false);

    assert_eq!(decision.verdict, Verdict::Refused);
    assert_eq!(decision.verdict.as_str(), "refused");
    assert!(!decision.is_admitted());
    let receipt = decision.receipt;
    assert_eq!(receipt.schema, SCHEMA);
    assert_eq!(receipt.server, "random-tool");
    assert_eq!(receipt.verdict, Verdict::Refused);
    assert!(!receipt.is_admitted());
    assert!(!receipt.team_approved);
    assert!(!receipt.principal_approved);
    assert_eq!(receipt.reason, Some(RefusalReason::NotTeamApproved));
    assert_eq!(receipt.reason_str(), Some("not_team_approved"));
}

#[test]
fn install_does_not_grant_call() {
    let reg = team_registry();

    // The principal installed / individually approved `random-tool`, but that
    // is evidence on the receipt, not permission. The team catalog still
    // refuses the call.
    let decision = admit(&reg, "random-tool", true);

    assert_eq!(decision.verdict, Verdict::Refused);
    assert!(!decision.is_admitted());
    let receipt = decision.receipt;
    assert!(receipt.principal_approved, "install approval is recorded");
    assert!(!receipt.team_approved, "team did not approve the server");
    assert_eq!(receipt.verdict, Verdict::Refused);
    assert_eq!(receipt.reason, Some(RefusalReason::NotTeamApproved));

    // The same approval on a team-approved server is admitted and shows both
    // flags set — proof the two concepts are tracked independently.
    let allowed = admit(&reg, "github", true);
    assert!(allowed.is_admitted());
    assert!(allowed.receipt.principal_approved);
    assert!(allowed.receipt.team_approved);

    // Only a change to the team catalog — an operator action, not an install —
    // promotes the server to callable. The catalog stays enumerable in stable
    // order for audit.
    let mut operator = team_registry();
    operator.approve("random-tool");
    assert!(operator.is_approved("random-tool"));
    assert_eq!(
        operator.approved().collect::<Vec<_>>(),
        vec!["github", "linear", "random-tool"]
    );
    assert!(admit(&operator, "random-tool", false).is_admitted());
}
