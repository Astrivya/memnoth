//! Remembered approvals: exact-tool grants with expiry and revocation,
//! an in-memory grant store, and a prompt budget (HA-38 slices 1-2).
//!
//! This module is a pure core. It reads no files and touches no network;
//! its only state is the in-memory [`GrantStore`] below, and every time
//! and grant arrives as a value. It is not wired into `lib.rs` yet; a
//! later slice persists [`RememberedGrant`]s, offers them on the approval
//! card, consults them after deny rules and before the card, and replaces
//! the [`TierInput`] mirror below with `crate::policy_decide::Tier`.
//!
//! # Grant rules
//!
//! * Matching is exact and case-sensitive: a grant names one tool by its
//!   exact name string and covers only that string. No prefix, wildcard or
//!   pattern expansion happens here; narrower bindings (arguments, command
//!   prefix, workspace) belong to the slice that mints and stores grants.
//! * Fail-closed: an expired, revoked, or not-yet-created grant never
//!   matches, and neither does a grant for a different tool.
//! * A grant never waives the tiers that must not be waived: `T0` (deny)
//!   and `T3` (gated — destructive or irreversible) are never grantable,
//!   even when a stored grant matches the tool exactly. Only `T1` and
//!   `T2` can be satisfied by a grant; see [`TierInput::is_grantable`].
//! * [`grant_allows`] answers only whether a live grant covers the call.
//!   It does not decide allow/ask/deny overall: deny rules still win in
//!   the caller, and `T1` calls already run unasked without a grant.
//!
//! # Tier mirror
//!
//! [`TierInput`] mirrors `crate::policy_decide::Tier` variant for variant
//! (`T0` deny, `T1` allow, `T2` ask, `T3` gated), following the mirror
//! pattern that module uses for its own inputs. Conversion when both
//! modules are wired is one-to-one by variant; this module only
//! interprets the grantable / never-grantable split. Until then it stays
//! compilable on its own.
//!
//! # Scope class
//!
//! [`GrantScope::Session`] grants live for one session and
//! [`GrantScope::Pattern`] grants persist across sessions for the exact
//! tool named. Within this core the class changes one thing: a persisted
//! grant must carry a wall-clock expiry, so a `Pattern` grant with
//! `expires_at_ms: None` is treated as invalid and never matches, while a
//! `Session` grant may carry `None` and live until the caller discards it
//! at session end. Persistence, expiry minting and workspace binding
//! belong to a later slice.
//!
//! # Grant store
//!
//! [`GrantStore`] keeps grants in memory in insertion order. Expiry stays
//! derived from `expires_at_ms` — no expired flag is stored — exactly as
//! [`grant_allows`] reads it. [`GrantStore::list_active`] reports the
//! grants live at a given time, and [`GrantStore::sweep_expired`] drops
//! grants that expired or were revoked at least a retention period ago.
//! Nothing here persists; durability belongs to a later slice.

/// The consent level of one concrete call, as a grant sees it.
///
/// Variant-for-variant mirror of `crate::policy_decide::Tier`; see the
/// module docs for the conversion note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TierInput {
    /// Never runs. A grant never waives a deny.
    T0,
    /// Runs unasked, receipted. A matching grant also covers it.
    T1,
    /// Asks once. A matching grant is what waives the ask.
    T2,
    /// Asks every time (destructive or irreversible). Never grantable.
    T3,
}

impl TierInput {
    /// Every tier, in label order.
    pub const ALL: [TierInput; 4] = [TierInput::T0, TierInput::T1, TierInput::T2, TierInput::T3];

    /// The label the screen and config use.
    pub const fn as_str(self) -> &'static str {
        match self {
            TierInput::T0 => "T0",
            TierInput::T1 => "T1",
            TierInput::T2 => "T2",
            TierInput::T3 => "T3",
        }
    }

    /// Whether a remembered grant may satisfy a call at this tier.
    ///
    /// `T0` (deny) and `T3` (gated) are never grantable: no stored grant,
    /// however exact, covers them.
    pub const fn is_grantable(self) -> bool {
        matches!(self, TierInput::T1 | TierInput::T2)
    }
}

