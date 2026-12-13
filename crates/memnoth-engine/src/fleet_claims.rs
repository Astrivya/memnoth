//! Fleet claims — the pure holder/subject/expiry core of a fleet claim.
//!
//! A [`Claim`] records that one holder owns one subject until an expiry
//! instant: `holder` is the session or worker that took the claim,
//! `subject` is the thing claimed (a task id, a path, or a path
//! pattern), and `expires_at_ms` is the expiry instant in milliseconds
//! since the epoch. The claim is active strictly before that instant —
//! at `now_ms == expires_at_ms` it is already expired.
//!
//! Everything here is data and predicates: no I/O, no storage, and no
//! clock reads. Callers pass the current time (`now_ms`) to
//! [`Claim::expire`], [`Claim::is_active`], [`active_claims`],
//! [`render_claims_text`], and [`render_claims_report_text`], so the
//! same inputs always produce the same result.
//!
//! Lifecycle: a claim starts [`ClaimState::Active`] via
//! [`Claim::take`]. Only its holder may [`release`](Claim::release)
//! it, moving it to [`ClaimState::Released`]; a release attempt by any
//! other holder is refused and the claim is left unchanged.
//! [`Claim::expire`] moves an active claim to [`ClaimState::Expired`]
//! once the caller's clock reaches the expiry instant. Released and
//! expired are terminal: neither transitions further, and neither
//! counts as active.

use std::fmt;

/// Lifecycle state of one [`Claim`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimState {
    /// The holder currently owns the subject, until the expiry instant.
    Active,
    /// The holder gave the claim back.
    Released,
    /// The expiry instant was reached while the claim was active.
    Expired,
}

impl ClaimState {
    /// Short label: `"active"`, `"released"`, or `"expired"`.
    pub const fn as_str(&self) -> &'static str {
        match self {
            ClaimState::Active => "active",
            ClaimState::Released => "released",
            ClaimState::Expired => "expired",
        }
    }

    /// True for the terminal states, [`ClaimState::Released`] and
    /// [`ClaimState::Expired`]: a terminal claim never transitions again.
    pub const fn is_terminal(&self) -> bool {
        matches!(self, ClaimState::Released | ClaimState::Expired)
    }
}

/// Why a [`Claim`] transition was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    /// Only the holder may release a claim; the caller is not the holder.
    WrongHolder,
    /// The claim is not active, so it cannot be released. Carries the
    /// claim's current state.
    NotActive(ClaimState),
}

impl fmt::Display for ClaimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClaimError::WrongHolder => f.write_str("only the claim holder may release a claim"),
            ClaimError::NotActive(state) => {
                write!(f, "claim is not active (state: {})", state.as_str())
            }
        }
    }
}

impl std::error::Error for ClaimError {}

/// One holder's claim on one subject, until an expiry instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    /// Identifier of this claim.
    pub id: String,
    /// Session or worker holding the claim. Only this holder may
    /// [`release`](Claim::release) it.
    pub holder: String,
    /// The thing claimed: a task id, a path, or a path pattern.
    pub subject: String,
    /// Expiry instant, milliseconds since the epoch (exclusive): the
    /// claim is active strictly before this instant and expired at it.
    pub expires_at_ms: i64,
    /// Current lifecycle state.
    pub state: ClaimState,
}

impl Claim {
    /// Take a new claim on `subject` for `holder`, in the
    /// [`ClaimState::Active`] state until `expires_at_ms`.
    ///
    /// The claim is not checked against any clock here; whether it is
    /// active at a given instant is decided by [`Claim::is_active`]
    /// and [`active_claims`] from the caller's `now_ms`.
    pub fn take(
        id: impl Into<String>,
        holder: impl Into<String>,
        subject: impl Into<String>,
        expires_at_ms: i64,
    ) -> Self {
        Claim {
            id: id.into(),
            holder: holder.into(),
            subject: subject.into(),
            expires_at_ms,
            state: ClaimState::Active,
        }
    }

    /// Build a claim directly; see [`Claim::take`].
    pub fn new(
        id: impl Into<String>,
        holder: impl Into<String>,
        subject: impl Into<String>,
        expires_at_ms: i64,
    ) -> Self {
        Claim::take(id, holder, subject, expires_at_ms)
    }

    /// True while the claim holds its subject at `now_ms`: the state
    /// is [`ClaimState::Active`] and `now_ms` is strictly before
    /// `expires_at_ms` (at the expiry instant the claim is expired).
    ///
    /// This is a predicate only — it never changes the state. Call
    /// [`Claim::expire`] to record the transition to
    /// [`ClaimState::Expired`].
    pub fn is_active(&self, now_ms: i64) -> bool {
        self.state == ClaimState::Active && now_ms < self.expires_at_ms
    }

    /// Release the claim, moving it to [`ClaimState::Released`].
    ///
    /// Only the holder named on the claim may release it: a `holder`
    /// that does not match exactly is refused with
    /// [`ClaimError::WrongHolder`] and the claim is left unchanged. A
    /// claim that is no longer [`ClaimState::Active`] is refused with
    /// [`ClaimError::NotActive`].
    pub fn release(&mut self, holder: &str) -> Result<(), ClaimError> {
        if self.state != ClaimState::Active {
            return Err(ClaimError::NotActive(self.state));
        }
        if holder != self.holder {
            return Err(ClaimError::WrongHolder);
        }
        self.state = ClaimState::Released;
        Ok(())
    }

    /// Expire the claim if the caller's clock has reached its expiry
    /// instant (`now_ms >= expires_at_ms`), moving it to
    /// [`ClaimState::Expired`]. Returns true when this call made the
    /// transition.
    ///
    /// Expiry is driven by the clock alone — no holder check — and
    /// terminal claims never transition: releasing or expiring first
    /// wins, and the other transition is then a no-op.
    pub fn expire(&mut self, now_ms: i64) -> bool {
        if self.state == ClaimState::Active && now_ms >= self.expires_at_ms {
            self.state = ClaimState::Expired;
            true
        } else {
            false
        }
    }
}

