//! Remembered approvals: exact-tool grants with expiry and revocation,
//! an in-memory grant store, a prompt budget, the pure grant/budget
//! decision checks over them, the combined consume, and plain-text
//! rendering of the stored grants and of a prompt budget (HA-38 slices
//! 1-8).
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
//! [`GrantStore::merge`] folds another store in first-wins per grant id,
//! and [`GrantStore::retain_active`] drops every grant not live at a
//! given time. [`GrantStore::from_grants`] builds a store by validating
//! each grant through [`GrantStore::add_grant`] in order, and
//! [`GrantStore::into_grants`] exports every stored grant back in
//! insertion order. Nothing here persists; durability belongs to a later
//! slice.
//!
//! # Decisions
//!
//! [`check_grant`] turns the matching and liveness rules above into a
//! named verdict: `Allowed` carries the covering grant's id, and `Denied`
//! carries one [`DenyReason`]. Its action class is a [`TierInput`] label
//! ([`TierInput::as_str`]); only `T1` and `T2` can be covered. When more
//! than one deny reason applies, precedence is: class not covered, then
//! no grant, then tool mismatch, then revoked, then expired — see the
//! function docs. [`check_budget`] does the same for [`PromptBudget`]: a
//! pure check against [`PromptBudget::remaining`] that spends nothing.
//! [`try_consume`] combines the two: it spends from the budget only when
//! a grant allows the call and the budget covers the cost, and a denial
//! on either side spends nothing. [`render_grants_text`] renders every
//! stored grant as one plain-text line in insertion order, with its
//! derived state at a given time. [`render_grant_events`] numbers those
//! same lines for an ordered feed, or renders `no grants` when the store
//! is empty. [`render_budget_text`] renders a [`PromptBudget`] as one
//! plain-text line with its used, remaining and limit counts.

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

    /// Build a store by inserting each grant through
    /// [`GrantStore::add_grant`], in the order given, so the stored
    /// grants keep that order and every grant passes the same validation
    /// as a one-by-one insert (non-empty id and tool, no revocation yet,
    /// an expiry on every persisted grant, an expiry after creation, and
    /// no id already used).
    ///
    /// The first refusal — validation or duplicate id — is returned and
    /// the partially built store is discarded: the caller gets the error
    /// and no store, so grants inserted before the failing one are not
    /// observable. An empty `grants` builds an empty store. Because
    /// insertion goes through [`GrantStore::add_grant`], a grant that
    /// arrives already revoked is refused
    /// ([`GrantStoreError::AlreadyRevoked`]) here too.
    pub fn from_grants(grants: Vec<RememberedGrant>) -> Result<Self, GrantStoreError> {
        let mut store = Self::new();
        for grant in grants {
            store.add_grant(grant)?;
        }
        Ok(store)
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

    /// Export every stored grant, live or dead, in insertion order —
    /// the owned counterpart of [`GrantStore::grants`]. Consumes the
    /// store.
    pub fn into_grants(self) -> Vec<RememberedGrant> {
        self.grants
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

    /// Fold `other` into this store, first-wins per grant id, and return
    /// how many grants were added.
    ///
    /// A grant already stored here keeps its stored copy — tool, expiry
    /// and revocation included — and a grant in `other` with the same id
    /// is skipped. Grants whose ids are new are appended in `other`'s
    /// insertion order, after every grant already here, with their fields
    /// carried over unchanged, including any revocation already recorded
    /// in `other`; merging does not re-validate them, because `other` is
    /// a store whose grants were validated on entry. Checking against
    /// the growing store also makes the first copy in `other` win among
    /// duplicates there. Merging an empty store, or one whose ids are
    /// all already present, adds nothing.
    pub fn merge(&mut self, other: GrantStore) -> usize {
        let mut added = 0;
        for grant in other.grants {
            if self.grants.iter().any(|stored| stored.id == grant.id) {
                continue;
            }
            self.grants.push(grant);
            added += 1;
        }
        added
    }

    /// Drop every grant that is not active at `now_ms` and return how
    /// many were dropped.
    ///
    /// Retention is exactly [`RememberedGrant::is_active_at`]: expired
    /// and revoked grants are removed — the expiry instant itself is
    /// already expired — and so is any grant not yet created at
    /// `now_ms`. Grants that stay keep their relative order, and
    /// retaining again at the same instant drops nothing. Unlike
    /// [`GrantStore::sweep_expired`], there is no retention grace period:
    /// a grant dead by one millisecond is dropped here.
    pub fn retain_active(&mut self, now_ms: i64) -> usize {
        let before = self.grants.len();
        self.grants.retain(|grant| grant.is_active_at(now_ms));
        before - self.grants.len()
    }
}

/// Why a remembered grant did not cover a call. See [`check_grant`] for
/// the precedence between reasons when more than one applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DenyReason {
    /// The store holds no grants at all.
    NoGrant,
    /// Grants name this tool and none was revoked, but none is live at
    /// `now_ms` for a time reason: the expiry was reached, the grant was
    /// created in the future, or a persisted grant carries no expiry.
    /// See [`RememberedGrant::is_active_at`].
    Expired,
    /// Grants name this tool, none is live, and at least one was revoked.
    /// Revocation outranks expiry when both are present among the
    /// matching grants.
    Revoked,
    /// The action class is not a grantable tier — `T0`, `T3`, or not a
    /// tier label at all — so no grant could cover the call whatever
    /// the store holds.
    ClassNotCovered,
    /// The store holds grants, but none names this exact tool.
    ToolMismatch,
}

