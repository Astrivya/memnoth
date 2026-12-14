//! MC-16 receipt tests for the tool browser completeness core.
//!
//! The module is included by source path, so these tests grade the same
//! code the CLI will dispatch to once `src/tool_browser.rs` is declared
//! in `lib.rs`. No tool is called or spawned — only the pure completeness
//! classification and the receipts it emits.

#[path = "../src/tool_browser.rs"]
mod tool_browser;

use serde_json::json;
use tool_browser::{MIN_HINTS, RECEIPT_SCHEMA, ToolMeta, inspect, run};

fn hints() -> Vec<String> {
    ["read_only", "non_destructive", "idempotent", "closed_world"]
        .iter()
        .map(|hint| hint.to_string())
        .collect()
}

fn complete(name: &str) -> ToolMeta {
    ToolMeta {
        name: name.to_string(),
        title: Some(format!("{name} tool")),
        has_output_schema: true,
        hints: hints(),
        advertised: true,
        spawned: false,
    }
}

#[test]
fn complete_tool_is_callable() {
    let tools = vec![complete("read_file")];
    let receipt = inspect(&tools);

    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["total_count"], 1);
    assert_eq!(receipt["complete"], json!(["read_file"]));
    assert_eq!(receipt["complete_count"], 1);
    assert_eq!(receipt["incomplete_count"], 0);
    assert_eq!(receipt["callable"], json!(["read_file"]));
    assert_eq!(receipt["callable_count"], 1);
    assert_eq!(receipt["violation_count"], 0);

    let tool = &receipt["tools"][0];
    assert_eq!(tool["name"], "read_file");
    assert_eq!(tool["complete"], true, "{tool}");
    assert_eq!(tool["callable"], true, "{tool}");
    assert_eq!(tool["advertised"], true, "{tool}");
    assert_eq!(tool["has_output_schema"], true, "{tool}");
    assert_eq!(tool["hint_count"], MIN_HINTS, "{tool}");
    assert_eq!(tool["missing"], json!([]), "{tool}");
    assert_eq!(tool["violations"], json!([]), "{tool}");

    // The JSON entry point reaches the same classification.
    let via_run = run(&json!({
        "tools": [{
            "name": "read_file",
            "title": "Read file",
            "has_output_schema": true,
            "hints": ["read_only", "non_destructive", "idempotent", "closed_world"],
            "advertised": true,
            "spawned": false,
        }],
    }))
    .expect("tool browser receipt");
    assert_eq!(via_run["callable"], json!(["read_file"]));
    assert_eq!(via_run["tools"][0]["callable"], true, "{via_run}");
}

#[test]
fn incomplete_tool_is_named_and_not_callable() {
    let mut tool = complete("fuzzy_search");
    tool.title = None;
    tool.has_output_schema = false;
    tool.hints = vec!["read_only".to_string(), "idempotent".to_string()];

    let receipt = inspect(&[tool]);

    assert_eq!(receipt["schema"], RECEIPT_SCHEMA);
    assert_eq!(receipt["incomplete"], json!(["fuzzy_search"]));
    assert_eq!(receipt["incomplete_count"], 1);
    assert_eq!(receipt["complete_count"], 0);
    assert_eq!(receipt["callable"], json!([]));
    assert_eq!(receipt["callable_count"], 0);

    let row = &receipt["tools"][0];
    assert_eq!(row["name"], "fuzzy_search");
    assert_eq!(row["complete"], false, "{row}");
    assert_eq!(row["callable"], false, "{row}");
    assert_eq!(
        row["missing"],
        json!([
            "missing_title",
            "missing_output_schema",
            "insufficient_hints"
        ]),
        "{row}"
    );

    // A blank title counts as missing too, and either way the name is
    // carried in the incomplete list rather than dropped.
    let mut blank_title = complete("blank_titled");
    blank_title.title = Some("  ".to_string());
    let blank_receipt = inspect(&[blank_title]);
    assert_eq!(blank_receipt["incomplete"], json!(["blank_titled"]));
    assert_eq!(
        blank_receipt["callable"],
        json!([]),
        "incomplete tool callable: {blank_receipt}"
    );

    // The JSON entry point names the same incomplete tool.
    let via_run = run(&json!({
        "tools": [{
            "name": "fuzzy_search",
            "has_output_schema": false,
            "hints": ["read_only"],
            "advertised": true,
        }],
    }))
    .expect("tool browser receipt");
    assert_eq!(via_run["incomplete"], json!(["fuzzy_search"]));
    assert_eq!(via_run["tools"][0]["callable"], false, "{via_run}");
}

#[test]
fn spawned_disabled_tool_is_flagged_violation() {
    let mut spawned_disabled = complete("hidden_spawned");
    spawned_disabled.advertised = false;
    spawned_disabled.spawned = true;

    let mut hidden_idle = complete("hidden_idle");
    hidden_idle.advertised = false;

    let receipt = inspect(&[spawned_disabled, hidden_idle]);

    // Both tools are complete but hidden, so neither is callable.
    assert_eq!(
        receipt["complete"],
        json!(["hidden_spawned", "hidden_idle"])
    );
    assert_eq!(receipt["callable"], json!([]));
    assert_eq!(receipt["hidden"], json!(["hidden_spawned", "hidden_idle"]));
    assert_eq!(receipt["hidden_count"], 2);

    // Only the spawned disabled tool is a violation, named as such.
    assert_eq!(receipt["violation_count"], 1);
    let violations = receipt["violations"].as_array().expect("violations");
    assert_eq!(violations.len(), 1, "{receipt}");
    assert_eq!(violations[0]["name"], "hidden_spawned", "{violations:?}");
    assert_eq!(
        violations[0]["violation"], "spawned_disabled_tool",
        "{violations:?}"
    );

    let rows = receipt["tools"].as_array().expect("tools");
    assert_eq!(rows[0]["callable"], false, "{rows:?}");
    assert_eq!(
        rows[0]["violations"],
        json!(["spawned_disabled_tool"]),
        "{rows:?}"
    );
    assert_eq!(rows[1]["callable"], false, "{rows:?}");
    assert_eq!(rows[1]["violations"], json!([]), "{rows:?}");

    // The JSON entry point flags the same violation.
    let via_run = run(&json!({
        "tools": [
            {
                "name": "hidden_spawned",
                "title": "Hidden spawned",
                "has_output_schema": true,
                "hints": ["read_only", "non_destructive", "idempotent", "closed_world"],
                "advertised": false,
                "spawned": true,
            },
            {
                "name": "hidden_idle",
                "title": "Hidden idle",
                "has_output_schema": true,
                "hints": ["read_only", "non_destructive", "idempotent", "closed_world"],
                "advertised": false,
                "spawned": false,
            },
        ],
    }))
    .expect("tool browser receipt");
    assert_eq!(via_run["violation_count"], 1, "{via_run}");
    assert_eq!(
        via_run["violations"][0]["name"], "hidden_spawned",
        "{via_run}"
    );
    assert_eq!(via_run["callable"], json!([]), "{via_run}");
}
