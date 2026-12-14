//! Focused receipt tests for host tool filtering (MC-37).
//!
//! The module is included by path so this suite compiles and runs before
//! the CLI wiring lands. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees: the
//! filtered tools, and the widening that was refused by name.

#[path = "../src/tool_filtering.rs"]
mod tool_filtering;

use serde_json::{Value, json};
use tool_filtering::{SCHEMA, intersect, run, widen_attempt_would_fail};

fn strings(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

/// Intersection is exact: admitted order wins, duplicates collapse, and a
/// profile name the host never admitted does not appear.
#[test]
fn intersect_is_exact_and_never_widens() {
    let admitted = strings(&["read_file", "write_file", "run_shell", "read_file"]);
    let profile = ["run_shell", "read_file", "network_open"];
    assert_eq!(
        intersect(&admitted, &profile, &[]),
        strings(&["read_file", "run_shell"])
    );

    let receipt = run(&json!({
        "admitted": ["read_file", "write_file", "run_shell", "read_file"],
        "profile": ["run_shell", "read_file", "network_open"],
        "deny": [],
        "requested": ["read_file", "run_shell"],
    }))
    .expect("exact intersection must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["tools"], json!(["read_file", "run_shell"]));
    assert_eq!(receipt["widening_refused"], json!([]));
    assert_eq!(receipt["widening_attempt_would_fail"], json!(false));
}

/// Deny removes a tool the profile admitted; deny wins over profile.
#[test]
fn deny_removes_profile_tool() {
    let admitted = strings(&["read_file", "write_file", "run_shell"]);
    let profile = ["read_file", "write_file", "run_shell"];
    let deny = ["write_file"];
    assert_eq!(
        intersect(&admitted, &profile, &deny),
        strings(&["read_file", "run_shell"])
    );

    let receipt = run(&json!({
        "admitted": ["read_file", "write_file", "run_shell"],
        "profile": ["read_file", "write_file", "run_shell"],
        "deny": ["write_file"],
        "requested": ["read_file", "run_shell"],
    }))
    .expect("deny removal must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["tools"], json!(["read_file", "run_shell"]));
    assert_eq!(receipt["widening_refused"], json!([]));
    assert_eq!(receipt["widening_attempt_would_fail"], json!(false));
}

/// A widening request names the extras the host did not admit, and they
/// stay out of the filtered tools even when the profile lists them.
#[test]
fn widening_names_extras_and_excludes_them() {
    let admitted = strings(&["read_file", "run_shell"]);
    let requested = strings(&["run_shell", "network_open", "read_file", "network_open"]);
    assert_eq!(
        widen_attempt_would_fail(&admitted, &requested),
        strings(&["network_open"])
    );

    let receipt = run(&json!({
        "admitted": ["read_file", "run_shell"],
        "profile": ["read_file", "run_shell", "network_open"],
        "deny": [],
        "requested": ["run_shell", "network_open", "read_file", "network_open"],
    }))
    .expect("widening attempt must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["widening_refused"], json!(["network_open"]));
    assert_eq!(receipt["widening_attempt_would_fail"], json!(true));
    assert_eq!(receipt["tools"], json!(["read_file", "run_shell"]));
    let tools: Vec<&Value> = receipt["tools"]
        .as_array()
        .expect("tools must be an array")
        .iter()
        .collect();
    assert!(
        !tools.iter().any(|t| *t == &json!("network_open")),
        "a refused widening tool must never reach the filtered set"
    );
}