impl DenyReason {
    /// Every deny reason, in declaration order.
    pub const ALL: [DenyReason; 5] = [
        DenyReason::NoGrant,
        DenyReason::Expired,
        DenyReason::Revoked,
        DenyReason::ClassNotCovered,
        DenyReason::ToolMismatch,
    ];

    /// The word receipts and logs use.
    pub const fn as_str(self) -> &'static str {
        match self {
            DenyReason::NoGrant => "no_grant",
            DenyReason::Expired => "expired",
            DenyReason::Revoked => "revoked",
            DenyReason::ClassNotCovered => "class_not_covered",
            DenyReason::ToolMismatch => "tool_mismatch",
        }
    }
}

/// Whether a remembered grant covers one concrete call, and if not, why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrantDecision {
    /// A live grant covers the call. `grant_id` names the first such
    /// grant in insertion order.
    Allowed {
        /// The id of the covering grant.
        grant_id: String,
    },
    /// No grant covers the call.
    Denied {
        /// The first applicable reason, per [`check_grant`] precedence.
        reason: DenyReason,
    },
}

impl GrantDecision {
    /// Whether a grant covers the call.
    pub fn is_allowed(&self) -> bool {
        matches!(self, GrantDecision::Allowed { .. })
    }

    /// The deny reason, or `None` when allowed.
    pub const fn reason(&self) -> Option<DenyReason> {
        match self {
            GrantDecision::Allowed { .. } => None,
            GrantDecision::Denied { reason } => Some(*reason),
        }
    }
}

/// The tier an action class names, by exact [`TierInput::as_str`] label.
/// Matching is case-sensitive, like every other match in this module.
fn tier_from_action_class(action_class: &str) -> Option<TierInput> {
    TierInput::ALL
        .iter()
        .copied()
        .find(|tier| tier.as_str() == action_class)
}

/// Whether any grant in `store` covers a call to `tool` in action class
/// `action_class` at `now_ms`, naming the covering grant or the reason
/// none does. Pure and fail-closed; spends nothing and stores nothing.
///
/// `action_class` is a [`TierInput`] label (`T0`..`T3`, as
/// [`TierInput::as_str`] spells it, case-sensitive). Only grantable
/// tiers (`T1`, `T2`) can be covered, exactly as [`grant_allows`] rules:
/// the allowed path reuses that rule's halves —
/// [`GrantStore::list_active`] for liveness and
/// [`TierInput::is_grantable`] for the tier — and names the first live
/// grant for the exact tool in insertion order.
///
/// When no grant covers the call, the reason is the first that applies,
/// in this order:
///
/// 1. [`DenyReason::ClassNotCovered`] — the class is `T0`, `T3`, or not
///    a tier label at all. Checked first, mirroring the tier gate in
///    [`grant_allows`]: no store contents could cover such a class.
/// 2. [`DenyReason::NoGrant`] — the store holds no grants at all.
/// 3. [`DenyReason::ToolMismatch`] — grants are stored, but none names
///    this exact tool (an empty tool name lands here too).
/// 4. [`DenyReason::Revoked`] — grants name this tool, none is live,
///    and at least one was revoked.
/// 5. [`DenyReason::Expired`] — grants name this tool, none is live,
///    and none was revoked: every match is inactive for a time reason.
pub fn check_grant(
    store: &GrantStore,
    tool: &str,
    action_class: &str,
    now_ms: i64,
) -> GrantDecision {
    let grantable = tier_from_action_class(action_class).is_some_and(|tier| tier.is_grantable());
    if !grantable {
        return GrantDecision::Denied {
            reason: DenyReason::ClassNotCovered,
        };
    }
    if let Some(grant) = store
        .list_active(now_ms)
        .iter()
        .find(|grant| !tool.is_empty() && grant.tool_pattern == tool)
    {
        return GrantDecision::Allowed {
            grant_id: grant.id.clone(),
        };
    }
    if store.is_empty() {
        return GrantDecision::Denied {
            reason: DenyReason::NoGrant,
        };
    }
    let mut saw_matching = false;
    let mut saw_revoked_matching = false;
    for grant in store.grants() {
        if grant.tool_pattern != tool {
            continue;
        }
        saw_matching = true;
        if grant.is_revoked() {
            saw_revoked_matching = true;
        }
    }
    let reason = if !saw_matching {
        DenyReason::ToolMismatch
    } else if saw_revoked_matching {
        DenyReason::Revoked
    } else {
        DenyReason::Expired
    };
    GrantDecision::Denied { reason }
}

/// Whether a prompt budget covers a cost, and what remains either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BudgetDecision {
    /// The cost fits. `remaining_after` is what the budget would hold
    /// once the cost is spent.
    Allowed {
        /// [`PromptBudget::remaining`] minus the checked cost.
        remaining_after: u32,
    },
    /// The cost exceeds what remains.
    Denied {
        /// The cost that was checked.
        cost: u32,
        /// [`PromptBudget::remaining`], unchanged.
        remaining: u32,
    },
}

impl BudgetDecision {
    /// Whether the cost fits in the budget.
    pub const fn is_allowed(&self) -> bool {
        matches!(self, BudgetDecision::Allowed { .. })
    }
}

/// Whether `budget` covers a prompt `cost` (a count of prompts, as
/// [`PromptBudget::consume`] spends them one at a time). Pure: the check
/// spends nothing; the caller spends after an `Allowed` verdict. A cost
/// of zero always fits, even in an exhausted budget.
pub fn check_budget(budget: &PromptBudget, cost: u32) -> BudgetDecision {
    let remaining = budget.remaining();
    if cost <= remaining {
        BudgetDecision::Allowed {
            remaining_after: remaining - cost,
        }
    } else {
        BudgetDecision::Denied { cost, remaining }
    }
}

