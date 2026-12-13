//! Split connect/call timeout budget with a hard total cap.
//!
//! A single deadline shared by connecting and calling either cuts long
//! legitimate calls short or lets a hung connect block for the whole call
//! allowance. This budget gives each sequential phase its own allowance
//! while `total_ms` bounds the whole operation from the same start:
//!
//! * [`Phase::Connect`] ends at `started_ms + connect_ms`.
//! * [`Phase::Call`] follows connect, so it ends at
//!   `started_ms + connect_ms + call_ms`.
//! * Neither deadline passes `started_ms + total_ms`.
//!
//! [`TimeoutBudget::validate`] requires every allowance to be positive and
//! `total_ms >= connect_ms + call_ms` (saturating sum). The sum rule is
//! conservative on purpose: the phases run sequentially, so a total below
//! their sum would promise a full call allowance that the total cap then
//! truncates mid-flight. Refusing that shape at validation time keeps the
//! truncation defensive ([`TimeoutBudget::deadline_for`] still caps by the
//! total for unvalidated inputs) instead of routine.
//!
//! All deadline arithmetic saturates at `i64` bounds rather than wrapping,
//! so a start near the maximum cannot wrap a deadline into the past.

/// Phase of a bounded operation, in sequential order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    /// Establish the connection / start the peer.
    Connect,
    /// Perform the call after connecting.
    Call,
}

/// Timeout allowances in milliseconds for one bounded operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimeoutBudget {
    /// Allowance for [`Phase::Connect`].
    pub connect_ms: i64,
    /// Allowance for [`Phase::Call`], following a successful connect.
    pub call_ms: i64,
    /// Hard cap on the whole operation, measured from the operation start.
    pub total_ms: i64,
}

/// Why a [`TimeoutBudget`] was refused by [`TimeoutBudget::validate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeoutBudgetError {
    /// `connect_ms` was zero or negative.
    NonPositiveConnect,
    /// `call_ms` was zero or negative.
    NonPositiveCall,
    /// `total_ms` was zero or negative.
    NonPositiveTotal,
    /// `total_ms` was below `connect_ms + call_ms`.
    TotalTooSmall,
}

impl core::fmt::Display for TimeoutBudgetError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let message = match self {
            Self::NonPositiveConnect => "connect_ms must be positive",
            Self::NonPositiveCall => "call_ms must be positive",
            Self::NonPositiveTotal => "total_ms must be positive",
            Self::TotalTooSmall => "total_ms must be at least connect_ms + call_ms",
        };
        f.write_str(message)
    }
}

impl std::error::Error for TimeoutBudgetError {}

impl TimeoutBudget {
    /// Refuse a budget with a non-positive allowance, or with a total below
    /// the saturating sum of the sequential connect and call allowances.
    pub fn validate(&self) -> Result<(), TimeoutBudgetError> {
        if self.connect_ms <= 0 {
            return Err(TimeoutBudgetError::NonPositiveConnect);
        }
        if self.call_ms <= 0 {
            return Err(TimeoutBudgetError::NonPositiveCall);
        }
        if self.total_ms <= 0 {
            return Err(TimeoutBudgetError::NonPositiveTotal);
        }
        let phases_ms = self.connect_ms.saturating_add(self.call_ms);
        if self.total_ms < phases_ms {
            return Err(TimeoutBudgetError::TotalTooSmall);
        }
        Ok(())
    }

    /// Deadline in the same millisecond clock as `started_ms`, which is the
    /// operation start (connect begins there, not the call).
    ///
    /// [`Phase::Connect`] gets `connect_ms`; [`Phase::Call`] gets
    /// `connect_ms + call_ms` because the call follows the connect. Both
    /// are capped by `total_ms`. Arithmetic saturates instead of wrapping.
    /// Callers should [`validate`](Self::validate) first; the cap keeps an
    /// unvalidated budget from producing a phase deadline past its total.
    pub fn deadline_for(&self, phase: Phase, started_ms: i64) -> i64 {
        let offset_ms = match phase {
            Phase::Connect => self.connect_ms,
            Phase::Call => self.connect_ms.saturating_add(self.call_ms),
        };
        let phase_deadline = started_ms.saturating_add(offset_ms);
        let total_deadline = started_ms.saturating_add(self.total_ms);
        phase_deadline.min(total_deadline)
    }
}
