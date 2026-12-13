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

/// A receipt recording one gate decision: who queried whose brain, under
/// what scope, whether it was allowed, and when (`at_ms` is supplied by the
/// caller; this module keeps no clock of its own).
///
/// `digest` is the lowercase hex SHA-256 of the canonical preimage
/// `caller|owner|scope|allowed|at_ms`, built from the trimmed organisation
/// ids, [`QueryScope::as_str`], and `allowed` rendered as `true`/`false`.
/// Identical decisions at identical times therefore digest identically, and
/// any change to a field changes the digest.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QueryReceipt {
    /// Trimmed id of the organisation the caller acts for.
    pub caller_org: String,
    /// Trimmed id of the organisation that owns the queried brain.
    pub owner_org: String,
    /// Scope the gate decided for this query.
    pub scope: QueryScope,
    /// Whether the gate permits the query to proceed.
    pub allowed: bool,
    /// Caller-supplied instant the decision was made at, in milliseconds.
    pub at_ms: i64,
    /// Lowercase hex SHA-256 sealing the fields above.
    pub digest: String,
}

/// Build the [`QueryReceipt`] for a caller querying an owner organisation's
/// brain at `at_ms`.
///
/// `scope` and `allowed` come solely from [`query_scope_for`] — there is no
/// second decision path — with `allowed = scope != QueryScope::Denied`. The
/// stored ids are the trimmed inputs, matching how the gate compares them.
pub fn receipt_for(
    caller_org: &str,
    owner_org: &str,
    consent_active: bool,
    federated: bool,
    at_ms: i64,
) -> QueryReceipt {
    let scope = query_scope_for(caller_org, owner_org, consent_active, federated);
    let allowed = scope != QueryScope::Denied;
    let caller_org = caller_org.trim().to_string();
    let owner_org = owner_org.trim().to_string();
    let canonical = format!("{caller_org}|{owner_org}|{scope}|{allowed}|{at_ms}");
    use sha2::{Digest, Sha256};
    let digest = hex::encode(Sha256::digest(canonical.as_bytes()));
    QueryReceipt {
        caller_org,
        owner_org,
        scope,
        allowed,
        at_ms,
        digest,
    }
}

/// Render a [`QueryReceipt`] as deterministic plain text: three lines joined
/// by `\n`, with no trailing newline.
///
/// ```text
/// org-brain query caller=<caller_org> owner=<owner_org> scope=<scope> allowed=<true|false>
/// at_ms=<at_ms>
/// digest=<digest>
/// ```
///
/// `scope` is [`QueryScope::as_str`]; the caller/owner ids and digest are
/// taken verbatim from the receipt. Pure: identical receipts render
/// identically.
pub fn render_receipt_text(receipt: &QueryReceipt) -> String {
    format!(
        "org-brain query caller={} owner={} scope={} allowed={}\nat_ms={}\ndigest={}",
        receipt.caller_org,
        receipt.owner_org,
        receipt.scope.as_str(),
        receipt.allowed,
        receipt.at_ms,
        receipt.digest
    )
}

/// Render receipts as deterministic plain text, joining each
/// [`render_receipt_text`] output with `\n---\n` between receipts.
///
/// There is no trailing separator, a single receipt renders exactly as
/// [`render_receipt_text`] renders it, and an empty slice renders as the
/// empty string. Pure: identical receipts render identically.
pub fn render_receipts_text(receipts: &[QueryReceipt]) -> String {
    receipts
        .iter()
        .map(render_receipt_text)
        .collect::<Vec<_>>()
        .join("\n---\n")
}

/// True when every receipt in `receipts` was allowed.
///
/// Vacuously true for an empty slice: with no receipts there is no denial
/// to report. A single denied receipt makes the result false.
pub fn receipts_allow_all(receipts: &[QueryReceipt]) -> bool {
    receipts.iter().all(|receipt| receipt.allowed)
}

/// The receipts in `receipts` that were denied, in input order.
pub fn denied_receipts(receipts: &[QueryReceipt]) -> Vec<&QueryReceipt> {
    receipts.iter().filter(|receipt| !receipt.allowed).collect()
}