/// How far a remembered grant reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GrantScope {
    /// This session only. The caller discards these at session end.
    Session,
    /// Persisted across sessions, for the exact tool named, until its
    /// wall-clock expiry or revocation.
    Pattern,
}

impl GrantScope {
    /// Every scope class.
    pub const ALL: [GrantScope; 2] = [GrantScope::Session, GrantScope::Pattern];

    /// The word the screen and config use.
    pub const fn as_str(self) -> &'static str {
        match self {
            GrantScope::Session => "session",
            GrantScope::Pattern => "pattern",
        }
    }

    /// Whether grants of this class persist across sessions.
    pub const fn is_persisted(self) -> bool {
        matches!(self, GrantScope::Pattern)
    }
}

/// One remembered approval: one exact tool, one scope class, one lifetime.
///
/// The grant is live at `now_ms` when it is not revoked, was not created
/// in the future, and has not reached its expiry; see
/// [`RememberedGrant::is_active_at`]. The in-memory [`GrantStore`]
/// carries storage and revocation writes for this slice; persistence and
/// minting belong to a later slice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RememberedGrant {
    /// The stable id naming this grant in receipts and revocation.
    pub id: String,
    /// The exact tool name this grant covers. Matching is string
    /// equality; an empty name never matches anything.
    pub tool_pattern: String,
    /// Session-scoped or persisted.
    pub scope_class: GrantScope,
    /// When the grant was minted, in milliseconds since the Unix epoch.
    pub created_at_ms: i64,
    /// When the grant expires, in milliseconds since the Unix epoch.
    /// `None` means no wall-clock expiry and is valid only for
    /// [`GrantScope::Session`] grants.
    pub expires_at_ms: Option<i64>,
    /// When the grant was revoked, in milliseconds since the Unix epoch.
    /// `Some(..)` — at any timestamp — means revoked.
    pub revoked_at_ms: Option<i64>,
}

impl RememberedGrant {
    /// Whether this grant has been revoked. Any recorded revocation
    /// counts, even one timestamped in the future: fail-closed beats
    /// clock trust.
    pub fn is_revoked(&self) -> bool {
        self.revoked_at_ms.is_some()
    }

    /// Whether the wall-clock expiry has been reached at `now_ms`. The
    /// expiry instant itself is already expired. A grant with no expiry
    /// never expires by the clock (its scope class may still make it
    /// invalid; see [`RememberedGrant::is_active_at`]).
    pub fn is_expired_at(&self, now_ms: i64) -> bool {
        self.expires_at_ms.is_some_and(|expires| expires <= now_ms)
    }

    /// Whether this grant is live at `now_ms`: not revoked, already
    /// created, not expired, and — for persisted grants — carrying the
    /// expiry every persisted grant must have.
    pub fn is_active_at(&self, now_ms: i64) -> bool {
        if self.revoked_at_ms.is_some() || self.created_at_ms > now_ms {
            return false;
        }
        match self.expires_at_ms {
            Some(expires) => expires > now_ms,
            None => matches!(self.scope_class, GrantScope::Session),
        }
    }
}

/// Whether any live grant in `grants` covers a call to `tool` at `tier`
/// at `now_ms` (milliseconds since the Unix epoch). Pure and fail-closed.
///
/// A call is covered only when all of these hold: the tier is grantable
/// (see [`TierInput::is_grantable`]), the tool name is non-empty, and some
/// grant names that exact tool string and is active at `now_ms`. In
/// particular an expired or revoked grant never covers, and a `T3` call
/// is never covered even by an exact live grant for its tool.
pub fn grant_allows(grants: &[RememberedGrant], tool: &str, tier: TierInput, now_ms: i64) -> bool {
    if tool.is_empty() || !tier.is_grantable() {
        return false;
    }
    grants
        .iter()
        .any(|grant| grant.tool_pattern == tool && grant.is_active_at(now_ms))
}

