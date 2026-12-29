//! Pure recovery policy: deadlines, bounded backoff, retry classification,
//! and the idempotency guard for one logical call.
//!
//! This module is deliberately free of I/O, clocks and randomness. It
//! decides *whether* a failed attempt may be repeated and *how long* to
//! wait; it never performs the attempt. Timing decisions are therefore
//! reproducible in tests: the caller supplies a deterministic `seed`
//! (for example a hash of the logical call's idempotency key) and the
//! same inputs always yield the same delay.
//!
//! Three rules are encoded here so a caller cannot get them wrong by
//! accident:
//!
//! * **Fail closed.** An error shape this module does not recognise is
//!   not retryable. Retry is granted only to the transient shapes named
//!   in [`is_retryable_kind`].
//! * **A mutating call without an idempotency key is never retried.**
//!   The first attempt may have committed before its reply was lost;
//!   re-sending it can apply the mutation twice. Such a call stops with
//!   [`RetryStopReason::WriteWithoutIdempotencyKey`] even when the
//!   failure itself looks transient.
//! * **Annotations are not proof.** [`LogicalCall::ReadOnly`] is a
//!   caller's verified assertion about one call, not something derived
//!   from a server-supplied hint. A hint that a tool only *claims* to be
//!   read-only must never by itself unlock an auto-retry; unverified
//!   calls are modelled as mutating and need a key.
//!
//! ## Proposed defaults
//!
//! [`RecoveryPolicy::default`] carries the proposed values from the
//! failure/recovery report (§5.1). They are proposals for the wiring
//! layer to adopt or override, not behaviour this module enforces:
//!
//! | Field | Proposed default | Rationale |
//! |---|---|---|
//! | `connect_timeout` | 8 s | Matches the existing launch bound used elsewhere in this workspace; a server that cannot start within it is treated as down. |
//! | `idle_timeout` | 300 s (5 min) | The shorter idle bound discussed in the report; conservative for both transports. Only a server that no longer answers is reconnected, so a quiet one keeps its state. |
//! | `call_timeout` | 120 s | Well above the current single 20 s deadline, so legitimately long tools are not cut off by a startup-sized budget. |
//! | `max_retries` | 5 | Five retries after the first attempt, then the failure is surfaced. |
//! | `backoff_base` | 1 s | First retry waits about a second (plus deterministic jitter). |
//! | `backoff_cap` | 30 s | No single wait exceeds half a minute, keeping a retry sequence inside one turn-sized budget. |

use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

/// Proposed default for [`RecoveryPolicy::connect_timeout`]: 8 seconds.
pub const PROPOSED_CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
/// Proposed default for [`RecoveryPolicy::idle_timeout`]: 5 minutes.
pub const PROPOSED_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Proposed default for [`RecoveryPolicy::call_timeout`]: 120 seconds.
pub const PROPOSED_CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// Proposed default for [`RecoveryPolicy::max_retries`]: five retries
/// after the first attempt.
pub const PROPOSED_MAX_RETRIES: u32 = 5;
/// Proposed default for [`RecoveryPolicy::backoff_base`]: 1 second.
pub const PROPOSED_BACKOFF_BASE: Duration = Duration::from_secs(1);
/// Proposed default for [`RecoveryPolicy::backoff_cap`]: 30 seconds.
pub const PROPOSED_BACKOFF_CAP: Duration = Duration::from_secs(30);

/// The deadlines and retry bounds for one connection's recovery
/// behaviour. See the module documentation for the proposed default
/// values and their rationale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryPolicy {
    /// How long one connect/startup attempt may take before it is
    /// abandoned and (subject to [`retry_decision`]) retried.
    pub connect_timeout: Duration,
    /// How long a connection may go without a reply before the next
    /// request checks it with a `ping`. A server that answers is kept; one
    /// that does not is reconnected (see `Client::with_reconnect`). Checked
    /// by the client on access; nothing runs in the background.
    pub idle_timeout: Duration,
    /// How long one call may run before it is abandoned. Separate from
    /// `connect_timeout` so a long tool is not held to a startup budget.
    pub call_timeout: Duration,
    /// How many retries may follow the first attempt. `0` means a
    /// single attempt and no retry, whatever the failure.
    pub max_retries: u32,
    /// The wait before the first retry; each later retry doubles it
    /// (see [`backoff_delay`]).
    pub backoff_base: Duration,
    /// The largest single wait between attempts.
    pub backoff_cap: Duration,
}

impl Default for RecoveryPolicy {
    /// The proposed defaults documented at module level. Labelling
    /// them "proposed" is load-bearing: whoever wires this module into
    /// the client may override any field, and tunes them against live
    /// behaviour rather than treating these numbers as settled.
    fn default() -> Self {
        Self {
            connect_timeout: PROPOSED_CONNECT_TIMEOUT,
            idle_timeout: PROPOSED_IDLE_TIMEOUT,
            call_timeout: PROPOSED_CALL_TIMEOUT,
            max_retries: PROPOSED_MAX_RETRIES,
            backoff_base: PROPOSED_BACKOFF_BASE,
            backoff_cap: PROPOSED_BACKOFF_CAP,
        }
    }
}

