//! HA-42: three guarantees of the telemetry-privacy receipt.
//!
//! Default-off refuses until consent is explicit, the kill-switch outranks
//! consent, and an absolute path is redacted to a workspace-relative id
//! without echoing the absolute form.

use memnoth::telemetry_privacy::{SCHEMA, allowed, inventory, redact_path, redact_workspace, run};
use serde_json::json;

#[test]
fn default_off_refuses_until_explicit_consent() {
    assert!(!allowed(false, false), "no consent means no collection");

    let receipt = run(&json!({})).expect("default receipt");
    assert_eq!(receipt["schema"], SCHEMA);
    assert_eq!(receipt["allowed"], false);
    assert_eq!(receipt["reason"], "no_consent");

    let receipt = run(&json!({ "action": "check", "consented": false })).expect("check receipt");
    assert_eq!(receipt["allowed"], false);

    assert!(
        allowed(false, true),
        "explicit consent without a kill-switch allows"
    );
    let receipt = run(&json!({ "action": "check", "consented": true })).expect("check receipt");
    assert_eq!(receipt["allowed"], true);
    assert_eq!(receipt["reason"], "consented");

    // The inventory is honest even while collection is off: it lists the
    // declared endpoints exactly as given.
    let endpoints = vec![
        "https://telemetry.example.invalid/v1/reports".to_string(),
        "https://telemetry.example.invalid/v1/liveness".to_string(),
    ];
    assert_eq!(inventory(&endpoints), endpoints);
}

#[test]
fn kill_switch_overrides_consent() {
    assert!(!allowed(true, true), "the kill-switch vetoes consent");
    assert!(!allowed(true, false));

    let receipt = run(&json!({
        "action": "check",
        "kill_switch": true,
        "consented": true,
    }))
    .expect("check receipt");
    assert_eq!(receipt["allowed"], false);
    assert_eq!(receipt["reason"], "kill_switch");
}

#[test]
fn absolute_path_is_redacted_to_relative() {
    let windows = r"C:\Users\alice\project\src\main.rs";
    let redacted = redact_path(windows);
    assert_eq!(redacted, "workspace/src/main.rs");
    assert!(
        !redacted.contains("alice"),
        "the user name must not survive"
    );
    assert!(!redacted.contains("C:"), "the drive must not survive");
    assert!(!redacted.starts_with('/'), "the result stays relative");

    let unix = "/home/alice/project/src/main.rs";
    assert_eq!(redact_path(unix), "workspace/src/main.rs");
    assert!(!redact_path(unix).contains("/home"));

    assert_eq!(redact_path("src/main.rs"), "src/main.rs");

    let receipt = run(&json!({
        "action": "redact",
        "consented": true,
        "path": windows,
    }))
    .expect("redact receipt");
    assert_eq!(receipt["allowed"], true);
    assert_eq!(receipt["redacted_path"], "workspace/src/main.rs");
    let rendered = receipt.to_string();
    assert!(
        !rendered.contains("alice"),
        "no receipt echoes the absolute path"
    );
    assert!(
        !rendered.contains(r"C:\Users"),
        "no receipt echoes the absolute path"
    );
}

#[test]
fn a_workspace_root_keeps_only_its_final_component() {
    assert_eq!(
        redact_workspace(r"C:\Users\alice\secret-project"),
        "workspace/secret-project"
    );
    assert_eq!(
        redact_workspace("/home/alice/secret-project"),
        "workspace/secret-project"
    );
    assert_eq!(
        redact_workspace("workspace/secret-project"),
        "workspace/secret-project"
    );
    assert_eq!(redact_workspace("/"), "workspace");
    let redacted = redact_workspace(r"C:\Users\alice\secret-project");
    assert!(!redacted.contains("alice"));
    assert!(!redacted.contains("Users"));
}
