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

/// One stable line describing the agent's MCP state for callers that want a
/// compact, machine-readable summary rather than the prompt hint.
///
/// Pure and side-effect free: the caller supplies the enabled flag and server
/// count, so rendering never touches a file or the process environment. The
/// boolean is the lowercase `Display` form (`true` / `false`).
pub fn render_agent_mcp_state(enabled: bool, servers: usize) -> String {
    format!("agent_mcp enabled={enabled} servers={servers}")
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
    add_with_auth(ctx, name, command, args, env, url, McpAuth::default())
}

/// HTTP authentication attached to one server entry.
///
/// `token_env` names an environment variable holding a bearer token; the token
/// itself is never written here. `headers` is for static headers a host config
/// already supplied. Both travel with the server entry so the transport can
/// send `Authorization` plus the CSRF proof on every request.
#[derive(Debug, Default)]
pub struct McpAuth {
    pub headers: BTreeMap<String, String>,
    pub token_env: Option<String>,
}

/// Add or replace one server with HTTP auth metadata.
pub fn add_with_auth(
    ctx: &AppContext,
    name: &str,
    command: Option<&str>,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    url: Option<&str>,
    auth: McpAuth,
) -> Result<ServerConfig> {
    let McpAuth { headers, token_env } = auth;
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
    // A URL from chat is untrusted input. Check it before any config write so
    // a model suggestion cannot register an internal service or a metadata
    // endpoint for later calls. `validate_configured_url` refuses private and
    // reserved literals; loopback is refused separately because a server name
    // suggested in chat must not become a port scan against this machine.
    if let Some(url) = url.as_deref() {
        let parsed = crate::net_guard::validate_configured_url(url)
            .map_err(|error| anyhow::anyhow!("refusing an unsafe MCP URL: {error}"))?;
        refuse_private_dns_resolution(&parsed)
            .map_err(|error| anyhow::anyhow!("refusing an unsafe MCP URL: {error}"))?;
        if parsed.host_str().is_some_and(|host| {
            let host = host.trim_start_matches('[').trim_end_matches(']');
            let loopback = host.eq_ignore_ascii_case("localhost")
                || host.eq_ignore_ascii_case("localhost.localdomain")
                || host.ends_with(".localhost");
            loopback
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }) {
            bail!("refusing an unsafe MCP URL: loopback endpoints cannot be added from chat");
        }
    }
    let server = ServerConfig {
        name: name.to_string(),
        enabled: true,
        command,
        args,
        env,
        url,
        headers,
        token_env,
    };
    add_to(&path(ctx), server)
}

/// Resolve the URL's host at add time and refuse when any answer is a
/// private, loopback or reserved address.
///
/// A public hostname that resolves into a private range is the DNS-rebinding
/// shape literal validation cannot see. Resolution *failure* is not a
/// refusal: the server may simply be unreachable from this add (offline, or
/// a name only the eventual caller can resolve), and the literal checks
/// above have already refused every private spelling. What resolves to a
/// forbidden address here is refused before any config write.
fn refuse_private_dns_resolution(url: &reqwest::Url) -> Result<()> {
    use std::net::ToSocketAddrs;
    let Some(host) = url.host_str() else {
        return Ok(());
    };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.parse::<std::net::IpAddr>().is_ok() {
        return Ok(()); // literal already validated above
    }
    let port = url.port_or_known_default().unwrap_or(443);
    let Ok(addresses) = (host, port).to_socket_addrs() else {
        return Ok(());
    };
    let ips: Vec<std::net::IpAddr> = addresses.map(|address| address.ip()).collect();
    if ips.iter().any(|ip| ip_is_forbidden(*ip)) {
        bail!("{host} resolves to a private, loopback or reserved address");
    }
    Ok(())
}

fn ip_is_forbidden(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_multicast()
                || ip.is_documentation()
        }
        std::net::IpAddr::V6(ip) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
        }
    }
}

