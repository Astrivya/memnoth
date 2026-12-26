impl McpsOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    /// The screen preset to the Live traffic tab, for `/live`. `/mcps` opens
    /// on Hosts so connecting a coding agent is the first thing in view.
    pub fn with_live() -> Self {
        Self {
            tab: Tab::Live,
            ..Self::default()
        }
    }

    fn rows_for(&self, tab: Tab) -> Vec<String> {
        let q = self.query.trim().to_ascii_lowercase();
        let hit = |fields: &[&str]| {
            q.is_empty() || fields.iter().any(|f| f.to_ascii_lowercase().contains(&q))
        };
        match tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    // The target picker replaces the server list while open.
                    return ClientKind::ALL
                        .iter()
                        .filter(|kind| self.host_detected(kind.name()) != Some(false))
                        .map(|kind| kind.name().to_string())
                        .collect();
                }
                let local_names: Vec<String> =
                    self.locals().keys().map(|s| s.to_string()).collect();
                let agent_names: Vec<String> = self
                    .agent_servers
                    .iter()
                    .map(|server| server.name.clone())
                    .collect();
                let local_hit = |name: &str| {
                    self.local_hosts(name).is_some_and(|rows| {
                        hit(&[name])
                            || rows.iter().any(|row| {
                                row.host.to_ascii_lowercase().contains(&q)
                                    || (row.enabled == Some(false) && "off disabled".contains(&q))
                            })
                    })
                };
                let agent_hit = |name: &str| {
                    self.agent_server(name).is_some_and(|server| {
                        hit(&[
                            server.name.as_str(),
                            if server.url.is_some() {
                                "http"
                            } else {
                                "stdio"
                            },
                            server.command.as_deref().unwrap_or(""),
                            server.url.as_deref().unwrap_or(""),
                            if server.enabled {
                                "on enabled"
                            } else {
                                "off disabled"
                            },
                        ])
                    })
                };
                let suggested: Vec<String> = CATALOG
                    .iter()
                    .filter(|entry| {
                        !local_names
                            .iter()
                            .chain(agent_names.iter())
                            .any(|name| name.eq_ignore_ascii_case(entry.name))
                            && (hit(&[entry.name, entry.category, entry.summary])
                                || catalog_keywords(entry.name)
                                    .iter()
                                    .any(|keyword| keyword.contains(&q)))
                    })
                    .map(|entry| entry.name.to_string())
                    .collect();
                let mut rows = Vec::new();
                match self.server_filter {
                    ServerFilter::All => {
                        rows.extend(local_names.iter().filter(|name| local_hit(name)).cloned());
                        for name in &agent_names {
                            if !rows.iter().any(|row| row.eq_ignore_ascii_case(name))
                                && agent_hit(name)
                            {
                                rows.push(name.clone());
                            }
                        }
                        rows.extend(suggested);
                    }
                    ServerFilter::InHosts => {
                        rows.extend(local_names.into_iter().filter(|name| local_hit(name)));
                    }
                    ServerFilter::Agent => {
                        rows.extend(agent_names.into_iter().filter(|name| agent_hit(name)));
                    }
                    ServerFilter::Suggested => rows.extend(suggested),
                }
                rows
            }
            // Every supported host gets a row, detected or not: an
            // undetected host stays visible (greyed) with its paste-in
            // snippet in the detail pane, because "install the host first"
            // is exactly when a person needs the exact config to write.
            Tab::Hosts => ClientKind::ALL
                .iter()
                .filter(|kind| {
                    let name = kind.name();
                    // A host row is searchable by every word it shows, so
                    // "broken" and "project" find rows the same way they
                    // do on the Wired tab.
                    hit(&[
                        name,
                        self.host_state(name),
                        self.host_connect_state(name),
                        self.host_scope_label(name),
                        self.host_path(name).unwrap_or(""),
                    ])
                })
                .map(|kind| kind.name().to_string())
                .collect(),
            // One string per shown event, so row counts, mouse mapping, and
            // the tab badge all read the filtered view the Live tab draws.
            // The events themselves live in `live`; these labels are only
            // the index the shared selection machinery walks.
            Tab::Live => self
                .live
                .filtered()
                .iter()
                .map(|event| format!("{} {}", live::client_label(event), event.tool))
                .collect(),
        }
    }

    fn rows(&self) -> Vec<String> {
        self.rows_for(self.tab)
    }

    /// Keep the row the person acted on selected across a reload.
    ///
    /// A server that becomes local moves to the top of the Catalog, and an
    /// index would land on whatever slid into that slot — so the second press
    /// of `space` would switch a row the person never chose.
    fn reselect(&mut self, name: &str) {
        if let Some(index) = self
            .rows()
            .iter()
            .position(|row| row.eq_ignore_ascii_case(name))
        {
            self.selected = index;
        }
    }

    /// Drop whatever the last key press reported.
    fn clear_note(&mut self) {
        self.note = None;
        self.outcome = None;
        self.receipt_status = None;
    }

    /// The list as drawn. On the Servers tab the All filter separates host
    /// configs from Memnoth's own agent list and suggestions; a focused filter
    /// or the install picker is one flat list.
    fn list_entries(&self) -> Vec<ListEntry> {
        let rows = self.rows();
        if self.tab != Tab::Servers
            || self.install_name.is_some()
            || self.server_filter != ServerFilter::All
        {
            return (0..rows.len()).map(ListEntry::Row).collect();
        }
        let mut entries = Vec::with_capacity(rows.len() + 3);
        let mut index = 0;
        while index < rows.len() {
            let source = self.server_source(&rows[index]);
            let start = index;
            while index < rows.len() && self.server_source(&rows[index]) == source {
                index += 1;
            }
            entries.push(ListEntry::Group {
                label: source.to_string(),
                count: index - start,
            });
            entries.extend((start..index).map(ListEntry::Row));
        }
        entries
    }

    fn server_source(&self, name: &str) -> &'static str {
        if self.local_hosts(name).is_some() {
            "in host configs"
        } else if self.agent_server(name).is_some() {
            "memnoth agent"
        } else {
            "suggested"
        }
    }

    /// Re-read host configs and detection. Returns whether the read succeeded;
    /// the error note is set here so every caller reports the same sentence.
    fn reload(&mut self) -> bool {
        self.clear_note();
        let Some(ctx) = &self.ctx else {
            self.hosts.clear();
            self.detected = None;
            return false;
        };
        match crate::mcp::list(ctx) {
            Ok(report) => {
                self.host_refresh_fingerprint = host_state_fingerprint(&report).ok();
                self.endpoint = report.url.clone();
                let env_token = ctx.mcp_token();
                let endpoint = self.endpoint.clone();
                self.token_state = std::mem::take(&mut self.token_state).synced(
                    report.token_present,
                    env_token,
                    &endpoint,
                );
                self.registrations = report.registrations;
                let registrations = self.registrations.clone();
                self.hosts = report
                    .clients
                    .into_iter()
                    .map(|row| {
                        // The transport is read from the typed registration,
                        // not from the prose in `detail`: a reworded sentence
                        // used to relabel every local server as `http`.
                        let transport =
                            registrations
                                .get(&row.client)
                                .map(|entry| match entry.transport {
                                    ClientTransport::Stdio => "stdio",
                                    ClientTransport::Http => "http",
                                });
                        let scope = if row.path.is_empty() {
                            None
                        } else if std::path::Path::new(&row.path).starts_with(&ctx.root) {
                            Some("project")
                        } else {
                            Some("user")
                        };
                        let enabled = registrations
                            .get(&row.client)
                            .and_then(|entry| entry.enabled)
                            .or_else(|| {
                                (row.detail.starts_with("disabled") && !row.registered)
                                    .then_some(false)
                            });
                        HostRow {
                            client: row.client,
                            registered: row.registered,
                            ok: row.ok,
                            detail: row.detail,
                            path: row.path,
                            transport,
                            scope,
                            enabled,
                        }
                    })
                    .collect();
            }
            Err(error) => {
                self.host_refresh_fingerprint = None;
                self.note = Some(format!("could not read host configs: {error:#}"));
                self.hosts.clear();
                self.registrations.clear();
                self.endpoint = ctx.mcp_url();
                let env_token = ctx.mcp_token();
                let present = env_token.is_some();
                let endpoint = self.endpoint.clone();
                self.token_state =
                    std::mem::take(&mut self.token_state).synced(present, env_token, &endpoint);
            }
        }
        self.detected = crate::mcp::clients::home_dir().map(|home| {
            crate::mcp::clients::detect(&home)
                .into_iter()
                .map(|kind| kind.name().to_string())
                .collect()
        });
        self.servers = match (&self.ctx, crate::mcp::clients::home_dir()) {
            (Some(ctx), Some(home)) => {
                crate::mcp::clients::discover_servers(&home, Some(&ctx.root))
            }
            _ => Vec::new(),
        };
        self.agent_servers = match &self.ctx {
            Some(ctx) => match crate::agent_mcp::all(ctx) {
                Ok(servers) => servers,
                Err(error) => {
                    if self.note.is_none() {
                        self.note = Some(format!("could not read the agent's MCP list: {error:#}"));
                    }
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        // Connect-host truth, recomputed per reload at each host's preferred
        // scope: a verify result describes the config as it was, so it does
        // not survive a re-read either.
        self.verifies.clear();
        self.connect_states.clear();
        if let Some(ctx) = self.ctx.clone() {
            if let Some(home) = crate::mcp::clients::home_dir() {
                let endpoint = self.endpoint.clone();
                let mut states = BTreeMap::new();
                let mut scoped_rows = Vec::with_capacity(ClientKind::ALL.len());
                let mut scoped_registrations = BTreeMap::new();
                for kind in ClientKind::ALL {
                    let workspace = self.host_scope_workspace(&ctx, kind.name());
                    let (status, registration) = crate::mcp::clients::status_with_registration(
                        kind,
                        &home,
                        workspace.as_deref(),
                        &endpoint,
                    );
                    let transport = registration.as_ref().map(|entry| match entry.transport {
                        ClientTransport::Stdio => "stdio",
                        ClientTransport::Http => "http",
                    });
                    let scope = if status.path.is_empty() {
                        None
                    } else if std::path::Path::new(&status.path).starts_with(&ctx.root) {
                        Some("project")
                    } else {
                        Some("user")
                    };
                    let enabled = registration
                        .as_ref()
                        .and_then(|entry| entry.enabled)
                        .or_else(|| {
                            (status.detail.starts_with("disabled") && !status.registered)
                                .then_some(false)
                        });
                    scoped_rows.push(HostRow {
                        client: kind.name().to_string(),
                        registered: status.registered,
                        ok: status.ok,
                        detail: status.detail.clone(),
                        path: status.path.clone(),
                        transport,
                        scope,
                        enabled,
                    });
                    states.insert(
                        kind.name().to_string(),
                        connect_state_of(&status, registration.as_ref()),
                    );
                    if let Some(registration) = registration {
                        scoped_registrations.insert(kind.name().to_string(), registration);
                    }
                }
                self.hosts = scoped_rows;
                self.registrations = scoped_registrations;
                self.connect_states = states;
            }
            self.know_target = match crate::auth::signed_in_identity() {
                Some(identity) => {
                    let org = if identity.org_name.trim().is_empty() {
                        "no org".to_string()
                    } else {
                        identity.org_name
                    };
                    let project =
                        crate::report::project_id(&ctx).unwrap_or_else(|| "org-wide".to_string());
                    format!("{} · {} · {}", identity.email, org, project)
                }
                None => "signed out — sign in, then upload".to_string(),
            };
            self.graph_line = Some(match crate::kg::status(&ctx) {
                Ok(status) if status.indexed => {
                    format!(
                        "indexed {} files · {} symbols",
                        status.files, status.symbols
                    )
                }
                _ if ctx.graph_path.exists() => "indexed".to_string(),
                _ => "missing — press i to index".to_string(),
            });
        }
        if self.tab == Tab::Live {
            // The Live selection indexes the filtered journal view and is
            // clamped by `LiveState::poll`; the shared index is not its
            // to move. A reload is also a fresh chance to tail the journal.
            self.live.poll();
        } else {
            self.selected = self.selected.min(self.rows().len().saturating_sub(1));
        }
        self.note.is_none()
    }

    /// Check host configs on a worker thread so changes from `mcp watch` (or
    /// another local writer) appear in an already-open `/mcps` screen. Only a
    /// changed fingerprint triggers the more complete UI reload.
    fn poll_host_state(&mut self) {
        if let Some(rx) = self.host_refresh_rx.take() {
            match rx.try_recv() {
                Ok(Ok(fingerprint)) => {
                    let changed = self.host_refresh_fingerprint != Some(fingerprint);
                    self.host_refresh_fingerprint = Some(fingerprint);
                    if changed {
                        let note = self.note.take();
                        self.reload();
                        if self.note.is_none() {
                            self.note = note;
                        }
                    }
                }
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => self.host_refresh_rx = Some(rx),
            }
        }

        const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
        let due = self
            .host_refresh_started
            .is_none_or(|started| started.elapsed() >= REFRESH_INTERVAL);
        if self.host_refresh_rx.is_none() && due {
            let Some(ctx) = self.ctx.clone() else {
                return;
            };
            let (tx, rx) = std::sync::mpsc::channel();
            self.host_refresh_rx = Some(rx);
            self.host_refresh_started = Some(Instant::now());
            std::thread::spawn(move || {
                let result = crate::mcp::list(&ctx)
                    .and_then(|report| host_state_fingerprint(&report).map_err(anyhow::Error::msg))
                    .map_err(|error| format!("{error:#}"));
                let _ = tx.send(result);
            });
        }
    }

    fn host_row(&self, client: &str) -> Option<&HostRow> {
        self.hosts.iter().find(|row| row.client == client)
    }

    /// A config this build could not confirm. `ok` is false for a parse
    /// failure; a read error is reported in `detail` and leaves `ok` true, so
    /// both forms must count.
    fn unreadable(row: &HostRow) -> bool {
        !row.ok || row.detail.starts_with("unreadable")
    }

    /// The state as a word, so a screen reader and a test can assert it
    /// without relying on a glyph.
    /// Local servers grouped by name, in name order. One entry per host the
    /// server appears in, so a name wired in two hosts is one catalog row with
    /// two switches, not two rows.
    fn locals(&self) -> BTreeMap<&str, Vec<&DiscoveredServer>> {
        let mut map: BTreeMap<&str, Vec<&DiscoveredServer>> = BTreeMap::new();
        for server in &self.servers {
            map.entry(server.name.as_str()).or_default().push(server);
        }
        map
    }

    fn local_hosts(&self, name: &str) -> Option<Vec<&DiscoveredServer>> {
        self.locals().get(name).cloned()
    }

    /// The state word for a locally discovered row: `on`, `off`, `mixed` when
    /// its hosts disagree, or `—` when every host keeps it host-side.
    fn local_state(&self, name: &str, plain: bool) -> String {
        let Some(rows) = self.local_hosts(name) else {
            return "—".to_string();
        };
        let on = rows.iter().any(|row| row.enabled == Some(true));
        let off = rows.iter().any(|row| row.enabled == Some(false));
        let unknown = rows.iter().any(|row| row.enabled.is_none());
        let text = match (on, off, unknown) {
            (true, false, false) => "on",
            (false, true, false) => "off",
            (false, false, true) => "—",
            _ => "mixed",
        };
        match (text, plain) {
            ("on", false) => "● on".to_string(),
            ("off", false) => "○ off".to_string(),
            _ => text.to_string(),
        }
    }

    fn local_switch_hint(&self, name: &str) -> String {
        let Some(rows) = self.local_hosts(name) else {
            return "—".to_string();
        };
        if rows.iter().all(|row| row.enabled.is_none()) {
            return "host configs do not expose a switch for this row".to_string();
        }
        "t toggles the host configs (native switch, or parked where the host has none)".to_string()
    }

    /// Switch a locally discovered server in every host that supports it.
    fn toggle_local(&mut self, name: &str) {
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so host configs cannot be edited.".into());
            return;
        };
        let Some(home) = crate::mcp::clients::home_dir() else {
            self.note = Some("No home directory to locate host configs.".into());
            return;
        };
        let Some(rows) = self.local_hosts(name) else {
            return;
        };
        // Any host with it off (or unknown) turns everything on; only when all
        // known switches are on does space turn them off.
        let target = !rows.iter().all(|row| row.enabled == Some(true));
        let mut written = Vec::new();
        let mut skipped = Vec::new();
        for row in rows {
            let Some(kind) = ClientKind::from_name(&row.host) else {
                continue;
            };
            match crate::mcp::clients::set_server_enabled(
                kind,
                &home,
                Some(&ctx.root),
                name,
                target,
            ) {
                Ok(path) => written.push(path),
                Err(_) => skipped.push(row.host.clone()),
            }
        }
        self.reload();
        self.reselect(name);
        let verb = if target { "on" } else { "off" };
        let mut outcome = if written.is_empty() {
            Outcome::warn(format!("{name} stays as it is"))
                .skipped("no host config could be switched — check the detail for errors")
        } else {
            Outcome::done(format!(
                "{name} switched {verb} in {} host config(s)",
                written.len()
            ))
        };
        for path in &written {
            outcome = outcome.wrote(short_path(path));
        }
        for host in &skipped {
            outcome = outcome.skipped(format!(
                "{host} — could not switch it; open Hosts for details"
            ));
        }
        self.outcome = Some(outcome);
    }

    /// The Catalog's Enabled cell: Memnoth's own list, not a host's.
    ///
    /// A server the agent already holds gets flipped. A catalog entry it does
    /// not hold yet is added, because that is a connection this build knows
    /// how to make. A row that lives only in another app's config has no
    /// launch command here, so the press says what to do instead of writing a
    /// guess.
    fn toggle_agent_switch(&mut self, name: &str) {
        let Some(ctx) = self.ctx.clone() else {
            self.note =
                Some("No workspace context, so the agent's MCP list cannot be edited.".into());
            return;
        };
        if let Some(server) = self.agent_server(name) {
            let canonical = server.name.clone();
            let target = !server.enabled;
            match crate::agent_mcp::set_enabled(&ctx, &canonical, target) {
                Ok(path) => {
                    self.reload();
                    self.reselect(name);
                    self.outcome = Some(
                        Outcome::done(format!(
                            "{name} {} for the agent",
                            if target { "enabled" } else { "disabled" }
                        ))
                        .wrote(short_path(&path.display().to_string())),
                    );
                }
                Err(error) => {
                    self.note = Some(format!("{name}: could not switch it — {error:#}"));
                }
            }
            return;
        }
        let Some(entry) = CATALOG
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
        else {
            self.note = Some(format!(
                "{name} lives in another app's config and Memnoth has no launch command for it. Add it from chat with mcp_add, or install a catalog entry."
            ));
            return;
        };
        if let Some(blocker) = catalog_blocker(entry) {
            self.note = Some(blocker);
            return;
        }
        let (command, args, url) = match entry.install {
            Install::Http(url) => (None, Vec::new(), Some(url)),
            Install::Stdio { command, args } => (
                Some(command),
                args.iter().map(|arg| (*arg).to_string()).collect(),
                None,
            ),
        };
        match crate::agent_mcp::add(&ctx, name, command, args, BTreeMap::new(), url) {
            Ok(server) => {
                self.reload();
                self.reselect(name);
                self.outcome = Some(
                    Outcome::done(format!("{} connected to the agent", server.name)).wrote(
                        short_path(&crate::agent_mcp::path(&ctx).display().to_string()),
                    ),
                );
            }
            Err(error) => {
                self.note = Some(format!("{name}: could not add it — {error:#}"));
            }
        }
    }

    fn host_state(&self, client: &str) -> &'static str {
        match self.host_row(client) {
            Some(row) if Self::unreadable(row) => "unreadable",
            Some(row) if row.registered => "linked",
            Some(_) => "not linked",
            None => "unknown",
        }
    }

    #[cfg(test)]
    fn host_glyph(&self, client: &str) -> &'static str {
        match self.host_row(client) {
            Some(row) if !row.ok => "!",
            Some(row) if row.registered => "●",
            Some(_) => "○",
            None => "·",
        }
    }

    /// Similar entries the host configs already hold. A second `memnoth-dev`
    /// entry can win over the one we wrote; hiding it makes "linked" misleading.
    fn collisions(&self, client: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .servers
            .iter()
            .filter(|server| {
                server.host.eq_ignore_ascii_case(client)
                    && server.name.to_ascii_lowercase().contains("memnoth")
                    && !server.name.eq_ignore_ascii_case("memnoth")
            })
            .map(|server| server.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// A probe result for this host, as one detail row. Never derived from a
    /// config entry: the whole point is that config presence is not health.
    fn probe_field(&self, client: &str) -> Option<(&'static str, String)> {
        let row = self.probes.get(client)?;
        let value = if row.initialized {
            let protocol = row.protocol.as_deref().unwrap_or("—");
            let version = row.server_version.as_deref().unwrap_or("—");
            let access = match row.read_only {
                Some(true) => "read-only",
                Some(false) => "writes allowed",
                None => "switch unknown",
            };
            format!(
                "ok · {protocol} · v{version} · {} tools · {access}",
                row.tool_count
            )
        } else {
            format!("failed · {}", row.detail)
        };
        Some(("Probe", value))
    }

    fn host_path(&self, client: &str) -> Option<&str> {
        self.host_row(client).map(|row| row.path.as_str())
    }

    /// Whether this host connects at project scope. The default (no entry in
    /// the map) is project for hosts that support it — what `mn mcp add`
    /// writes today — and the toggle only ever flips for those hosts.
    fn host_project_pref(&self, client: &str) -> bool {
        self.host_project_scope.get(client).copied().unwrap_or(true)
    }

    /// The workspace a connect/read for this host scopes to: the session
    /// root at project scope, `None` at user scope. Hosts without a project
    /// config resolve their user path either way; passing the root still
    /// matters for the one whose writer pins its launch directory from it.
    fn host_scope_workspace(&self, ctx: &AppContext, client: &str) -> Option<std::path::PathBuf> {
        let kind = ClientKind::from_name(client)?;
        if kind.supports_project_scope() && !self.host_project_pref(client) {
            None
        } else {
            Some(ctx.root.clone())
        }
    }

    /// The scope this host will write at, as a word: the toggle's answer for
    /// hosts that support both, `user` for the rest (their only file).
    fn host_scope_label(&self, client: &str) -> &'static str {
        match ClientKind::from_name(client) {
            Some(kind) if kind.supports_project_scope() && self.host_project_pref(client) => {
                "project"
            }
            _ => "user",
        }
    }

    /// Detection as known here: `Some(true)`/`Some(false)` only when a home
    /// directory made detection possible at all.
    fn host_detected(&self, client: &str) -> Option<bool> {
        self.detected
            .as_ref()
            .map(|detected| detected.iter().any(|name| name == client))
    }

    /// The connection state at this host's preferred scope (see
    /// `connect_state_of`), falling back to the `mcp::list` row when no
    /// scoped re-read has run (a hand-built overlay in a test).
    fn host_connect_state(&self, client: &str) -> &'static str {
        if let Some(state) = self.connect_states.get(client) {
            return state;
        }
        match self.host_row(client) {
            Some(row) if Self::unreadable(row) => "unreadable",
            Some(row) if row.detail.starts_with("disabled") && !row.registered => "disabled",
            Some(row) if row.registered => {
                let broken = self.registrations.get(client).is_some_and(|reg| {
                    reg.transport == ClientTransport::Stdio
                        && (!reg.command_exists || reg.vault_exists == Some(false))
                });
                if broken { "broken" } else { "connected" }
            }
            _ => "absent",
        }
    }

    /// The glyph for a connect state. Words carry the fact for a screen
    /// reader and a test; the glyph only echoes the existing row pattern.
    fn host_connect_glyph(state: &str) -> &'static str {
        match state {
            "connected" => "●",
            "broken" | "unreadable" => "!",
            "disabled" | "absent" => "○",
            _ => "·",
        }
    }

    /// The profile the registered entry actually asks for, read from its
    /// stored env; the tab profile before anything is registered.
    fn host_profile_text(&self, client: &str) -> String {
        let registered = self.host_connect_state(client) != "absent";
        if registered
            && let (Some(ctx), Some(home), Some(kind)) = (
                &self.ctx,
                crate::mcp::clients::home_dir(),
                ClientKind::from_name(client),
            )
        {
            let workspace = self.host_scope_workspace(ctx, client);
            if let Some(launch) =
                crate::mcp::clients::registered_launch(kind, &home, workspace.as_deref())
                && let Some(profile) = launch.env.get("MEMNOTH_MCP_PROFILE")
            {
                return profile.clone();
            }
            if self.host_connect_state(client) == "disabled" {
                return "code (parked)".to_string();
            }
            return "—".to_string();
        }
        "code (on connect)".to_string()
    }

    /// The config path at the preferred scope when a home is known, else the
    /// path `mcp::list` read.
    fn host_config_path_active(&self, client: &str) -> String {
        if let (Some(ctx), Some(home), Some(kind)) = (
            &self.ctx,
            crate::mcp::clients::home_dir(),
            ClientKind::from_name(client),
        ) {
            let workspace = self.host_scope_workspace(ctx, client);
            return kind
                .config_path_for(&home, workspace.as_deref())
                .display()
                .to_string();
        }
        self.host_path(client).unwrap_or("").to_string()
    }

    /// The `.bak` a writer left beside the active config, when one exists.
    fn host_backup_text(&self, client: &str) -> Option<String> {
        let path = self.host_config_path_active(client);
        if path.is_empty() {
            return None;
        }
        let backup = crate::mcp::clients::backup_path(std::path::Path::new(&path));
        backup.exists().then(|| backup.display().to_string())
    }

    /// The verify verdict for this host, as one detail row.
    fn verify_field(&self, client: &str) -> Option<(&'static str, String)> {
        self.verifies.get(client).map(|verify| {
            (
                "Verify",
                verify_status_text(verify, env!("CARGO_PKG_VERSION")),
            )
        })
    }

    /// The transport this host's entry uses, from the typed registration;
    /// `stdio` before anything is registered, because that is what this tab
    /// connects.
    fn host_transport_active(&self, client: &str) -> String {
        match self.registrations.get(client) {
            Some(registration) => match registration.transport {
                ClientTransport::Stdio => "stdio",
                ClientTransport::Http => "http",
            }
            .to_string(),
            None => "stdio".to_string(),
        }
    }

    /// The paste-in snippet for an undetected host, from the same entry a
    /// tab connect writes (`clients::snippet`, verbatim).
    fn host_snippet(&self, client: &str) -> String {
        let Some(kind) = ClientKind::from_name(client) else {
            return String::new();
        };
        let entry = match &self.ctx {
            Some(ctx) => crate::mcp::build_local_entry(
                ctx,
                memnoth_capability::Profile::Code,
                false,
                None,
                None,
                true,
            )
            .map(|(entry, _, _)| entry)
            .ok(),
            None => None,
        }
        .unwrap_or_else(|| {
            crate::mcp::clients::Entry::stdio(
                "memnoth",
                vec![
                    "mcp".to_string(),
                    "serve".to_string(),
                    "--db".to_string(),
                    "vault.db".to_string(),
                    "--trust-folder".to_string(),
                ],
                BTreeMap::from([
                    ("MEMNOTH_MCP_PROFILE".to_string(), "code".to_string()),
                    ("MEMNOTH_MCP_READ_ONLY".to_string(), "1".to_string()),
                ]),
            )
        });
        crate::mcp::clients::snippet(kind, &entry)
    }

}

/// Hash only the local MCP list report. The serialized bytes stay in memory;
/// the fingerprint is never displayed or sent to the cloud.
fn host_state_fingerprint(report: &crate::mcp::ListReport) -> anyhow::Result<u64> {
    use std::hash::{Hash, Hasher};

    let bytes = serde_json::to_vec(&(&report.clients, &report.registrations))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok(hasher.finish())
}
