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
//!
//! [`TimeoutBudget::remaining_ms`] and [`TimeoutBudget::exhausted`] are the
//! elapsed-time view of the same deadlines: they evaluate
//! [`TimeoutBudget::deadline_for`] with a start of `0`, so `elapsed_ms` is
//! measured from the operation start (for [`Phase::Call`] it includes the
//! connect time). Remaining time is floored at `0`; a negative
//! `elapsed_ms` is treated as `0` rather than credited back as extra
//! allowance, and `exhausted` is exactly "no time remains".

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

    /// Time left in `phase` after `elapsed_ms` since the operation start.
    ///
    /// This is `deadline_for(phase, 0) - elapsed_ms`, floored at `0` and
    /// computed with saturating subtraction, so it never returns a negative
    /// value and never wraps. `elapsed_ms` shares the origin of
    /// [`deadline_for`](Self::deadline_for)'s `started_ms`: it is measured
    /// from the operation start, so for [`Phase::Call`] it includes any
    /// time already spent connecting.
    ///
    /// A negative `elapsed_ms` is clamped to `0`: time cannot be un-spent,
    /// so a negative value yields the phase's full (total-capped)
    /// allowance rather than credit beyond it.
    ///
    /// Delegating to [`deadline_for`](Self::deadline_for) means the
    /// `total_ms` cap applies here too. Callers should
    /// [`validate`](Self::validate) first; the floor and cap keep an
    /// unvalidated budget from returning a negative remainder.
    pub fn remaining_ms(&self, phase: Phase, elapsed_ms: i64) -> i64 {
        let elapsed_ms = elapsed_ms.max(0);
        self.deadline_for(phase, 0)
            .saturating_sub(elapsed_ms)
            .max(0)
    }

    /// Whether `phase` has no time left after `elapsed_ms` since the
    /// operation start.
    ///
    /// This is exactly `remaining_ms(phase, elapsed_ms) == 0`: true at or
    /// past the phase deadline (capped by `total_ms`), and false one
    /// millisecond before a positive deadline. A negative `elapsed_ms` is
    /// treated as `0`, as in [`remaining_ms`](Self::remaining_ms).
    pub fn exhausted(&self, phase: Phase, elapsed_ms: i64) -> bool {
        self.remaining_ms(phase, elapsed_ms) == 0
    }
}

/// Render the remaining connect and call allowances as a single line:
/// `connect=<remaining>ms call=<remaining>ms total=<total>ms`.
///
/// Each remaining value comes from [`TimeoutBudget::remaining_ms`] with its
/// own elapsed argument, so the flooring and negative-elapsed clamping of
/// that method apply unchanged. The `total` field is `budget.total_ms`
/// verbatim, not a remaining-time computation.
pub fn render_budget_text(
    budget: &TimeoutBudget,
    elapsed_connect_ms: i64,
    elapsed_call_ms: i64,
) -> String {
    format!(
        "connect={}ms call={}ms total={}ms",
        budget.remaining_ms(Phase::Connect, elapsed_connect_ms),
        budget.remaining_ms(Phase::Call, elapsed_call_ms),
        budget.total_ms
    )
}

