//! Per-tool schema-cost accounting for one tool profile.
//!
//! Pure arithmetic over serialized schema byte counts: no transport, no
//! I/O, and no profile-registry lookup. A caller measures each tool's
//! serialized schema, builds [`ToolCost`] values with [`ToolCost::new`],
//! aggregates one profile with [`profile_costs`], sums a tool set with
//! [`total_estimate`], and compares that total against a caller-supplied
//! budget with [`check_budget`].
//!
//! Every estimate in this module uses the single estimator named by
//! [`ESTIMATOR_ID`]: `ceil(schema_bytes / 4)`. Estimates from different
//! estimators must never be mixed into one sum; byte counts are carried
//! beside each estimate so a caller can re-derive under another estimator.

use serde::{Deserialize, Serialize};

/// Identifier for the div-by-4 ceiling estimator used by every estimate
/// in this module (`ceil(bytes / 4)`). Stamp this id beside any figure
/// produced here so a reader can tell which estimator produced it.
pub const ESTIMATOR_ID: &str = "bytes_div_4_v1";

/// Estimated tokens for `schema_bytes` under [`ESTIMATOR_ID`]: ceiling
/// division by 4, so zero bytes estimate to zero and any nonzero byte
/// count estimates to at least one token.
pub fn estimate_tokens_div4(schema_bytes: u64) -> u64 {
    schema_bytes.div_ceil(4)
}

/// The measured cost of one tool's serialized schema.
///
/// Build with [`ToolCost::new`] so `est_tokens_div4` is always derived
/// from `schema_bytes` under [`ESTIMATOR_ID`], never set independently.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolCost {
    /// The tool's name, as advertised.
    pub name: String,
    /// Serialized schema size in bytes (UTF-8).
    pub schema_bytes: u64,
    /// `ceil(schema_bytes / 4)`, per [`ESTIMATOR_ID`].
    pub est_tokens_div4: u64,
}

impl ToolCost {
    /// A tool cost with its token estimate derived from `schema_bytes`.
    pub fn new(name: impl Into<String>, schema_bytes: u64) -> Self {
        Self {
            name: name.into(),
            est_tokens_div4: estimate_tokens_div4(schema_bytes),
            schema_bytes,
        }
    }
}

/// Aggregated schema cost for one profile's tools.
///
/// Averages are floor divisions (`total / tool_count`), and every field
/// is zero when the profile has no tools. Totals saturate at `u64::MAX`
/// instead of overflowing on absurd inputs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileCosts {
    /// Number of tools aggregated.
    pub tool_count: usize,
    /// Sum of per-tool `schema_bytes`.
    pub total_schema_bytes: u64,
    /// Sum of per-tool `est_tokens_div4` estimates. Per-tool estimates
    /// are summed as stored, so this can differ by a few tokens from
    /// re-deriving `ceil(total_schema_bytes / 4)`; the per-tool sum is
    /// the figure a per-tool listing adds up to.
    pub total_est_tokens_div4: u64,
    /// `total_schema_bytes / tool_count`, floored; zero when empty.
    pub avg_schema_bytes: u64,
    /// `total_est_tokens_div4 / tool_count`, floored; zero when empty.
    pub avg_est_tokens_div4: u64,
    /// Largest per-tool `schema_bytes`; zero when empty.
    pub max_schema_bytes: u64,
    /// Largest per-tool `est_tokens_div4`; zero when empty.
    pub max_est_tokens_div4: u64,
    /// Name of the tool with `max_schema_bytes` (first such tool on a
    /// tie); `None` when empty.
    pub max_tool_name: Option<String>,
}

impl ProfileCosts {
    /// The estimator id every estimate in this aggregate was derived
    /// under. See [`ESTIMATOR_ID`].
    pub fn estimator_id() -> &'static str {
        ESTIMATOR_ID
    }
}

/// Aggregate one profile's per-tool costs into totals, averages, and
/// maxima. An empty slice aggregates to all zeros with no max tool.
pub fn profile_costs(tools: &[ToolCost]) -> ProfileCosts {
    let mut costs = ProfileCosts {
        tool_count: tools.len(),
        ..ProfileCosts::default()
    };
    for tool in tools {
        costs.total_schema_bytes = costs.total_schema_bytes.saturating_add(tool.schema_bytes);
        costs.total_est_tokens_div4 = costs
            .total_est_tokens_div4
            .saturating_add(tool.est_tokens_div4);
        if costs.max_tool_name.is_none() || tool.schema_bytes > costs.max_schema_bytes {
            costs.max_schema_bytes = tool.schema_bytes;
            costs.max_tool_name = Some(tool.name.clone());
        }
        if tool.est_tokens_div4 > costs.max_est_tokens_div4 {
            costs.max_est_tokens_div4 = tool.est_tokens_div4;
        }
    }
    if costs.tool_count > 0 {
        let count = costs.tool_count as u64;
        costs.avg_schema_bytes = costs.total_schema_bytes / count;
        costs.avg_est_tokens_div4 = costs.total_est_tokens_div4 / count;
    }
    costs
}

