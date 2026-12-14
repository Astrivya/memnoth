//! Wave-6 HA-60 — Release-update policy core: persisted `[update]` policy in,
//! install/report decision out.
//!
//! This module is a pure core. It reads no files, touches no network and
//! holds no state: the persisted policy ([`Policy`]: channel, pinned
//! version, opt-in auto-apply) and the versions a release tree advertises
//! arrive as values, and the answer is one receipt ([`Value`]) naming the
//! action (`install`, `report` or `none`), the target version when one will
//! be installed, and why. Fetching manifests, rendering `--list` /
//! `--history`, and applying an update stay with the caller; this module
//! only decides.
//!
//! Precedence, in order:
//!
//! 1. **Nothing available** is an honest `none`: no target is invented and
//!    the receipt says so.
//! 2. **A pinned version that is available installs, and only that version
//!     installs.** A pin is an explicit, persisted instruction naming one
//!     version, so it outranks both the latest version and the auto-apply
//!     gate. A pin that is *not* available installs nothing: the receipt is
//!     `none` and never falls back to another version.
//! 3. **Auto-apply off is report-only.** With no pin in force, nothing is
//!     installed; the receipt lists every available version by name so the
//!     caller can show them (the `--list` answer).
//! 4. **Auto-apply on, unpinned, installs the latest available version** —
//!    the numerically greatest one (`0.10.0` above `0.9.0`), not the
//!    lexicographically greatest string and not merely the last entry.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-update-policy/1";

/// The channel a policy with no channel named runs on.
pub const DEFAULT_CHANNEL: &str = "stable";

/// The persisted `[update]` policy, as values.
///
/// Mirrors the stored policy the caller already loads: `channel` is the
/// release channel, `pinned` is the one version the machine is pinned to
/// (`None` for no pin; the stored `pin_version` key maps onto it in
/// [`run`]), and `auto_apply` is the opt-in to install without being asked
/// (off unless switched on).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// Whether updates may apply themselves. The default is off.
    pub auto_apply: bool,
    /// The one version this machine installs, when pinned. An optional
    /// leading `v` is accepted and matches the same version without one.
    pub pinned: Option<String>,
    /// `stable`, `beta` or `nightly`. Echoed into the receipt for the
    /// caller to act on; an empty channel means [`DEFAULT_CHANNEL`].
    pub channel: String,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            auto_apply: false,
            pinned: None,
            channel: DEFAULT_CHANNEL.to_string(),
        }
    }
}

/// A version spelled plainly: surrounding space and one leading `v` removed,
/// so `v0.2.0` and `0.2.0` name the same version.
fn bare(version: &str) -> &str {
    let version = version.trim();
    version
        .strip_prefix('v')
        .or_else(|| version.strip_prefix('V'))
        .unwrap_or(version)
}

/// The channel a policy runs on: its own, trimmed, or the default when it
/// names none.
fn channel_of(policy: &Policy) -> String {
    let channel = policy.channel.trim();
    if channel.is_empty() {
        DEFAULT_CHANNEL.to_string()
    } else {
        channel.to_string()
    }
}

/// The pin in force, spelled plainly, or `None` when the policy pins
/// nothing (no pin, or a blank one — a blank pin is no pin, not a version).
fn pinned_of(policy: &Policy) -> Option<String> {
    policy
        .pinned
        .as_deref()
        .map(bare)
        .filter(|pin| !pin.is_empty())
        .map(str::to_string)
}

/// The numeric segments of a version: `0.10.0` is `[0, 10, 0]`. Each segment
/// contributes its leading number, so a suffix after the number does not
/// change the ordering of the release numbers themselves.
fn segments(version: &str) -> Vec<u64> {
    bare(version)
        .split('.')
        .map(|part| {
            let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<u64>().unwrap_or(0)
        })
        .collect()
}

/// Compare two versions by segment, numerically, padding the shorter with
/// zeroes: `0.10.0` sorts above `0.9.0`, and `0.2` equals `0.2.0`.
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let a = segments(a);
    let b = segments(b);
    for index in 0..a.len().max(b.len()) {
        let ordering = a
            .get(index)
            .copied()
            .unwrap_or(0)
            .cmp(&b.get(index).copied().unwrap_or(0));
        if ordering != std::cmp::Ordering::Equal {
            return ordering;
        }
    }
    std::cmp::Ordering::Equal
}