/// Add or replace a server in an explicit file.
pub fn add_to(path: &Path, server: ServerConfig) -> Result<ServerConfig> {
    let mut servers = load_from(path)?;
    if let Some(existing) = servers
        .iter_mut()
        .find(|existing| existing.name.eq_ignore_ascii_case(server.name.as_str()))
    {
        *existing = server.clone();
    } else {
        servers.push(server.clone());
    }
    memnoth_mcp_client::save_config(path, &servers)?;
    // A replacement changes the tool surface. Forget what the old entry
    // advertised so the next `mcp_list` discovers the new server's tools
    // instead of describing it from a stale cache.
    if let Some(home) = path.parent() {
        let _ = forget_tools_in(home, &server.name);
    }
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

/// Remove one server from the agent's own list, case-insensitively.
pub fn remove(ctx: &AppContext, name: &str) -> Result<PathBuf> {
    remove_at(&path(ctx), name)?;
    Ok(path(ctx))
}

/// Remove one server from an explicit agent list file, and forget its cached
/// tools. Returns whether an entry was present.
pub fn remove_at(path: &Path, name: &str) -> Result<bool> {
    if !memnoth_mcp_client::remove_server(path, name)? {
        return Ok(false);
    }
    if let Some(home) = path.parent() {
        let _ = forget_tools_in(home, name);
    }
    Ok(true)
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

/// Drop one server from the tool cache. `mcp_add` replaces an entry by name,
/// so the tools remembered for the old endpoint must not survive the write.
pub fn forget_tools_in(home: &Path, server: &str) -> Result<()> {
    let path = home.join("mcp_tools.json");
    if !path.exists() {
        return Ok(());
    }
    let mut cache = load_tool_cache(home);
    let before = cache.len();
    cache.retain(|key, _| !key.eq_ignore_ascii_case(server));
    if cache.len() == before {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&cache)?;
    std::fs::write(&path, text).with_context(|| format!("cannot write {}", path.display()))
}

/// Append one agent-side row to the shared MCP call ledger.
///
/// Only the server, tool and outcome are written — never arguments or results,
/// which belong to the caller's content. The caller is always `memnoth`: the
/// agent is a first-class MCP client, and the ledger's "which client called?"
/// question must include its own calls rather than showing them as `unknown`.
pub fn record_call(ctx: &AppContext, server: &str, tool: &str, ok: bool) {
    record_call_with_ms(ctx, server, tool, ok, 0);
}

/// Record one agent-routed third-party MCP call with its measured latency.
pub fn record_call_with_ms(ctx: &AppContext, server: &str, tool: &str, ok: bool, ms: u64) {
    let path = ctx.home.join("mcp-activity.jsonl");
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let line = serde_json::json!({
        "schema": 2,
        "call_id": format!("agent-{}-{}-{}", std::process::id(), at_ms, HOME_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)),
        "client": "memnoth",
        "client_version": env!("CARGO_PKG_VERSION"),
        "workspace": crate::stats::workspace_key(&ctx.root),
        "at_ms": at_ms,
        "server": server,
        "tool": format!("{server}.{tool}"),
        "ok": ok,
        "ms": ms,
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        use std::io::Write;
        let _ = writeln!(file, "{line}");
    }
}

static HOME_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Hard cap on the MCP prompt hint, in characters.
///
/// The per-server/server-count caps in [`prompt_hint_at`] bound how many
/// names are listed, not how long those names are: a cached tool list with
/// long names could otherwise blow the identity prompt slot the hint sits
/// in. The cap is applied once, at the end of hint generation, so every
/// branch of [`prompt_hint_at`] is bounded the same way.
const PROMPT_HINT_MAX_CHARS: usize = 900;

/// Appended when [`cap_prompt_hint`] truncates, so the model knows the rest
/// is one `mcp_list` call away rather than missing.
const PROMPT_HINT_TRUNCATION_MARKER: &str = "… (more available via mcp_list)";

/// Bound `hint` to [`PROMPT_HINT_MAX_CHARS`] characters, replacing the tail
/// with [`PROMPT_HINT_TRUNCATION_MARKER`] when it has to cut.
fn cap_prompt_hint(hint: String) -> String {
    if hint.chars().count() <= PROMPT_HINT_MAX_CHARS {
        return hint;
    }
    let marker_len = PROMPT_HINT_TRUNCATION_MARKER.chars().count();
    let keep = PROMPT_HINT_MAX_CHARS
        .saturating_sub(marker_len)
        .saturating_sub(1);
    let kept: String = hint.chars().take(keep).collect();
    format!("{} {}", kept.trim_end(), PROMPT_HINT_TRUNCATION_MARKER)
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
    cap_prompt_hint(match load_from(&home.join("mcp_servers.json")) {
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
    })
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

    #[test]
    fn render_agent_mcp_state_is_one_exact_line() {
        assert_eq!(
            render_agent_mcp_state(true, 0),
            "agent_mcp enabled=true servers=0"
        );
        assert_eq!(
            render_agent_mcp_state(false, 0),
            "agent_mcp enabled=false servers=0"
        );
        assert_eq!(
            render_agent_mcp_state(true, 3),
            "agent_mcp enabled=true servers=3"
        );
        assert_eq!(
            render_agent_mcp_state(false, 42),
            "agent_mcp enabled=false servers=42"
        );
        // Lowercase bool, single line, no trailing whitespace or newline.
        for rendered in [
            render_agent_mcp_state(true, 0),
            render_agent_mcp_state(false, 1),
        ] {
            assert!(!rendered.contains('\n'));
            assert_eq!(rendered.trim_end(), rendered);
            assert!(
                rendered.to_lowercase().contains("enabled=true")
                    || rendered.to_lowercase().contains("enabled=false")
            );
        }
    }

    fn config_at(dir: &Path) -> AppContext {
        // `AppContext::resolve` reads the process environment for home. Build
        // the struct directly instead so these tests never touch a real home.
        AppContext {
            root: dir.to_path_buf(),
            previous_root: None,
            added_roots: Vec::new(),
            trust_folder: false,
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
    fn a_large_cached_tool_list_cannot_blow_the_prompt_hint_cap() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        // Six servers (the per-hint server cap) each advertising six long
        // tool names: without a character cap this alone is several
        // thousand characters in the identity prompt slot.
        for server in 0..6 {
            let name = format!("server-{server}");
            add(&ctx, &name, Some("npx"), Vec::new(), BTreeMap::new(), None).unwrap();
        }
        for server in 0..6 {
            let name = format!("server-{server}");
            let tools: Vec<String> = (0..6)
                .map(|tool| format!("tool-{server}-{tool}-{}", "x".repeat(120)))
                .collect();
            remember_tools(&ctx, &name, &tools).unwrap();
        }
        let hint = prompt_hint(&ctx);
        assert!(
            hint.chars().count() <= PROMPT_HINT_MAX_CHARS,
            "hint is {} chars: {hint}",
            hint.chars().count()
        );
        assert!(hint.ends_with(PROMPT_HINT_TRUNCATION_MARKER), "{hint}");
        assert!(hint.contains("more available via mcp_list"), "{hint}");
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
    fn private_metadata_and_loopback_urls_are_refused_before_a_config_write() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        for refused in [
            "https://169.254.169.254/latest/meta-data",
            "https://10.0.0.1/mcp",
            "https://192.168.1.10/mcp",
            "http://api.example.com/mcp",
            "http://127.0.0.1:8788/mcp",
            "http://localhost:8788/mcp",
            "https://service.localhost/mcp",
        ] {
            let error = add(
                &ctx,
                "unsafe",
                None,
                Vec::new(),
                BTreeMap::new(),
                Some(refused),
            )
            .unwrap_err()
            .to_string();
            assert!(error.contains("unsafe MCP URL"), "{refused}: {error}");
        }
        assert!(all(&ctx).unwrap().is_empty(), "no config may be written");
    }

    #[test]
    fn an_http_entry_keeps_only_the_token_env_name_not_the_token() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        let mut headers = BTreeMap::new();
        headers.insert("X-Tenant".to_string(), "acme".to_string());
        add_with_auth(
            &ctx,
            "hosted",
            None,
            Vec::new(),
            BTreeMap::new(),
            Some("https://mcp.example.com/mcp"),
            McpAuth {
                headers,
                token_env: Some("MEMNOTH_MCP_TOKEN".to_string()),
            },
        )
        .unwrap();
        let saved = std::fs::read_to_string(path(&ctx)).unwrap();
        assert!(saved.contains("MEMNOTH_MCP_TOKEN"));
        assert!(saved.contains("X-Tenant"));
        assert!(!saved.contains("Bearer"));
        assert!(!prompt_hint(&ctx).contains("MEMNOTH_MCP_TOKEN"));
    }

    #[test]
    fn replacing_a_server_forgets_its_advertised_tools() {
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
        remember_tools(&ctx, "context7", &["old_tool".to_string()]).unwrap();
        add(
            &ctx,
            "context7",
            None,
            Vec::new(),
            BTreeMap::new(),
            Some("https://mcp.context7.com/mcp"),
        )
        .unwrap();
        assert!(!prompt_hint(&ctx).contains("old_tool"));
    }

    #[test]
    fn an_agent_call_is_a_thin_memnoth_row_with_no_arguments_or_results() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        record_call(&ctx, "github", "create_issue", true);
        let text = std::fs::read_to_string(ctx.home.join("mcp-activity.jsonl")).unwrap();
        let row: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(row["client"], "memnoth");
        assert_eq!(row["tool"], "github.create_issue");
        assert_eq!(row["ok"], true);
        assert!(row.get("arguments").is_none());
        assert!(row.get("result").is_none());
    }

    #[test]
    fn server_identity_is_case_insensitive_for_add_toggle_and_remove() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = config_at(dir.path());
        add(
            &ctx,
            "Context7",
            Some("npx"),
            vec!["-y".into()],
            BTreeMap::new(),
            None,
        )
        .unwrap();
        add(
            &ctx,
            "context7",
            Some("npx"),
            vec!["-y".into(), "server".into()],
            BTreeMap::new(),
            None,
        )
        .unwrap();
        assert_eq!(all(&ctx).unwrap().len(), 1, "one server, not two spellings");
        set_enabled(&ctx, "CONTEXT7", false).unwrap();
        assert!(enabled(&ctx).unwrap().is_empty());
        assert!(remove(&ctx, "cOnTeXt7").unwrap().exists());
        assert!(all(&ctx).unwrap().is_empty());
    }

    #[test]
    fn private_and_reserved_addresses_are_forbidden_dns_answers() {
        use std::net::IpAddr;
        for forbidden in [
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "0.0.0.0",
            "224.0.0.1",
            "198.51.100.1",
            "::1",
            "fc00::1",
            "fe80::1",
        ] {
            assert!(
                ip_is_forbidden(forbidden.parse::<IpAddr>().unwrap()),
                "{forbidden}"
            );
        }
        for allowed in [
            "93.184.216.34",
            "8.8.8.8",
            "2606:2800:220:1:248:1893:25c8:1946",
        ] {
            assert!(
                !ip_is_forbidden(allowed.parse::<IpAddr>().unwrap()),
                "{allowed}"
            );
        }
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