/// Sum the per-tool estimates in `tools` under [`ESTIMATOR_ID`].
///
/// This is the same per-tool sum [`profile_costs`] reports as
/// `total_est_tokens_div4`, without the rest of the aggregate. The sum
/// saturates at `u64::MAX` instead of overflowing on absurd inputs,
/// and an empty slice sums to zero.
pub fn total_estimate(tools: &[ToolCost]) -> u64 {
    tools
        .iter()
        .fold(0u64, |sum, tool| sum.saturating_add(tool.est_tokens_div4))
}

/// Whether a set of estimates fits a caller's budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetVerdict {
    /// Total estimate is at or under the budget.
    Within,
    /// Total estimate exceeds the budget by `over_by`
    /// (in the same [`ESTIMATOR_ID`] units as the estimates).
    Over {
        /// `total_estimate(tools) - budget`, always positive.
        over_by: u64,
    },
}

impl BudgetVerdict {
    /// True when the total fit the budget ([`BudgetVerdict::Within`]).
    pub fn is_within(self) -> bool {
        matches!(self, BudgetVerdict::Within)
    }
}

/// Legacy name for [`BudgetVerdict`], kept so imports written against
/// the earlier budget-status shape keep resolving. New code should
/// name [`BudgetVerdict`] directly.
pub type BudgetStatus = BudgetVerdict;

/// Compare the [`total_estimate`] of `tools` against
/// `budget_est_tokens_div4` (in the same [`ESTIMATOR_ID`] units as the
/// per-tool estimates). A total exactly at the budget is
/// [`BudgetVerdict::Within`]; a total over it reports the excess as
/// [`BudgetVerdict::Over`] with `over_by` set.
pub fn check_budget(tools: &[ToolCost], budget_est_tokens_div4: u64) -> BudgetVerdict {
    let total = total_estimate(tools);
    if total <= budget_est_tokens_div4 {
        BudgetVerdict::Within
    } else {
        BudgetVerdict::Over {
            over_by: total - budget_est_tokens_div4,
        }
    }
}

