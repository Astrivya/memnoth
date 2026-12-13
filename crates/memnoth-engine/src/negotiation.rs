//! Tool-access negotiation: offers, counter-offers, and leases. Pure rules.
//!
//! A [`NegotiationOffer`] records one ask: a tool, the scope it wants, how
//! wide that scope is, and the class of access it wants. [`evaluate`] turns
//! an offer into at most one deterministic [`CounterOffer`]: the requested
//! class narrows by one tier and the requested scope narrows by one step,
//! and a counter-offer never widens either dimension. Floors are not
//! waivable: a denied or destructive ask yields no counter-offer at all,
//! only a [`RefusalReason`].
//!
//! An accepted counter-offer mints a [`Lease`]: a hash-bound, single-use
//! token carrying the tool, the workspace scope, a caller-supplied pin
//! hash, and an expiry. [`lease_is_valid`] checks a lease against an
//! attempted tool and scope at a caller-supplied instant: the match must
//! be exact, the lease must be unexpired, and a consumed single-use lease
//! never validates again.
//!
//! Everything here is pure: no I/O, no clocks, no storage, and no hashing.
//! Callers supply the current instant (`now_ms`), the counter-offer TTL,
//! and the pin hash placeholder; this module only decides.

use std::fmt;

/// Where an offer sits in its lifecycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OfferState {
    /// The ask is open and has not been answered.
    Offered,
    /// A narrowed counter-offer has been made in response.
    Countered,
    /// The counter-offer (or the ask) was accepted.
    Accepted,
    /// The ask was refused; no lease follows from it.
    Refused,
    /// The offer deadline passed before acceptance.
    Expired,
}

impl OfferState {
    /// Lowercase name: `offered`, `countered`, `accepted`, `refused`, or
    /// `expired`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Offered => "offered",
            Self::Countered => "countered",
            Self::Accepted => "accepted",
            Self::Refused => "refused",
            Self::Expired => "expired",
        }
    }
}

impl fmt::Display for OfferState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How wide the scope of an ask is, from broadest to narrowest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScopeClass {
    /// Unbounded: wherever the tool can reach.
    Anywhere,
    /// Bounded to one workspace.
    Workspace,
    /// Bounded to one exact item.
    ExactItem,
}

impl ScopeClass {
    /// Lowercase name: `anywhere`, `workspace`, or `exact_item`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Anywhere => "anywhere",
            Self::Workspace => "workspace",
            Self::ExactItem => "exact_item",
        }
    }

    /// Width rank: anywhere 2, workspace 1, exact item 0.
    ///
    /// A narrower scope class always has a strictly smaller width, unless
    /// the class is already at the narrowest step.
    pub fn width(&self) -> u8 {
        match self {
            Self::Anywhere => 2,
            Self::Workspace => 1,
            Self::ExactItem => 0,
        }
    }

    /// One step narrower: anywhere to workspace, workspace to exact item.
    ///
    /// Saturates at [`ScopeClass::ExactItem`]: an exact-item ask cannot
    /// narrow further on the scope axis.
    pub fn narrowed(&self) -> Self {
        match self {
            Self::Anywhere => Self::Workspace,
            Self::Workspace => Self::ExactItem,
            Self::ExactItem => Self::ExactItem,
        }
    }
}

impl fmt::Display for ScopeClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The class of access an ask wants, ordered by tier.
///
/// Declaration order is tier order: a lower tier is always the narrower
/// ask. Tiers follow the consent ladder: denied and gated at the ends,
/// safe read below mutating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RequestClass {
    /// T0: no access at this class, and no negotiation can grant it.
    Denied,
    /// T1: read-only access with no side effects.
    SafeRead,
    /// T2: access that mutates state.
    Mutating,
    /// T3: destructive access; gated every time and never leaseable.
    Destructive,
}

