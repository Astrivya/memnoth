//! Wave-6 F159 — legal / brand operations: review cadence for legal and brand assets.
//!
//! A legal or brand asset (a trademark registration, a brand guideline, a
//! policy page) stays current only until its next scheduled review. This
//! module is the pure calendar core for that promise:
//!
//! * [`readiness`] measures a supplied slice of [`Asset`] values at a given
//!   `now_ms` and reports how many are `current` and how many are `overdue`.
//! * An asset is overdue strictly after its due instant
//!   (`now_ms > review_due_ms`); on the due instant itself it is still
//!   current. A review recorded late does not move the due date on its own —
//!   the next due date is what the calendar governs — so `reviewed_at_ms` is
//!   echoed into the receipt rather than used to excuse a passed due date.
//!
//! Two honesty rules shape every receipt:
//!
//! * **Overdue is stated by name.** An overdue asset still appears in the
//!   receipt with its `name`, `review_due_ms`, `reviewed_at_ms`, how far
//!   overdue it is, and an explicit reason code. It is never dropped in
//!   silence and never quietly counted as current.
//! * **Counts reconcile, empty is honest.** `current + overdue == total`
//!   always, and `total` is the denominator: the number of assets supplied.
//!   An empty calendar reports `0/0`, `ready: false`, and a
//!   `not_ready_gaps_remain` claim — never a readiness claim over no assets.
//!
//! The module is deliberately pure: no files, no network, no model, and no
//! clock of its own. A caller supplies the assets and `now_ms` and receives
//! the readiness receipt. It is self-contained (only `anyhow` and
//! `serde_json`) so it can be included straight from a test with `#[path]`
//! before it is wired into `lib.rs`.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-legal-brand-ops/1";

/// Stable reason code for an asset still inside its review window.
pub const REASON_CURRENT: &str = "current";

/// Stable reason code for an asset past its review due date.
pub const REASON_REVIEW_OVERDUE: &str = "review_overdue";

/// One legal or brand asset on the review calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    /// Name of the asset (e.g. a trademark registration or a brand guideline).
    /// Echoed into every receipt so an overdue asset is attributable by name.
    pub name: String,
    /// Next scheduled review instant, in milliseconds since the epoch. The
    /// asset is overdue strictly after this instant.
    pub review_due_ms: u64,
    /// When the asset was last reviewed, in milliseconds since the epoch;
    /// `0` means no review time was recorded and is echoed as-is rather
    /// than invented.
    pub reviewed_at_ms: u64,
}

impl Asset {
    /// Build an asset from its name, review due instant and last review time.
    pub fn new(name: impl Into<String>, review_due_ms: u64, reviewed_at_ms: u64) -> Self {
        Self {
            name: name.into(),
            review_due_ms,
            reviewed_at_ms,
        }
    }

    /// True only strictly after the review due instant. On the due instant
    /// itself the asset is still current.
    pub fn is_overdue(&self, now_ms: u64) -> bool {
        now_ms > self.review_due_ms
    }

    /// True while the review due instant has not passed.
    pub fn is_current(&self, now_ms: u64) -> bool {
        !self.is_overdue(now_ms)
    }

    /// `"current"` or `"overdue"`.
    pub fn status(&self, now_ms: u64) -> &'static str {
        if self.is_overdue(now_ms) {
            "overdue"
        } else {
            "current"
        }
    }

    /// Milliseconds past the review due instant; `0` while still current.
    pub fn overdue_by_ms(&self, now_ms: u64) -> u64 {
        now_ms.saturating_sub(self.review_due_ms)
    }

    /// Stable machine-readable reason code at `now_ms`.
    pub fn reason_code(&self, now_ms: u64) -> &'static str {
        if self.is_overdue(now_ms) {
            REASON_REVIEW_OVERDUE
        } else {
            REASON_CURRENT
        }
    }

    /// Read an [`Asset`] from a JSON object with `name`, `review_due_ms` and
    /// `reviewed_at_ms` fields (`review_due_at_ms` / `due_ms` and
    /// `last_reviewed_at_ms` are accepted aliases).
    ///
    /// A missing `reviewed_at_ms` parses to `0` and is echoed as-is. A
    /// missing or wrongly typed `name` or due date is an error, not a
    /// default: an asset whose due date cannot be read must not be assumed
    /// current.
    pub fn from_value(value: &Value) -> Result<Self> {
        let name = value
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("asset.name must be a string"))?
            .to_string();
        let due = first_present(value, &["review_due_ms", "review_due_at_ms", "due_ms"])
            .ok_or_else(|| anyhow!("asset.review_due_ms must be an unsigned integer"))?;
        let review_due_ms = due
            .as_u64()
            .ok_or_else(|| anyhow!("asset.review_due_ms must be an unsigned integer"))?;
        let reviewed_at_ms = match first_present(
            value,
            &["reviewed_at_ms", "last_reviewed_at_ms", "reviewed_ms"],
        ) {
            None | Some(Value::Null) => 0,
            Some(other) => other
                .as_u64()
                .ok_or_else(|| anyhow!("asset.reviewed_at_ms must be an unsigned integer"))?,
        };
        Ok(Self {
            name,
            review_due_ms,
            reviewed_at_ms,
        })
    }

    /// Serialize this asset into a receipt row at `now_ms`. An overdue asset
    /// keeps its name, due date and last review time, with the reason named.
    pub fn to_receipt(&self, now_ms: u64) -> Value {
        let overdue = self.is_overdue(now_ms);
        let reason = if overdue {
            format!(
                "asset '{}' is overdue: review was due at {} (now {}, last reviewed at {})",
                self.name, self.review_due_ms, now_ms, self.reviewed_at_ms
            )
        } else {
            format!(
                "asset '{}' is current: review due at {} (now {}, last reviewed at {})",
                self.name, self.review_due_ms, now_ms, self.reviewed_at_ms
            )
        };
        json!({
            "name": self.name,
            "status": self.status(now_ms),
            "current": !overdue,
            "overdue": overdue,
            "reason_code": self.reason_code(now_ms),
            "reason": reason,
            "review_due_ms": self.review_due_ms,
            "reviewed_at_ms": self.reviewed_at_ms,
            "overdue_by_ms": self.overdue_by_ms(now_ms),
        })
    }
}