/// Proof that [`try_consume`] spent from a budget under a grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumeReceipt {
    /// The id of the grant that allowed the call.
    pub grant_id: String,
    /// [`PromptBudget::remaining`] once the cost has been spent.
    pub remaining_after: u32,
}

/// Why [`try_consume`] spent nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConsumeDenial {
    /// No grant covered the call. Carries the [`DenyReason`] from the
    /// [`GrantDecision::Denied`] verdict, so an allowed grant can never
    /// appear inside a denial.
    Grant(DenyReason),
    /// The grant allowed the call, but the budget does not cover the
    /// cost. `remaining` is [`PromptBudget::remaining`] before the call,
    /// unchanged, because nothing was spent.
    Budget {
        /// The cost that was checked.
        cost: u32,
        /// [`PromptBudget::remaining`], unchanged.
        remaining: u32,
    },
}

/// Spend `cost` from `budget`, but only when a grant in `store` allows a
/// call to `tool` in action class `action_class` at `now_ms` and the
/// budget covers the cost. All-or-nothing: on success exactly `cost` is
/// spent and the receipt names the covering grant; on any denial nothing
/// is spent. See [`check_grant`] and [`check_budget`] for the two halves.
///
/// The grant is checked first: a [`GrantDecision::Denied`] verdict maps
/// to [`ConsumeDenial::Grant`] with its [`DenyReason`], and the budget is
/// left untouched even when the budget would also have denied the cost.
/// Only an allowed grant reaches the budget check, whose denial maps to
/// [`ConsumeDenial::Budget`] with the checked cost and the remaining
/// budget before the call.
///
/// Spending reuses [`PromptBudget::consume`], which spends one prompt per
/// call, so an allowed `cost` is spent by that many calls. The budget
/// check guarantees each of them succeeds (`cost` fits in the remaining
/// budget of this owned `&mut PromptBudget`, and nothing mutates it
/// between the check and the spends here). If a spend nevertheless
/// failed, the partial spends are rolled back and a
/// [`ConsumeDenial::Budget`] is returned instead of panicking or keeping
/// a partial spend: fail-closed, with the budget as it was before the
/// call.
///
/// A `cost` of zero spends nothing and succeeds under an allowed grant
/// even in an exhausted budget, because zero always fits a budget (see
/// [`check_budget`]); the receipt's `remaining_after` is then the
/// unchanged remaining budget.
pub fn try_consume(
    budget: &mut PromptBudget,
    store: &GrantStore,
    tool: &str,
    action_class: &str,
    cost: u32,
    now_ms: i64,
) -> Result<ConsumeReceipt, ConsumeDenial> {
    let grant_id = match check_grant(store, tool, action_class, now_ms) {
        GrantDecision::Allowed { grant_id } => grant_id,
        GrantDecision::Denied { reason } => return Err(ConsumeDenial::Grant(reason)),
    };
    match check_budget(budget, cost) {
        BudgetDecision::Allowed { .. } => {}
        BudgetDecision::Denied {
            cost: denied_cost,
            remaining,
        } => {
            return Err(ConsumeDenial::Budget {
                cost: denied_cost,
                remaining,
            });
        }
    }

    let mut spent: u32 = 0;
    while spent < cost {
        if budget.consume() {
            spent += 1;
        } else {
            // Unreachable after the checks above with this owned budget;
            // roll the partial spend back rather than keep it.
            budget.used -= spent;
            return Err(ConsumeDenial::Budget {
                cost,
                remaining: budget.remaining(),
            });
        }
    }

    Ok(ConsumeReceipt {
        grant_id,
        remaining_after: budget.remaining(),
    })
}