impl RequestClass {
    /// Lowercase name: `denied`, `safe_read`, `mutating`, or `destructive`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Denied => "denied",
            Self::SafeRead => "safe_read",
            Self::Mutating => "mutating",
            Self::Destructive => "destructive",
        }
    }

    /// Consent tier: denied 0, safe read 1, mutating 2, destructive 3.
    pub fn tier(&self) -> u8 {
        match self {
            Self::Denied => 0,
            Self::SafeRead => 1,
            Self::Mutating => 2,
            Self::Destructive => 3,
        }
    }

    /// True when the class is a floor that negotiation cannot move: the
    /// denied floor refuses outright, and the destructive floor is gated
    /// every time, so neither ever yields a counter-offer or a lease.
    pub fn is_non_negotiable(&self) -> bool {
        matches!(self, Self::Denied | Self::Destructive)
    }

    /// One tier narrower, or `None` when the class is non-negotiable.
    ///
    /// Mutating narrows to safe read. Safe read is already the floor for
    /// grantable access, so it narrows to itself (saturates): a counter
    /// for a safe-read ask can still narrow the scope axis and adds an
    /// expiry, but the class does not move.
    pub fn narrowed(&self) -> Option<Self> {
        match self {
            Self::Mutating => Some(Self::SafeRead),
            Self::SafeRead => Some(Self::SafeRead),
            Self::Denied | Self::Destructive => None,
        }
    }
}

impl fmt::Display for RequestClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One ask for tool access, as opened by the requester.
///
/// `requested_scope` names the scope (a workspace, a path, a selector);
/// `requested_scope_class` says how wide that naming is, and
/// `requested_class` says what kind of access is wanted. `expires_at_ms`
/// is the offer deadline in epoch milliseconds: at or after it the offer
/// is expired. Constructors store fields as given; [`evaluate`] refuses
/// a blank tool or scope rather than widening around it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NegotiationOffer {
    /// The tool the ask wants to call.
    pub tool: String,
    /// The scope the ask names, for example a workspace identifier.
    pub requested_scope: String,
    /// How wide `requested_scope` is.
    pub requested_scope_class: ScopeClass,
    /// The class of access the ask wants.
    pub requested_class: RequestClass,
    /// Where the offer sits in its lifecycle.
    pub state: OfferState,
    /// Offer deadline, epoch milliseconds; the offer is expired at it.
    pub expires_at_ms: i64,
}

impl NegotiationOffer {
    /// Open a new offer in the [`OfferState::Offered`] state.
    pub fn new(
        tool: impl Into<String>,
        requested_scope: impl Into<String>,
        requested_scope_class: ScopeClass,
        requested_class: RequestClass,
        expires_at_ms: i64,
    ) -> Self {
        Self {
            tool: tool.into(),
            requested_scope: requested_scope.into(),
            requested_scope_class,
            requested_class,
            state: OfferState::Offered,
            expires_at_ms,
        }
    }

    /// True when `now_ms` is at or past the offer deadline. A non-positive
    /// deadline is already expired: a deadline is always required.
    pub fn is_expired(&self, now_ms: i64) -> bool {
        self.expires_at_ms <= 0 || now_ms >= self.expires_at_ms
    }

    /// Evaluate this offer; see [`evaluate`].
    pub fn evaluate(&self, now_ms: i64, ttl_ms: i64) -> Evaluation {
        evaluate(self, now_ms, ttl_ms)
    }
}

/// Why an offer was refused instead of countered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefusalReason {
    /// The tool name is blank.
    EmptyTool,
    /// The requested scope is blank.
    EmptyScope,
    /// The offer is no longer open (accepted, refused, or expired).
    InactiveState(OfferState),
    /// The offer deadline has passed.
    OfferExpired,
    /// The counter-offer TTL must be positive.
    InvalidTtl,
    /// T0: denied class is a floor; nothing is offered.
    DeniedClass,
    /// T3: destructive class is gated every time; no counter, no lease.
    DestructiveClass,
}

impl RefusalReason {
    /// Lowercase name for the refusal.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::EmptyTool => "empty_tool",
            Self::EmptyScope => "empty_scope",
            Self::InactiveState(_) => "inactive_state",
            Self::OfferExpired => "offer_expired",
            Self::InvalidTtl => "invalid_ttl",
            Self::DeniedClass => "denied_class",
            Self::DestructiveClass => "destructive_class",
        }
    }
}

impl fmt::Display for RefusalReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InactiveState(state) => write!(f, "offer is not open: {state}"),
            Self::EmptyTool => f.write_str("tool is empty"),
            Self::EmptyScope => f.write_str("requested scope is empty"),
            Self::OfferExpired => f.write_str("offer deadline has passed"),
            Self::InvalidTtl => f.write_str("counter-offer ttl must be positive"),
            Self::DeniedClass => f.write_str("denied class: no offer is generated"),
            Self::DestructiveClass => {
                f.write_str("destructive class: gated every time, never countered")
            }
        }
    }
}

impl std::error::Error for RefusalReason {}