/// The wait before retry number `attempt` (0 is the first retry),
/// derived purely from `policy`, `attempt` and the caller's `seed`.
///
/// The schedule is exponential — `backoff_base` doubled `attempt`
/// times — capped at `backoff_cap`, plus a deterministic jitter of up
/// to 25% of the exponential value. The jitter fraction comes from a
/// splitmix64 mix of `seed` and `attempt`, so:
///
/// * the same `(policy, attempt, seed)` always yields the same delay
///   (no randomness, no clock);
/// * different logical calls (different seeds) decorrelate their
///   retries from one another;
/// * the returned delay never exceeds `backoff_cap`.
///
/// A zero `backoff_base` yields a zero delay at every attempt. Attempts
/// at or beyond 32 doublings are already far past any sane cap, so
/// they return the cap without looping.
pub fn backoff_delay(policy: &RecoveryPolicy, attempt: u32, seed: u64) -> Duration {
    if policy.backoff_base.is_zero() {
        return Duration::ZERO;
    }
    if attempt >= 32 {
        return policy.backoff_cap;
    }
    let mut exponential = policy.backoff_base;
    for _ in 0..attempt {
        exponential = exponential.checked_mul(2).unwrap_or(policy.backoff_cap);
        if exponential >= policy.backoff_cap {
            exponential = policy.backoff_cap;
            break;
        }
    }
    let exponential = exponential.min(policy.backoff_cap);
    // Deterministic jitter: a permille in 0..=250 (0%..=25% extra),
    // mixed from the seed and the attempt so the sequence for one
    // logical call is reproducible but not lockstep with other calls.
    let mixed = splitmix64(seed ^ (attempt as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let permille = (mixed % 251) as u32;
    let extra = exponential
        .checked_mul(permille)
        .map(|scaled| scaled / 1000)
        .unwrap_or(exponential);
    exponential.saturating_add(extra).min(policy.backoff_cap)
}

/// splitmix64 finaliser: a fast bijective mix, used here only to turn
/// `(seed, attempt)` into a stable pseudo-random-looking fraction.
fn splitmix64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = value;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The classified shape of a failed attempt.
///
/// The variants mirror the error shapes this crate actually produces:
/// transport deadlines and closures in `transport.rs`, non-success HTTP
/// answers, the `server error {code}: {message}` rendering of a
/// JSON-RPC error in `protocol.rs`, framing failures, a missing token
/// environment variable, and the `tools/list` budget refusals in
/// `client.rs`. Classification is by message content because the crate
/// surfaces these as `anyhow` errors; see [`classify_message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The reply did not arrive within its deadline, or the HTTP
    /// transport reported a timeout. Transient: the server may be
    /// slow or stalled rather than gone.
    Timeout,
    /// The far end went away mid-exchange: a closed stdio pipe, an
    /// unreadable HTTP reply body, a disconnected reader. A reconnect
    /// (re-handshake, re-list) is the recovery path.
    TransportClosed,
    /// The server could not be reached or started at all (connection
    /// refused, DNS failure, spawn failure). Transient until the
    /// attempt budget runs out.
    TransportUnreachable,
    /// Writing the request to the transport failed. The request may or
    /// may not have arrived, so this is retryable only under the same
    /// rules as any ambiguous failure: reads freely, writes only with
    /// an idempotency key.
    WriteFailed,
    /// The peer's bytes could not be read as the protocol requires:
    /// a non-JSON line on stdio, a non-JSON HTTP body, an event stream
    /// with no matching reply, a reply with neither `result` nor
    /// `error`, a non-string pagination cursor. Retrying the same
    /// exchange against the same peer reproduces the same bytes, so
    /// this is never retried.
    FramingError,
    /// The server refused work for exceeding a client-side budget
    /// (pages, items, bytes or elapsed time for one `tools/list` walk,
    /// a cursor loop). A budget refusal is the client keeping a
    /// promise, not a transient failure; never retried unchanged.
    BudgetExceeded,
    /// The server expects a bearer token from an environment variable
    /// that is unset or empty. Retrying cannot conjure the credential;
    /// this is a configuration fault, reported as such.
    TokenMissing,
    /// The server answered 401 or 403. Credentials are wrong or gone;
    /// retrying with the same credentials only repeats the refusal.
    AuthFailed(u16),
    /// The server answered 404 or 410: the endpoint is not there.
    /// Retrying cannot invent a route, and a gone server must be
    /// dropped rather than retried forever.
    NotFound(u16),
    /// The server answered 429. Potentially retryable, but only when
    /// the caller supplies the server's `Retry-After` guidance; see
    /// [`retry_decision`].
    RateLimited(u16),
    /// The server answered 408. Potentially retryable, subject to the
    /// same `Retry-After` gate as [`ErrorKind::RateLimited`].
    HttpRequestTimeout(u16),
    /// The server answered a 5xx status. Transient on the server's
    /// side; retryable within the attempt budget.
    HttpServerError(u16),
    /// The server answered any other 4xx status. The request itself is
    /// at fault; never retried unchanged.
    HttpClientError(u16),
    /// The server answered any other non-success status (for example a
    /// redirect this client did not follow). Never retried.
    HttpOther(u16),
    /// A JSON-RPC error reply, carrying the server's error code.
    /// Only the internal-error code (-32603) and the server-defined
    /// range (-32099..=-32000) are treated as transient; parse errors,
    /// invalid requests, unknown methods and invalid params are
    /// deterministic refusals and never retry.
    RpcError(i64),
    /// Nothing recognised. Fail closed: never retried, so an
    /// unclassified failure is surfaced rather than resent blindly.
    Unknown,
}

/// Classify an already-rendered error message (an `anyhow` chain
/// flattened with `{:#}` works well).
///
/// Matching is case-insensitive substring matching over the exact
/// phrases the transports, the protocol layer and the tool-list walk
/// produce, checked most-specific first: budget refusals and the
/// missing-token refusal before HTTP statuses, HTTP statuses before
/// RPC codes, deadline wording before unreachable wording (a timed-out
/// HTTP send renders both layers). Anything unrecognised is
/// [`ErrorKind::Unknown`].
pub fn classify_message(message: &str) -> ErrorKind {
    let lower = message.to_ascii_lowercase();
    if (lower.contains("exceeded the") && lower.contains("budget"))
        || lower.contains("cursor loop")
        || lower.contains("refusing to loop")
        || lower.contains("kept returning a nextcursor")
    {
        return ErrorKind::BudgetExceeded;
    }
    if lower.contains("expects its token") {
        return ErrorKind::TokenMissing;
    }
    if let Some(kind) = classify_http_status(&lower) {
        return kind;
    }
    if let Some(code) = parse_rpc_code(&lower) {
        return ErrorKind::RpcError(code);
    }
    if lower.contains("timed out") {
        return ErrorKind::Timeout;
    }
    if lower.contains("not json-rpc")
        || lower.contains("reply body is not json")
        || lower.contains("carried no reply")
        || lower.contains("sent a reply this client cannot read")
        || lower.contains("neither `result` nor `error`")
        || lower.contains("nextcursor must be")
        || lower.contains("needs a numeric id")
    {
        return ErrorKind::FramingError;
    }
    if lower.contains("closed its stdout")
        || lower.contains("cannot read stdout")
        || lower.contains("cannot read the reply")
        || lower.contains("disconnected")
    {
        return ErrorKind::TransportClosed;
    }
    if lower.contains("cannot write to") {
        return ErrorKind::WriteFailed;
    }
    if lower.contains("cannot reach") || lower.contains("cannot start") {
        return ErrorKind::TransportUnreachable;
    }
    ErrorKind::Unknown
}

/// Classify an `anyhow` error by walking its rendered chain, so a
/// transport failure wrapped in call context (`tools/call \`x\` failed:
/// timed out after …`) still classifies by the underlying shape.
pub fn classify_error(error: &anyhow::Error) -> ErrorKind {
    classify_message(&format!("{error:#}"))
}

/// Extract the status from an HTTP transport refusal
/// (`` `{label}` answered {status}: {body} ``), if present.
fn classify_http_status(lower: &str) -> Option<ErrorKind> {
    let start = lower.find("answered ")? + "answered ".len();
    let digits: String = lower[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let status: u16 = digits.parse().ok()?;
    Some(match status {
        401 | 403 => ErrorKind::AuthFailed(status),
        404 | 410 => ErrorKind::NotFound(status),
        408 => ErrorKind::HttpRequestTimeout(status),
        429 => ErrorKind::RateLimited(status),
        500..=599 => ErrorKind::HttpServerError(status),
        400..=499 => ErrorKind::HttpClientError(status),
        _ => ErrorKind::HttpOther(status),
    })
}

/// Extract the code from a protocol-layer refusal rendered as
/// `server error {code}: {message}`, if present.
fn parse_rpc_code(lower: &str) -> Option<i64> {
    let start = lower.find("server error ")? + "server error ".len();
    let rest = &lower[start..];
    let digits: String = rest
        .chars()
        .skip_while(|ch| *ch == '-')
        .take_while(char::is_ascii_digit)
        .collect();
    if rest.starts_with('-') {
        digits.parse::<i64>().ok().map(|n| -n)
    } else {
        digits.parse().ok()
    }
}

/// Whether failures of this kind may be retried at all, before the
/// per-call safety rules in [`retry_decision`] are applied.
///
/// This is the kind-level gate only: `RateLimited` and
/// `HttpRequestTimeout` pass it, and [`retry_decision`] then requires
/// `Retry-After` guidance before actually retrying them. Auth
/// failures, missing tokens, other 4xx answers, framing errors,
/// budget refusals, goto-style gone endpoints and unrecognised shapes
/// never pass.
pub fn is_retryable_kind(kind: ErrorKind) -> bool {
    match kind {
        ErrorKind::Timeout
        | ErrorKind::TransportClosed
        | ErrorKind::TransportUnreachable
        | ErrorKind::WriteFailed
        | ErrorKind::RateLimited(_)
        | ErrorKind::HttpRequestTimeout(_)
        | ErrorKind::HttpServerError(_) => true,
        ErrorKind::RpcError(code) => code == -32603 || (-32099..=-32000).contains(&code),
        _ => false,
    }
}

/// What one logical call is, for retry-safety purposes.
///
/// The caller asserts this from knowledge it trusts — its own tool
/// registry, a verified annotation store — never from a hint the
/// server merely asserts about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogicalCall {
    /// A call with no effect beyond observing state. Re-issuing it
    /// with a fresh request id is always safe; at-least-once is the
    /// guarantee.
    ReadOnly,
    /// A call that may mutate, carrying the stable idempotency key
    /// generated once for this logical call (see [`generate_call_id`]).
    /// Retries reuse the same key so the server can store the first
    /// result and replay it instead of applying the mutation twice;
    /// at-most-once is the guarantee.
    MutatingWithIdempotencyKey(CallId),
    /// A call that may mutate, with no key. Never auto-retried: the
    /// first attempt may have committed before its reply was lost.
    MutatingWithoutIdempotencyKey,
}

impl LogicalCall {
    /// A verified read-only logical call.
    pub fn read_only() -> Self {
        Self::ReadOnly
    }

    /// A mutating logical call carrying its stable idempotency key.
    pub fn mutating_with_key(key: CallId) -> Self {
        Self::MutatingWithIdempotencyKey(key)
    }

    /// A mutating logical call with no idempotency key. Such a call is
    /// single-shot: [`retry_decision`] always stops it.
    pub fn mutating_without_key() -> Self {
        Self::MutatingWithoutIdempotencyKey
    }

    /// Whether this logical call carries an idempotency key.
    pub fn has_idempotency_key(&self) -> bool {
        matches!(self, Self::MutatingWithIdempotencyKey(_))
    }
}

/// Why [`retry_decision`] refused a retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetryStopReason {
    /// The failure kind is never retryable (see [`is_retryable_kind`]).
    NonRetryableKind,
    /// The call may mutate and carries no idempotency key, so an
    /// auto-retry could apply it twice. The failure is surfaced and
    /// the caller decides what to tell the user.
    WriteWithoutIdempotencyKey,
    /// The retry budget in the policy is spent (`attempt` retries
    /// have already been used).
    AttemptsExhausted,
    /// The failure is a 408/429 answer and the caller supplied no
    /// `Retry-After` guidance, so there is no server-sanctioned time
    /// to wait before trying again.
    RetryAfterRequired,
}

