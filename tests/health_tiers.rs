//! MC-14: MCP health tiers grade the deepest proven evidence, no further.
//!
//! A full probe reaches tier 4; a call that lists zero tools (or fails)
//! stays at tier 3 with `tools_list_ok` false; and a stale snapshot still
//! reports its exact age instead of silently reading as fresh.

use memnoth::health_tiers::{Probe, run, tier};
use serde_json::json;

fn full_probe() -> Probe {
    Probe {
        registered: true,
        server_up: true,
        launched: true,
        call_ok: true,
        tools: 7,
        at_ms: 10_000,
    }
}

#[test]
fn full_probe_reaches_tier_four_and_tools_list_ok() {
    let receipt = tier(&full_probe(), 10_250);
    assert_eq!(receipt["tier"], json!(4));
    assert_eq!(receipt["tier_name"], json!("call"));
    assert_eq!(receipt["ok"], json!(true));
    assert_eq!(receipt["tools_list_ok"], json!(true));
    assert_eq!(receipt["tools"], json!(7));
    assert_eq!(receipt["snapshot_age_ms"], json!(250));

    let via_run = run(&json!({
        "registered": true,
        "server_up": true,
        "launched": true,
        "call_ok": true,
        "tools": 7,
        "at_ms": 10_000,
        "now_ms": 10_250,
    }))
    .expect("a flat probe object grades");
    assert_eq!(via_run["tier"], json!(4));
    assert_eq!(via_run["tools_list_ok"], json!(true));
}

#[test]
fn zero_tool_call_is_not_ok_and_stays_below_tier_four() {
    let zero_tools = Probe {
        tools: 0,
        ..full_probe()
    };
    let receipt = tier(&zero_tools, 10_250);
    assert_eq!(receipt["tier"], json!(3));
    assert_eq!(receipt["tier_name"], json!("launch"));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["tools_list_ok"], json!(false));

    let failed_call = Probe {
        call_ok: false,
        ..full_probe()
    };
    let receipt = tier(&failed_call, 10_250);
    assert_eq!(receipt["tier"], json!(3));
    assert_eq!(receipt["ok"], json!(false));
    assert_eq!(receipt["tools_list_ok"], json!(false));
}

#[test]
fn stale_snapshot_age_is_computed_from_now_ms() {
    let mut stale = full_probe();
    stale.at_ms = 1_000;
    let receipt = tier(&stale, 61_000);
    assert_eq!(receipt["snapshot_age_ms"], json!(60_000));
    assert_eq!(receipt["tier"], json!(4));

    // Clock skew saturates at zero rather than underflowing.
    assert_eq!(tier(&stale, 500)["snapshot_age_ms"], json!(0));

    let via_run = run(&json!({
        "probe": {
            "registered": true,
            "server_up": true,
            "launched": true,
            "call_ok": true,
            "tools": 2,
            "at_ms": 1_000,
        },
        "now_ms": 61_000,
    }))
    .expect("a nested probe object grades");
    assert_eq!(via_run["snapshot_age_ms"], json!(60_000));
}
