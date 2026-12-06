//! The MCP servers this agent itself may use.
//!
//! Host configs (`/mcps` Catalog and Wired tabs) say which servers another
//! application starts. This module is the other direction: a server list the
//! agent reads at turn time, so a tool the person enabled in `/mcps` is a tool
//! the model can actually call.
//!
//! The file is `~/.memnoth/mcp_servers.json`, the same shape the hosts write
//! and the same path `memnoth-mcp-client` already documents. An entry with no
//! `enabled` field is on, which keeps a pasted host entry working.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use memnoth_mcp_client::ServerConfig;

use crate::context::AppContext;

/// Where the agent's server list lives.
pub fn path(ctx: &AppContext) -> PathBuf {
    ctx.home.join("mcp_servers.json")
}

/// Read the list, treating a missing file as "no servers".
///
/// A malformed file is an error rather than an empty list: silently dropping
/// every server the person configured is the one failure this file must not
/// have. The tool that reads it turns the error into a sentence the model can
/// report.
pub fn load(ctx: &AppContext) -> Result<Vec<ServerConfig>> {
    load_from(&path(ctx))
}

/// Read a list from an explicit path; the tests use temp files.
pub fn load_from(path: &Path) -> Result<Vec<ServerConfig>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    memnoth_mcp_client::load_config(path)
}

/// The servers the agent may connect to this turn.
pub fn enabled(ctx: &AppContext) -> Result<Vec<ServerConfig>> {
    Ok(load(ctx)?
        .into_iter()
        .filter(|server| server.enabled)
        .collect())
}

/// Every configured server, on or off.
pub fn all(ctx: &AppContext) -> Result<Vec<ServerConfig>> {
    load(ctx)
}

/// Add or replace one server, enabled.
///
/// Replacing by name is deliberate: a model that retries `mcp_add` after a
/// network failure should fix the entry, not create a second one with the same
/// name that the client would then refuse.
pub fn add(
    ctx: &AppContext,
    name: &str,
    command: Option<&str>,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    url: Option<&str>,
) -> Result<ServerConfig> {
    let name = name.trim();
    if name.is_empty() {
        bail!("mcp_add needs a server name");
    }
    let command = command
        .map(str::trim)
        .filter(|command| !command.is_empty())
        .map(str::to_string);
    let url = url
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string);
    if command.is_some() == url.is_some() {
        bail!("mcp_add needs exactly one of `command` (stdio) or `url` (HTTP)");
    }
    let server = ServerConfig {
        name: name.to_string(),
        enabled: true,
        command,
        args,
        env,
        url,
    };
    add_to(&path(ctx), server)
}

/// Add or replace a server in an explicit file.
pub fn add_to(path: &Path, server: ServerConfig) -> Result<ServerConfig> {
    let mut servers = load_from(path)?;
    if let Some(existing) = servers
        .iter_mut()
        .find(|existing| existing.name == server.name)
    {
        *existing = server.clone();
    } else {
        servers.push(server.clone());
    }
    memnoth_mcp_client::save_config(path, &servers)?;
    Ok(server)
}

/// Flip one server on or off in the agent's own list.
pub fn set_enabled(ctx: &AppContext, name: &str, enabled: bool) -> Result<PathBuf> {
    set_enabled_at(&path(ctx), name, enabled)?;
    Ok(path(ctx))
}

/// Flip one server in an explicit file.
pub fn set_enabled_at(path: &Path, name: &str, enabled: bool) -> Result<()> {
    if !path.exists() {
        bail!("no agent MCP list at {}", path.display());
    }
    memnoth_mcp_client::set_enabled(path, name, enabled)
        .with_context(|| format!("cannot switch `{name}` in {}", path.display()))
}

/// Where the tool names seen on each server are remembered.
///
/// The prompt has to name what a server offers without starting it: connecting
/// to every server on every turn would turn a prompt rebuild into a process
/// spawn. `mcp_list` writes this after a real `tools/list`, and the prompt reads
/// it, so the second turn knows the tools the first turn discovered.
pub fn tool_cache_path(ctx: &AppContext) -> PathBuf {
    ctx.home.join("mcp_tools.json")
}

