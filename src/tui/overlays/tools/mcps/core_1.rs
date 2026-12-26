impl Transport {
    fn label(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
        }
    }
}
impl Access {
    /// Spelled out for the detail block: the table no longer carries an
    /// abbreviation, so this is the only place the fact appears.
    fn detail_label(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::OAuth => "OAuth",
            Self::ApiKey => "API key",
            Self::Both => "OAuth or API key",
        }
    }
}
impl Install {
    /// The registration the host receives. This is the exact entry, not the
    /// vendor's interactive installer: no command is run on the person's
    /// machine, and no environment variable is guessed.
    fn entry(self) -> crate::mcp::clients::Entry {
        match self {
            Self::Http(url) => crate::mcp::clients::Entry::http(url, None),
            Self::Stdio { command, args } => crate::mcp::clients::Entry::stdio(
                command,
                args.iter().map(|arg| (*arg).to_string()).collect(),
                BTreeMap::new(),
            ),
        }
    }

    fn label(self) -> String {
        match self {
            Self::Http(url) => format!("http {url}"),
            Self::Stdio { command, args } => {
                let mut line = command.to_string();
                for arg in args {
                    line.push(' ');
                    line.push_str(arg);
                }
                format!("stdio {line}")
            }
        }
    }
}
/// Why this catalog entry must not be written yet, or `None` to proceed.
///
/// Env-dependent entries refuse honestly instead of writing a config that
/// cannot start: Grafana needs its URL and service-account token in the
/// host environment, and Sentry's endpoint must be scoped to an org and
/// project this screen does not know.
fn catalog_blocker(entry: &CatalogEntry) -> Option<String> {
    match entry.name {
        "Grafana" => {
            let missing: Vec<&str> = ["GRAFANA_URL", "GRAFANA_SERVICE_ACCOUNT_TOKEN"]
                .into_iter()
                .filter(|name| {
                    std::env::var(name).map_or(true, |value| value.trim().is_empty())
                })
                .collect();
            if missing.is_empty() {
                None
            } else {
                Some(format!(
                    "Grafana needs {} in the host environment before it can be registered; set {} and retry — Memnoth will not write an entry that cannot start",
                    missing.join(" and "),
                    missing.join(", ")
                ))
            }
        }
        "Sentry" => Some(
            "Sentry's endpoint must be scoped to your org and project (https://mcp.sentry.dev/mcp/{organization}/{project}); Memnoth will not register the unscoped URL — copy the setup URL and fill in your org and project"
                .to_string(),
        ),
        _ => None,
    }
}
impl Tab {
    const ALL: [Tab; 3] = [Tab::Hosts, Tab::Servers, Tab::Live];

    fn next(self, delta: isize) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        Self::ALL[(i + delta).rem_euclid(Self::ALL.len() as isize) as usize]
    }

    fn label(self) -> &'static str {
        match self {
            Self::Hosts => "Hosts",
            Self::Servers => "Servers",
            Self::Live => "Live",
        }
    }
}
impl ServerFilter {
    const ALL: [ServerFilter; 4] = [
        ServerFilter::All,
        ServerFilter::InHosts,
        ServerFilter::Agent,
        ServerFilter::Suggested,
    ];

    fn next(self, delta: isize) -> Self {
        let i = Self::ALL.iter().position(|t| *t == self).unwrap_or(0) as isize;
        Self::ALL[(i + delta).rem_euclid(Self::ALL.len() as isize) as usize]
    }

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::InHosts => "In hosts",
            Self::Agent => "Memnoth agent",
            Self::Suggested => "Suggested",
        }
    }
}
impl Outcome {
    fn done(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ok: true,
            lines: Vec::new(),
        }
    }

    fn warn(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ok: false,
            lines: Vec::new(),
        }
    }

    fn wrote(mut self, text: impl Into<String>) -> Self {
        self.lines.push((OutcomeMark::Wrote, text.into()));
        self
    }

    fn skipped(mut self, text: impl Into<String>) -> Self {
        self.lines.push((OutcomeMark::Skipped, text.into()));
        self
    }

    fn failed(mut self, text: impl Into<String>) -> Self {
        self.lines.push((OutcomeMark::Failed, text.into()));
        self
    }
}
impl TokenState {
    #[cfg(test)]
    fn is_present(&self) -> bool {
        matches!(self, Self::Ready { .. })
    }

    /// A state the `g` key (and its click twin) can act on.
    fn wants_token(&self) -> bool {
        matches!(self, Self::Missing | Self::Failed(_))
    }

    /// Fold the environment token read (`mcp::list` reports only whether
    /// `MEMNOTH_MCP_TOKEN` is set) into the state. A mint in flight, a mint
    /// already held, and a failure all survive a reload: re-reading host
    /// configs must not unmint a token or resurrect one that went away.
    /// Pure and field-free so `reload` can call it while its `ctx` borrow
    /// of `self.ctx` is still live.
    fn synced(self, present: bool, env_token: Option<String>, endpoint: &str) -> Self {
        if present {
            if matches!(self, Self::Missing) {
                return Self::Ready {
                    expires_hhmm: String::new(),
                    token: env_token.unwrap_or_default(),
                    endpoint: endpoint.to_string(),
                };
            }
        } else if matches!(&self, Self::Ready { expires_hhmm, .. } if expires_hhmm.is_empty()) {
            // An environment ready has no expiry; a minted one always
            // carries the `HH:MM` (or its `--:--` fallback), so this arm
            // only ever drops the environment copy.
            return Self::Missing;
        }
        self
    }
}
/// One host's connection state at the scope that was read: entry present and
/// its binary resolves (`connected`), entry present but the binary is gone
/// (`broken`), no entry (`absent`), or a config that could not be read
/// (`unreadable`). A local entry whose command or `--db` vault disappeared is
/// `broken` as well. Pure so the row wording is pinned without a filesystem.
fn connect_state_of(
    status: &crate::mcp::clients::ClientStatus,
    registration: Option<&Registration>,
) -> &'static str {
    if !status.ok || status.detail.starts_with("unreadable") {
        "unreadable"
    } else if status.detail.starts_with("disabled") {
        "disabled"
    } else if !status.registered {
        "absent"
    } else if registration.is_some_and(|reg| {
        reg.transport == ClientTransport::Stdio
            && (!reg.command_exists || reg.vault_exists == Some(false))
    }) {
        "broken"
    } else {
        "connected"
    }
}
/// The one-line verdict of a verify handshake, as the row and the detail
/// pane show it. The count and timing come from the handshake that ran —
/// never from catalog math — and a server version that is not this CLI's
/// version is named as skew instead of being spelled over.
fn verify_status_text(verify: &crate::mcp::HostVerify, cli_version: &str) -> String {
    if !verify.ok {
        let line = verify
            .detail
            .lines()
            .next()
            .unwrap_or("verify failed")
            .trim();
        return format!("✗ {line}");
    }
    let server = verify.server_version.as_deref();
    match server {
        Some(version) if version != cli_version => format!(
            "✓ {} tools · {}ms · version skew: server {} vs cli {}",
            verify.tool_count, verify.elapsed_ms, version, cli_version
        ),
        Some(version) => format!(
            "✓ {} tools · {}ms · server {}",
            verify.tool_count, verify.elapsed_ms, version
        ),
        None => format!(
            "✓ {} tools · {}ms · server —",
            verify.tool_count, verify.elapsed_ms
        ),
    }
}