/// The number of denied receipts in `receipts`.
pub fn denial_count(receipts: &[QueryReceipt]) -> usize {
    receipts.iter().filter(|receipt| !receipt.allowed).count()
}

/// Render a one-line denial summary for `receipts`:
/// `receipts=<total> denied=<denied>`, with no trailing newline.
///
/// `<total>` is the slice length and `<denied>` is
/// [`denied_receipts`]`.len()`, so the summary composes the denied
/// filter rather than re-deriving it. Pure: identical receipts render
/// identically.
pub fn render_denial_summary_text(receipts: &[QueryReceipt]) -> String {
    format!(
        "receipts={} denied={}",
        receipts.len(),
        denied_receipts(receipts).len()
    )
}

#[cfg(test)]
mod tests {
    use super::{
        QueryReceipt, QueryScope, denial_count, denied_receipts, receipt_for, receipts_allow_all,
        render_denial_summary_text, render_receipt_text, render_receipts_text,
    };

    #[test]
    fn same_org_receipt_is_allowed_own_org() {
        let receipt = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        assert_eq!(receipt.caller_org, "org-a");
        assert_eq!(receipt.owner_org, "org-a");
        assert_eq!(receipt.scope, QueryScope::OwnOrg);
        assert!(receipt.allowed);
        assert_eq!(receipt.at_ms, 1_700_000_000_000);
    }

    #[test]
    fn denied_receipt_has_denied_scope() {
        let receipt = receipt_for("org-a", "org-b", true, false, 1_700_000_000_000);
        assert_eq!(receipt.scope, QueryScope::Denied);
        assert!(!receipt.allowed);
    }

    #[test]
    fn digest_matches_canonical_preimage() {
        let receipt = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        // SHA-256 hex of "org-a|org-a|own_org|true|1700000000000".
        assert_eq!(
            receipt.digest,
            "9c24e526710fb1aacbcfd98a22adcf2be26fc1ef6bba37bdfc2d1996b43d598b"
        );
    }

    #[test]
    fn digest_is_stable_across_calls() {
        let first = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        let second = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        assert_eq!(first, second);
        assert_eq!(first.digest, second.digest);
    }

    #[test]
    fn digest_differs_when_at_ms_differs() {
        let first = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        let second = receipt_for("org-a", "org-a", true, false, 1_700_000_000_001);
        assert_ne!(first.digest, second.digest);
    }

    #[test]
    fn render_receipt_text_matches_allowed_fixture_exactly() {
        let receipt = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        assert_eq!(
            render_receipt_text(&receipt),
            "org-brain query caller=org-a owner=org-a scope=own_org allowed=true\n\
             at_ms=1700000000000\n\
             digest=9c24e526710fb1aacbcfd98a22adcf2be26fc1ef6bba37bdfc2d1996b43d598b"
        );
    }

    #[test]
    fn render_receipt_text_matches_denied_fixture_exactly() {
        let receipt = receipt_for("org-a", "org-b", true, false, 1_700_000_000_000);
        assert_eq!(
            render_receipt_text(&receipt),
            "org-brain query caller=org-a owner=org-b scope=denied allowed=false\n\
             at_ms=1700000000000\n\
             digest=d935cd1dabd2065ff7286438dc0c7f69b4b44a4b1ddfabb23bcaf81314c14c46"
        );
    }

    #[test]
    fn receipts_allow_all_is_vacuously_true_when_empty() {
        assert!(receipts_allow_all(&[]));
    }

    #[test]
    fn receipts_allow_all_is_true_when_every_receipt_allowed() {
        let own = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        let federated = receipt_for("org-a", "org-b", true, true, 1_700_000_000_000);
        assert!(receipts_allow_all(&[own, federated]));
    }

    #[test]
    fn receipts_allow_all_is_false_when_any_receipt_denied() {
        let own = receipt_for("org-a", "org-a", true, false, 1_700_000_000_000);
        let denied = receipt_for("org-a", "org-b", true, false, 1_700_000_000_000);
        assert!(!receipts_allow_all(&[own.clone(), denied.clone()]));
        assert!(!receipts_allow_all(&[denied, own]));
    }