/// A typed narrowing of an ask: same tool and scope text, one tier down on
/// the class axis where the floor allows, one step down on the scope
/// axis, with an expiry. The scope text is carried over unchanged in this
/// slice; the narrowed classes are the ceilings a lease must enforce, and
/// selector rewriting belongs to callers, not to this pure core.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CounterOffer {
    /// The tool, unchanged from the ask.
    pub tool: String,
    /// The scope, unchanged from the ask.
    pub narrowed_scope: String,
    /// The requested scope class narrowed by one step.
    pub narrowed_scope_class: ScopeClass,
    /// The requested class narrowed by one tier (saturating at safe read).
    pub narrowed_class: RequestClass,
    /// Expiry, epoch milliseconds; the counter is expired at it.
    pub expires_at_ms: i64,
}

impl CounterOffer {
    /// True when `now_ms` is at or past the counter expiry. A
    /// non-positive expiry is already expired.
    pub fn is_expired(&self, now_ms: i64) -> bool {
        self.expires_at_ms <= 0 || now_ms >= self.expires_at_ms
    }

    /// True when this counter narrows `offer` without widening it: same
    /// tool and scope text, class tier and scope width no greater than
    /// the ask, and at least one of the two axes strictly narrower.
    pub fn narrows(&self, offer: &NegotiationOffer) -> bool {
        self.tool == offer.tool
            && self.narrowed_scope == offer.requested_scope
            && self.narrowed_class.tier() <= offer.requested_class.tier()
            && self.narrowed_scope_class.width() <= offer.requested_scope_class.width()
            && (self.narrowed_class.tier() < offer.requested_class.tier()
                || self.narrowed_scope_class.width() < offer.requested_scope_class.width())
    }
}

/// The outcome of [`evaluate`]: exactly one counter-offer, or a refusal.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Evaluation {
    /// A narrowed counter-offer, ready to accept or decline.
    Counter(CounterOffer),
    /// No counter-offer exists for this ask; the reason is the floor or
    /// the defect that stopped it.
    Refused(RefusalReason),
}

impl Evaluation {
    /// The counter-offer, when one was generated.
    pub fn counter(&self) -> Option<&CounterOffer> {
        match self {
            Self::Counter(counter) => Some(counter),
            Self::Refused(_) => None,
        }
    }

    /// True when no counter-offer was generated.
    pub fn is_refusal(&self) -> bool {
        self.counter().is_none()
    }
}

/// Evaluate an offer into a counter-offer or a refusal. Pure and
/// deterministic: the same inputs always yield the same outcome.
///
/// Checks run in a fixed order, failing closed at the first defect:
/// blank tool, blank scope, offer not open, offer deadline passed,
/// non-positive TTL, then the class floor. A denied (T0) or destructive
/// (T3) class is refused with no counter-offer. Any other class counters
/// at one tier narrower (safe read saturates at the grantable floor) and
/// one scope step narrower (exact item saturates), expiring at
/// `now_ms + ttl_ms`.
///
/// On refusal the caller records the reason; nothing here mutates the
/// offer, and no lease is minted as a side effect.
pub fn evaluate(offer: &NegotiationOffer, now_ms: i64, ttl_ms: i64) -> Evaluation {
    if offer.tool.trim().is_empty() {
        return Evaluation::Refused(RefusalReason::EmptyTool);
    }
    if offer.requested_scope.trim().is_empty() {
        return Evaluation::Refused(RefusalReason::EmptyScope);
    }
    if !matches!(offer.state, OfferState::Offered | OfferState::Countered) {
        return Evaluation::Refused(RefusalReason::InactiveState(offer.state));
    }
    if offer.is_expired(now_ms) {
        return Evaluation::Refused(RefusalReason::OfferExpired);
    }
    if ttl_ms <= 0 {
        return Evaluation::Refused(RefusalReason::InvalidTtl);
    }
    let narrowed_class = match offer.requested_class.narrowed() {
        Some(class) => class,
        None => {
            return Evaluation::Refused(match offer.requested_class {
                RequestClass::Denied => RefusalReason::DeniedClass,
                _ => RefusalReason::DestructiveClass,
            });
        }
    };
    Evaluation::Counter(CounterOffer {
        tool: offer.tool.clone(),
        narrowed_scope: offer.requested_scope.clone(),
        narrowed_scope_class: offer.requested_scope_class.narrowed(),
        narrowed_class,
        expires_at_ms: now_ms.saturating_add(ttl_ms),
    })
}