/// One receipt: the action, the target (when installing), the policy echoed
/// back, every available version named, and the reason in one line — so a
/// `report` or a `none` can never be mistaken for an install that merely
/// forgot to say its version.
fn receipt(
    policy: &Policy,
    pinned: &Option<String>,
    action: &str,
    target: Option<&str>,
    available: &[String],
    reason: String,
) -> Value {
    json!({
        "schema": SCHEMA,
        "channel": channel_of(policy),
        "action": action,
        "target": target,
        "pinned": pinned,
        "auto_apply": policy.auto_apply,
        "available": available,
        "reason": reason,
    })
}

/// Decide what an update run does under `policy` given the versions
/// `available` advertises. Pure and total: every combination has an answer,
/// and the receipt's `reason` names which clause gave it. See the module
/// docs for the precedence.
pub fn decide(policy: &Policy, available: &[String]) -> Value {
    let pinned = pinned_of(policy);

    if available.is_empty() {
        return receipt(
            policy,
            &pinned,
            "none",
            None,
            available,
            "none: no versions are available, so nothing can be installed".to_string(),
        );
    }

    if let Some(pin) = &pinned {
        return match available.iter().find(|version| bare(version) == pin) {
            Some(entry) => receipt(
                policy,
                &pinned,
                "install",
                Some(entry),
                available,
                format!("pinned version {pin} is available; installing the pinned version only"),
            ),
            None => receipt(
                policy,
                &pinned,
                "none",
                None,
                available,
                format!(
                    "pinned version {pin} is not available; refusing to fall back to another version"
                ),
            ),
        };
    }

    if !policy.auto_apply {
        return receipt(
            policy,
            &pinned,
            "report",
            None,
            available,
            "report-only: auto-apply is off, so no version will be installed".to_string(),
        );
    }

    let latest = available
        .iter()
        .max_by(|a, b| compare_versions(a, b))
        .expect("available is not empty");
    receipt(
        policy,
        &pinned,
        "install",
        Some(latest),
        available,
        "auto-apply is on; installing the latest available version".to_string(),
    )
}

/// CLI-shaped entry point: read a policy and the available versions from a
/// JSON object and return the decision receipt.
///
/// Keys: `available` (required array of version strings; an empty array is
/// the honest `none`), `auto_apply` (boolean, default off), `pinned`
/// (string or null; the stored `pin_version` key is accepted as an alias),
/// and `channel` (string, default [`DEFAULT_CHANNEL`]). A key present with
/// the wrong type is an error rather than a silent default: a policy nobody
/// could parse must never be mistaken for the permissive one.
pub fn run(args: &Value) -> Result<Value> {
    let auto_apply = match args.get("auto_apply") {
        None => false,
        Some(value) => value
            .as_bool()
            .ok_or_else(|| anyhow!("'auto_apply' must be a boolean"))?,
    };
    let pinned = match args.get("pinned").or_else(|| args.get("pin_version")) {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .ok_or_else(|| anyhow!("'pinned' must be a string"))?
                .to_string(),
        ),
    };
    let channel = match args.get("channel") {
        None => DEFAULT_CHANNEL.to_string(),
        Some(value) => value
            .as_str()
            .ok_or_else(|| anyhow!("'channel' must be a string"))?
            .to_string(),
    };
    let listed = args
        .get("available")
        .ok_or_else(|| anyhow!("missing 'available' array"))?;
    let listed = listed
        .as_array()
        .ok_or_else(|| anyhow!("'available' must be an array of version strings"))?;
    let mut available = Vec::with_capacity(listed.len());
    for entry in listed {
        available.push(
            entry
                .as_str()
                .ok_or_else(|| anyhow!("'available' entries must be version strings"))?
                .to_string(),
        );
    }
    Ok(decide(
        &Policy {
            auto_apply,
            pinned,
            channel,
        },
        &available,
    ))
}
