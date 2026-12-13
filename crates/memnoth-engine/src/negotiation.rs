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
//! never validates again. [`accept_offer`] moves an open offer to
//! [`OfferState::Accepted`] when the counter does not widen it, and
//! [`mint_lease_from_counter`] mints that single-use lease, refusing an
//! expired counter, a blank pin hash, or a non-positive TTL.
//! [`consume_lease`] spends a valid single-use lease: it refuses an already
//! consumed lease, validates via [`Lease::is_valid`], and returns a copy
//! marked consumed.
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

/// True when `counter` is for `offer`'s tool and scope and widens
/// neither axis: class tier and scope width are no greater than the ask.
/// Unlike [`CounterOffer::narrows`], this allows a saturating counter
/// whose axes are both already at their floor.
fn counter_does_not_widen(offer: &NegotiationOffer, counter: &CounterOffer) -> bool {
    counter.tool == offer.tool
        && counter.narrowed_scope == offer.requested_scope
        && counter.narrowed_class.tier() <= offer.requested_class.tier()
        && counter.narrowed_scope_class.width() <= offer.requested_scope_class.width()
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
        counter_does_not_widen(offer, self)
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

/// Why an offer could not be moved to [`OfferState::Accepted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AcceptOfferError {
    /// The offer is no longer open (accepted, refused, or expired).
    InactiveState(OfferState),
    /// The counter is for a different tool or scope, or widens the
    /// class or scope width beyond the ask.
    IncompatibleCounter,
}

impl AcceptOfferError {
    /// Lowercase name for the refusal.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InactiveState(_) => "inactive_state",
            Self::IncompatibleCounter => "incompatible_counter",
        }
    }
}

impl fmt::Display for AcceptOfferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InactiveState(state) => write!(f, "offer is not open: {state}"),
            Self::IncompatibleCounter => {
                f.write_str("counter is for a different tool or scope, or widens the ask")
            }
        }
    }
}

impl std::error::Error for AcceptOfferError {}

/// Move an open offer to [`OfferState::Accepted`] in response to
/// `counter`. Pure and read-only: neither input is mutated, and the
/// accepted offer is returned with every other field unchanged.
///
/// Checks run in a fixed order, failing closed at the first defect: the
/// offer must be open ([`OfferState::Offered`] or
/// [`OfferState::Countered`]), and the counter must be for the same tool
/// and scope without widening either axis. The widening check allows a
/// saturating counter — both axes already at their floor, so
/// [`CounterOffer::narrows`] is false — because such a counter is what
/// [`evaluate`] produces for a safe-read, exact-item ask. Expiry is not
/// checked here (no instant is supplied); [`mint_lease_from_counter`]
/// refuses an expired counter before any lease exists.
pub fn accept_offer(
    offer: &NegotiationOffer,
    counter: &CounterOffer,
) -> Result<NegotiationOffer, AcceptOfferError> {
    if !matches!(offer.state, OfferState::Offered | OfferState::Countered) {
        return Err(AcceptOfferError::InactiveState(offer.state));
    }
    if !counter_does_not_widen(offer, counter) {
        return Err(AcceptOfferError::IncompatibleCounter);
    }
    let mut accepted = offer.clone();
    accepted.state = OfferState::Accepted;
    Ok(accepted)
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

/// Why minting a lease from a counter-offer was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MintLeaseError {
    /// The counter-offer deadline has passed at `now_ms`.
    CounterExpired,
    /// The pin hash is blank; whitespace-only counts as blank.
    EmptyPinHash,
    /// The lease TTL must be positive.
    InvalidTtl,
}

impl MintLeaseError {
    /// Lowercase name for the refusal.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CounterExpired => "counter_expired",
            Self::EmptyPinHash => "empty_pin_hash",
            Self::InvalidTtl => "invalid_ttl",
        }
    }
}

