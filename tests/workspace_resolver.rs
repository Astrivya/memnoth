//! Focused receipt tests for the host workspace root resolver (MC-34).
//!
//! The module is included by path so this suite compiles and runs before the
//! CLI wiring lands. Once `workspace_resolver` is exported from the library,
//! this file can switch to `use memnoth::workspace_resolver::…` without
//! changing a test body. Every test reads the receipt returned by `run`,
//! because the receipt is the contract a caller actually sees.

#[path = "../src/workspace_resolver.rs"]
mod workspace_resolver;

use serde_json::{Value, json};
use workspace_resolver::{SCHEMA, Signals, resolve, run};

/// Every signal set at once: the pin beats them all.
#[test]
fn pin_beats_all() {
    let signals = Signals {
        pin: Some("/pin/root".to_string()),
        project_dir: Some("/env/root".to_string()),
        workspace_folder: Some("/folder/root".to_string()),
        roots: vec!["/roots/root".to_string(), "/roots/second".to_string()],
        cwd: "/cwd/root".to_string(),
    };
    assert_eq!(resolve(&signals), "/pin/root");
    let receipt = run(&json!({
        "pin": "/pin/root",
        "project_dir": "/env/root",
        "workspace_folder": "/folder/root",
        "roots": ["/roots/root", "/roots/second"],
        "cwd": "/cwd/root",
    }))
    .expect("a fully signalled input must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["root"], json!("/pin/root"));
    assert_eq!(receipt["source"], json!("pin"));
    assert_eq!(
        receipt["ancestors"],
        json!(["/pin/root", "/pin", "/"]),
        "ancestors walk closest-first up to the filesystem root"
    );
}

/// No pin: the project env beats the workspace folder (and everything below).
#[test]
fn project_env_beats_workspace_folder() {
    let signals = Signals {
        pin: None,
        project_dir: Some("/env/root".to_string()),
        workspace_folder: Some("/folder/root".to_string()),
        roots: vec!["/roots/root".to_string()],
        cwd: "/cwd/root".to_string(),
    };
    assert_eq!(resolve(&signals), "/env/root");
    let args: Value = json!({
        "project_dir": "/env/root",
        "workspace_folder": "/folder/root",
        "roots": ["/roots/root"],
        "cwd": "/cwd/root",
    });
    let receipt = run(&args).expect("a project-env input must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["root"], json!("/env/root"));
    assert_eq!(receipt["source"], json!("project_dir"));
}

/// Nothing set above cwd: the cwd is the fallback root.
#[test]
fn cwd_fallback_when_nothing_set() {
    let signals = Signals {
        pin: None,
        project_dir: None,
        workspace_folder: None,
        roots: Vec::new(),
        cwd: "/cwd/root".to_string(),
    };
    assert_eq!(resolve(&signals), "/cwd/root");
    let args: Value = json!({ "cwd": "/cwd/root" });
    let receipt = run(&args).expect("a cwd-only input must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["root"], json!("/cwd/root"));
    assert_eq!(receipt["source"], json!("cwd"));
    assert_eq!(receipt["ancestors"], json!(["/cwd/root", "/cwd", "/"]));
}