    #[test]
    fn denied_receipts_returns_denied_in_input_order() {
        let receipts = vec![
            receipt_for("org-a", "org-a", true, false, 1_700_000_000_000),
            receipt_for("org-a", "org-b", true, false, 1_700_000_000_001),
            receipt_for("org-a", "org-b", true, true, 1_700_000_000_002),
            receipt_for("org-c", "org-c", false, false, 1_700_000_000_003),
        ];
        let denied = denied_receipts(&receipts);
        assert_eq!(denied, vec![&receipts[1], &receipts[3]]);
        assert!(denied.iter().all(|receipt| !receipt.allowed));
        assert_eq!(denied[0].at_ms, 1_700_000_000_001);
        assert_eq!(denied[1].at_ms, 1_700_000_000_003);
        assert_eq!(denial_count(&receipts), 2);
    }

    #[test]
    fn denied_receipts_is_empty_when_all_receipts_allowed() {
        let receipts = vec![
            receipt_for("org-a", "org-a", true, false, 1_700_000_000_000),
            receipt_for("org-a", "org-b", true, true, 1_700_000_000_000),
        ];
        assert!(denied_receipts(&receipts).is_empty());
        assert_eq!(denial_count(&receipts), 0);
    }

    #[test]
    fn denied_receipts_is_empty_when_input_is_empty() {
        let receipts: &[QueryReceipt] = &[];
        assert!(denied_receipts(receipts).is_empty());
        assert_eq!(denial_count(receipts), 0);
    }

    #[test]
    fn render_receipts_text_joins_two_receipts_exactly() {
        let receipts = vec![
            receipt_for("org-a", "org-a", true, false, 1_700_000_000_000),
            receipt_for("org-a", "org-b", true, false, 1_700_000_000_000),
        ];
        assert_eq!(
            render_receipts_text(&receipts),
            "org-brain query caller=org-a owner=org-a scope=own_org allowed=true\n\
             at_ms=1700000000000\n\
             digest=9c24e526710fb1aacbcfd98a22adcf2be26fc1ef6bba37bdfc2d1996b43d598b\n\
             ---\n\
             org-brain query caller=org-a owner=org-b scope=denied allowed=false\n\
             at_ms=1700000000000\n\
             digest=d935cd1dabd2065ff7286438dc0c7f69b4b44a4b1ddfabb23bcaf81314c14c46"
        );
    }

    #[test]
    fn render_receipts_text_single_receipt_has_no_separator() {
        let receipts = vec![receipt_for(
            "org-a",
            "org-a",
            true,
            false,
            1_700_000_000_000,
        )];
        let rendered = render_receipts_text(&receipts);
        assert_eq!(rendered, render_receipt_text(&receipts[0]));
        assert!(!rendered.contains("---"));
    }

    #[test]
    fn render_receipts_text_is_empty_when_input_is_empty() {
        let receipts: &[QueryReceipt] = &[];
        assert_eq!(render_receipts_text(receipts), "");
    }

    #[test]
    fn render_denial_summary_text_matches_mixed_fixture_exactly() {
        let receipts = vec![
            receipt_for("org-a", "org-a", true, false, 1_700_000_000_000),
            receipt_for("org-a", "org-b", true, false, 1_700_000_000_001),
            receipt_for("org-a", "org-b", true, true, 1_700_000_000_002),
            receipt_for("org-c", "org-c", false, false, 1_700_000_000_003),
        ];
        assert_eq!(render_denial_summary_text(&receipts), "receipts=4 denied=2");
    }

    #[test]
    fn render_denial_summary_text_matches_empty_fixture_exactly() {
        let receipts: &[QueryReceipt] = &[];
        assert_eq!(render_denial_summary_text(receipts), "receipts=0 denied=0");
    }

    #[test]
    fn render_denial_summary_text_matches_all_allowed_fixture_exactly() {
        let receipts = vec![
            receipt_for("org-a", "org-a", true, false, 1_700_000_000_000),
            receipt_for("org-a", "org-b", true, true, 1_700_000_000_000),
        ];
        assert_eq!(render_denial_summary_text(&receipts), "receipts=2 denied=0");
    }
}