/// The outcome of [`retry_decision`]: wait this long and try again, or
/// stop for the stated reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetryDecision {
    /// Retry after at least this long (the server's `Retry-After`,
    /// when supplied, can only lengthen the wait).
    Retry(Duration),
    /// Do not retry; surface the original failure.
    Stop(RetryStopReason),
}

/// Decide whether a failed attempt may be retried, and after how long.
///
/// Pure: the answer depends only on `policy`, `kind`, `call`,
/// `attempt`, `seed` and `retry_after`. The gates, in order:
///
/// 1. the failure kind must pass [`is_retryable_kind`];
/// 2. a mutating call without an idempotency key never retries;
/// 3. `attempt` (retries already used, 0 before the first retry) must
///    be below `policy.max_retries`;
/// 4. 408/429 failures retry only when `retry_after` is `Some`.
///
/// The delay is [`backoff_delay`] for this `attempt` and `seed`,
/// lengthened to `retry_after` when the server supplied one.
pub fn retry_decision(
    policy: &RecoveryPolicy,
    kind: ErrorKind,
    call: &LogicalCall,
    attempt: u32,
    seed: u64,
    retry_after: Option<Duration>,
) -> RetryDecision {
    if !is_retryable_kind(kind) {
        return RetryDecision::Stop(RetryStopReason::NonRetryableKind);
    }
    if matches!(call, LogicalCall::MutatingWithoutIdempotencyKey) {
        return RetryDecision::Stop(RetryStopReason::WriteWithoutIdempotencyKey);
    }
    if attempt >= policy.max_retries {
        return RetryDecision::Stop(RetryStopReason::AttemptsExhausted);
    }
    if matches!(
        kind,
        ErrorKind::RateLimited(_) | ErrorKind::HttpRequestTimeout(_)
    ) && retry_after.is_none()
    {
        return RetryDecision::Stop(RetryStopReason::RetryAfterRequired);
    }
    let mut delay = backoff_delay(policy, attempt, seed);
    if let Some(after) = retry_after {
        delay = delay.max(after);
    }
    RetryDecision::Retry(delay)
}