/// A hash-bound token minted from an accepted counter-offer.
///
/// The lease binds the tool, the workspace scope, and `pin_hash` — an
/// opaque, caller-supplied placeholder for the hash of the tool
/// definition the offer was made against. This module never computes the
/// hash; it only requires one to be present and carries it unchanged, so
/// any change to the bound definition is a different lease to callers
/// that compare pin hashes before dispatch. A blank pin hash fails
/// closed in [`Lease::is_valid`].
///
/// `single_use` leases validate once: [`Lease::mark_consumed`] retires
/// them permanently. Multi-use leases ignore the consumed flag.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Lease {
    /// The tool this lease permits.
    pub tool: String,
    /// The workspace scope this lease permits, matched exactly.
    pub workspace_scope: String,
    /// Caller-supplied hash of the bound tool definition; opaque here.
    pub pin_hash: String,
    /// Expiry, epoch milliseconds; the lease is expired at it.
    pub expires_at_ms: i64,
    /// When true, the lease validates at most once.
    pub single_use: bool,
    /// Set when a single-use lease has been spent.
    pub consumed: bool,
}

impl Lease {
    /// Build a single-use lease. Fields are stored as given; call
    /// [`Lease::is_valid`] to check them.
    pub fn new(
        tool: impl Into<String>,
        workspace_scope: impl Into<String>,
        pin_hash: impl Into<String>,
        expires_at_ms: i64,
    ) -> Self {
        Self {
            tool: tool.into(),
            workspace_scope: workspace_scope.into(),
            pin_hash: pin_hash.into(),
            expires_at_ms,
            single_use: true,
            consumed: false,
        }
    }

    /// Mint a single-use lease from an accepted counter-offer, binding
    /// the counter's tool, narrowed scope, and expiry to `pin_hash`.
    pub fn from_counter_offer(counter: &CounterOffer, pin_hash: impl Into<String>) -> Self {
        Self::new(
            counter.tool.clone(),
            counter.narrowed_scope.clone(),
            pin_hash,
            counter.expires_at_ms,
        )
    }

    /// True when `now_ms` is at or past the lease expiry. A non-positive
    /// expiry is already expired: a lease always carries a deadline.
    pub fn is_expired(&self, now_ms: i64) -> bool {
        self.expires_at_ms <= 0 || now_ms >= self.expires_at_ms
    }

    /// Spend a single-use lease. After this, [`Lease::is_valid`] is false
    /// for this lease at every instant.
    pub fn mark_consumed(&mut self) {
        self.consumed = true;
    }

    /// True when this lease permits `tool` in `workspace_scope` at
    /// `now_ms`; see [`lease_is_valid`].
    pub fn is_valid(&self, tool: &str, workspace_scope: &str, now_ms: i64) -> bool {
        lease_is_valid(self, tool, workspace_scope, now_ms)
    }
}

