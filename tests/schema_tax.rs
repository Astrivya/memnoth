//! MC-36 receipt tests: loaded schemas are taxed, deferred schemas cost
//! zero, per-host totals reconcile with the total, and an empty input is
//! an honest zero receipt.
//!
//! The module is included by path so these tests run without any change to
//! the library's module list. Integrating it into the binary only adds a
//! `pub mod` line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/schema_tax.rs"]
mod schema_tax;

use schema_tax::{DEFERRAL, METHOD, SCHEMA, ToolBytes, report, run};
use serde_json::json;

fn tool(host: &str, schema_bytes: u64, loaded: bool) -> ToolBytes {
    ToolBytes {
        host: host.to_string(),
        schema_bytes,
        loaded,
    }
}

#[test]
fn loaded_bytes_are_taxed_and_deferred_schemas_cost_zero() {
    let tools = vec![
        tool("host-a", 120, true),
        tool("host-a", 999, false),
        tool("host-b", 30, true),
        tool("host-b", 7, false),
    ];
    let receipt = report(&tools);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["method"], "bytes-input");
    assert_eq!(receipt["method"], METHOD);
    assert_eq!(receipt["deferral"], "discovery-first");
    assert_eq!(receipt["deferral"], DEFERRAL);
    // Tax is the loaded bytes only: 120 + 30. The deferred 999 + 7 are
    // recorded, not charged.
    assert_eq!(receipt["total_tax_bytes"], 150);
    assert_eq!(receipt["tax_bytes"], 150);
    assert_eq!(receipt["loaded_bytes"], 150);
    assert_eq!(receipt["deferred_bytes"], 1006);
    assert_eq!(receipt["loaded_count"], 2);
    assert_eq!(receipt["deferred_count"], 2);
    assert_eq!(receipt["tool_count"], 4);

    // The CLI-shaped entry point reads the same bytes inputs and agrees.
    let via_run = run(&json!({
        "tools": [
            { "host": "host-a", "schema_bytes": 120, "loaded": true },
            { "host": "host-a", "schema_bytes": 999, "loaded": false },
            { "host": "host-b", "schema_bytes": 30, "loaded": true },
            { "host": "host-b", "schema_bytes": 7, "loaded": false },
        ],
    }))
    .expect("well-formed tools input");
    assert_eq!(via_run["method"], METHOD);
    assert_eq!(via_run["total_tax_bytes"], 150);
    assert_eq!(via_run["deferred_bytes"], 1006);
}

#[test]
fn per_host_totals_reconcile_with_the_total() {
    let tools = vec![
        tool("zeta", 100, true),
        tool("alpha", 10, true),
        tool("zeta", 40, false),
        tool("alpha", 20, true),
        tool("mid", 8, false),
        tool("alpha", 5, false),
        tool("zeta", 60, false),
    ];
    let receipt = report(&tools);
    assert_eq!(receipt["total_tax_bytes"], 130);
    assert_eq!(receipt["loaded_bytes"], 130);
    assert_eq!(receipt["deferred_bytes"], 113);
    assert_eq!(receipt["tool_count"], 7);
    assert_eq!(receipt["loaded_count"], 3);
    assert_eq!(receipt["deferred_count"], 4);

    let hosts = receipt["hosts"].as_array().expect("hosts is an array");
    assert_eq!(hosts.len(), 3);
    // Deterministic receipt: hosts sorted by name regardless of input order.
    let names: Vec<&str> = hosts
        .iter()
        .map(|row| row["host"].as_str().expect("host name"))
        .collect();
    assert_eq!(names, ["alpha", "mid", "zeta"]);

    let by_host = |name: &str| {
        hosts
            .iter()
            .find(|row| row["host"] == name)
            .unwrap_or_else(|| panic!("host {name} present"))
            .clone()
    };
    let alpha = by_host("alpha");
    assert_eq!(alpha["loaded_bytes"], 30);
    assert_eq!(alpha["deferred_bytes"], 5);
    assert_eq!(alpha["tax_bytes"], 30, "per-host tax is its loaded bytes");
    assert_eq!(alpha["loaded_count"], 2);
    assert_eq!(alpha["deferred_count"], 1);
    assert_eq!(alpha["tool_count"], 3);

    let mid = by_host("mid");
    assert_eq!(mid["loaded_bytes"], 0);
    assert_eq!(mid["deferred_bytes"], 8);
    assert_eq!(mid["tax_bytes"], 0, "a fully deferred host pays no tax");
    assert_eq!(mid["tool_count"], 1);

    let zeta = by_host("zeta");
    assert_eq!(zeta["loaded_bytes"], 100);
    assert_eq!(zeta["deferred_bytes"], 100);
    assert_eq!(zeta["tax_bytes"], 100);
    assert_eq!(zeta["loaded_count"], 1);
    assert_eq!(zeta["deferred_count"], 2);

    // The per-host rows add back up to the top-level receipt exactly.
    let sum_loaded: u64 = hosts
        .iter()
        .map(|row| row["loaded_bytes"].as_u64().expect("loaded_bytes"))
        .sum();
    let sum_deferred: u64 = hosts
        .iter()
        .map(|row| row["deferred_bytes"].as_u64().expect("deferred_bytes"))
        .sum();
    let sum_tools: u64 = hosts
        .iter()
        .map(|row| row["tool_count"].as_u64().expect("tool_count"))
        .sum();
    assert_eq!(sum_loaded, receipt["total_tax_bytes"].as_u64().unwrap());
    assert_eq!(sum_loaded, receipt["loaded_bytes"].as_u64().unwrap());
    assert_eq!(sum_deferred, receipt["deferred_bytes"].as_u64().unwrap());
    assert_eq!(sum_tools, receipt["tool_count"].as_u64().unwrap());
}

#[test]
fn empty_input_is_an_honest_zero_receipt() {
    let receipt = report(&[]);
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["method"], METHOD);
    assert_eq!(receipt["deferral"], DEFERRAL);
    assert_eq!(receipt["total_tax_bytes"], 0);
    assert_eq!(receipt["tax_bytes"], 0);
    assert_eq!(receipt["loaded_bytes"], 0);
    assert_eq!(receipt["deferred_bytes"], 0);
    assert_eq!(receipt["tool_count"], 0);
    assert_eq!(receipt["loaded_count"], 0);
    assert_eq!(receipt["deferred_count"], 0);
    assert_eq!(receipt["hosts"], json!([]));

    // An explicitly empty tools array through `run` is the same receipt.
    let via_run = run(&json!({ "tools": [] })).expect("explicitly empty tools");
    assert_eq!(via_run, receipt);

    // Missing is not empty: a call that never supplied the tools is refused
    // rather than silently taxed at zero.
    assert!(
        run(&json!({})).is_err(),
        "missing 'tools' must not read as empty"
    );
}