/// A stable identifier for one logical call, reused verbatim on every
/// retry of that call so a server-side dedupe store can recognise a
/// resend as the same logical call rather than a new one.
///
/// This is not the transport request id: that changes per attempt by
/// design. The `CallId` is generated once (see [`generate_call_id`]),
/// stored by the caller, and resent unchanged until the logical call
/// succeeds or the retry budget stops it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CallId(String);

impl CallId {
    /// The identifier as text, for placing in a request's metadata.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CallId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for CallId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Everything [`generate_call_id`] mixes into one logical call's id.
///
/// The caller captures one input per logical call and generates the id
/// once. Retries must reuse the stored [`CallId`], never regenerate:
/// regenerating with a fresh `issued_at_ms` or `sequence` defines a
/// new logical call, and dedupe will (correctly) treat it as one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallIdInput<'a> {
    /// Which server the call targets, so identical sequences on two
    /// servers cannot collide.
    pub server: &'a str,
    /// Which tool the call invokes, for the same reason.
    pub tool: &'a str,
    /// A caller-assigned monotonic sequence for logical calls.
    pub sequence: u64,
    /// Caller-supplied entropy (for example from a CSPRNG). Mixed in
    /// so ids are unguessable; the value is captured once per logical
    /// call, not redrawn per attempt.
    pub seed: u64,
    /// Caller-supplied issue time in milliseconds. Part of the logical
    /// call's identity, captured once; not a clock read this module
    /// performs.
    pub issued_at_ms: u64,
}

