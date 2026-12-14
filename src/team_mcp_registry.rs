//! Wave-6 F137 — team MCP registry: an approved catalog per team, where installing a
//! server is not the same as being allowed to call it.
//!
//! The team's approved catalog is the only source of call permission. A
//! principal may install or individually approve a server, and that fact is
//! carried on the receipt as evidence, but it never grants a call: a server
//! absent from the team catalog is refused at call time even when the
//! principal approved it. Every check emits a [`Receipt`] so a refused call is
//! auditable rather than silent.
//!
//! This module is intentionally `std`-only so it can be compiled and tested
//! before the CLI wiring lands. The parent owns the `pub mod team_mcp_registry;`
//! line in `src/lib.rs`; until then `tests/team_mcp_registry.rs` includes this
//! file by path.

use std::collections::BTreeSet;

/// Wire schema of the receipt this module emits.
pub const SCHEMA: &str = "mn-team-mcp-registry/1";

/// Outcome of a call-time admission check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The server is in the team's approved catalog and may be called.
    Admitted,
    /// The server is not team-approved; the call is refused.
    Refused,
}

impl Verdict {
    /// Stable snake-case name for the verdict.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::Refused => "refused",
        }
    }

    /// Whether the call is allowed to proceed.
    pub fn is_admitted(self) -> bool {
        matches!(self, Self::Admitted)
    }
}

/// Why a call was refused. Individual approval is deliberately absent: it is
/// evidence on the receipt, never a reason to admit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusalReason {
    /// The server is absent from the team's approved catalog.
    NotTeamApproved,
}

impl RefusalReason {
    /// Stable snake-case name for the refusal reason.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotTeamApproved => "not_team_approved",
        }
    }
}

/// Evidence emitted for every admission decision.
///
/// `principal_approved` and `team_approved` are recorded separately so a
/// refusal can show that install approval was present yet insufficient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// Schema label: `mn-team-mcp-registry/1`.
    pub schema: String,
    /// Server the call targeted.
    pub server: String,
    /// The call-time outcome.
    pub verdict: Verdict,
    /// Set when the verdict is [`Verdict::Refused`].
    pub reason: Option<RefusalReason>,
    /// Whether the principal had installed / individually approved the server.
    /// Evidence only: this never changes the verdict.
    pub principal_approved: bool,
    /// Whether the server was in the team catalog at decision time. This is
    /// the sole gate on calling.
    pub team_approved: bool,
}

impl Receipt {
    /// Whether the receipt records an admitted call.
    pub fn is_admitted(&self) -> bool {
        self.verdict.is_admitted()
    }

    /// Stable snake-case refusal reason, or `None` when admitted.
    pub fn reason_str(&self) -> Option<&'static str> {
        self.reason.map(RefusalReason::as_str)
    }
}

/// A call-time admission decision: the verdict plus its evidence receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    /// The call-time outcome.
    pub verdict: Verdict,
    /// Evidence for this decision.
    pub receipt: Receipt,
}

impl Decision {
    /// Whether the call is allowed to proceed.
    pub fn is_admitted(&self) -> bool {
        self.verdict.is_admitted()
    }
}

/// The per-team approved MCP catalog.
///
/// Membership is the only source of call permission: installing or
/// individually approving a server is not enough to call it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registry {
    approved: BTreeSet<String>,
}

impl Registry {
    /// Build a registry from the team's approved server names.
    pub fn new(approved: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            approved: approved.into_iter().map(Into::into).collect(),
        }
    }

    /// Whether the server is in the team's approved catalog.
    pub fn is_approved(&self, server: &str) -> bool {
        self.approved.contains(server)
    }

    /// Add a server to the team catalog (an operator action).
    pub fn approve(&mut self, server: impl Into<String>) {
        self.approved.insert(server.into());
    }

    /// Iterate the approved server names in stable order.
    pub fn approved(&self) -> impl Iterator<Item = &str> {
        self.approved.iter().map(String::as_str)
    }
}

/// Decide whether `server` may be CALLED for this principal.
///
/// The team catalog is the sole gate. `principal_approved` records that the
/// principal installed / individually approved the server, but install is not
/// call permission: an unapproved server is refused even when the principal
/// approved it. Every call emits a receipt.
pub fn admit(reg: &Registry, server: &str, principal_approved: bool) -> Decision {
    let team_approved = reg.is_approved(server);
    let verdict = if team_approved {
        Verdict::Admitted
    } else {
        Verdict::Refused
    };
    let reason = if team_approved {
        None
    } else {
        Some(RefusalReason::NotTeamApproved)
    };

    Decision {
        verdict,
        receipt: Receipt {
            schema: SCHEMA.to_string(),
            server: server.to_string(),
            verdict,
            reason,
            principal_approved,
            team_approved,
        },
    }
}
