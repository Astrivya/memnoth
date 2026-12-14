//! Wave-6 F133 — Context freshness verification lifecycle.
//!
//! A [`Freshness`] record says when a named context was last observed and how
//! long that observation stays valid. [`evaluate`] decides the current
//! [`State`], and [`demote`] emits a reversible [`Value`] receipt: a sweep can
//! record the demotion, and the receipt carries everything needed to undo it
//! without losing the original observation.

/// Outcome of checking a [`Freshness`] record against a point in time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// The observation is still inside its time-to-live window.
    Fresh,
    /// The time-to-live window has elapsed; the entry is a sweep candidate.
    Stale,
}

impl State {
    /// Stable lowercase label for logs and JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            State::Fresh => "fresh",
            State::Stale => "stale",
        }
    }
}

/// A timestamped freshness observation for one context owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Freshness {
    /// Identifies the context owner (a session, cache key, or fact id).
    pub owner: String,
    /// Time-to-live in milliseconds.
    pub ttl_ms: u64,
    /// When the context was observed, in milliseconds since the Unix epoch.
    pub observed_at: u64,
}

impl Freshness {
    /// Build a freshness record from an owner, a TTL and an observation time.
    pub fn new(owner: impl Into<String>, ttl_ms: u64, observed_at: u64) -> Self {
        Self {
            owner: owner.into(),
            ttl_ms,
            observed_at,
        }
    }
}

/// A reversible sweep receipt produced by [`demote`].
///
/// It keeps the original observation verbatim alongside the state the sweep
/// recorded, so [`Value::revert`] restores the exact pre-sweep record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    /// Owner whose context was demoted.
    pub owner: String,
    /// The original time-to-live in milliseconds.
    pub ttl_ms: u64,
    /// The original observation time in milliseconds.
    pub observed_at: u64,
    /// State recorded by the sweep (always [`State::Stale`]).
    pub state: State,
}

impl Value {
    /// Rebuild the exact [`Freshness`] record that existed before the sweep.
    pub fn revert(&self) -> Freshness {
        Freshness {
            owner: self.owner.clone(),
            ttl_ms: self.ttl_ms,
            observed_at: self.observed_at,
        }
    }

    /// Re-evaluate the restored record at `now_ms` without applying the revert.
    pub fn recheck(&self, now_ms: u64) -> State {
        evaluate(&self.revert(), now_ms)
    }
}

/// Decide whether `f` is still fresh at `now_ms`.
///
/// Fresh while `now_ms - observed_at < ttl_ms`; stale once the TTL has fully
/// elapsed. A clock that reads earlier than the observation is treated as no
/// elapsed time, so clock skew can never make an entry stale.
pub fn evaluate(f: &Freshness, now_ms: u64) -> State {
    let elapsed = now_ms.saturating_sub(f.observed_at);
    if elapsed < f.ttl_ms {
        State::Fresh
    } else {
        State::Stale
    }
}

/// Produce a reversible sweep receipt for `f`.
///
/// The receipt records a [`State::Stale`] demotion while retaining every field
/// of the original record, so it can be reverted with [`Value::revert`].
pub fn demote(f: &Freshness) -> Value {
    Value {
        owner: f.owner.clone(),
        ttl_ms: f.ttl_ms,
        observed_at: f.observed_at,
        state: State::Stale,
    }
}