/// Generate the [`CallId`] for one logical call from `input`.
///
/// Deterministic and pure: the same input always yields the same id
/// (FNV-1a over length-prefixed fields, so no two field splits can
/// collide, finished with a splitmix64 avalanche), and no clock or
/// RNG is consulted. Change any field and the id changes.
pub fn generate_call_id(input: &CallIdInput<'_>) -> CallId {
    let mut state: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            state ^= u64::from(*byte);
            state = state.wrapping_mul(0x0000_0100_0000_01B3);
        }
    };
    let mut feed_field = |bytes: &[u8]| {
        feed(&(bytes.len() as u64).to_le_bytes());
        feed(bytes);
    };
    feed_field(input.server.as_bytes());
    feed_field(input.tool.as_bytes());
    feed_field(&input.sequence.to_le_bytes());
    feed_field(&input.seed.to_le_bytes());
    feed_field(&input.issued_at_ms.to_le_bytes());
    CallId(format!("call-{:016x}", splitmix64(state)))
}

/// What a dedupe lookup concluded about one [`CallId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DedupeDecision {
    /// This key has not been seen: execute the call and record the key.
    ExecuteNew,
    /// This key was seen before: do not execute again — replay the
    /// stored result (server side), or recognise the resend as the
    /// same logical call (client side).
    ReplayStoredResult,
}

/// The pure dedupe lookup over a set of already-claimed keys.
///
/// Kept as a free function so the decision can be made over any
/// caller's set representation; [`IdempotencyGuard`] wraps the common
/// owned-set case.
pub fn dedupe_decision(seen: &BTreeSet<CallId>, id: &CallId) -> DedupeDecision {
    if seen.contains(id) {
        DedupeDecision::ReplayStoredResult
    } else {
        DedupeDecision::ExecuteNew
    }
}

/// The outcome of claiming a [`CallId`] with an [`IdempotencyGuard`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// First sight of this key; the caller may execute the call.
    FirstAttempt,
    /// This key was already claimed; the caller must not execute it
    /// again — this is a resend of a logical call already in flight
    /// or completed.
    DuplicateAttempt,
}

/// The client-side mirror of a server dedupe store: the set of
/// [`CallId`]s already claimed for logical calls whose outcome is not
/// yet known to be settled.
///
/// Each logical call claims its key exactly once, before the first
/// attempt, via [`IdempotencyGuard::claim`]. A retry of the same
/// logical call presents the same key and is recognised as a duplicate
/// *attempt* — which is precisely the point: the retry is expected and
/// safe because the key is unchanged, while a duplicate *execution*
/// is what the key exists to prevent on the server side.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IdempotencyGuard {
    seen: BTreeSet<CallId>,
}

impl IdempotencyGuard {
    /// An empty guard.
    pub fn new() -> Self {
        Self {
            seen: BTreeSet::new(),
        }
    }

