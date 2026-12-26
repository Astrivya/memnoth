//! Server configuration: how to start one, or where to POST to it.
//!
//! Deliberately the same shape the hosts already write (`command` + `args` + `env`, or `url`), so a
//! user can paste an entry from another client's config rather than learning a second dialect.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::transport::{HttpTransport, StdioTransport, Transport};

fn enabled_by_default() -> bool {
    true
}

/// One server to talk to.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ServerConfig {
    /// The name this session uses for the server. Required: an unnamed server cannot be reported
    /// on, and two unnamed servers cannot be told apart in a health line.
    pub name: String,
    /// Whether this session may use the server. Missing means on, so an entry pasted from another
    /// host keeps working without a field that host does not have.
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// For stdio: the executable.
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Extra environment for the child. Additive: the child keeps the parent's environment.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// For Streamable HTTP: the endpoint.
    #[serde(default)]
    pub url: Option<String>,
    /// Static headers for a Streamable HTTP server, from a pasted host entry.
    ///
    /// Values are sent verbatim. A bearer token does **not** belong here: use
    /// [`ServerConfig::token_env`] so the secret stays in the environment and
    /// never in a config file the prompt can read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    /// Name of the environment variable holding this server's bearer token.
    ///
    /// Resolved on every request, so a short-lived hosted token can be rotated
    /// without rewriting the config. When set, the transport sends
    /// `Authorization: Bearer <token>` and the same-origin CSRF proof header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
}

impl ServerConfig {
    /// Build the transport this entry describes.
    ///
    /// Exactly one of `command` / `url` must be set: both is ambiguous and neither is a typo, and
    /// guessing which one the user meant is how a session ends up talking to the wrong thing.
    /// Connect this server for an agent turn with a scrubbed environment for
    /// stdio children; HTTP servers keep their normal token-env auth.
    pub fn transport_scrubbed(&self) -> Result<Box<dyn Transport>> {
        match (&self.command, &self.url) {
            (Some(command), None) => Ok(Box::new(StdioTransport::spawn_scrubbed(
                command, &self.args, &self.env, None,
            )?)),
            _ => self.transport(),
        }
    }

    pub fn transport(&self) -> Result<Box<dyn Transport>> {
        match (&self.command, &self.url) {
            (Some(command), None) => Ok(Box::new(StdioTransport::spawn(
                command, &self.args, &self.env,
            )?)),
            (None, Some(url)) => Ok(Box::new(HttpTransport::new(
                url.clone(),
                self.headers.clone(),
                self.token_env.clone(),
            )?)),
            (Some(_), Some(_)) => bail!(
                "server `{}` sets both `command` and `url`; pick one",
                self.name
            ),
            (None, None) => bail!(
                "server `{}` sets neither `command` nor `url`; nothing to connect to",
                self.name
            ),
        }
    }
}

#[derive(Deserialize, Serialize)]
struct File {
    servers: Vec<ServerConfig>,
}

fn validate(path: &Path, servers: &[ServerConfig]) -> Result<()> {
    let mut seen: Vec<&str> = Vec::new();
    for server in servers {
        if server.name.trim().is_empty() {
            bail!("{} has a server with an empty name", path.display());
        }
        if seen
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(server.name.as_str()))
        {
            bail!(
                "{} names `{}` twice; two servers cannot share a name (case-insensitive)",
                path.display(),
                server.name
            );
        }
        seen.push(&server.name);
    }
    Ok(())
}

/// Read a config file. Secrets stay in the environment block, exactly as the host would pass them.
pub fn load_config(path: &Path) -> Result<Vec<ServerConfig>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let file: File = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a valid server list", path.display()))?;
    validate(path, &file.servers)?;
    Ok(file.servers)
}

/// Write a server list, creating its parent directory.
///
/// The temp-then-rename write is deliberate: a half-written list loses every server the person
/// configured, and this file is edited by a chat tool while a session is running.
pub fn save_config(path: &Path, servers: &[ServerConfig]) -> Result<()> {
    validate(path, servers)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&File {
        servers: servers.to_vec(),
    })
    .context("cannot serialize the server list")?;
    #[cfg(unix)]
    let mode = std::fs::metadata(path)
        .ok()
        .map(|meta| {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode()
        })
        .unwrap_or(0o600);
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, format!("{text}\n"))
        .with_context(|| format!("cannot write {}", temp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode));
    }
    std::fs::rename(&temp, path)
        .with_context(|| format!("cannot replace {} with the new server list", path.display()))
}

/// Flip one server's `enabled` flag, leaving every other byte of the list intact.
///
/// The name matches case-insensitively: hosts treat `Context7` and
/// `context7` as one server, and a toggle that misses on case would report
/// "no such server" for an entry plainly on the list.
pub fn set_enabled(path: &Path, name: &str, enabled: bool) -> Result<()> {
    let mut servers = load_config(path)?;
    let Some(server) = servers
        .iter_mut()
        .find(|server| server.name.eq_ignore_ascii_case(name))
    else {
        bail!("{} has no server named `{name}`", path.display());
    };
    server.enabled = enabled;
    save_config(path, &servers)
}

/// Remove one server from the list, case-insensitively. Returns whether an
/// entry was present and removed.
pub fn remove_server(path: &Path, name: &str) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let mut servers = load_config(path)?;
    let before = servers.len();
    servers.retain(|server| !server.name.eq_ignore_ascii_case(name));
    if servers.len() == before {
        return Ok(false);
    }
    save_config(path, &servers)?;
    Ok(true)
}

/// Where the default config lives, next to the rest of the user's memnoth state.
pub fn default_config_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from);
    match home {
        Some(home) => home.join(".memnoth").join("mcp_servers.json"),
        None => PathBuf::from(".memnoth").join("mcp_servers.json"),
    }
}