/// True when `lease` permits `tool` in `workspace_scope` at `now_ms`.
///
/// All of these must hold, failing closed: the stored tool, scope, and
/// pin hash are non-blank; the attempted tool and scope match the lease
/// exactly (case-sensitive, no trimming or prefix matching); the instant
/// is before the expiry (the expiry instant itself is already expired);
/// and a single-use lease has not been consumed. Pure: reads no clock.
pub fn lease_is_valid(lease: &Lease, tool: &str, workspace_scope: &str, now_ms: i64) -> bool {
    if lease.tool.trim().is_empty()
        || lease.workspace_scope.trim().is_empty()
        || lease.pin_hash.trim().is_empty()
        || tool.trim().is_empty()
        || workspace_scope.trim().is_empty()
    {
        return false;
    }
    if lease.tool != tool || lease.workspace_scope != workspace_scope {
        return false;
    }
    if lease.is_expired(now_ms) {
        return false;
    }
    !(lease.single_use && lease.consumed)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000_000;
    const TTL: i64 = 15 * 60_000;

    fn offer(class: RequestClass, scope_class: ScopeClass) -> NegotiationOffer {
        NegotiationOffer::new("fs_read", "repo-b", scope_class, class, NOW + 60_000)
    }

    #[test]
    fn mutating_anywhere_counters_one_tier_down_and_one_step_narrower() {
        let ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        let evaluation = evaluate(&ask, NOW, TTL);
        let counter = evaluation.counter().expect("mutating ask counters");
        assert_eq!(counter.tool, "fs_read");
        assert_eq!(counter.narrowed_scope, "repo-b");
        assert_eq!(counter.narrowed_class, RequestClass::SafeRead);
        assert_eq!(
            counter.narrowed_class.tier(),
            ask.requested_class.tier() - 1
        );
        assert_eq!(counter.narrowed_scope_class, ScopeClass::Workspace);
        assert_eq!(counter.expires_at_ms, NOW + TTL);
        assert!(counter.narrows(&ask));
        assert!(!evaluation.is_refusal());
    }

    #[test]
    fn counter_never_widens_for_any_negotiable_ask() {
        for class in [RequestClass::SafeRead, RequestClass::Mutating] {
            for scope_class in [
                ScopeClass::Anywhere,
                ScopeClass::Workspace,
                ScopeClass::ExactItem,
            ] {
                let ask = offer(class, scope_class);
                let counter = ask
                    .evaluate(NOW, TTL)
                    .counter()
                    .expect("negotiable ask counters")
                    .clone();
                assert_eq!(counter.tool, ask.tool);
                assert_eq!(counter.narrowed_scope, ask.requested_scope);
                assert!(counter.narrowed_class.tier() <= ask.requested_class.tier());
                assert!(counter.narrowed_scope_class.width() <= ask.requested_scope_class.width());
                assert_eq!(counter.expires_at_ms, NOW + TTL);
                if class == RequestClass::Mutating {
                    assert_eq!(counter.narrowed_class, RequestClass::SafeRead);
                    assert!(counter.narrows(&ask));
                }
            }
        }
    }

    #[test]
    fn safe_read_saturates_at_the_floor_and_still_narrows_scope() {
        let ask = offer(RequestClass::SafeRead, ScopeClass::Anywhere);
        let counter = evaluate(&ask, NOW, TTL).counter().unwrap().clone();
        assert_eq!(counter.narrowed_class, RequestClass::SafeRead);
        assert_eq!(counter.narrowed_scope_class, ScopeClass::Workspace);
        assert!(counter.narrows(&ask));

        let exact = offer(RequestClass::SafeRead, ScopeClass::ExactItem);
        let counter = evaluate(&exact, NOW, TTL).counter().unwrap().clone();
        assert_eq!(counter.narrowed_scope_class, ScopeClass::ExactItem);
        assert!(!counter.narrows(&exact));
    }

    #[test]
    fn destructive_and_denied_get_no_counter() {
        let destructive = offer(RequestClass::Destructive, ScopeClass::Workspace);
        assert_eq!(
            evaluate(&destructive, NOW, TTL),
            Evaluation::Refused(RefusalReason::DestructiveClass)
        );
        let denied = offer(RequestClass::Denied, ScopeClass::Workspace);
        assert_eq!(
            evaluate(&denied, NOW, TTL),
            Evaluation::Refused(RefusalReason::DeniedClass)
        );
        assert!(RequestClass::Destructive.is_non_negotiable());
        assert!(RequestClass::Denied.is_non_negotiable());
        assert_eq!(RequestClass::Destructive.narrowed(), None);
        assert_eq!(RequestClass::Denied.narrowed(), None);
    }

    #[test]
    fn inactive_and_expired_offers_are_refused() {
        for state in [
            OfferState::Accepted,
            OfferState::Refused,
            OfferState::Expired,
        ] {
            let mut ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
            ask.state = state;
            assert_eq!(
                evaluate(&ask, NOW, TTL),
                Evaluation::Refused(RefusalReason::InactiveState(state))
            );
        }

        let countered = NegotiationOffer {
            state: OfferState::Countered,
            ..offer(RequestClass::Mutating, ScopeClass::Anywhere)
        };
        assert!(evaluate(&countered, NOW, TTL).counter().is_some());

        let ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        assert_eq!(
            evaluate(&ask, ask.expires_at_ms, TTL),
            Evaluation::Refused(RefusalReason::OfferExpired)
        );
        assert_eq!(
            evaluate(&ask, ask.expires_at_ms + 1, TTL),
            Evaluation::Refused(RefusalReason::OfferExpired)
        );
    }

    #[test]
    fn blank_parts_and_bad_ttl_fail_closed() {
        let mut ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        ask.tool = "  ".to_string();
        assert_eq!(
            evaluate(&ask, NOW, TTL),
            Evaluation::Refused(RefusalReason::EmptyTool)
        );

        let mut ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        ask.requested_scope = String::new();
        assert_eq!(
            evaluate(&ask, NOW, TTL),
            Evaluation::Refused(RefusalReason::EmptyScope)
        );

        let ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        for ttl in [0, -1] {
            assert_eq!(
                evaluate(&ask, NOW, ttl),
                Evaluation::Refused(RefusalReason::InvalidTtl)
            );
        }
    }

    #[test]
    fn evaluation_is_deterministic() {
        let ask = offer(RequestClass::Mutating, ScopeClass::Workspace);
        assert_eq!(evaluate(&ask, NOW, TTL), evaluate(&ask, NOW, TTL));
        assert_eq!(ask.evaluate(NOW, TTL), evaluate(&ask, NOW, TTL));
        assert_eq!(ask.state, OfferState::Offered);
    }

    fn sample_lease() -> Lease {
        let ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        let counter = evaluate(&ask, NOW, TTL).counter().unwrap().clone();
        Lease::from_counter_offer(&counter, "sha256:placeholder")
    }

    #[test]
    fn lease_mints_from_counter_and_validates_until_expiry() {
        let lease = sample_lease();
        assert_eq!(lease.tool, "fs_read");
        assert_eq!(lease.workspace_scope, "repo-b");
        assert_eq!(lease.pin_hash, "sha256:placeholder");
        assert_eq!(lease.expires_at_ms, NOW + TTL);
        assert!(lease.single_use);
        assert!(!lease.consumed);

        assert!(lease.is_valid("fs_read", "repo-b", NOW));
        assert!(lease_is_valid(&lease, "fs_read", "repo-b", NOW + TTL - 1));
        assert!(!lease.is_valid("fs_read", "repo-b", NOW + TTL));
        assert!(!lease.is_valid("fs_read", "repo-b", NOW + TTL + 1));
        assert!(lease.is_expired(NOW + TTL));
        assert!(!lease.is_expired(NOW));
    }

    #[test]
    fn lease_scope_and_tool_must_match_exactly() {
        let lease = sample_lease();
        assert!(!lease.is_valid("fs_write", "repo-b", NOW));
        assert!(!lease.is_valid("fs_read", "repo-a", NOW));
        assert!(!lease.is_valid("fs_read", "repo-b/sub", NOW));
        assert!(!lease.is_valid("FS_READ", "repo-b", NOW));
        assert!(!lease.is_valid("fs_read", "REPO-B", NOW));
        assert!(!lease.is_valid("", "repo-b", NOW));
        assert!(!lease.is_valid("fs_read", "", NOW));
    }

    #[test]
    fn consumed_single_use_lease_never_validates_again() {
        let mut lease = sample_lease();
        assert!(lease.is_valid("fs_read", "repo-b", NOW));
        lease.mark_consumed();
        assert!(!lease.is_valid("fs_read", "repo-b", NOW));

        let mut reusable = sample_lease();
        reusable.single_use = false;
        reusable.mark_consumed();
        assert!(reusable.is_valid("fs_read", "repo-b", NOW));
    }

    #[test]
    fn lease_without_pin_hash_fails_closed() {
        let mut lease = sample_lease();
        lease.pin_hash = "  ".to_string();
        assert!(!lease.is_valid("fs_read", "repo-b", NOW));

        let unbound = Lease::new("fs_read", "repo-b", "", NOW + TTL);
        assert!(!unbound.is_valid("fs_read", "repo-b", NOW));
        let no_expiry = Lease::new("fs_read", "repo-b", "sha256:placeholder", 0);
        assert!(!no_expiry.is_valid("fs_read", "repo-b", NOW));
        assert!(no_expiry.is_expired(NOW));
    }

    #[test]
    fn tier_and_width_orderings_are_the_narrowing_axes() {
        assert_eq!(RequestClass::Denied.tier(), 0);
        assert_eq!(RequestClass::SafeRead.tier(), 1);
        assert_eq!(RequestClass::Mutating.tier(), 2);
        assert_eq!(RequestClass::Destructive.tier(), 3);
        assert!(RequestClass::SafeRead < RequestClass::Mutating);

        assert_eq!(ScopeClass::Anywhere.width(), 2);
        assert_eq!(ScopeClass::Workspace.width(), 1);
        assert_eq!(ScopeClass::ExactItem.width(), 0);
        assert_eq!(ScopeClass::Anywhere.narrowed(), ScopeClass::Workspace);
        assert_eq!(ScopeClass::Workspace.narrowed(), ScopeClass::ExactItem);
        assert_eq!(ScopeClass::ExactItem.narrowed(), ScopeClass::ExactItem);

        assert_eq!(OfferState::Offered.to_string(), "offered");
        assert_eq!(ScopeClass::ExactItem.to_string(), "exact_item");
        assert_eq!(RequestClass::Mutating.to_string(), "mutating");
        assert_eq!(
            RefusalReason::DestructiveClass.to_string(),
            "destructive class: gated every time, never countered"
        );
    }
}