/// The tool names last seen on each server, keyed by server name.
///
/// A missing or unreadable cache is an empty map: it only ever adds detail to
/// the prompt, so failing to read it must not fail a turn.
pub fn load_tool_cache(home: &Path) -> BTreeMap<String, Vec<String>> {
    std::fs::read_to_string(home.join("mcp_tools.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Record what `tools/list` returned for one server.
pub fn remember_tools(ctx: &AppContext, server: &str, tools: &[String]) -> Result<()> {
    remember_tools_in(&ctx.home, server, tools)
}

/// The same write against an explicit state directory, for the tests.
pub fn remember_tools_in(home: &Path, server: &str, tools: &[String]) -> Result<()> {
    let path = home.join("mcp_tools.json");
    let mut cache = load_tool_cache(home);
    if cache.get(server).map(Vec::as_slice) == Some(tools) {
        return Ok(());
    }
    cache.insert(server.to_string(), tools.to_vec());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&cache)?;
    std::fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))
}

/// One line for the model's prompt: what is on, what it offers, and how many
/// servers are off.
///
/// Only names, never env values: an env block can hold an API key, and a prompt
/// is the easiest place in the product to leak one by accident.
pub fn prompt_hint(ctx: &AppContext) -> String {
    prompt_hint_at(&ctx.home)
}

/// The same hint when only the state directory is known, which is what the
/// system prompt has.
pub fn prompt_hint_at(home: &Path) -> String {
    match load_from(&home.join("mcp_servers.json")) {
        Ok(servers) if servers.is_empty() => {
            "No MCP servers are enabled for this agent. If the person asks for one, add it with \
             `mcp_add` (stdio: `command` plus `args`; HTTP: `url`), then use `mcp_list` to see its \
             tools. Never say MCP is unavailable; you can add it."
                .to_string()
        }
        Ok(servers) => {
            let cache = load_tool_cache(home);
            let on: Vec<String> = servers
                .iter()
                .filter(|server| server.enabled)
                .map(|server| describe_server(server.name.as_str(), cache.get(&server.name)))
                .collect();
            let off = servers.len().saturating_sub(on.len());
            // The identity slot has a token cap, and a truncated identity would
            // drop the approval rule it ends with. Six servers is more than a
            // person enables by hand; the rest are one `mcp_list` away.
            const SHOWN: usize = 6;
            let hidden = on.len().saturating_sub(SHOWN);
            let shown = on.iter().take(SHOWN).cloned().collect::<Vec<_>>();
            let mut line = if on.is_empty() {
                "MCP servers configured but all disabled:".to_string()
            } else {
                format!("MCP servers connected to you: {}.", shown.join(", "))
            };
            if hidden > 0 {
                line.push_str(&format!(
                    " {hidden} more {} enabled; `mcp_list` names every one.",
                    if hidden == 1 {
                        "server is"
                    } else {
                        "servers are"
                    }
                ));
            }
            if off > 0 {
                line.push_str(&format!(
                    " {off} more {} disabled in /mcps.",
                    if off == 1 { "server is" } else { "servers are" }
                ));
            }
            line.push_str(
                " Their tools are not copied into this list; call `mcp_list` for every tool and \
                 the arguments it takes, and `mcp_call` to run one. `mcp_add` adds a new server \
                 from chat, and `mcp_call` on a disabled server is refused. Use these tools \
                 whenever the request needs them; a connected server is the right answer to a \
                 task its name suggests.",
            );
            line
        }
        Err(error) => format!(
            "The MCP server list could not be read ({error:#}). Report that plainly; do not claim a \
             server is connected."
        ),
    }
}

