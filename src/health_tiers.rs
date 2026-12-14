//! Wave-6 MC-14 — MCP server health tiers.
//!
//! Health is a ladder of evidence, not a single boolean. A server can be
//! registered without being up, up without having launched, and launched
//! without a call that lists tools. [`tier`] reports the deepest tier the
//! evidence actually proves, in order:
//!
//! * `0` — unregistered: no registration evidence;
//! * `1` — registered: registered, but the server is not up;
//! * `2` — server: the server is up, but nothing has launched;
//! * `3` — launch: launched, but no successful call has listed tools;
//! * `4` — call: launched and a call succeeded with at least one tool.
//!
//! The tier-4 bar is deliberately strict: `tools_list_ok` is
//! `call_ok && tools > 0`. A failed probe, and a probe that lists zero
//! tools, never count as a working call, so they stay at tier 3.
//!
//! Each receipt also carries `snapshot_age_ms` — how old the probe snapshot
//! is at `now_ms`. Age is reported, not folded into the tier: this module
//! states how stale the evidence is and leaves any freshness threshold to
//! the caller. A clock reading earlier than the snapshot yields an age of
//! zero rather than underflowing.

use anyhow::{Result, bail};
use serde_json::{Value, json};

/// Schema tag written into every receipt this module emits.
pub const SCHEMA: &str = "mn-mcp-health-tiers/1";

/// Tier 0: no registration evidence.
pub const TIER_UNREGISTERED: u64 = 0;
/// Tier 1: registered, but the server is not up.
pub const TIER_REGISTERED: u64 = 1;
/// Tier 2: server is up, but nothing has launched.
pub const TIER_SERVER: u64 = 2;
/// Tier 3: launched, but no successful call has listed tools.
pub const TIER_LAUNCH: u64 = 3;
/// Tier 4: launched and a call succeeded with at least one tool.
pub const TIER_CALL: u64 = 4;

/// One health probe snapshot for a single MCP server.
///
/// Each field is a piece of evidence the caller gathered elsewhere; this
/// module does no probing itself, so a tier can never claim more than the
/// snapshot it was handed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Probe {
    /// The server is registered with its host.
    pub registered: bool,
    /// The server process is up.
    pub server_up: bool,
    /// The server has been launched.
    pub launched: bool,
    /// A call against the server succeeded.
    pub call_ok: bool,
    /// How many tools the last probe listed.
    pub tools: usize,
    /// When this snapshot was taken, in milliseconds since the Unix epoch.
    pub at_ms: u64,
}

/// Stable lowercase name for a tier level. Out-of-range levels clamp to the
/// nearest defined tier so a caller cannot invent a tier name.
fn tier_name(level: u64) -> &'static str {
    match level {
        TIER_UNREGISTERED => "unregistered",
        TIER_REGISTERED => "registered",
        TIER_SERVER => "server",
        TIER_LAUNCH => "launch",
        _ => "call",
    }
}

/// Grade `p` at `now_ms`, returning the health receipt.
///
/// The tier is the deepest level in the registration → server → launch →
/// call chain that the evidence proves contiguously: a level counts only
/// when every level below it is also proven. `tools_list_ok` is
/// `call_ok && tools > 0`, so a failed probe or a zero-tool listing never
/// reaches tier 4. `ok` is true only at tier 4. `snapshot_age_ms` is
/// `now_ms - at_ms`, saturating at zero on clock skew.
pub fn tier(p: &Probe, now_ms: u64) -> Value {
    let tools_list_ok = p.call_ok && p.tools > 0;
    let level = if !p.registered {
        TIER_UNREGISTERED
    } else if !p.server_up {
        TIER_REGISTERED
    } else if !p.launched {
        TIER_SERVER
    } else if !tools_list_ok {
        TIER_LAUNCH
    } else {
        TIER_CALL
    };
    json!({
        "schema": SCHEMA,
        "tier": level,
        "tier_name": tier_name(level),
        "ok": level == TIER_CALL,
        "registered": p.registered,
        "server_up": p.server_up,
        "launched": p.launched,
        "call_ok": p.call_ok,
        "tools": p.tools,
        "tools_list_ok": tools_list_ok,
        "at_ms": p.at_ms,
        "now_ms": now_ms,
        "snapshot_age_ms": now_ms.saturating_sub(p.at_ms),
    })
}

/// Read a probe from a JSON object. Missing or mistyped fields are treated
/// as no evidence (`false`/`0`) rather than an error: an absent flag never
/// proves a tier, so the receipt can only come out lower, never higher.
fn probe_from(value: &Value) -> Probe {
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    Probe {
        registered: flag("registered"),
        server_up: flag("server_up"),
        launched: flag("launched"),
        call_ok: flag("call_ok"),
        tools: value.get("tools").and_then(Value::as_u64).unwrap_or(0) as usize,
        at_ms: value.get("at_ms").and_then(Value::as_u64).unwrap_or(0),
    }
}

/// CLI-shaped entry point: grade a probe supplied as JSON.
///
/// `args` is a JSON object holding either the probe fields flat
/// (`registered`, `server_up`, `launched`, `call_ok`, `tools`, `at_ms`)
/// plus `now_ms`, or a nested `probe` object with `now_ms` beside it (a
/// `now_ms` inside the probe is also accepted). Without any `now_ms` the
/// snapshot age comes out as zero. Errors only when `args` is not an
/// object, so malformed input can never be mistaken for a health receipt.
pub fn run(args: &Value) -> Result<Value> {
    if !args.is_object() {
        bail!("health tier args must be a JSON object");
    }
    let probe = args.get("probe").unwrap_or(args);
    let p = probe_from(probe);
    let now_ms = args
        .get("now_ms")
        .and_then(Value::as_u64)
        .or_else(|| probe.get("now_ms").and_then(Value::as_u64))
        .unwrap_or(p.at_ms);
    Ok(tier(&p, now_ms))
}
