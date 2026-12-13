//! Remembered approvals: exact-tool grants with expiry and revocation, and
//! a prompt budget (HA-38 slice 1, types only).
//!
//! This module is a pure core. It reads no files, touches no network, and
//! holds no state beyond the values it is handed: every input arrives as a
//! value and every output is a value. It is not wired into `lib.rs` yet; a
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
//! belong to the storage slice.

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
/// [`RememberedGrant::is_active_at`]. Storage, minting and revocation
/// writes belong to a later slice — this type only carries their facts.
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
}