/// `name` plus the tools last seen on it, capped so one large server cannot
/// take over the prompt.
///
/// The cap is on names, not characters: six tool names tell a model whether the
/// server is worth a `mcp_list`, and the rest are one call away.
fn describe_server(name: &str, tools: Option<&Vec<String>>) -> String {
    let Some(tools) = tools.filter(|tools| !tools.is_empty()) else {
        return name.to_string();
    };
    const SHOWN: usize = 6;
    let listed = tools
        .iter()
        .take(SHOWN)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let rest = tools.len().saturating_sub(SHOWN);
    if rest == 0 {
        format!("{name} (tools: {listed})")
    } else {
        format!("{name} (tools: {listed}, +{rest} more)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config_at(dir: &Path) -> AppContext {
        // `AppContext::resolve` reads the process environment for home. Build
        // the struct directly instead so these tests never touch a real home.
        AppContext {
            root: dir.to_path_buf(),
            home: dir.join("state"),
            vault_path: dir.join("state").join("vault.db"),
            namespace: "default".into(),
            graph_path: dir.join(".memnoth").join("graph.db"),
            sessions_dir: dir.join("state").join("sessions"),
            config_path: dir.join("state").join("config.toml"),
            config: Default::default(),
            json: false,
            quiet: false,
            progress_tx: None,
            exe_path: PathBuf::from("memnoth"),
        }
    }

    #[test]
    fn a_missing_list_is_empty_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        assert!(all(&ctx).unwrap().is_empty());
        assert!(prompt_hint(&ctx).contains("mcp_add"));
    }

    #[test]
    fn a_server_added_from_chat_is_enabled_and_replaces_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        let server = add(
            &ctx,
            "context7",
            Some("npx"),
            vec!["-y".into(), "@upstash/context7-mcp".into()],
            BTreeMap::new(),
            None,
        )
        .unwrap();
        assert!(server.enabled);
        assert_eq!(enabled(&ctx).unwrap().len(), 1);

        let replaced = add(
            &ctx,
            "context7",
            None,
            Vec::new(),
            BTreeMap::new(),
            Some("https://mcp.context7.com/mcp"),
        )
        .unwrap();
        assert_eq!(
            replaced.url.as_deref(),
            Some("https://mcp.context7.com/mcp")
        );
        assert_eq!(all(&ctx).unwrap().len(), 1);
        assert!(prompt_hint(&ctx).contains("context7"));
    }

    #[test]
    fn a_toggle_is_visible_to_the_next_turn() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        add(
            &ctx,
            "local",
            Some("memnoth"),
            vec!["mcp".into(), "serve".into()],
            BTreeMap::new(),
            None,
        )
        .unwrap();
        set_enabled(&ctx, "local", false).unwrap();
        assert!(enabled(&ctx).unwrap().is_empty());
        assert!(prompt_hint(&ctx).contains("all disabled"));
        set_enabled(&ctx, "local", true).unwrap();
        assert_eq!(enabled(&ctx).unwrap().len(), 1);
    }

    #[test]
    fn the_prompt_names_the_tools_last_seen_on_a_server() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        add(
            &ctx,
            "github",
            None,
            Vec::new(),
            BTreeMap::new(),
            Some("https://mcp.github.test/mcp"),
        )
        .unwrap();
        assert!(!prompt_hint(&ctx).contains("tools:"));
        remember_tools(
            &ctx,
            "github",
            &[
                "create_issue".to_string(),
                "get_file".to_string(),
                "search".to_string(),
            ],
        )
        .unwrap();
        let hint = prompt_hint(&ctx);
        assert!(
            hint.contains("github (tools: create_issue, get_file, search)"),
            "{hint}"
        );
        // A long list is capped with a count rather than truncated silently.
        let many: Vec<String> = (0..9).map(|i| format!("t{i}")).collect();
        remember_tools(&ctx, "github", &many).unwrap();
        let hint = prompt_hint(&ctx);
        assert!(hint.contains("+3 more"), "{hint}");
    }

    #[test]
    fn a_corrupt_tool_cache_is_ignored_instead_of_failing_the_prompt() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        add(
            &ctx,
            "github",
            Some("npx"),
            vec!["-y".into(), "server-github".into()],
            BTreeMap::new(),
            None,
        )
        .unwrap();
        std::fs::write(ctx.home.join("mcp_tools.json"), "{ not json").unwrap();
        assert!(prompt_hint(&ctx).contains("github"));
    }

    #[test]
    fn a_disabled_server_is_not_described_as_connected() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        add(
            &ctx,
            "context7",
            Some("npx"),
            Vec::new(),
            BTreeMap::new(),
            None,
        )
        .unwrap();
        remember_tools(&ctx, "context7", &["resolve".to_string()]).unwrap();
        set_enabled(&ctx, "context7", false).unwrap();
        let hint = prompt_hint(&ctx);
        assert!(hint.contains("all disabled"), "{hint}");
        assert!(!hint.contains("connected to you: context7"), "{hint}");
    }

    #[test]
    fn both_or_neither_transport_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        assert!(
            add(
                &ctx,
                "x",
                Some("a"),
                Vec::new(),
                BTreeMap::new(),
                Some("https://x")
            )
            .is_err()
        );
        assert!(add(&ctx, "x", None, Vec::new(), BTreeMap::new(), None).is_err());
    }
}