/// A counting budget for prompts: how many may still be shown.
///
/// Pure counter, no clock and no I/O. The caller owns the window (per
/// turn, per session) and builds a fresh budget — or resets the count —
/// when the window rolls over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PromptBudget {
    /// Prompts shown so far in this window.
    pub used: u32,
    /// Prompts allowed in this window. `0` allows none.
    pub limit: u32,
}

impl PromptBudget {
    /// A fresh budget for a window that allows `limit` prompts.
    pub const fn new(limit: u32) -> Self {
        Self { used: 0, limit }
    }

    /// Spend one prompt. Returns `true` and counts it when the budget
    /// still has room; at or over the limit returns `false` and counts
    /// nothing, so `used` never rises past a caller-set limit through
    /// this method.
    pub fn consume(&mut self) -> bool {
        if self.used < self.limit {
            self.used += 1;
            true
        } else {
            false
        }
    }

    /// Prompts still available in this window. Saturates at zero when
    /// `used` was set past `limit` directly.
    pub const fn remaining(&self) -> u32 {
        self.limit.saturating_sub(self.used)
    }

    /// Whether no further prompt fits in this window.
    pub const fn is_exhausted(&self) -> bool {
        self.used >= self.limit
    }
}

/// Why [`GrantStore::add_grant`] refused a grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantStoreError {
    /// The grant id is empty.
    EmptyId,
    /// The tool name is empty; an empty name can never match a call.
    EmptyTool,
    /// A persisted ([`GrantScope::Pattern`]) grant carries no expiry.
    MissingExpiry,
    /// The expiry is at or before the creation time, so the grant could
    /// never be live.
    ExpiresAtOrBeforeCreated,
    /// The grant arrives already revoked. Revocation goes through
    /// [`GrantStore::revoke`] so the store records its timestamp.
    AlreadyRevoked,
    /// A grant with this id is already stored.
    DuplicateId,
}

impl std::fmt::Display for GrantStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            GrantStoreError::EmptyId => "grant id must not be empty",
            GrantStoreError::EmptyTool => "grant tool name must not be empty",
            GrantStoreError::MissingExpiry => "a persisted grant must carry an expiry",
            GrantStoreError::ExpiresAtOrBeforeCreated => {
                "grant expiry must be after its creation time"
            }
            GrantStoreError::AlreadyRevoked => "grant arrives already revoked",
            GrantStoreError::DuplicateId => "a grant with this id is already stored",
        };
        f.write_str(message)
    }
}

impl std::error::Error for GrantStoreError {}

/// The earliest instant `grant` became dead by revocation or expiry as of
/// `now_ms`, or `None` while neither has happened. Expiry is derived from
/// `expires_at_ms`, never stored as a flag.
fn dead_since_ms(grant: &RememberedGrant, now_ms: i64) -> Option<i64> {
    let revoked_at = grant.is_revoked().then_some(grant.revoked_at_ms).flatten();
    let expired_at = grant
        .is_expired_at(now_ms)
        .then_some(grant.expires_at_ms)
        .flatten();
    match (revoked_at, expired_at) {
        (Some(revoked), Some(expired)) => Some(revoked.min(expired)),
        (Some(revoked), None) => Some(revoked),
        (None, Some(expired)) => Some(expired),
        (None, None) => None,
    }
}

/// In-memory collection of remembered grants, in insertion order.
///
/// Expiry is never stored as a flag: it stays derived from each grant's
/// `expires_at_ms`, exactly as [`grant_allows`] reads it. The store adds
/// only id uniqueness, revocation writes and retention-based removal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrantStore {
    grants: Vec<RememberedGrant>,
}