    /// Claim `id` for one logical call. The first claim records the
    /// key and returns [`ClaimOutcome::FirstAttempt`]; any later claim
    /// of the same key returns [`ClaimOutcome::DuplicateAttempt`]
    /// without changing the set.
    pub fn claim(&mut self, id: &CallId) -> ClaimOutcome {
        if self.seen.insert(id.clone()) {
            ClaimOutcome::FirstAttempt
        } else {
            ClaimOutcome::DuplicateAttempt
        }
    }

    /// Whether `id` has already been claimed.
    pub fn contains(&self, id: &CallId) -> bool {
        self.seen.contains(id)
    }

    /// How many logical-call keys are currently claimed.
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Whether no key has been claimed yet.
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    /// The claimed keys. Exposed so a caller can persist or inspect
    /// the guard's memory without a second dedupe representation.
    pub fn seen(&self) -> &BTreeSet<CallId> {
        &self.seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input() -> CallIdInput<'static> {
        CallIdInput {
            server: "srv-a",
            tool: "mem_add_fact",
            sequence: 7,
            seed: 0xDEAD_BEEF,
            issued_at_ms: 1_700_000_000_000,
        }
    }

    #[test]
    fn proposed_defaults_match_the_documented_values() {
        let policy = RecoveryPolicy::default();
        assert_eq!(policy.connect_timeout, Duration::from_secs(8));
        assert_eq!(policy.idle_timeout, Duration::from_secs(300));
        assert_eq!(policy.call_timeout, Duration::from_secs(120));
        assert_eq!(policy.max_retries, 5);
        assert_eq!(policy.backoff_base, Duration::from_secs(1));
        assert_eq!(policy.backoff_cap, Duration::from_secs(30));
        assert_eq!(PROPOSED_CONNECT_TIMEOUT, policy.connect_timeout);
        assert_eq!(PROPOSED_CALL_TIMEOUT, policy.call_timeout);
    }

    #[test]
    fn backoff_doubles_from_the_base_and_is_capped() {
        let policy = RecoveryPolicy::default();
        let first = backoff_delay(&policy, 0, 42);
        assert!(
            (Duration::from_secs(1)..=Duration::from_millis(1250)).contains(&first),
            "first retry waits the base plus at most 25% jitter: {first:?}"
        );
        for attempt in 0..24u32 {
            let delay = backoff_delay(&policy, attempt, 42);
            assert!(
                delay <= policy.backoff_cap,
                "attempt {attempt} must not exceed the cap: {delay:?}"
            );
        }
        assert_eq!(
            backoff_delay(&policy, 20, 42),
            policy.backoff_cap,
            "long past the cap the delay sits exactly on it"
        );
        assert_eq!(
            backoff_delay(&policy, 10_000, 42),
            policy.backoff_cap,
            "an absurd attempt count still returns the cap, without looping"
        );
    }

    #[test]
    fn backoff_is_deterministic_for_a_seed_and_decorrelated_across_seeds() {
        let policy = RecoveryPolicy::default();
        for attempt in 0..6u32 {
            assert_eq!(
                backoff_delay(&policy, attempt, 99),
                backoff_delay(&policy, attempt, 99),
                "same seed and attempt must reproduce the same delay"
            );
        }
        let differs_somewhere = (0..6u32).any(|attempt| {
            backoff_delay(&policy, attempt, 1) != backoff_delay(&policy, attempt, 2)
        });
        assert!(
            differs_somewhere,
            "different seeds should decorrelate at least one early attempt"
        );
    }

    #[test]
    fn backoff_with_a_zero_base_is_always_zero() {
        let policy = RecoveryPolicy {
            backoff_base: Duration::ZERO,
            ..RecoveryPolicy::default()
        };
        assert_eq!(backoff_delay(&policy, 0, 7), Duration::ZERO);
        assert_eq!(backoff_delay(&policy, 5, 7), Duration::ZERO);
    }

