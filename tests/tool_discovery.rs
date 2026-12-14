//! F110 receipt tests: matches load their schema and non-matches stay
//! deferred, the byte saving is computed from the declared inputs, and an
//! empty query loads nothing.
//!
//! The module is included by path so these tests run without any change to
//! the library's module list. Integrating it into the binary only adds a
//! `pub mod` line in `src/lib.rs`; the tests keep compiling either way.

#[path = "../src/tool_discovery.rs"]
mod tool_discovery;

use serde_json::json;
use tool_discovery::{SCHEMA, ToolMeta, plan, run};

fn meta(name: &str, schema_bytes: u64) -> ToolMeta {
    ToolMeta {
        name: name.to_string(),
        schema_bytes,
    }
}

fn names<'a>(receipt: &'a serde_json::Value, key: &str) -> Vec<&'a str> {
    receipt[key]
        .as_array()
        .expect("receipt list")
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect()
}

#[test]
fn match_loaded_non_match_deferred() {
    let tools = vec![
        meta("read_file", 1200),
        meta("write_file", 800),
        meta("search_code", 2000),
        meta("git_status", 500),
    ];

    let receipt = plan(&tools, "FILE");

    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(names(&receipt, "loaded"), ["read_file", "write_file"]);
    assert_eq!(names(&receipt, "deferred"), ["search_code", "git_status"]);
    assert_eq!(receipt["loaded_count"], 2);
    assert_eq!(receipt["deferred_count"], 2);
    assert_eq!(receipt["total_count"], 4);
    for tool in receipt["loaded"].as_array().expect("loaded list") {
        assert_eq!(tool["schema_loaded"], true, "{tool}");
    }
    for tool in receipt["deferred"].as_array().expect("deferred list") {
        assert_eq!(tool["schema_loaded"], false, "{tool}");
    }
}

#[test]
fn savings_computed_from_inputs() {
    let tools = vec![
        meta("alpha_tool", 100),
        meta("beta_tool", 250),
        meta("gamma_tool", 1000),
    ];

    let receipt = plan(&tools, "gamma");
    let deferred_bytes = 100u64 + 250;
    let total_bytes = deferred_bytes + 1000;

    assert_eq!(receipt["loaded_bytes"], 1000);
    assert_eq!(receipt["deferred_bytes"], deferred_bytes);
    assert_eq!(receipt["total_bytes"], total_bytes);
    assert_eq!(receipt["saved_bytes"], deferred_bytes);
    assert_eq!(
        receipt["saved_bytes"].as_u64().expect("saved bytes"),
        total_bytes - 1000
    );
    assert_eq!(receipt["saved_percent"], deferred_bytes * 100 / total_bytes);

    // The same query over different declared sizes saves different bytes:
    // the saving is arithmetic on the inputs, not a constant.
    let resized = vec![meta("alpha_tool", 40), meta("gamma_tool", 1000)];
    let resized_receipt = plan(&resized, "gamma");
    assert_eq!(resized_receipt["saved_bytes"], 40);
    assert_eq!(resized_receipt["total_bytes"], 1040);

    // The JSON entry point reaches the same arithmetic.
    let via_run = run(&json!({
        "query": "gamma",
        "tools": [
            {"name": "alpha_tool", "schema_bytes": 100},
            {"name": "beta_tool", "schema_bytes": 250},
            {"name": "gamma_tool", "schema_bytes": 1000},
        ],
    }))
    .expect("discovery receipt");
    assert_eq!(via_run["saved_bytes"], deferred_bytes);
    assert_eq!(via_run["loaded_bytes"], 1000);
}

#[test]
fn empty_query_loads_nothing() {
    let tools = vec![meta("read_file", 1200), meta("search_code", 2000)];

    for query in ["", "   "] {
        let receipt = plan(&tools, query);

        assert!(
            receipt["loaded"]
                .as_array()
                .expect("loaded list")
                .is_empty()
        );
        assert_eq!(names(&receipt, "deferred"), ["read_file", "search_code"]);
        assert_eq!(receipt["loaded_count"], 0);
        assert_eq!(receipt["loaded_bytes"], 0);
        assert_eq!(receipt["deferred_bytes"], 3200);
        assert_eq!(receipt["total_bytes"], 3200);
        assert_eq!(receipt["saved_bytes"], 3200);
        assert_eq!(receipt["saved_percent"], 100);
        for tool in receipt["deferred"].as_array().expect("deferred list") {
            assert_eq!(tool["schema_loaded"], false, "{tool}");
        }
    }
}