impl GrantStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    /// How many grants are stored, live or dead.
    pub fn len(&self) -> usize {
        self.grants.len()
    }

    /// Whether nothing is stored.
    pub fn is_empty(&self) -> bool {
        self.grants.is_empty()
    }

    /// Every stored grant, live or dead, in insertion order. Pass this
    /// slice to [`grant_allows`] to ask whether a concrete call is covered.
    pub fn grants(&self) -> &[RememberedGrant] {
        &self.grants
    }

    /// Look up one stored grant by id, live or dead.
    pub fn get(&self, id: &str) -> Option<&RememberedGrant> {
        self.grants.iter().find(|grant| grant.id == id)
    }

    /// Store one grant after validating the structural rules the liveness
    /// checks in [`RememberedGrant::is_active_at`] rely on: a non-empty
    /// id and tool name, no revocation yet, an expiry on every persisted
    /// grant, an expiry after the creation time, and an id no stored
    /// grant already uses. On refusal nothing is stored and the store is
    /// unchanged.
    ///
    /// There is no clock here, so a grant whose expiry already lies in
    /// the caller's past may still be stored; it is simply never active
    /// and a later [`GrantStore::sweep_expired`] will drop it.
    pub fn add_grant(&mut self, grant: RememberedGrant) -> Result<(), GrantStoreError> {
        if grant.id.is_empty() {
            return Err(GrantStoreError::EmptyId);
        }
        if grant.tool_pattern.is_empty() {
            return Err(GrantStoreError::EmptyTool);
        }
        if grant.revoked_at_ms.is_some() {
            return Err(GrantStoreError::AlreadyRevoked);
        }
        if matches!(grant.scope_class, GrantScope::Pattern) && grant.expires_at_ms.is_none() {
            return Err(GrantStoreError::MissingExpiry);
        }
        if grant
            .expires_at_ms
            .is_some_and(|expires| expires <= grant.created_at_ms)
        {
            return Err(GrantStoreError::ExpiresAtOrBeforeCreated);
        }
        if self.grants.iter().any(|stored| stored.id == grant.id) {
            return Err(GrantStoreError::DuplicateId);
        }
        self.grants.push(grant);
        Ok(())
    }

    /// Revoke the grant named `id` at `now_ms`; returns `true` only when
    /// this call newly revoked a stored grant.
    ///
    /// Idempotent: revoking an already-revoked grant returns `false` and
    /// keeps the first revocation timestamp, and an unknown id returns
    /// `false`. The grant stays stored (and so stays visible to
    /// [`GrantStore::sweep_expired`]) until a sweep drops it.
    pub fn revoke(&mut self, id: &str, now_ms: i64) -> bool {
        let Some(grant) = self.grants.iter_mut().find(|grant| grant.id == id) else {
            return false;
        };
        if grant.revoked_at_ms.is_some() {
            return false;
        }
        grant.revoked_at_ms = Some(now_ms);
        true
    }

    /// The grants live at `now_ms`, in insertion order.
    ///
    /// Tool-agnostic: this is the liveness half of [`grant_allows`] —
    /// expired, revoked and not-yet-created grants are excluded — without
    /// the tool and tier match, which stay the caller's check via
    /// [`grant_allows`].
    pub fn list_active(&self, now_ms: i64) -> Vec<&RememberedGrant> {
        self.grants
            .iter()
            .filter(|grant| grant.is_active_at(now_ms))
            .collect()
    }

    /// Drop every grant that has been dead — expired or revoked — for at
    /// least `retention_ms`, and return how many were dropped. A grant is
    /// dead from the earlier of its expiry and revocation instants; the
    /// boundary is inclusive, so a grant dead for exactly `retention_ms`
    /// is dropped. A negative retention counts as zero. Live grants are
    /// never dropped, and a sweep that drops nothing changes nothing.
    pub fn sweep_expired(&mut self, now_ms: i64, retention_ms: i64) -> usize {
        let cutoff_ms = now_ms.saturating_sub(retention_ms.max(0));
        let before = self.grants.len();
        self.grants
            .retain(|grant| match dead_since_ms(grant, now_ms) {
                Some(dead_since) => dead_since > cutoff_ms,
                None => true,
            });
        before - self.grants.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grant(tool: &str, scope_class: GrantScope, expires_at_ms: Option<i64>) -> RememberedGrant {
        grant_with_created(tool, scope_class, expires_at_ms, 1_000)
    }

    fn grant_with_created(
        tool: &str,
        scope_class: GrantScope,
        expires_at_ms: Option<i64>,
        created_at_ms: i64,
    ) -> RememberedGrant {
        RememberedGrant {
            id: "grant-1".to_string(),
            tool_pattern: tool.to_string(),
            scope_class,
            created_at_ms,
            expires_at_ms,
            revoked_at_ms: None,
        }
    }

    fn store_grant(
        id: &str,
        tool: &str,
        scope_class: GrantScope,
        expires_at_ms: Option<i64>,
    ) -> RememberedGrant {
        RememberedGrant {
            id: id.to_string(),
            tool_pattern: tool.to_string(),
            scope_class,
            created_at_ms: 1_000,
            expires_at_ms,
            revoked_at_ms: None,
        }
    }

    #[test]
    fn live_grant_allows_only_the_exact_tool_at_a_grantable_tier() {
        let grants = [grant("run_command", GrantScope::Pattern, Some(2_000))];
        assert!(grant_allows(&grants, "run_command", TierInput::T2, 1_500));
        assert!(grant_allows(&grants, "run_command", TierInput::T1, 1_500));
        // Exact means exact: no prefix, suffix, case or whitespace slack.
        assert!(!grant_allows(
            &grants,
            "run_command_extra",
            TierInput::T2,
            1_500
        ));
        assert!(!grant_allows(&grants, "run_comman", TierInput::T2, 1_500));
        assert!(!grant_allows(&grants, "Run_Command", TierInput::T2, 1_500));
        assert!(!grant_allows(&grants, "run_command ", TierInput::T2, 1_500));
        assert!(!grant_allows(&grants, "web_fetch", TierInput::T2, 1_500));
        assert!(!grant_allows(&[], "run_command", TierInput::T2, 1_500));
    }

    #[test]
    fn expired_and_revoked_grants_never_allow() {
        let expired = grant("run_command", GrantScope::Pattern, Some(1_500));
        assert!(
            expired.is_expired_at(1_500),
            "the expiry instant is expired"
        );
        assert!(!expired.is_active_at(1_500));
        assert!(!grant_allows(
            &[expired],
            "run_command",
            TierInput::T2,
            1_500
        ));
        assert!(!grant_allows(
            &[grant("run_command", GrantScope::Pattern, Some(1_499))],
            "run_command",
            TierInput::T2,
            1_500
        ));

        let mut revoked = grant("run_command", GrantScope::Pattern, Some(9_999));
        revoked.revoked_at_ms = Some(1_200);
        assert!(revoked.is_revoked());
        assert!(!revoked.is_active_at(1_500));
        assert!(!grant_allows(
            &[revoked],
            "run_command",
            TierInput::T2,
            1_500
        ));

        // A revocation timestamped in the future still revokes.
        let mut future_revoked = grant("run_command", GrantScope::Pattern, Some(9_999));
        future_revoked.revoked_at_ms = Some(8_888);
        assert!(!future_revoked.is_active_at(1_500));
    }

    #[test]
    fn t0_and_t3_are_never_grantable_even_with_a_live_exact_grant() {
        let grants = [grant("run_command", GrantScope::Pattern, Some(9_999))];
        assert!(!TierInput::T0.is_grantable());
        assert!(TierInput::T1.is_grantable());
        assert!(TierInput::T2.is_grantable());
        assert!(!TierInput::T3.is_grantable());
        assert!(!grant_allows(&grants, "run_command", TierInput::T0, 1_500));
        assert!(!grant_allows(&grants, "run_command", TierInput::T3, 1_500));
    }

    #[test]
    fn persisted_grants_need_an_expiry_session_grants_do_not() {
        let session = grant("web_fetch", GrantScope::Session, None);
        let persisted_without_expiry = grant("web_fetch", GrantScope::Pattern, None);
        let session_expired = grant("web_fetch", GrantScope::Session, Some(1_200));
        assert!(session.is_active_at(1_500));
        assert!(!session.is_expired_at(1_500));
        assert!(grant_allows(&[session], "web_fetch", TierInput::T2, 1_500));

        assert!(!persisted_without_expiry.is_expired_at(1_500));
        assert!(!persisted_without_expiry.is_active_at(1_500));
        assert!(!grant_allows(
            &[persisted_without_expiry],
            "web_fetch",
            TierInput::T2,
            1_500
        ));
        assert!(!grant_allows(
            &[session_expired],
            "web_fetch",
            TierInput::T2,
            1_500
        ));
    }

    #[test]
    fn future_created_and_empty_tool_grants_never_allow() {
        let from_the_future = grant_with_created("web_fetch", GrantScope::Session, None, 9_999);
        assert!(!from_the_future.is_active_at(1_500));
        assert!(!grant_allows(
            &[from_the_future],
            "web_fetch",
            TierInput::T2,
            1_500
        ));

        let empty_tool = grant("", GrantScope::Session, None);
        assert!(empty_tool.is_active_at(1_500), "liveness is not matching");
        assert!(!grant_allows(&[empty_tool], "", TierInput::T2, 1_500));
    }

    #[test]
    fn any_one_live_matching_grant_is_enough() {
        let mut revoked = grant("run_command", GrantScope::Pattern, Some(9_999));
        revoked.revoked_at_ms = Some(1_100);
        let mut live = grant("run_command", GrantScope::Session, None);
        live.id = "grant-2".to_string();
        let grants = [revoked, live];
        assert!(grant_allows(&grants, "run_command", TierInput::T2, 1_500));
    }

    #[test]
    fn scope_and_tier_labels_are_stable() {
        assert_eq!(GrantScope::Session.as_str(), "session");
        assert_eq!(GrantScope::Pattern.as_str(), "pattern");
        assert!(!GrantScope::Session.is_persisted());
        assert!(GrantScope::Pattern.is_persisted());
        assert_eq!(GrantScope::ALL.len(), 2);
        assert_eq!(
            TierInput::ALL.map(|tier| tier.as_str()),
            ["T0", "T1", "T2", "T3"]
        );
    }

    #[test]
    fn prompt_budget_spends_up_to_the_limit_then_refuses_without_counting() {
        let mut budget = PromptBudget::new(2);
        assert_eq!(budget.used, 0);
        assert_eq!(budget.limit, 2);
        assert_eq!(budget.remaining(), 2);
        assert!(!budget.is_exhausted());

        assert!(budget.consume());
        assert!(budget.consume());
        assert_eq!(budget.used, 2);
        assert_eq!(budget.remaining(), 0);
        assert!(budget.is_exhausted());

        assert!(!budget.consume());
        assert!(!budget.consume());
        assert_eq!(budget.used, 2, "a refused prompt is not counted");
    }

    #[test]
    fn prompt_budget_zero_limit_and_overdrawn_counts_fail_closed() {
        let mut zero = PromptBudget::new(0);
        assert!(!zero.consume());
        assert_eq!(zero.used, 0);
        assert_eq!(zero.remaining(), 0);
        assert!(zero.is_exhausted());
        assert!(PromptBudget::default().is_exhausted());

        let overdrawn = PromptBudget { used: 5, limit: 2 };
        assert_eq!(overdrawn.remaining(), 0);
        assert!(overdrawn.is_exhausted());
        let mut overdrawn = overdrawn;
        assert!(!overdrawn.consume());
        assert_eq!(overdrawn.used, 5);
    }

    #[test]
    fn store_adds_grants_and_lists_only_live_ones_in_insertion_order() {
        let mut store = GrantStore::new();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert!(store.list_active(2_000).is_empty());

        store
            .add_grant(store_grant(
                "g-live",
                "run_command",
                GrantScope::Pattern,
                Some(9_000),
            ))
            .expect("live persisted grant");
        store
            .add_grant(store_grant(
                "g-session",
                "web_fetch",
                GrantScope::Session,
                None,
            ))
            .expect("session grant without expiry");
        store
            .add_grant(store_grant(
                "g-expired",
                "web_search",
                GrantScope::Pattern,
                Some(1_500),
            ))
            .expect("structurally valid, already expired at query time");

        assert_eq!(store.len(), 3, "the expired grant is stored until swept");
        assert!(store.get("g-expired").is_some());
        let active_ids: Vec<&str> = store
            .list_active(2_000)
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(active_ids, ["g-live", "g-session"]);
        assert!(!grant_allows(
            store.grants(),
            "web_search",
            TierInput::T2,
            2_000
        ));
        assert!(grant_allows(
            store.grants(),
            "run_command",
            TierInput::T2,
            2_000
        ));
    }

    #[test]
    fn store_rejects_invalid_grants_and_duplicate_ids_without_storing() {
        let mut store = GrantStore::new();
        assert_eq!(
            store.add_grant(store_grant("", "run_command", GrantScope::Session, None)),
            Err(GrantStoreError::EmptyId)
        );
        assert_eq!(
            store.add_grant(store_grant("g1", "", GrantScope::Session, None)),
            Err(GrantStoreError::EmptyTool)
        );
        assert_eq!(
            store.add_grant(store_grant("g1", "run_command", GrantScope::Pattern, None)),
            Err(GrantStoreError::MissingExpiry)
        );
        assert_eq!(
            store.add_grant(store_grant(
                "g1",
                "run_command",
                GrantScope::Pattern,
                Some(1_000)
            )),
            Err(GrantStoreError::ExpiresAtOrBeforeCreated),
            "expiry at the creation instant is never live"
        );
        let mut already_revoked = store_grant("g1", "run_command", GrantScope::Session, None);
        already_revoked.revoked_at_ms = Some(1_200);
        assert_eq!(
            store.add_grant(already_revoked),
            Err(GrantStoreError::AlreadyRevoked)
        );
        assert!(store.is_empty(), "a refused grant stores nothing");

        store
            .add_grant(store_grant("g1", "run_command", GrantScope::Session, None))
            .expect("first use of the id");
        assert_eq!(
            store.add_grant(store_grant("g1", "web_fetch", GrantScope::Session, None)),
            Err(GrantStoreError::DuplicateId)
        );
        assert_eq!(store.len(), 1);
        assert_eq!(
            store.get("g1").expect("stored grant").tool_pattern,
            "run_command",
            "the refused duplicate does not replace the stored grant"
        );
    }

    #[test]
    fn store_revoke_is_idempotent_and_keeps_the_first_timestamp() {
        let mut store = GrantStore::new();
        store
            .add_grant(store_grant(
                "g1",
                "run_command",
                GrantScope::Pattern,
                Some(9_000),
            ))
            .expect("live grant");
        store
            .add_grant(store_grant("g2", "web_fetch", GrantScope::Session, None))
            .expect("session grant");

        assert!(store.revoke("g1", 3_000), "first revoke newly revokes");
        assert_eq!(
            store.get("g1").expect("stored grant").revoked_at_ms,
            Some(3_000)
        );
        assert!(!store.revoke("g1", 4_000), "second revoke changes nothing");
        assert_eq!(
            store.get("g1").expect("stored grant").revoked_at_ms,
            Some(3_000),
            "the first revocation timestamp wins"
        );
        assert!(!store.revoke("g-unknown", 4_000));
        assert!(!store.revoke("", 4_000));
        assert_eq!(store.len(), 2, "revoked grants stay stored until swept");

        let active_ids: Vec<&str> = store
            .list_active(3_500)
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(active_ids, ["g2"]);
        assert!(!grant_allows(
            store.grants(),
            "run_command",
            TierInput::T2,
            3_500
        ));
    }

    #[test]
    fn store_list_active_excludes_grants_created_in_the_future() {
        let mut future = store_grant("g-future", "run_command", GrantScope::Pattern, Some(9_999));
        future.created_at_ms = 9_000;
        let mut store = GrantStore::new();
        store.add_grant(future).expect("structurally valid grant");

        assert_eq!(store.len(), 1);
        assert!(store.list_active(1_500).is_empty());
        let active_ids: Vec<&str> = store
            .list_active(9_500)
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(active_ids, ["g-future"]);
        assert!(
            store.list_active(9_999).is_empty(),
            "the expiry instant is already expired"
        );
    }

    #[test]
    fn store_sweep_drops_only_grants_dead_past_the_retention_and_counts_them() {
        let mut store = GrantStore::new();
        for grant in [
            store_grant("live", "run_command", GrantScope::Pattern, Some(9_000)),
            store_grant(
                "expired-long",
                "web_fetch",
                GrantScope::Pattern,
                Some(2_000),
            ),
            store_grant(
                "expired-recent",
                "web_search",
                GrantScope::Pattern,
                Some(4_800),
            ),
            store_grant("revoked-long", "read_file", GrantScope::Session, None),
            store_grant("revoked-recent", "write_file", GrantScope::Session, None),
            store_grant("session-live", "list_dir", GrantScope::Session, None),
        ] {
            store.add_grant(grant).expect("valid grant");
        }
        assert!(store.revoke("revoked-long", 1_500));
        assert!(store.revoke("revoked-recent", 4_900));
        assert_eq!(store.len(), 6);

        // At 5_000 with 1_000 retention the cutoff is 4_000: the grant
        // expired at 2_000 and the one revoked at 1_500 are past it; the
        // ones dead since 4_800 and 4_900 are not yet.
        assert_eq!(store.sweep_expired(5_000, 1_000), 2);
        assert_eq!(store.len(), 4);
        assert!(store.get("expired-long").is_none());
        assert!(store.get("revoked-long").is_none());
        assert!(store.get("expired-recent").is_some());
        assert!(store.get("revoked-recent").is_some());
        let active_ids: Vec<&str> = store
            .list_active(5_000)
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(
            active_ids,
            ["live", "session-live"],
            "retained-but-dead grants are still not active"
        );

        assert_eq!(
            store.sweep_expired(5_000, 1_000),
            0,
            "repeating the same sweep drops nothing new"
        );
        // At 6_000 the cutoff is 5_000, past both remaining death instants.
        assert_eq!(store.sweep_expired(6_000, 1_000), 2);
        assert_eq!(store.len(), 2);
        assert!(store.get("live").is_some());
        assert!(store.get("session-live").is_some());
    }

    #[test]
    fn store_sweep_retention_boundary_is_inclusive_and_negative_means_zero() {
        let mut store = GrantStore::new();
        store
            .add_grant(store_grant(
                "boundary",
                "run_command",
                GrantScope::Pattern,
                Some(4_000),
            ))
            .expect("valid grant");
        store
            .add_grant(store_grant(
                "session-live",
                "web_fetch",
                GrantScope::Session,
                None,
            ))
            .expect("valid grant");

        assert_eq!(
            store.sweep_expired(4_999, 1_000),
            0,
            "dead for 999ms of a 1_000ms retention"
        );
        assert_eq!(
            store.sweep_expired(5_000, 1_000),
            1,
            "dead for exactly the retention"
        );
        assert_eq!(store.len(), 1);

        store
            .add_grant(store_grant(
                "boundary",
                "run_command",
                GrantScope::Pattern,
                Some(4_000),
            ))
            .expect("the swept id is free again");
        assert_eq!(
            store.sweep_expired(4_000, -250),
            1,
            "negative retention counts as zero"
        );
        assert_eq!(store.len(), 1);
        assert!(store.get("session-live").is_some());
    }
}