impl fmt::Display for MintLeaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CounterExpired => f.write_str("counter-offer deadline has passed"),
            Self::EmptyPinHash => f.write_str("pin hash is empty"),
            Self::InvalidTtl => f.write_str("lease ttl must be positive"),
        }
    }
}

impl std::error::Error for MintLeaseError {}

/// Mint a single-use [`Lease`] from an accepted counter-offer, binding
/// its tool, narrowed scope, and `pin_hash`. Pure: the counter is only
/// read, hashing stays with the caller, and the pin hash is carried
/// unchanged (stored as given, as in [`Lease::new`]).
///
/// Checks run in a fixed order, failing closed at the first defect: the
/// counter must be unexpired at `now_ms`, the pin hash must be non-blank,
/// and `ttl_ms` must be positive. The lease expiry is the earlier of the
/// counter expiry and `now_ms + ttl_ms`: minting never extends the
/// accepted counter, and the TTL can only shorten it. The resulting
/// lease is single-use and unconsumed, like [`Lease::from_counter_offer`].
pub fn mint_lease_from_counter(
    counter: &CounterOffer,
    pin_hash: &str,
    now_ms: i64,
    ttl_ms: i64,
) -> Result<Lease, MintLeaseError> {
    if counter.is_expired(now_ms) {
        return Err(MintLeaseError::CounterExpired);
    }
    if pin_hash.trim().is_empty() {
        return Err(MintLeaseError::EmptyPinHash);
    }
    if ttl_ms <= 0 {
        return Err(MintLeaseError::InvalidTtl);
    }
    let expires_at_ms = counter.expires_at_ms.min(now_ms.saturating_add(ttl_ms));
    Ok(Lease::new(
        counter.tool.clone(),
        counter.narrowed_scope.clone(),
        pin_hash,
        expires_at_ms,
    ))
}

/// Why a lease could not be consumed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaseError {
    /// The lease is single-use and has already been spent.
    AlreadyConsumed,
    /// The lease failed [`Lease::is_valid`]: a blank or mismatched tool,
    /// scope, or pin hash, or the lease has expired.
    Invalid,
}

impl LeaseError {
    /// Lowercase name for the refusal.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AlreadyConsumed => "already_consumed",
            Self::Invalid => "invalid",
        }
    }
}

impl fmt::Display for LeaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyConsumed => f.write_str("single-use lease has already been consumed"),
            Self::Invalid => f.write_str("lease is invalid or expired"),
        }
    }
}

impl std::error::Error for LeaseError {}