    #[test]
    fn classification_covers_the_crates_error_shapes() {
        // stdio / transport shapes.
        assert_eq!(
            classify_message("timed out after 20s waiting for the reply to request 3"),
            ErrorKind::Timeout
        );
        assert_eq!(
            classify_message("`npx-thing` closed its stdout"),
            ErrorKind::TransportClosed
        );
        assert_eq!(
            classify_message("cannot read stdout: broken pipe"),
            ErrorKind::TransportClosed
        );
        assert_eq!(
            classify_message("cannot write to `npx-thing`"),
            ErrorKind::WriteFailed
        );
        assert_eq!(
            classify_message("cannot start `npx-thing`"),
            ErrorKind::TransportUnreachable
        );
        assert_eq!(
            classify_message("cannot reach `https://srv.example/mcp`"),
            ErrorKind::TransportUnreachable
        );
        assert_eq!(
            classify_message("`npx-thing` wrote a line that is not JSON-RPC: hello"),
            ErrorKind::FramingError
        );
        // HTTP shapes.
        assert_eq!(
            classify_message("`https://srv.example/mcp` answered 503 Service Unavailable: down"),
            ErrorKind::HttpServerError(503)
        );
        assert_eq!(
            classify_message("`https://srv.example/mcp` answered 401 Unauthorized: nope"),
            ErrorKind::AuthFailed(401)
        );
        assert_eq!(
            classify_message("`https://srv.example/mcp` answered 404 Not Found: gone"),
            ErrorKind::NotFound(404)
        );
        assert_eq!(
            classify_message("`https://srv.example/mcp` answered 429 Too Many Requests: slow"),
            ErrorKind::RateLimited(429)
        );
        assert_eq!(
            classify_message("`https://srv.example/mcp` answered 408 Request Timeout: slow"),
            ErrorKind::HttpRequestTimeout(408)
        );
        assert_eq!(
            classify_message("`https://srv.example/mcp` answered 400 Bad Request: bad"),
            ErrorKind::HttpClientError(400)
        );
        assert_eq!(
            classify_message(
                "MCP server `https://srv.example/mcp` expects its token in $TOK, which is unset or empty"
            ),
            ErrorKind::TokenMissing
        );
        assert_eq!(
            classify_message("`https://srv.example/mcp` sent a reply this client cannot read"),
            ErrorKind::FramingError
        );
        // JSON-RPC shapes.
        assert_eq!(
            classify_message("server error -32601: method not found"),
            ErrorKind::RpcError(-32601)
        );
        assert_eq!(
            classify_message("server error -32603: internal error"),
            ErrorKind::RpcError(-32603)
        );
        assert_eq!(
            classify_message("reply has neither `result` nor `error`: {}"),
            ErrorKind::FramingError
        );
        // Tool-list walk shapes.
        assert_eq!(
            classify_message(
                "`tools/list` from `srv` exceeded the bytes budget: the server returned more than 10 bytes"
            ),
            ErrorKind::BudgetExceeded
        );
        assert_eq!(
            classify_message("`tools/list` cursor loop from `srv`: cursor `c` twice"),
            ErrorKind::BudgetExceeded
        );
        // Fail closed.
        assert_eq!(
            classify_message("something entirely new went wrong"),
            ErrorKind::Unknown
        );
    }

    #[test]
    fn classification_sees_through_call_context_wrapping() {
        let error = anyhow::anyhow!("timed out after 20s waiting for the reply to request 9")
            .context("tools/call `mem_search` failed");
        assert_eq!(classify_error(&error), ErrorKind::Timeout);
    }

    #[test]
    fn only_transient_kinds_pass_the_kind_gate() {
        assert!(is_retryable_kind(ErrorKind::Timeout));
        assert!(is_retryable_kind(ErrorKind::TransportClosed));
        assert!(is_retryable_kind(ErrorKind::HttpServerError(503)));
        assert!(is_retryable_kind(ErrorKind::RateLimited(429)));
        assert!(is_retryable_kind(ErrorKind::RpcError(-32603)));
        assert!(is_retryable_kind(ErrorKind::RpcError(-32042)));
        assert!(!is_retryable_kind(ErrorKind::AuthFailed(401)));
        assert!(!is_retryable_kind(ErrorKind::TokenMissing));
        assert!(!is_retryable_kind(ErrorKind::NotFound(404)));
        assert!(!is_retryable_kind(ErrorKind::HttpClientError(400)));
        assert!(!is_retryable_kind(ErrorKind::FramingError));
        assert!(!is_retryable_kind(ErrorKind::BudgetExceeded));
        assert!(!is_retryable_kind(ErrorKind::RpcError(-32601)));
        assert!(!is_retryable_kind(ErrorKind::RpcError(-32700)));
        assert!(!is_retryable_kind(ErrorKind::Unknown));
    }

    #[test]
    fn a_read_retries_within_budget_and_stops_when_spent() {
        let policy = RecoveryPolicy::default();
        let call = LogicalCall::read_only();
        let first = retry_decision(&policy, ErrorKind::Timeout, &call, 0, 5, None);
        assert!(
            matches!(first, RetryDecision::Retry(_)),
            "a read-only timeout retries first: {first:?}"
        );
        assert_eq!(
            retry_decision(
                &policy,
                ErrorKind::Timeout,
                &call,
                policy.max_retries,
                5,
                None
            ),
            RetryDecision::Stop(RetryStopReason::AttemptsExhausted)
        );
        let no_budget = RecoveryPolicy {
            max_retries: 0,
            ..policy
        };
        assert_eq!(
            retry_decision(&no_budget, ErrorKind::Timeout, &call, 0, 5, None),
            RetryDecision::Stop(RetryStopReason::AttemptsExhausted),
            "zero budget means single-shot"
        );
    }

