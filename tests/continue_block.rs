//! Receipt tests for the standalone YAML block core.
//!
//! The module is included by path so this suite compiles and runs before
//! the library wiring lands. Once `continue_block` is exported from the
//! library, this file can switch to `use memnoth::continue_block::…`
//! without changing a test body. Every test reads the receipt returned by
//! `run`, because the receipt is the contract a caller actually sees.

#[path = "../src/continue_block.rs"]
mod continue_block;

use continue_block::{SCHEMA, Server, render, run};
use serde_json::json;

fn server() -> Server {
    Server {
        name: "memnoth".to_string(),
        command: "memnoth-mcp serve".to_string(),
        cwd: "/work/project".to_string(),
        env_refs: vec!["MEMNOTH_API_KEY".to_string(), "OTHER_REF".to_string()],
    }
}

/// The block renders exactly, with the per-server cwd line present.
#[test]
fn render_exact_block_with_cwd() {
    let expected = "name: \"memnoth\"\n\
        command: \"memnoth-mcp serve\"\n\
        cwd: \"/work/project\"\n\
        env:\n\
        \x20 - \"MEMNOTH_API_KEY\"\n\
        \x20 - \"OTHER_REF\"\n";
    assert_eq!(
        render(&server()).expect("a full server must render"),
        expected
    );

    let receipt = run(&json!({
        "name": "memnoth",
        "command": "memnoth-mcp serve",
        "cwd": "/work/project",
        "env_refs": ["MEMNOTH_API_KEY", "OTHER_REF"],
    }))
    .expect("a full server must produce a receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["block"], json!(expected));
    assert_eq!(receipt["name"], json!("memnoth"));
    assert_eq!(receipt["cwd"], json!("/work/project"));
    assert_eq!(receipt["env_refs"], json!(["MEMNOTH_API_KEY", "OTHER_REF"]));
}

/// A literal secret value is refused, naming the key and never the value.
#[test]
fn literal_secret_refused_by_key() {
    let secret = "supersecretvalue";
    let mut server = server();
    server.env_refs = vec![format!("API_TOKEN={secret}")];

    let error = render(&server).expect_err("a literal value must be refused");
    assert!(error.contains("API_TOKEN"), "error names the key: {error}");
    assert!(!error.contains(secret), "error leaks the value: {error}");

    let error = run(&json!({
        "name": "memnoth",
        "command": "memnoth-mcp serve",
        "cwd": "/work/project",
        "env_refs": [format!("API_TOKEN={secret}")],
    }))
    .expect_err("a literal value must be refused");
    let message = error.to_string();
    assert!(
        message.contains("API_TOKEN"),
        "error names the key: {message}"
    );
    assert!(
        !message.contains(secret),
        "error leaks the value: {message}"
    );
}

/// An empty server name is refused.
#[test]
fn empty_name_refused() {
    let mut server = server();
    server.name = String::new();

    let error = render(&server).expect_err("an empty name must be refused");
    assert!(error.contains("name"), "error names the field: {error}");

    let error = run(&json!({
        "name": "",
        "command": "memnoth-mcp serve",
        "cwd": "/work/project",
        "env_refs": [],
    }))
    .expect_err("an empty name must be refused");
    assert!(
        error.to_string().contains("name"),
        "error names the field: {error}"
    );
}
