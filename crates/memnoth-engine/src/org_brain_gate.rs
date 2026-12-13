//! Fail-closed gate for querying a governed organisation memory namespace.
//!
//! The gate decides only whether a caller may query an organisation brain
//! owned by another (or the same) organisation. It grants nothing on its
//! own: callers still apply their own authorisation, retrieval dials, and
//! receipt accounting after this check passes.
//!
//! Consent must be active for every allowed path. A same-organisation query
//! needs consent alone; a cross-organisation query additionally needs
//! federation. Blank organisation ids (empty, or whitespace only) are
//! refused, and every refused combination yields [`QueryScope::Denied`].
//! Organisation ids are compared exactly, after trimming surrounding
//! whitespace.
//!
//! Everything here is pure: no I/O, no clocks, no storage.

/// The scope a query is permitted under, or the reason it is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QueryScope {
    /// Caller and owner are the same organisation, with consent active.
    OwnOrg,
    /// Caller and owner differ, with consent active and federation enabled.
    FederatedOrg,
    /// The query is refused: no consent, a blank id, or a cross-organisation
    /// query without federation.
    Denied,
}

impl QueryScope {
    /// True when this scope permits the query to proceed.
    pub fn allows_query(&self) -> bool {
        matches!(self, Self::OwnOrg | Self::FederatedOrg)
    }

    /// Lowercase name: `own_org`, `federated_org`, or `denied`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OwnOrg => "own_org",
            Self::FederatedOrg => "federated_org",
            Self::Denied => "denied",
        }
    }
}

impl std::fmt::Display for QueryScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Derive the [`QueryScope`] for a caller querying an owner organisation's
/// brain.
///
/// Fail-closed rules, in order:
///
/// - a blank caller or owner id is [`QueryScope::Denied`];
/// - inactive consent is [`QueryScope::Denied`], whatever the ids;
/// - identical ids (after trimming) are [`QueryScope::OwnOrg`], whether or
///   not federation is enabled;
/// - differing ids are [`QueryScope::FederatedOrg`] only when `federated`
///   is true, and [`QueryScope::Denied`] otherwise.
pub fn query_scope_for(
    caller_org: &str,
    owner_org: &str,
    consent_active: bool,
    federated: bool,
) -> QueryScope {
    let caller_org = caller_org.trim();
    let owner_org = owner_org.trim();
    if caller_org.is_empty() || owner_org.is_empty() || !consent_active {
        return QueryScope::Denied;
    }
    if caller_org == owner_org {
        QueryScope::OwnOrg
    } else if federated {
        QueryScope::FederatedOrg
    } else {
        QueryScope::Denied
    }
}

/// True when `caller_org` may query `owner_org`'s organisation brain.
///
/// Equivalent to `query_scope_for(...).allows_query()`: same-organisation
/// queries need active consent, cross-organisation queries need active
/// consent and federation, and blank ids are always refused.
pub fn may_query_org_brain(
    caller_org: &str,
    owner_org: &str,
    consent_active: bool,
    federated: bool,
) -> bool {
    query_scope_for(caller_org, owner_org, consent_active, federated).allows_query()
}