    #[test]
    fn a_write_without_a_key_never_retries_even_on_a_transient_failure() {
        let policy = RecoveryPolicy::default();
        let call = LogicalCall::mutating_without_key();
        assert!(!call.has_idempotency_key());
        for kind in [
            ErrorKind::Timeout,
            ErrorKind::TransportClosed,
            ErrorKind::HttpServerError(503),
        ] {
            assert_eq!(
                retry_decision(&policy, kind, &call, 0, 5, None),
                RetryDecision::Stop(RetryStopReason::WriteWithoutIdempotencyKey),
                "unkeyed write must stop for {kind:?}"
            );
        }
    }

    #[test]
    fn a_write_with_a_key_retries_and_an_auth_failure_never_does() {
        let policy = RecoveryPolicy::default();
        let key = generate_call_id(&sample_input());
        let keyed = LogicalCall::mutating_with_key(key.clone());
        assert!(keyed.has_idempotency_key());
        assert!(
            matches!(
                retry_decision(&policy, ErrorKind::TransportClosed, &keyed, 0, 5, None),
                RetryDecision::Retry(_)
            ),
            "a keyed write retries a transient closure"
        );
        for call in [
            LogicalCall::read_only(),
            keyed.clone(),
            LogicalCall::mutating_without_key(),
        ] {
            assert_eq!(
                retry_decision(&policy, ErrorKind::AuthFailed(401), &call, 0, 5, None),
                RetryDecision::Stop(RetryStopReason::NonRetryableKind),
                "auth failures stop regardless of the call shape"
            );
        }
        assert_eq!(key.as_str(), key.to_string().as_str());
    }

    #[test]
    fn rate_limiting_needs_retry_after_guidance_and_honours_it() {
        let policy = RecoveryPolicy::default();
        let call = LogicalCall::read_only();
        assert_eq!(
            retry_decision(&policy, ErrorKind::RateLimited(429), &call, 0, 5, None),
            RetryDecision::Stop(RetryStopReason::RetryAfterRequired)
        );
        let granted = retry_decision(
            &policy,
            ErrorKind::RateLimited(429),
            &call,
            0,
            5,
            Some(Duration::from_secs(10)),
        );
        match granted {
            RetryDecision::Retry(delay) => assert!(
                delay >= Duration::from_secs(10),
                "the wait is at least the server's guidance: {delay:?}"
            ),
            other => panic!("429 with guidance must retry, got {other:?}"),
        }
    }

    #[test]
    fn call_id_generation_is_deterministic_and_sensitive_to_every_field() {
        let base = sample_input();
        let id = generate_call_id(&base);
        assert_eq!(id, generate_call_id(&base), "same input, same id");
        assert!(
            id.as_str().starts_with("call-") && id.as_str().len() == "call-".len() + 16,
            "ids are a prefixed 64-bit hex digest: {id}"
        );
        let variants = [
            CallIdInput {
                server: "srv-b",
                ..base
            },
            CallIdInput {
                tool: "mem_other",
                ..base
            },
            CallIdInput {
                sequence: base.sequence + 1,
                ..base
            },
            CallIdInput {
                seed: base.seed + 1,
                ..base
            },
            CallIdInput {
                issued_at_ms: base.issued_at_ms + 1,
                ..base
            },
        ];
        for variant in variants {
            assert_ne!(
                generate_call_id(&variant),
                id,
                "changing one input field must change the id: {variant:?}"
            );
        }
    }

    #[test]
    fn the_guard_claims_each_key_once_and_dedupes_any_set() {
        let mut guard = IdempotencyGuard::new();
        assert!(guard.is_empty());
        let first = generate_call_id(&sample_input());
        let second_input = CallIdInput {
            sequence: sample_input().sequence + 1,
            ..sample_input()
        };
        let second = generate_call_id(&second_input);
        assert_ne!(first, second);

        assert_eq!(guard.claim(&first), ClaimOutcome::FirstAttempt);
        assert_eq!(guard.claim(&first), ClaimOutcome::DuplicateAttempt);
        assert_eq!(guard.claim(&second), ClaimOutcome::FirstAttempt);
        assert!(guard.contains(&first) && guard.contains(&second));
        assert_eq!(guard.len(), 2);
        assert!(!guard.is_empty());

        // The free function agrees over the guard's own set.
        assert_eq!(
            dedupe_decision(guard.seen(), &first),
            DedupeDecision::ReplayStoredResult
        );
        let fresh = generate_call_id(&CallIdInput {
            sequence: 999,
            ..sample_input()
        });
        assert_eq!(
            dedupe_decision(guard.seen(), &fresh),
            DedupeDecision::ExecuteNew
        );
        assert_eq!(guard.len(), 2, "a lookup never claims");
    }
}
