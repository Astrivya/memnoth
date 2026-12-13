//! F74 receipts: one recipe, per-host verified installs, rendered without
//! leaking an env value into a host config.
//!
//! The module is included by source path so these tests run before the verb is
//! wired into the dispatcher, and so the same file compiles inside the crate.

#[path = "../src/host_recipes.rs"]
mod host_recipes;

use host_recipes::{RECEIPT_SCHEMA, Recipe, RunArgs, render, run};
use serde_json::Value;

fn sample_recipe(host: &str) -> Recipe {
    Recipe::new(
        host,
        vec!["mn".to_string(), "mcp".to_string(), "serve".to_string()],
        vec![(
            "MEMNOTH_MCP_TOKEN".to_string(),
            "literal-secret-must-not-be-rendered".to_string(),
        )],
    )
}

#[test]
fn recipe_renders_host_native_config() {
    let args = RunArgs::from(sample_recipe("json-servers"));
    let receipt = run(&args).expect("render receipt");

    assert_eq!(receipt["schema"], Value::String(RECEIPT_SCHEMA.to_string()));
    assert_eq!(
        receipt["env_refs"][0],
        Value::String("MEMNOTH_MCP_TOKEN".to_string())
    );
    assert_eq!(receipt["verified"], Value::Bool(false));

    let config = receipt["config"].as_str().expect("config text");
    assert!(config.contains("\"mcpServers\""), "{config}");
    assert!(config.contains("\"memnoth\""), "{config}");
    assert!(config.contains("\"command\": \"mn\""), "{config}");
    assert!(config.contains("\"$MEMNOTH_MCP_TOKEN\""), "{config}");

    // The JSON shape is a real document, not a snippet with a token pasted in.
    let parsed: Value = serde_json::from_str(config).expect("valid JSON config");
    assert_eq!(
        parsed["mcpServers"]["memnoth"]["args"][0],
        Value::String("mcp".to_string())
    );
    assert_eq!(
        parsed["mcpServers"]["memnoth"]["env"]["MEMNOTH_MCP_TOKEN"],
        Value::String("$MEMNOTH_MCP_TOKEN".to_string())
    );

    // The other shape is a TOML table, not JSON wearing a different name.
    let toml_config = render(&sample_recipe("toml"));
    assert!(
        toml_config.contains("[mcp_servers.memnoth]"),
        "{toml_config}"
    );
    assert!(toml_config.contains("env = {"), "{toml_config}");
    assert!(
        toml_config.contains("\"$MEMNOTH_MCP_TOKEN\""),
        "{toml_config}"
    );
}

#[test]
fn render_never_emits_literal_env_values() {
    const SECRET: &str = "sk-literal-secret-9f7c2a4e";
    let mut recipe = sample_recipe("json-servers");
    recipe.env[0].1 = SECRET.to_string();
    // A value smuggled into argv is scrubbed too: the secret has no path to
    // either the config or the receipt.
    recipe.argv.push("--token".to_string());
    recipe.argv.push(SECRET.to_string());

    let config = render(&recipe);
    assert!(
        !config.contains(SECRET),
        "literal value reached JSON config: {config}"
    );
    assert!(config.contains("$MEMNOTH_MCP_TOKEN"), "{config}");

    let receipt = run(&RunArgs::from(recipe)).expect("render receipt");
    assert!(
        !receipt.to_string().contains(SECRET),
        "literal value reached receipt: {receipt}"
    );

    let toml_recipe = sample_recipe("toml");
    assert!(!render(&toml_recipe).contains("literal-secret-must-not-be-rendered"));
}

#[test]
fn host_identifier_is_exact() {
    const HOST: &str = "MiXeD-Host-01";
    let recipe = sample_recipe(HOST);
    let receipt = run(&RunArgs::from(recipe)).expect("render receipt");

    assert_eq!(receipt["host"], Value::String(HOST.to_string()));
    let config = receipt["config"].as_str().expect("config text");
    assert!(config.contains(HOST), "host spelling was changed: {config}");
    assert!(
        !config.contains("mixed-host-01"),
        "host was lowercased: {config}"
    );

    // Shape selection is case-insensitive, but the stored identifier is not
    // rewritten: the TOML host still carries its exact spelling.
    let toml_config = render(&sample_recipe("TOML"));
    assert!(
        toml_config.contains("[mcp_servers.memnoth]"),
        "{toml_config}"
    );
    assert!(
        toml_config.contains("\"TOML\""),
        "host spelling was changed: {toml_config}"
    );
}
