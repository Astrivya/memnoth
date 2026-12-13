//! Per-tool schema-cost accounting for one tool profile.
//!
//! Pure arithmetic over serialized schema byte counts: no transport, no
//! I/O, and no profile-registry lookup. A caller measures each tool's
//! serialized schema, builds [`ToolCost`] values with [`ToolCost::new`],
//! aggregates one profile with [`profile_costs`], and compares the total
//! against a caller-supplied limit with [`check_budget`].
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

/// Whether a profile's total estimated tokens fit a caller's limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BudgetStatus {
    /// Total estimate is at or under the limit.
    Within,
    /// Total estimate exceeds the limit.
    Over,
}

impl BudgetStatus {
    /// True when the total fit the limit ([`BudgetStatus::Within`]).
    pub fn is_within(self) -> bool {
        matches!(self, BudgetStatus::Within)
    }
}

/// Compare a profile's total estimated tokens against
/// `limit_est_tokens_div4` (in the same [`ESTIMATOR_ID`] units).
/// A total exactly at the limit is [`BudgetStatus::Within`].
pub fn check_budget(costs: &ProfileCosts, limit_est_tokens_div4: u64) -> BudgetStatus {
    if costs.total_est_tokens_div4 <= limit_est_tokens_div4 {
        BudgetStatus::Within
    } else {
        BudgetStatus::Over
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
    fn budget_boundary_is_within() {
        let costs = profile_costs(&[ToolCost::new("alpha", 400), ToolCost::new("beta", 801)]);
        assert_eq!(costs.total_est_tokens_div4, 301);
        assert_eq!(check_budget(&costs, 302), BudgetStatus::Within);
        assert_eq!(check_budget(&costs, 301), BudgetStatus::Within);
        assert_eq!(check_budget(&costs, 300), BudgetStatus::Over);
        assert!(check_budget(&costs, 301).is_within());
        assert!(!check_budget(&costs, 300).is_within());
        // An empty profile fits even a zero limit.
        assert_eq!(check_budget(&profile_costs(&[]), 0), BudgetStatus::Within);
    }
}