/// Render every stored grant as plain text, one line per grant in
/// insertion order. Pure formatting: it changes nothing and reads no
/// clock beyond the given `now_ms`.
///
/// Each line is `<id> tool=<tool> class=<class> state=<state>`, where
/// `class` is the grant's scope-class label ([`GrantScope::as_str`]:
/// `session` or `pattern`) — the only class label a stored grant
/// carries — and `state` is one of `active`, `expired`, `revoked` or
/// `future`. Lines are joined by `\n` with no trailing newline; an
/// empty store yields an empty string.
///
/// State is derived per grant, never stored, with this precedence when
/// more than one state applies: revoked outranks expired, expired
/// outranks future, and future outranks active. Revoked is
/// [`RememberedGrant::is_revoked`] (any recorded revocation, even one
/// timestamped in the future), expired is
/// [`RememberedGrant::is_expired_at`] at `now_ms` (the expiry instant
/// itself is already expired), future is a creation time after
/// `now_ms`, and active is the remaining live case per
/// [`RememberedGrant::is_active_at`]. A grant inactive for any other
/// reason — a persisted grant carrying no expiry, which
/// [`GrantStore::add_grant`] refuses to store — renders as `expired`
/// rather than `active`, fail-closed.
///
/// A grant carries no secret material: only its id, tool name, scope
/// class and timestamps, and only the id, tool, class and derived
/// state are rendered here.
pub fn render_grants_text(store: &GrantStore, now_ms: i64) -> String {
    store
        .grants()
        .iter()
        .map(|grant| {
            let state = if grant.is_revoked() {
                "revoked"
            } else if grant.is_expired_at(now_ms) {
                "expired"
            } else if grant.created_at_ms > now_ms {
                "future"
            } else if grant.is_active_at(now_ms) {
                "active"
            } else {
                "expired"
            };
            format!(
                "{} tool={} class={} state={}",
                grant.id,
                grant.tool_pattern,
                grant.scope_class.as_str(),
                state
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render every stored grant as a numbered plain-text line, one per grant
/// in insertion order, for an ordered event feed.
///
/// Pure formatting built directly on [`render_grants_text`]: it changes
/// nothing, reads no clock beyond the given `now_ms`, and keeps each
/// grant's exact rendered line. The `i`-th line (one-based) is prefixed
/// with `i. ` and a space, so a store of `N` grants yields lines `1. `
/// through `N. ` in insertion order. Lines are joined by `\n` with no
/// trailing newline. An empty store renders as the single line
/// `no grants` rather than an empty string, since an ordered feed has a
/// line to show even when nothing is stored.
pub fn render_grant_events(store: &GrantStore, now_ms: i64) -> String {
    let text = render_grants_text(store, now_ms);
    if text.is_empty() {
        return "no grants".to_string();
    }
    text.lines()
        .enumerate()
        .map(|(index, line)| format!("{}. {}", index + 1, line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render a prompt budget as one plain-text line:
/// `budget used=<used> remaining=<remaining> limit=<limit>`.
///
/// Pure formatting: it changes nothing, reads no clock and does no I/O.
/// `used` and `limit` are the stored counts ([`PromptBudget::used`] and
/// [`PromptBudget::limit`]); `remaining` is [`PromptBudget::remaining`],
/// so a budget whose `used` was set past its `limit` renders as
/// `remaining=0` (the saturating value) rather than a negative count.
/// The line has no trailing newline.
pub fn render_budget_text(budget: &PromptBudget) -> String {
    format!(
        "budget used={} remaining={} limit={}",
        budget.used,
        budget.remaining(),
        budget.limit
    )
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

    #[test]
    fn store_merge_adds_disjoint_grants_in_the_other_store_order_and_counts_them() {
        let mut store = GrantStore::new();
        for grant in [
            store_grant("g1", "run_command", GrantScope::Pattern, Some(9_000)),
            store_grant("g2", "web_fetch", GrantScope::Session, None),
        ] {
            store.add_grant(grant).expect("valid grant");
        }
        let mut other = GrantStore::new();
        for grant in [
            store_grant("g3", "web_search", GrantScope::Session, None),
            store_grant("g4", "read_file", GrantScope::Pattern, Some(9_000)),
        ] {
            other.add_grant(grant).expect("valid grant");
        }
        assert!(other.revoke("g4", 1_300));

        assert_eq!(store.merge(other), 2);
        assert_eq!(store.len(), 4);
        let ids: Vec<&str> = store
            .grants()
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["g1", "g2", "g3", "g4"],
            "new grants are appended in the other store's insertion order"
        );
        assert_eq!(
            store.get("g4").expect("merged grant").revoked_at_ms,
            Some(1_300),
            "a revocation recorded in the other store travels with its grant"
        );
        let active_ids: Vec<&str> = store
            .list_active(2_000)
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(active_ids, ["g1", "g2", "g3"]);

        assert_eq!(
            store.merge(GrantStore::new()),
            0,
            "merging an empty store adds nothing"
        );
        assert_eq!(store.len(), 4);
    }

    #[test]
    fn store_merge_is_first_wins_per_grant_id_and_skips_conflicts() {
        let mut store = GrantStore::new();
        for grant in [
            store_grant("g1", "run_command", GrantScope::Pattern, Some(9_000)),
            store_grant("g-left", "web_fetch", GrantScope::Session, None),
        ] {
            store.add_grant(grant).expect("valid grant");
        }
        assert!(store.revoke("g1", 1_200));

        let mut other = GrantStore::new();
        for grant in [
            store_grant("g-new-1", "read_file", GrantScope::Session, None),
            store_grant("g1", "web_search", GrantScope::Pattern, Some(8_000)),
            store_grant("g-left", "list_dir", GrantScope::Session, None),
            store_grant("g-new-2", "write_file", GrantScope::Pattern, Some(9_000)),
        ] {
            other.add_grant(grant).expect("valid grant");
        }
        let other_again = other.clone();

        assert_eq!(store.merge(other), 2, "only the two new ids are added");
        assert_eq!(store.len(), 4);
        let ids: Vec<&str> = store
            .grants()
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(ids, ["g1", "g-left", "g-new-1", "g-new-2"]);
        let kept = store.get("g1").expect("stored grant");
        assert_eq!(kept.tool_pattern, "run_command");
        assert_eq!(kept.expires_at_ms, Some(9_000));
        assert_eq!(
            kept.revoked_at_ms,
            Some(1_200),
            "the existing copy wins wholesale; the other store's live \
             copy does not resurrect or replace it"
        );
        assert_eq!(
            store.get("g-left").expect("stored grant").tool_pattern,
            "web_fetch"
        );

        assert_eq!(
            store.merge(other_again),
            0,
            "merging a store whose ids are all present adds nothing"
        );
        assert_eq!(store.len(), 4);
        assert_eq!(
            store.get("g1").expect("stored grant").tool_pattern,
            "run_command"
        );
    }

    #[test]
    fn store_retain_active_drops_expired_and_revoked_and_keeps_live_ones() {
        let mut future = store_grant("future", "open_url", GrantScope::Pattern, Some(9_999));
        future.created_at_ms = 9_000;
        let mut store = GrantStore::new();
        for grant in [
            store_grant("live", "run_command", GrantScope::Pattern, Some(9_000)),
            store_grant("session-live", "web_fetch", GrantScope::Session, None),
            store_grant("expired", "web_search", GrantScope::Pattern, Some(1_500)),
            store_grant(
                "expires-at-now",
                "read_file",
                GrantScope::Pattern,
                Some(5_000),
            ),
            store_grant(
                "session-expired",
                "write_file",
                GrantScope::Session,
                Some(2_000),
            ),
            store_grant("revoked", "list_dir", GrantScope::Pattern, Some(9_000)),
            store_grant("revoked-session", "open_url", GrantScope::Session, None),
            future,
        ] {
            store.add_grant(grant).expect("valid grant");
        }
        assert!(store.revoke("revoked", 1_200));
        assert!(store.revoke("revoked-session", 1_300));
        assert_eq!(store.len(), 8);

        // At 5_000 the expired, expiring-now, session-expired and revoked
        // grants are dead, and the future grant is not yet active: only
        // `is_active_at` grants are retained.
        assert_eq!(store.retain_active(5_000), 6);
        assert_eq!(store.len(), 2);
        for dropped in [
            "expired",
            "expires-at-now",
            "session-expired",
            "revoked",
            "revoked-session",
            "future",
        ] {
            assert!(store.get(dropped).is_none(), "{dropped} was dropped");
        }
        let ids: Vec<&str> = store
            .grants()
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["live", "session-live"],
            "live grants stay, in their original order"
        );
        let active_ids: Vec<&str> = store
            .list_active(5_000)
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(active_ids, ["live", "session-live"]);

        assert_eq!(
            store.retain_active(5_000),
            0,
            "retaining again at the same instant drops nothing new"
        );
        assert_eq!(store.len(), 2);

        let mut empty = GrantStore::new();
        assert_eq!(empty.retain_active(5_000), 0);
        assert!(empty.is_empty());
    }

    #[test]
    fn store_from_grants_round_trips_ids_and_insertion_order_and_into_grants_exports_them() {
        let mut store = GrantStore::new();
        for grant in [
            store_grant("g1", "run_command", GrantScope::Pattern, Some(9_000)),
            store_grant("g2", "web_fetch", GrantScope::Session, None),
            // Structurally valid even though already expired at query
            // time, so it round-trips like any other stored grant.
            store_grant("g3", "web_search", GrantScope::Pattern, Some(1_500)),
        ] {
            store.add_grant(grant).expect("valid grant");
        }

        let rebuilt = GrantStore::from_grants(store.grants().to_vec()).expect("round-trip");
        assert_eq!(rebuilt, store);
        let ids: Vec<&str> = rebuilt
            .grants()
            .iter()
            .map(|grant| grant.id.as_str())
            .collect();
        assert_eq!(ids, ["g1", "g2", "g3"], "ids and order are preserved");
        assert_eq!(
            rebuilt.into_grants(),
            store.grants().to_vec(),
            "the consuming export hands back every grant in insertion order"
        );

        let empty = GrantStore::from_grants(Vec::new()).expect("empty input");
        assert!(empty.is_empty());
        assert!(empty.into_grants().is_empty());
    }

    #[test]
    fn store_from_grants_refuses_a_duplicate_id() {
        assert_eq!(
            GrantStore::from_grants(vec![
                store_grant("g1", "run_command", GrantScope::Session, None),
                store_grant("g2", "web_fetch", GrantScope::Session, None),
                store_grant("g1", "web_search", GrantScope::Session, None),
            ]),
            Err(GrantStoreError::DuplicateId),
            "the second use of an id refuses the whole build, with no \
             partial store handed back"
        );
    }

    #[test]
    fn store_from_grants_refuses_an_invalid_grant_and_returns_the_first_error() {
        let mut already_revoked = store_grant("g1", "run_command", GrantScope::Session, None);
        already_revoked.revoked_at_ms = Some(1_200);
        for (label, grants, expected) in [
            (
                "empty id",
                vec![store_grant("", "run_command", GrantScope::Session, None)],
                GrantStoreError::EmptyId,
            ),
            (
                "persisted grant without an expiry",
                vec![store_grant("g1", "run_command", GrantScope::Pattern, None)],
                GrantStoreError::MissingExpiry,
            ),
            (
                "expiry at the creation instant",
                vec![store_grant(
                    "g1",
                    "run_command",
                    GrantScope::Pattern,
                    Some(1_000),
                )],
                GrantStoreError::ExpiresAtOrBeforeCreated,
            ),
            (
                "already revoked",
                vec![already_revoked],
                GrantStoreError::AlreadyRevoked,
            ),
        ] {
            assert_eq!(GrantStore::from_grants(grants), Err(expected), "{label}");
        }

        // Insertion goes in order, so an invalid grant after a valid one
        // is the error reported — and the valid prefix is not handed
        // back as a partial store.
        assert_eq!(
            GrantStore::from_grants(vec![
                store_grant("g1", "run_command", GrantScope::Session, None),
                store_grant("g2", "", GrantScope::Session, None),
                store_grant("g1", "web_fetch", GrantScope::Session, None),
            ]),
            Err(GrantStoreError::EmptyTool),
            "the first refusal in order wins over the later duplicate"
        );
    }

    fn live_store() -> GrantStore {
        let mut store = GrantStore::new();
        store
            .add_grant(store_grant(
                "g-live",
                "run_command",
                GrantScope::Pattern,
                Some(9_000),
            ))
            .expect("live grant");
        store
    }

    #[test]
    fn check_grant_allowed_names_the_covering_grant() {
        let store = live_store();
        for class in ["T1", "T2"] {
            let decision = check_grant(&store, "run_command", class, 2_000);
            assert_eq!(
                decision,
                GrantDecision::Allowed {
                    grant_id: "g-live".to_string()
                },
                "class {class}"
            );
            assert!(decision.is_allowed());
            assert_eq!(decision.reason(), None);
        }

        // The first live matching grant in insertion order is named: a
        // revoked match stored earlier does not shadow it.
        let mut store = GrantStore::new();
        store
            .add_grant(store_grant(
                "g-dead",
                "run_command",
                GrantScope::Pattern,
                Some(9_000),
            ))
            .expect("valid grant");
        store
            .add_grant(store_grant(
                "g-live-2",
                "run_command",
                GrantScope::Session,
                None,
            ))
            .expect("valid grant");
        assert!(store.revoke("g-dead", 1_200));
        assert_eq!(
            check_grant(&store, "run_command", "T2", 2_000),
            GrantDecision::Allowed {
                grant_id: "g-live-2".to_string()
            }
        );
    }

    #[test]
    fn check_grant_no_grant_when_the_store_is_empty() {
        let decision = check_grant(&GrantStore::new(), "run_command", "T2", 2_000);
        assert_eq!(
            decision,
            GrantDecision::Denied {
                reason: DenyReason::NoGrant
            }
        );
        assert!(!decision.is_allowed());
        assert_eq!(decision.reason(), Some(DenyReason::NoGrant));
    }

    #[test]
    fn check_grant_tool_mismatch_when_no_grant_names_the_tool() {
        let store = live_store();
        for tool in ["web_fetch", "run_command_extra", "Run_Command", ""] {
            assert_eq!(
                check_grant(&store, tool, "T2", 2_000),
                GrantDecision::Denied {
                    reason: DenyReason::ToolMismatch
                },
                "tool {tool:?}"
            );
        }
    }

    #[test]
    fn check_grant_expired_when_matching_grants_are_dead_by_time() {
        let mut store = GrantStore::new();
        store
            .add_grant(store_grant(
                "g-expired",
                "run_command",
                GrantScope::Pattern,
                Some(1_500),
            ))
            .expect("valid grant");
        assert_eq!(
            check_grant(&store, "run_command", "T2", 1_500),
            GrantDecision::Denied {
                reason: DenyReason::Expired
            },
            "the expiry instant is already expired"
        );
        assert_eq!(
            check_grant(&store, "run_command", "T2", 2_000),
            GrantDecision::Denied {
                reason: DenyReason::Expired
            }
        );

        // Not yet created is a time reason too, and folds into Expired:
        // there is no not-yet-valid reason of its own.
        let mut future = store_grant("g-future", "web_fetch", GrantScope::Pattern, Some(9_999));
        future.created_at_ms = 9_000;
        store.add_grant(future).expect("valid grant");
        assert_eq!(
            check_grant(&store, "web_fetch", "T2", 2_000),
            GrantDecision::Denied {
                reason: DenyReason::Expired
            }
        );
    }

    #[test]
    fn check_grant_revoked_when_a_matching_grant_was_revoked() {
        let mut store = live_store();
        assert!(store.revoke("g-live", 1_200));
        assert_eq!(
            check_grant(&store, "run_command", "T2", 2_000),
            GrantDecision::Denied {
                reason: DenyReason::Revoked
            }
        );

        // Revocation outranks expiry when matching grants are dead both
        // ways and none is live.
        let mut store = GrantStore::new();
        store
            .add_grant(store_grant(
                "g-expired",
                "run_command",
                GrantScope::Pattern,
                Some(1_500),
            ))
            .expect("valid grant");
        store
            .add_grant(store_grant(
                "g-revoked",
                "run_command",
                GrantScope::Session,
                None,
            ))
            .expect("valid grant");
        assert!(store.revoke("g-revoked", 1_200));
        assert_eq!(
            check_grant(&store, "run_command", "T2", 2_000),
            GrantDecision::Denied {
                reason: DenyReason::Revoked
            }
        );
    }

    #[test]
    fn check_grant_class_not_covered_for_non_grantable_or_unknown_classes() {
        let store = live_store();
        for class in ["T0", "T3", "t2", "ask", "session", ""] {
            assert_eq!(
                check_grant(&store, "run_command", class, 2_000),
                GrantDecision::Denied {
                    reason: DenyReason::ClassNotCovered
                },
                "class {class:?}"
            );
        }
        // The class gate comes first: even an empty store reports it,
        // because no grant could ever cover such a class.
        assert_eq!(
            check_grant(&GrantStore::new(), "run_command", "T3", 2_000),
            GrantDecision::Denied {
                reason: DenyReason::ClassNotCovered
            }
        );
    }

    #[test]
    fn check_grant_agrees_with_grant_allows_on_allowed_verdicts() {
        let mut revoked_store = live_store();
        assert!(revoked_store.revoke("g-live", 1_200));
        let mut expired_store = GrantStore::new();
        expired_store
            .add_grant(store_grant(
                "g-expired",
                "run_command",
                GrantScope::Pattern,
                Some(1_500),
            ))
            .expect("valid grant");
        let stores = [
            GrantStore::new(),
            live_store(),
            expired_store,
            revoked_store,
        ];
        for store in &stores {
            for tier in TierInput::ALL {
                for tool in ["run_command", "web_fetch", ""] {
                    for now_ms in [500, 1_500, 2_000, 9_000] {
                        let decision = check_grant(store, tool, tier.as_str(), now_ms);
                        assert_eq!(
                            decision.is_allowed(),
                            grant_allows(store.grants(), tool, tier, now_ms),
                            "tool {tool:?} tier {} at {now_ms}",
                            tier.as_str()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn deny_reason_labels_are_stable() {
        assert_eq!(
            DenyReason::ALL.map(|reason| reason.as_str()),
            [
                "no_grant",
                "expired",
                "revoked",
                "class_not_covered",
                "tool_mismatch"
            ]
        );
    }

    #[test]
    fn check_budget_allows_costs_up_to_remaining_without_spending() {
        let budget = PromptBudget { used: 1, limit: 3 };
        assert_eq!(budget.remaining(), 2);
        assert_eq!(
            check_budget(&budget, 0),
            BudgetDecision::Allowed { remaining_after: 2 }
        );
        assert_eq!(
            check_budget(&budget, 1),
            BudgetDecision::Allowed { remaining_after: 1 }
        );
        assert_eq!(
            check_budget(&budget, 2),
            BudgetDecision::Allowed { remaining_after: 0 }
        );
        assert!(check_budget(&budget, 2).is_allowed());
        assert_eq!(budget.used, 1, "a check spends nothing");
        assert_eq!(budget.remaining(), 2);
    }

    #[test]
    fn check_budget_denies_costs_over_remaining_and_reports_them() {
        let budget = PromptBudget { used: 1, limit: 3 };
        assert_eq!(
            check_budget(&budget, 3),
            BudgetDecision::Denied {
                cost: 3,
                remaining: 2
            }
        );
        assert_eq!(
            check_budget(&budget, u32::MAX),
            BudgetDecision::Denied {
                cost: u32::MAX,
                remaining: 2
            }
        );
        assert!(!check_budget(&budget, 3).is_allowed());

        let exhausted = PromptBudget::new(0);
        assert_eq!(
            check_budget(&exhausted, 0),
            BudgetDecision::Allowed { remaining_after: 0 },
            "a zero cost always fits"
        );
        assert_eq!(
            check_budget(&exhausted, 1),
            BudgetDecision::Denied {
                cost: 1,
                remaining: 0
            }
        );

        let overdrawn = PromptBudget { used: 5, limit: 2 };
        assert_eq!(
            check_budget(&overdrawn, 1),
            BudgetDecision::Denied {
                cost: 1,
                remaining: 0
            },
            "remaining saturates at zero past the limit"
        );
    }

    #[test]
    fn try_consume_happy_path_spends_once_and_receipt_names_the_grant() {
        let store = live_store();
        let mut budget = PromptBudget::new(3);

        let receipt = try_consume(&mut budget, &store, "run_command", "T2", 1, 2_000)
            .expect("live grant and room in the budget");
        assert_eq!(
            receipt,
            ConsumeReceipt {
                grant_id: "g-live".to_string(),
                remaining_after: 2,
            }
        );
        assert_eq!(budget.used, 1, "a cost of one spends exactly once");
        assert_eq!(budget.remaining(), 2);

        // A larger allowed cost spends one consume() per unit.
        let receipt = try_consume(&mut budget, &store, "run_command", "T1", 2, 2_000)
            .expect("live grant and exactly enough budget left");
        assert_eq!(
            receipt,
            ConsumeReceipt {
                grant_id: "g-live".to_string(),
                remaining_after: 0,
            }
        );
        assert_eq!(budget.used, 3);
        assert_eq!(budget.remaining(), 0);
    }

    #[test]
    fn try_consume_grant_denied_spends_nothing() {
        let mut revoked_store = live_store();
        assert!(revoked_store.revoke("g-live", 1_200));
        let mut expired_store = GrantStore::new();
        expired_store
            .add_grant(store_grant(
                "g-expired",
                "run_command",
                GrantScope::Pattern,
                Some(1_500),
            ))
            .expect("valid grant");

        for (label, store, tool, class, reason) in [
            (
                "empty store",
                GrantStore::new(),
                "run_command",
                "T2",
                DenyReason::NoGrant,
            ),
            (
                "tool mismatch",
                live_store(),
                "web_fetch",
                "T2",
                DenyReason::ToolMismatch,
            ),
            (
                "class not covered",
                live_store(),
                "run_command",
                "T3",
                DenyReason::ClassNotCovered,
            ),
            (
                "revoked",
                revoked_store,
                "run_command",
                "T2",
                DenyReason::Revoked,
            ),
            (
                "expired",
                expired_store,
                "run_command",
                "T2",
                DenyReason::Expired,
            ),
        ] {
            // The cost fits the budget, so the grant is the only denial.
            let mut budget = PromptBudget { used: 1, limit: 3 };
            assert_eq!(
                try_consume(&mut budget, &store, tool, class, 2, 2_000),
                Err(ConsumeDenial::Grant(reason)),
                "{label}"
            );
            assert_eq!(budget.used, 1, "{label}: a grant denial spends nothing");
            assert_eq!(budget.remaining(), 2, "{label}");
        }
    }

    #[test]
    fn try_consume_budget_denied_spends_nothing() {
        let store = live_store();

        let mut budget = PromptBudget { used: 1, limit: 3 };
        assert_eq!(
            try_consume(&mut budget, &store, "run_command", "T2", 3, 2_000),
            Err(ConsumeDenial::Budget {
                cost: 3,
                remaining: 2
            })
        );
        assert_eq!(budget.used, 1, "a budget denial spends nothing");
        assert_eq!(budget.remaining(), 2);

        let mut exhausted = PromptBudget::new(0);
        assert_eq!(
            try_consume(&mut exhausted, &store, "run_command", "T2", 1, 2_000),
            Err(ConsumeDenial::Budget {
                cost: 1,
                remaining: 0
            })
        );
        assert_eq!(exhausted.used, 0);

        let mut overdrawn = PromptBudget { used: 5, limit: 2 };
        assert_eq!(
            try_consume(&mut overdrawn, &store, "run_command", "T2", 1, 2_000),
            Err(ConsumeDenial::Budget {
                cost: 1,
                remaining: 0
            }),
            "remaining saturates at zero past the limit"
        );
        assert_eq!(overdrawn.used, 5);
    }

    #[test]
    fn try_consume_zero_cost_with_a_grant_spends_nothing() {
        let store = live_store();

        let mut exhausted = PromptBudget { used: 2, limit: 2 };
        assert_eq!(
            try_consume(&mut exhausted, &store, "run_command", "T2", 0, 2_000),
            Ok(ConsumeReceipt {
                grant_id: "g-live".to_string(),
                remaining_after: 0,
            }),
            "a zero cost fits even an exhausted budget"
        );
        assert_eq!(exhausted.used, 2, "a zero cost spends zero");

        let mut fresh = PromptBudget::new(3);
        assert_eq!(
            try_consume(&mut fresh, &store, "run_command", "T2", 0, 2_000),
            Ok(ConsumeReceipt {
                grant_id: "g-live".to_string(),
                remaining_after: 3,
            })
        );
        assert_eq!(fresh.used, 0);
        assert_eq!(fresh.remaining(), 3);
    }

    #[test]
    fn render_grants_text_empty_store_is_empty_string() {
        assert_eq!(render_grants_text(&GrantStore::new(), 2_000), "");
    }

    #[test]
    fn render_grants_text_lists_each_state_in_insertion_order() {
        let mut future = store_grant("g-future", "open_url", GrantScope::Pattern, Some(9_999));
        future.created_at_ms = 9_000;
        let mut store = GrantStore::new();
        for grant in [
            store_grant("g-active", "run_command", GrantScope::Pattern, Some(9_000)),
            store_grant("g-session", "web_fetch", GrantScope::Session, None),
            store_grant("g-expired", "web_search", GrantScope::Pattern, Some(1_500)),
            store_grant("g-revoked", "read_file", GrantScope::Session, None),
            future,
        ] {
            store.add_grant(grant).expect("valid grant");
        }
        assert!(store.revoke("g-revoked", 1_200));

        assert_eq!(
            render_grants_text(&store, 2_000),
            "g-active tool=run_command class=pattern state=active\n\
             g-session tool=web_fetch class=session state=active\n\
             g-expired tool=web_search class=pattern state=expired\n\
             g-revoked tool=read_file class=session state=revoked\n\
             g-future tool=open_url class=pattern state=future",
            "one line per grant, in insertion order, with no trailing newline"
        );
    }

    #[test]
    fn render_grants_text_revoked_outranks_expired_and_future() {
        let mut future = store_grant("g-future", "web_fetch", GrantScope::Pattern, Some(9_999));
        future.created_at_ms = 9_000;
        let mut store = GrantStore::new();
        for grant in [
            store_grant("g-expired", "run_command", GrantScope::Pattern, Some(1_500)),
            future,
        ] {
            store.add_grant(grant).expect("valid grant");
        }
        assert!(store.revoke("g-expired", 1_200));
        assert!(store.revoke("g-future", 1_300));

        assert_eq!(
            render_grants_text(&store, 2_000),
            "g-expired tool=run_command class=pattern state=revoked\n\
             g-future tool=web_fetch class=pattern state=revoked",
            "revoked wins over both expired and future"
        );
    }

    #[test]
    fn render_grant_events_empty_store_says_no_grants() {
        assert_eq!(render_grant_events(&GrantStore::new(), 2_000), "no grants");
    }

    #[test]
    fn render_grant_events_numbers_each_grant_line_from_one_in_insertion_order() {
        let mut future = store_grant("g-future", "open_url", GrantScope::Pattern, Some(9_999));
        future.created_at_ms = 9_000;
        let mut store = GrantStore::new();
        for grant in [
            store_grant("g-active", "run_command", GrantScope::Pattern, Some(9_000)),
            store_grant("g-session", "web_fetch", GrantScope::Session, None),
            store_grant("g-expired", "web_search", GrantScope::Pattern, Some(1_500)),
            store_grant("g-revoked", "read_file", GrantScope::Session, None),
            future,
        ] {
            store.add_grant(grant).expect("valid grant");
        }
        assert!(store.revoke("g-revoked", 1_200));

        assert_eq!(
            render_grant_events(&store, 2_000),
            "1. g-active tool=run_command class=pattern state=active\n\
             2. g-session tool=web_fetch class=session state=active\n\
             3. g-expired tool=web_search class=pattern state=expired\n\
             4. g-revoked tool=read_file class=session state=revoked\n\
             5. g-future tool=open_url class=pattern state=future",
            "one numbered line per grant, in insertion order, with no trailing newline"
        );
    }

    #[test]
    fn render_budget_text_fresh_budget_shows_full_remaining() {
        let budget = PromptBudget::new(3);
        assert_eq!(
            render_budget_text(&budget),
            "budget used=0 remaining=3 limit=3"
        );
    }

    #[test]
    fn render_budget_text_exhausted_budget_shows_zero_remaining() {
        let budget = PromptBudget { used: 3, limit: 3 };
        assert_eq!(
            render_budget_text(&budget),
            "budget used=3 remaining=0 limit=3"
        );

        // A zero-limit budget is exhausted from the start.
        let zero = PromptBudget::new(0);
        assert_eq!(
            render_budget_text(&zero),
            "budget used=0 remaining=0 limit=0"
        );
    }

    #[test]
    fn render_budget_text_partial_budget_shows_the_saturating_remaining() {
        let budget = PromptBudget { used: 1, limit: 3 };
        assert_eq!(
            render_budget_text(&budget),
            "budget used=1 remaining=2 limit=3"
        );

        // An overdrawn budget renders the saturating remaining of zero,
        // never a negative count.
        let overdrawn = PromptBudget { used: 5, limit: 2 };
        assert_eq!(
            render_budget_text(&overdrawn),
            "budget used=5 remaining=0 limit=2"
        );
    }
}