/// Render one [`BudgetVerdict`] as a single plain-text line, with no
/// trailing newline.
///
/// Pure formatting: no I/O, no clock, no profile lookup. [`BudgetVerdict::Over`]
/// reports the excess it recorded in `over_by` as `over by=<n>`, in the
/// same [`ESTIMATOR_ID`] units as the estimate. [`BudgetVerdict::Within`]
/// carries no headroom field, so the only remaining figure the verdict
/// itself can state is zero: it renders as `within remaining=0`.
pub fn render_budget_verdict(verdict: &BudgetVerdict) -> String {
    match verdict {
        BudgetVerdict::Within => "within remaining=0".to_string(),
        BudgetVerdict::Over { over_by } => format!("over by={over_by}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_is_ceiling_divide_by_four() {
        assert_eq!(estimate_tokens_div4(0), 0);
        assert_eq!(estimate_tokens_div4(1), 1);
        assert_eq!(estimate_tokens_div4(4), 1);
        assert_eq!(estimate_tokens_div4(5), 2);
        assert_eq!(estimate_tokens_div4(801), 201);
    }

    #[test]
    fn new_derives_estimate_from_bytes() {
        let cost = ToolCost::new("alpha", 801);
        assert_eq!(cost.name, "alpha");
        assert_eq!(cost.schema_bytes, 801);
        assert_eq!(cost.est_tokens_div4, 201);
        assert_eq!(ToolCost::new("empty", 0).est_tokens_div4, 0);
    }

    #[test]
    fn estimator_id_labels_every_estimate() {
        assert_eq!(ESTIMATOR_ID, "bytes_div_4_v1");
        assert_eq!(ProfileCosts::estimator_id(), "bytes_div_4_v1");
    }

    #[test]
    fn empty_profile_aggregates_to_zero() {
        let costs = profile_costs(&[]);
        assert_eq!(costs.tool_count, 0);
        assert_eq!(costs.total_schema_bytes, 0);
        assert_eq!(costs.total_est_tokens_div4, 0);
        assert_eq!(costs.avg_schema_bytes, 0);
        assert_eq!(costs.avg_est_tokens_div4, 0);
        assert_eq!(costs.max_schema_bytes, 0);
        assert_eq!(costs.max_est_tokens_div4, 0);
        assert_eq!(costs.max_tool_name, None);
    }

    #[test]
    fn aggregation_sums_averages_and_maxima() {
        let tools = [
            ToolCost::new("alpha", 400),
            ToolCost::new("beta", 801),
            ToolCost::new("gamma", 39),
        ];
        let costs = profile_costs(&tools);
        assert_eq!(costs.tool_count, 3);
        assert_eq!(costs.total_schema_bytes, 1_240);
        // 100 + 201 + 10 per-tool ceiling estimates.
        assert_eq!(costs.total_est_tokens_div4, 311);
        assert_eq!(costs.avg_schema_bytes, 413);
        assert_eq!(costs.avg_est_tokens_div4, 103);
        assert_eq!(costs.max_schema_bytes, 801);
        assert_eq!(costs.max_est_tokens_div4, 201);
        assert_eq!(costs.max_tool_name.as_deref(), Some("beta"));
    }

    #[test]
    fn max_tool_is_first_on_a_tie() {
        let tools = [ToolCost::new("first", 100), ToolCost::new("second", 100)];
        let costs = profile_costs(&tools);
        assert_eq!(costs.max_schema_bytes, 100);
        assert_eq!(costs.max_tool_name.as_deref(), Some("first"));
    }

    #[test]
    fn zero_byte_tools_still_name_the_max_tool() {
        let tools = [ToolCost::new("first", 0), ToolCost::new("second", 0)];
        let costs = profile_costs(&tools);
        assert_eq!(costs.tool_count, 2);
        assert_eq!(costs.max_schema_bytes, 0);
        assert_eq!(costs.max_tool_name.as_deref(), Some("first"));
    }

    #[test]
    fn totals_saturate_instead_of_overflowing() {
        // Five maximal inputs overflow both the byte total and the
        // summed per-tool estimates (`ceil(u64::MAX / 4)` each).
        let tools = [
            ToolCost::new("a", u64::MAX),
            ToolCost::new("b", u64::MAX),
            ToolCost::new("c", u64::MAX),
            ToolCost::new("d", u64::MAX),
            ToolCost::new("e", u64::MAX),
        ];
        let costs = profile_costs(&tools);
        assert_eq!(costs.total_schema_bytes, u64::MAX);
        assert_eq!(costs.total_est_tokens_div4, u64::MAX);
    }

    #[test]
    fn total_estimate_sums_per_tool_estimates() {
        let tools = [
            ToolCost::new("alpha", 400),
            ToolCost::new("beta", 801),
            ToolCost::new("gamma", 39),
        ];
        // 100 + 201 + 10 per-tool ceiling estimates.
        assert_eq!(total_estimate(&tools), 311);
        assert_eq!(total_estimate(&[]), 0);
    }

    #[test]
    fn total_estimate_saturates_instead_of_overflowing() {
        let tools = [
            ToolCost::new("a", u64::MAX),
            ToolCost::new("b", u64::MAX),
            ToolCost::new("c", u64::MAX),
            ToolCost::new("d", u64::MAX),
            ToolCost::new("e", u64::MAX),
        ];
        assert_eq!(total_estimate(&tools), u64::MAX);
    }

    #[test]
    fn budget_within_and_exactly_at_are_within() {
        let tools = [ToolCost::new("alpha", 400), ToolCost::new("beta", 801)];
        assert_eq!(total_estimate(&tools), 301);
        assert_eq!(check_budget(&tools, 302), BudgetVerdict::Within);
        // Exactly at the budget still fits.
        assert_eq!(check_budget(&tools, 301), BudgetVerdict::Within);
        assert!(check_budget(&tools, 301).is_within());
        // The legacy alias name resolves to the same verdict.
        assert_eq!(check_budget(&tools, 301), BudgetStatus::Within);
    }

    #[test]
    fn budget_over_reports_by_how_much() {
        let tools = [ToolCost::new("alpha", 400), ToolCost::new("beta", 801)];
        assert_eq!(
            check_budget(&tools, 300),
            BudgetVerdict::Over { over_by: 1 }
        );
        assert_eq!(
            check_budget(&tools, 1),
            BudgetVerdict::Over { over_by: 300 }
        );
        assert!(!check_budget(&tools, 300).is_within());
    }

    #[test]
    fn empty_estimate_list_fits_even_a_zero_budget() {
        assert_eq!(check_budget(&[], 0), BudgetVerdict::Within);
    }

    #[test]
    fn render_budget_verdict_formats_check_budget_fixtures_exactly() {
        // Total 301 (100 + 201) from the shared "alpha"/"beta" fixture.
        let tools = [ToolCost::new("alpha", 400), ToolCost::new("beta", 801)];

        // Within, exactly-at, and empty all render the same line: the
        // verdict records no headroom, so its remaining figure is zero.
        assert_eq!(
            render_budget_verdict(&check_budget(&tools, 302)),
            "within remaining=0"
        );
        assert_eq!(
            render_budget_verdict(&check_budget(&tools, 301)),
            "within remaining=0"
        );
        assert_eq!(
            render_budget_verdict(&check_budget(&[], 0)),
            "within remaining=0"
        );

        // Over reports the recorded excess verbatim, with no rounding.
        assert_eq!(
            render_budget_verdict(&check_budget(&tools, 300)),
            "over by=1"
        );
        assert_eq!(
            render_budget_verdict(&check_budget(&tools, 1)),
            "over by=300"
        );
    }
}
