//! MC-05 receipts: a project entry keeps the workspace placeholder
//! verbatim with the vault path under it, a global entry anchors the
//! vault at the home placeholder, and a project entry shadows a global
//! one only when both exist.
//!
//! The module is included by source path so these tests run before the
//! verb is wired into the dispatcher, and so the same file compiles
//! inside the crate.

#[path = "../src/project_template.rs"]
mod project_template;

use project_template::{
    GLOBAL_VAULT_PATH, HOME_PLACEHOLDER, PROJECT_VAULT_PATH, SCHEMA, WORKSPACE_ENV_VAR,
    WORKSPACE_PLACEHOLDER, run, shadows, template,
};
use serde_json::{Value, json};

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| part.to_string()).collect()
}

#[test]
fn project_template_exact() {
    let text = template("project", "memnoth", &argv(&["memnoth", "mcp", "serve"]))
        .expect("project template");
    assert_eq!(
        text,
        r#"{"mcpServers":{"memnoth":{"args":["mcp","serve","--db","${workspaceFolder}/.memnoth/vault.db"],"command":"memnoth","env":{"MEMNOTH_MCP_WORKSPACE":"${workspaceFolder}"},"type":"stdio"}}}"#
    );
    let parsed: Value = serde_json::from_str(&text).expect("template parses");
    assert_eq!(
        parsed,
        json!({
            "mcpServers": {
                "memnoth": {
                    "type": "stdio",
                    "command": "memnoth",
                    "args": ["mcp", "serve", "--db", PROJECT_VAULT_PATH],
                    "env": { WORKSPACE_ENV_VAR: WORKSPACE_PLACEHOLDER },
                }
            }
        })
    );
    assert!(
        text.contains(WORKSPACE_PLACEHOLDER),
        "workspace placeholder preserved verbatim: {text}"
    );

    let receipt = run(&json!({
        "action": "template",
        "scope": "project",
        "server": "memnoth",
        "argv": ["memnoth", "mcp", "serve"],
    }))
    .expect("project template receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("template"));
    assert_eq!(receipt["scope"], json!("project"));
    assert_eq!(receipt["server"], json!("memnoth"));
    assert_eq!(receipt["type"], json!("stdio"));
    assert_eq!(receipt["command"], json!("memnoth"));
    assert_eq!(
        receipt["args"],
        json!(["mcp", "serve", "--db", PROJECT_VAULT_PATH])
    );
    assert_eq!(receipt["vault_path"], json!(PROJECT_VAULT_PATH));
    assert_eq!(receipt["root_placeholder"], json!(WORKSPACE_PLACEHOLDER));
    assert_eq!(receipt["config"], parsed);
    assert_eq!(receipt["text"], json!(text));

    // An unknown scope is refused by name, never a guessed fallback.
    let error = template("workspace", "memnoth", &argv(&["memnoth", "mcp", "serve"]))
        .expect_err("unknown scope must be refused");
    assert!(
        error.contains("workspace"),
        "error must name the scope as supplied: {error}"
    );
}

#[test]
fn global_template_exact() {
    let text = template("global", "memnoth", &argv(&["memnoth", "mcp", "serve"]))
        .expect("global template");
    assert_eq!(
        text,
        r#"{"mcpServers":{"memnoth":{"args":["mcp","serve","--db","${userHome}/.memnoth/vault.db"],"command":"memnoth","env":{},"type":"stdio"}}}"#
    );
    let parsed: Value = serde_json::from_str(&text).expect("template parses");
    assert_eq!(
        parsed,
        json!({
            "mcpServers": {
                "memnoth": {
                    "type": "stdio",
                    "command": "memnoth",
                    "args": ["mcp", "serve", "--db", GLOBAL_VAULT_PATH],
                    "env": {},
                }
            }
        })
    );
    assert!(
        text.contains(HOME_PLACEHOLDER) && !text.contains(WORKSPACE_PLACEHOLDER),
        "global vault anchors at the home placeholder only: {text}"
    );

    let receipt = run(&json!({
        "action": "template",
        "scope": "global",
        "server": "memnoth",
        "argv": ["memnoth", "mcp", "serve"],
    }))
    .expect("global template receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["scope"], json!("global"));
    assert_eq!(receipt["type"], json!("stdio"));
    assert_eq!(receipt["vault_path"], json!(GLOBAL_VAULT_PATH));
    assert_eq!(receipt["root_placeholder"], json!(HOME_PLACEHOLDER));
    assert_eq!(receipt["config"], parsed);
    assert_eq!(receipt["text"], json!(text));

    let error = run(&json!({
        "action": "template",
        "scope": "local",
        "server": "memnoth",
        "argv": ["memnoth", "mcp", "serve"],
    }))
    .expect_err("unknown scope must be refused through run");
    assert!(
        error.to_string().contains("local"),
        "error must name the scope as supplied: {error}"
    );
}

#[test]
fn shadow_true_false() {
    assert!(shadows(true, true), "both present: project shadows global");
    assert!(!shadows(true, false), "no global entry to shadow");
    assert!(!shadows(false, true), "no project entry to shadow with");
    assert!(!shadows(false, false));

    let receipt = run(&json!({ "action": "shadow", "project": true, "global": true }))
        .expect("shadow receipt");
    assert_eq!(receipt["schema"], json!(SCHEMA));
    assert_eq!(receipt["action"], json!("shadow"));
    assert_eq!(receipt["shadows"], json!(true));
    assert_eq!(receipt["effective_scope"], json!("project"));

    let receipt = run(&json!({ "action": "shadow", "project": false, "global": true }))
        .expect("shadow receipt");
    assert_eq!(receipt["shadows"], json!(false));
    assert_eq!(receipt["effective_scope"], json!("global"));

    // A lone project entry is still the effective scope; it shadows
    // nothing because there is no global entry.
    let receipt = run(&json!({ "project": true, "global": false })).expect("shadow receipt");
    assert_eq!(receipt["shadows"], json!(false));
    assert_eq!(receipt["effective_scope"], json!("project"));
}