/// The claims on `subject` that are active at `now_ms`, in input order.
///
/// A claim is included when its `subject` matches exactly and
/// [`Claim::is_active`] holds at `now_ms` — so a claim at its expiry
/// instant (`now_ms == expires_at_ms`), a released claim, and an
/// expired claim are all excluded, whether or not anyone has called
/// [`Claim::expire`] on them yet.
pub fn active_claims<'a>(claims: &'a [Claim], subject: &str, now_ms: i64) -> Vec<&'a Claim> {
    claims
        .iter()
        .filter(|claim| claim.subject == subject && claim.is_active(now_ms))
        .collect()
}

/// Render claims as deterministic plain text, one line per claim in
/// input order: `<id> holder=<holder> subject=<subject> state=<state>`.
///
/// Lines are joined by `\n` with no trailing newline; an empty slice
/// renders as `no claims`.
///
/// The state label is derived from [`Claim::state`] without mutating
/// anything: a released or expired claim renders as its stored state,
/// while an [`ClaimState::Active`] claim renders as `expired` once the
/// caller's clock reaches its `expires_at_ms` — the same boundary as
/// [`Claim::is_active`] and [`Claim::expire`] — and as `active` strictly
/// before it. Pure: identical inputs render identically.
pub fn render_claims_text(claims: &[Claim], now_ms: i64) -> String {
    if claims.is_empty() {
        return "no claims".to_string();
    }
    claims
        .iter()
        .map(|claim| {
            let state = match claim.state {
                ClaimState::Active if !claim.is_active(now_ms) => ClaimState::Expired.as_str(),
                state => state.as_str(),
            };
            format!(
                "{} holder={} subject={} state={}",
                claim.id, claim.holder, claim.subject, state
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Render a claims report: a summary header followed by the per-claim
/// lines from [`render_claims_text`].
///
/// The first line is `claims total=<n> active=<a>`, where `total` is
/// the number of claims and `active` is the number that satisfy
/// [`Claim::is_active`] at `now_ms` — the same boundary as
/// [`active_claims`] and [`render_claims_text`]. The remaining lines
/// are exactly [`render_claims_text`] in input order, so an empty
/// slice renders as just `claims total=0 active=0` (no placeholder).
/// Pure: identical inputs render identically.
pub fn render_claims_report_text(claims: &[Claim], now_ms: i64) -> String {
    let header = format!(
        "claims total={} active={}",
        claims.len(),
        claims
            .iter()
            .filter(|claim| claim.is_active(now_ms))
            .count()
    );
    if claims.is_empty() {
        return header;
    }
    format!("{}\n{}", header, render_claims_text(claims, now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000;

    #[test]
    fn renders_exact_mixed_states_in_input_order() {
        let mut released = Claim::take("c2", "sess-b", "path:/b", 5_000);
        assert!(released.release("sess-b").is_ok());
        let mut expired = Claim::take("c3", "sess-c", "path:/c", 500);
        assert!(expired.expire(NOW));
        let claims = vec![
            Claim::take("c1", "sess-a", "task-1", 2_000),
            released,
            expired,
            Claim::take("c4", "sess-d", "task-4", NOW),
        ];
        assert_eq!(
            render_claims_text(&claims, NOW),
            concat!(
                "c1 holder=sess-a subject=task-1 state=active\n",
                "c2 holder=sess-b subject=path:/b state=released\n",
                "c3 holder=sess-c subject=path:/c state=expired\n",
                "c4 holder=sess-d subject=task-4 state=expired"
            )
        );
    }

    #[test]
    fn boundary_expiry_label_uses_active_semantics_without_mutating() {
        let at_boundary = Claim::take("b", "holder", "subject", NOW);
        let before_boundary = Claim::take("a", "holder", "subject", NOW + 1);
        let claims = [at_boundary, before_boundary];
        assert_eq!(
            render_claims_text(&claims, NOW),
            concat!(
                "b holder=holder subject=subject state=expired\n",
                "a holder=holder subject=subject state=active"
            )
        );
        assert_eq!(claims[0].state, ClaimState::Active);
        assert_eq!(claims[1].state, ClaimState::Active);
    }

    #[test]
    fn empty_claims_render_placeholder() {
        assert_eq!(render_claims_text(&[], NOW), "no claims");
    }

    #[test]
    fn report_renders_exact_mixed_states_with_counts() {
        let mut released = Claim::take("r1", "sess-b", "path:/b", 5_000);
        assert!(released.release("sess-b").is_ok());
        let mut expired = Claim::take("e1", "sess-c", "path:/c", 500);
        assert!(expired.expire(NOW));
        let claims = vec![
            Claim::take("a1", "sess-a", "task-1", 2_000),
            Claim::take("a2", "sess-d", "task-2", 5_000),
            released,
            expired,
            Claim::take("b1", "sess-e", "task-5", NOW),
        ];
        assert_eq!(
            render_claims_report_text(&claims, NOW),
            concat!(
                "claims total=5 active=2\n",
                "a1 holder=sess-a subject=task-1 state=active\n",
                "a2 holder=sess-d subject=task-2 state=active\n",
                "r1 holder=sess-b subject=path:/b state=released\n",
                "e1 holder=sess-c subject=path:/c state=expired\n",
                "b1 holder=sess-e subject=task-5 state=expired"
            )
        );
    }

    #[test]
    fn report_renders_exact_empty_header() {
        assert_eq!(
            render_claims_report_text(&[], NOW),
            "claims total=0 active=0"
        );
    }
}