/// Spend a lease: validate it, then return it marked consumed.
///
/// Pure: the lease is taken by value and the consumed copy is returned to
/// the caller; nothing is mutated in place and no clock or storage is read.
/// The caller supplies `now_ms`, and the lease is validated against its own
/// tool and scope at that instant via [`Lease::is_valid`].
///
/// Checks run in a fixed order, failing closed: a single-use lease that is
/// already consumed is refused with [`LeaseError::AlreadyConsumed`]; a
/// lease that fails validation (blank or mismatched tool, scope, or pin
/// hash, or an expired lease) is refused with [`LeaseError::Invalid`].
/// Only a valid, unconsumed lease is marked consumed and returned. A
/// multi-use lease is never refused for being already consumed, but is
/// still returned with the consumed flag set.
pub fn consume_lease(lease: Lease, now_ms: i64) -> Result<Lease, LeaseError> {
    if lease.single_use && lease.consumed {
        return Err(LeaseError::AlreadyConsumed);
    }
    if !lease.is_valid(&lease.tool, &lease.workspace_scope, now_ms) {
        return Err(LeaseError::Invalid);
    }
    let mut spent = lease;
    spent.mark_consumed();
    Ok(spent)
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

    fn sample_counter() -> CounterOffer {
        let ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        evaluate(&ask, NOW, TTL).counter().unwrap().clone()
    }

    #[test]
    fn mint_lease_from_counter_mints_a_single_use_lease() {
        let counter = sample_counter();
        let mut lease = mint_lease_from_counter(&counter, "sha256:placeholder", NOW, TTL).unwrap();
        assert_eq!(lease.tool, "fs_read");
        assert_eq!(lease.workspace_scope, "repo-b");
        assert_eq!(lease.pin_hash, "sha256:placeholder");
        assert_eq!(lease.expires_at_ms, NOW + TTL);
        assert!(lease.single_use);
        assert!(!lease.consumed);

        assert!(lease.is_valid("fs_read", "repo-b", NOW));
        lease.mark_consumed();
        assert!(!lease.is_valid("fs_read", "repo-b", NOW));
    }

    #[test]
    fn mint_lease_expiry_is_capped_by_counter_and_ttl() {
        let counter = sample_counter();

        let shortened =
            mint_lease_from_counter(&counter, "sha256:placeholder", NOW, 60_000).unwrap();
        assert_eq!(shortened.expires_at_ms, NOW + 60_000);

        let capped = mint_lease_from_counter(&counter, "sha256:placeholder", NOW, TTL * 2).unwrap();
        assert_eq!(capped.expires_at_ms, counter.expires_at_ms);
    }

    #[test]
    fn mint_lease_from_expired_counter_is_refused() {
        let counter = sample_counter();
        assert_eq!(
            mint_lease_from_counter(&counter, "sha256:placeholder", counter.expires_at_ms, TTL),
            Err(MintLeaseError::CounterExpired)
        );
        assert_eq!(
            mint_lease_from_counter(
                &counter,
                "sha256:placeholder",
                counter.expires_at_ms + 1,
                TTL
            ),
            Err(MintLeaseError::CounterExpired)
        );

        let mut no_expiry = counter;
        no_expiry.expires_at_ms = 0;
        assert_eq!(
            mint_lease_from_counter(&no_expiry, "sha256:placeholder", NOW, TTL),
            Err(MintLeaseError::CounterExpired)
        );
    }

    #[test]
    fn mint_lease_from_blank_pin_is_refused() {
        let counter = sample_counter();
        for pin_hash in ["", "   "] {
            assert_eq!(
                mint_lease_from_counter(&counter, pin_hash, NOW, TTL),
                Err(MintLeaseError::EmptyPinHash)
            );
        }
    }

    #[test]
    fn mint_lease_with_nonpositive_ttl_is_refused() {
        let counter = sample_counter();
        for ttl in [0, -1] {
            assert_eq!(
                mint_lease_from_counter(&counter, "sha256:placeholder", NOW, ttl),
                Err(MintLeaseError::InvalidTtl)
            );
        }
    }

    #[test]
    fn accept_offer_moves_an_open_offer_to_accepted_without_mutating_it() {
        let ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);
        let counter = evaluate(&ask, NOW, TTL).counter().unwrap().clone();

        let accepted = accept_offer(&ask, &counter).unwrap();
        assert_eq!(accepted.state, OfferState::Accepted);
        assert_eq!(accepted.tool, ask.tool);
        assert_eq!(accepted.requested_scope, ask.requested_scope);
        assert_eq!(accepted.requested_scope_class, ask.requested_scope_class);
        assert_eq!(accepted.requested_class, ask.requested_class);
        assert_eq!(accepted.expires_at_ms, ask.expires_at_ms);
        assert_eq!(ask.state, OfferState::Offered);

        let countered = NegotiationOffer {
            state: OfferState::Countered,
            ..ask.clone()
        };
        assert_eq!(
            accept_offer(&countered, &counter).unwrap().state,
            OfferState::Accepted
        );
    }

    #[test]
    fn accept_offer_refuses_inactive_and_incompatible_counters() {
        let counter = sample_counter();
        for state in [
            OfferState::Accepted,
            OfferState::Refused,
            OfferState::Expired,
        ] {
            let ask = NegotiationOffer {
                state,
                ..offer(RequestClass::Mutating, ScopeClass::Anywhere)
            };
            assert_eq!(
                accept_offer(&ask, &counter),
                Err(AcceptOfferError::InactiveState(state))
            );
        }

        let ask = offer(RequestClass::Mutating, ScopeClass::Anywhere);

        let mut other_tool = counter.clone();
        other_tool.tool = "fs_write".to_string();
        assert_eq!(
            accept_offer(&ask, &other_tool),
            Err(AcceptOfferError::IncompatibleCounter)
        );

        let mut widened_class = counter.clone();
        widened_class.narrowed_class = RequestClass::Destructive;
        assert_eq!(
            accept_offer(&ask, &widened_class),
            Err(AcceptOfferError::IncompatibleCounter)
        );

        let exact_ask = offer(RequestClass::Mutating, ScopeClass::ExactItem);
        let mut widened_scope = evaluate(&exact_ask, NOW, TTL).counter().unwrap().clone();
        widened_scope.narrowed_scope_class = ScopeClass::Workspace;
        assert_eq!(
            accept_offer(&exact_ask, &widened_scope),
            Err(AcceptOfferError::IncompatibleCounter)
        );
    }

    #[test]
    fn accept_offer_allows_a_saturating_counter() {
        let ask = offer(RequestClass::SafeRead, ScopeClass::ExactItem);
        let counter = evaluate(&ask, NOW, TTL).counter().unwrap().clone();
        assert!(!counter.narrows(&ask));
        assert_eq!(
            accept_offer(&ask, &counter).unwrap().state,
            OfferState::Accepted
        );
    }

    #[test]
    fn consume_lease_marks_a_valid_lease_consumed() {
        let lease = sample_lease();
        let spent = consume_lease(lease.clone(), NOW).unwrap();
        assert!(spent.consumed);
        assert_eq!(spent.tool, lease.tool);
        assert_eq!(spent.workspace_scope, lease.workspace_scope);
        assert_eq!(spent.pin_hash, lease.pin_hash);
        assert_eq!(spent.expires_at_ms, lease.expires_at_ms);
        assert!(spent.single_use);
        assert!(!lease.consumed);
        assert!(!spent.is_valid("fs_read", "repo-b", NOW));
    }

    #[test]
    fn consume_lease_refuses_an_already_consumed_lease() {
        let spent = consume_lease(sample_lease(), NOW).unwrap();
        assert_eq!(consume_lease(spent, NOW), Err(LeaseError::AlreadyConsumed));
    }

    #[test]
    fn consume_lease_refuses_expired_or_blank_leases() {
        let expired = Lease::new("fs_read", "repo-b", "sha256:placeholder", NOW + TTL);
        assert_eq!(consume_lease(expired, NOW + TTL), Err(LeaseError::Invalid));
        assert_eq!(
            consume_lease(
                Lease::new("fs_read", "repo-b", "sha256:placeholder", 0),
                NOW
            ),
            Err(LeaseError::Invalid)
        );
        assert_eq!(
            consume_lease(Lease::new("fs_read", "repo-b", "  ", NOW + TTL), NOW),
            Err(LeaseError::Invalid)
        );
        assert_eq!(
            consume_lease(
                Lease::new("  ", "repo-b", "sha256:placeholder", NOW + TTL),
                NOW
            ),
            Err(LeaseError::Invalid)
        );
        assert_eq!(
            consume_lease(
                Lease::new("fs_read", "  ", "sha256:placeholder", NOW + TTL),
                NOW
            ),
            Err(LeaseError::Invalid)
        );
    }

    #[test]
    fn consume_lease_error_display_and_names() {
        assert_eq!(LeaseError::AlreadyConsumed.as_str(), "already_consumed");
        assert_eq!(LeaseError::Invalid.as_str(), "invalid");
        assert_eq!(
            LeaseError::AlreadyConsumed.to_string(),
            "single-use lease has already been consumed"
        );
        assert_eq!(
            LeaseError::Invalid.to_string(),
            "lease is invalid or expired"
        );
    }
}