/// Measure calendar readiness over the supplied assets at `now_ms`.
///
/// The receipt always reports the denominator (`total`, the number of assets
/// supplied) beside the `current` and `overdue` counts, and
/// `current + overdue == total`. `ready` is true only when at least one
/// asset was supplied and none is overdue — an empty calendar is never ready.
pub fn readiness(assets: &[Asset], now_ms: u64) -> Value {
    let total = assets.len();
    let current: Vec<&Asset> = assets
        .iter()
        .filter(|asset| asset.is_current(now_ms))
        .collect();
    let overdue: Vec<&Asset> = assets
        .iter()
        .filter(|asset| asset.is_overdue(now_ms))
        .collect();
    let current_count = current.len();
    let overdue_count = overdue.len();
    let ready = total > 0 && overdue_count == 0;

    json!({
        "schema": SCHEMA,
        "ready": ready,
        "claim": if ready { "ready" } else { "not_ready_gaps_remain" },
        "now_ms": now_ms,
        "total": total,
        "current": current_count,
        "overdue": overdue_count,
        "denominator": total,
        "current_of_total": format!("{current_count}/{total}"),
        "overdue_of_total": format!("{overdue_count}/{total}"),
        "current_ratio": if total == 0 {
            0.0
        } else {
            current_count as f64 / total as f64
        },
        "current_names": current.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        "overdue_names": overdue.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        "overdue_assets": overdue
            .iter()
            .map(|a| json!({
                "name": a.name,
                "reason_code": a.reason_code(now_ms),
                "reason": format!(
                    "asset '{}' is overdue: review was due at {} (now {}, last reviewed at {})",
                    a.name, a.review_due_ms, now_ms, a.reviewed_at_ms
                ),
                "review_due_ms": a.review_due_ms,
                "reviewed_at_ms": a.reviewed_at_ms,
                "overdue_by_ms": a.overdue_by_ms(now_ms),
            }))
            .collect::<Vec<_>>(),
        "assets": assets
            .iter()
            .map(|a| a.to_receipt(now_ms))
            .collect::<Vec<_>>(),
    })
}

/// CLI-shaped entry point: read assets and the current time from a JSON
/// object, measure calendar readiness, and return the receipt.
///
/// Accepted shape is `{"assets": [{...}, ...], "now_ms": …}` (`now` and
/// `current_ms` are accepted aliases for `now_ms`). `now_ms` is always
/// required: omitting it is an error, not a reason to assume nothing is
/// overdue. With no `assets` supplied, the empty calendar is measured
/// instead — `0/0`, not ready — so an empty invocation can never read as a
/// readiness claim.
pub fn run(args: &Value) -> Result<Value> {
    let now_ms = first_present(args, &["now_ms", "now", "current_ms"])
        .and_then(Value::as_u64)
        .ok_or_else(|| anyhow!("missing 'now_ms' unsigned integer"))?;
    let assets = parse_assets(args)?;
    Ok(readiness(&assets, now_ms))
}

fn parse_assets(args: &Value) -> Result<Vec<Asset>> {
    let list = match args {
        Value::Object(_) => match first_present(args, &["assets", "brand_assets", "items"]) {
            None => None,
            Some(list @ Value::Array(_)) => Some(list),
            Some(_) => return Err(anyhow!("'assets' must be an array")),
        },
        _ => {
            return Err(anyhow!(
                "legal-brand-ops arguments must be an object with 'assets' and 'now_ms'"
            ));
        }
    };
    match list {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items.iter().map(Asset::from_value).collect(),
        Some(_) => unreachable!("array shape checked above"),
    }
}

fn first_present<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| value.get(*key))
}

/// Convenience wrapper for callers holding a JSON string instead of a [`Value`].
pub fn run_json(args_json: &str) -> Result<Value> {
    let args: Value = serde_json::from_str(args_json)
        .map_err(|err| anyhow!("invalid legal-brand-ops arguments: {err}"))?;
    run(&args)
}