/// Validate `budget` and render its configured allowances as a single line:
/// `connect=<connect_ms>ms call=<call_ms>ms total=<total_ms>ms`.
///
/// This echoes the configured allowances verbatim rather than remaining
/// time ([`render_budget_text`] is the elapsed-time view), and it refuses an
/// invalid budget by delegating to
/// [`TimeoutBudget::validate`]. The function is pure: it reads `budget` and
/// returns either the formatted line or the exact validation error.
pub fn validate_budget_text(budget: &TimeoutBudget) -> Result<String, TimeoutBudgetError> {
    budget.validate()?;
    Ok(format!(
        "connect={}ms call={}ms total={}ms",
        budget.connect_ms, budget.call_ms, budget.total_ms
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // connect deadline offset 1000, call deadline offset 3000, total cap 5000.
    const BUDGET: TimeoutBudget = TimeoutBudget {
        connect_ms: 1_000,
        call_ms: 2_000,
        total_ms: 5_000,
    };

    #[test]
    fn remaining_connect_mid_flight() {
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, 0), 1_000);
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, 400), 600);
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, 999), 1);
    }

    #[test]
    fn remaining_call_mid_flight_includes_connect_elapsed() {
        assert_eq!(BUDGET.remaining_ms(Phase::Call, 0), 3_000);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, 400), 2_600);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, 1_500), 1_500);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, 2_999), 1);
    }

    #[test]
    fn remaining_floors_at_zero_at_and_past_deadline() {
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, 1_000), 0);
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, 1_500), 0);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, 3_000), 0);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, 5_000), 0);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, i64::MAX), 0);
    }

    #[test]
    fn exhausted_at_and_past_deadline_only() {
        assert!(!BUDGET.exhausted(Phase::Connect, 0));
        assert!(!BUDGET.exhausted(Phase::Connect, 999));
        assert!(BUDGET.exhausted(Phase::Connect, 1_000));
        assert!(BUDGET.exhausted(Phase::Connect, 1_001));

        assert!(!BUDGET.exhausted(Phase::Call, 0));
        assert!(!BUDGET.exhausted(Phase::Call, 2_999));
        assert!(BUDGET.exhausted(Phase::Call, 3_000));
        assert!(BUDGET.exhausted(Phase::Call, 3_001));
    }

    #[test]
    fn negative_elapsed_is_treated_as_zero_not_credited() {
        // Pinned behaviour: a negative elapsed yields the full allowance,
        // never more than it.
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, -1), 1_000);
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, -500), 1_000);
        assert_eq!(BUDGET.remaining_ms(Phase::Connect, i64::MIN), 1_000);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, -1), 3_000);
        assert_eq!(BUDGET.remaining_ms(Phase::Call, -500), 3_000);

        assert!(!BUDGET.exhausted(Phase::Connect, -500));
        assert!(!BUDGET.exhausted(Phase::Call, -500));
        assert!(!BUDGET.exhausted(Phase::Call, i64::MIN));
    }

    #[test]
    fn remaining_inherits_total_cap_from_deadline_for() {
        // Unvalidated shape (total below connect + call): the call
        // remainder is still capped by the total, as deadline_for does.
        let budget = TimeoutBudget {
            connect_ms: 1_000,
            call_ms: 2_000,
            total_ms: 2_000,
        };
        assert_eq!(budget.remaining_ms(Phase::Call, 0), 2_000);
        assert_eq!(budget.remaining_ms(Phase::Call, 1_500), 500);
        assert!(!budget.exhausted(Phase::Call, 1_999));
        assert!(budget.exhausted(Phase::Call, 2_000));
    }

    #[test]
    fn remaining_saturates_instead_of_wrapping() {
        let budget = TimeoutBudget {
            connect_ms: i64::MAX,
            call_ms: i64::MAX,
            total_ms: i64::MAX,
        };
        assert_eq!(budget.remaining_ms(Phase::Connect, 0), i64::MAX);
        assert_eq!(budget.remaining_ms(Phase::Call, 0), i64::MAX);
        assert_eq!(budget.remaining_ms(Phase::Call, 1), i64::MAX - 1);
        assert!(!budget.exhausted(Phase::Call, 1));
    }

    #[test]
    fn remaining_and_exhausted_agree() {
        for elapsed_ms in [-500, 0, 400, 999, 1_000, 2_999, 3_000, 9_999] {
            for phase in [Phase::Connect, Phase::Call] {
                assert_eq!(
                    BUDGET.exhausted(phase, elapsed_ms),
                    BUDGET.remaining_ms(phase, elapsed_ms) == 0,
                    "{phase:?} at {elapsed_ms}ms",
                );
            }
        }
    }

    #[test]
    fn render_budget_text_exact_mid_flight() {
        assert_eq!(
            render_budget_text(&BUDGET, 0, 0),
            "connect=1000ms call=3000ms total=5000ms"
        );
        assert_eq!(
            render_budget_text(&BUDGET, 400, 1_500),
            "connect=600ms call=1500ms total=5000ms"
        );
        assert_eq!(
            render_budget_text(&BUDGET, 999, 1),
            "connect=1ms call=2999ms total=5000ms"
        );
    }

    #[test]
    fn render_budget_text_exhausted_is_zero() {
        assert_eq!(
            render_budget_text(&BUDGET, 1_000, 3_000),
            "connect=0ms call=0ms total=5000ms"
        );
        assert_eq!(
            render_budget_text(&BUDGET, 1_500, 5_000),
            "connect=0ms call=0ms total=5000ms"
        );
        assert_eq!(
            render_budget_text(&BUDGET, 1_000, 500),
            "connect=0ms call=2500ms total=5000ms"
        );
    }

    #[test]
    fn render_budget_text_negative_elapsed_clamped_is_inherited() {
        assert_eq!(
            render_budget_text(&BUDGET, -500, -500),
            "connect=1000ms call=3000ms total=5000ms"
        );
        assert_eq!(
            render_budget_text(&BUDGET, i64::MIN, i64::MIN),
            "connect=1000ms call=3000ms total=5000ms"
        );
        assert_eq!(
            render_budget_text(&BUDGET, -500, 400),
            "connect=1000ms call=2600ms total=5000ms"
        );
    }

    #[test]
    fn validate_budget_text_valid() {
        // Configured allowances are echoed verbatim, not remaining time.
        assert_eq!(
            validate_budget_text(&BUDGET),
            Ok("connect=1000ms call=2000ms total=5000ms".to_string())
        );

        // A budget whose total equals the sequential sum is still valid.
        let exact = TimeoutBudget {
            connect_ms: 250,
            call_ms: 750,
            total_ms: 1_000,
        };
        assert_eq!(
            validate_budget_text(&exact),
            Ok("connect=250ms call=750ms total=1000ms".to_string())
        );
    }

    #[test]
    fn validate_budget_text_invalid() {
        // Every refusal mirrors validate()'s error exactly, with no string.
        let cases = [
            (
                TimeoutBudget {
                    connect_ms: 0,
                    call_ms: 2_000,
                    total_ms: 5_000,
                },
                TimeoutBudgetError::NonPositiveConnect,
            ),
            (
                TimeoutBudget {
                    connect_ms: 1_000,
                    call_ms: -1,
                    total_ms: 5_000,
                },
                TimeoutBudgetError::NonPositiveCall,
            ),
            (
                TimeoutBudget {
                    connect_ms: 1_000,
                    call_ms: 2_000,
                    total_ms: 0,
                },
                TimeoutBudgetError::NonPositiveTotal,
            ),
            (
                TimeoutBudget {
                    connect_ms: 1_000,
                    call_ms: 2_000,
                    total_ms: 2_999,
                },
                TimeoutBudgetError::TotalTooSmall,
            ),
        ];
        for (budget, expected) in cases {
            assert_eq!(validate_budget_text(&budget), Err(expected), "{budget:?}");
        }
    }
}
