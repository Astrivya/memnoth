impl McpsOverlay {
    /// The sentence an empty Hosts tab earns. "None detected" and "could not
    /// detect" are different facts and must not share a line.
    fn hosts_empty_line(&self) -> &'static str {
        if !self.query.trim().is_empty() {
            return "No host applications match.";
        }
        match &self.detected {
            Some(detected) if detected.is_empty() => {
                "No host applications detected on this machine."
            }
            None => "Host detection is unavailable on this machine.",
            Some(_) => "No host applications detected on this machine.",
        }
    }

    /// One calm summary line above the Hosts list.
    fn hosts_summary(&self) -> String {
        let mut connected = 0;
        let mut disabled = 0;
        let mut broken = 0;
        let mut unreadable = 0;
        let mut absent = 0;
        for kind in ClientKind::ALL {
            match self.host_connect_state(kind.name()) {
                "connected" => connected += 1,
                "disabled" => disabled += 1,
                "broken" => broken += 1,
                "unreadable" => unreadable += 1,
                _ => absent += 1,
            }
        }
        let mut parts = Vec::new();
        if connected > 0 {
            parts.push(format!("{connected} connected"));
        }
        if disabled > 0 {
            parts.push(format!("{disabled} disabled"));
        }
        if broken > 0 {
            parts.push(format!("{broken} needs repair"));
        }
        if unreadable > 0 {
            parts.push(format!("{unreadable} unreadable"));
        }
        if absent > 0 {
            parts.push(format!("{absent} not connected"));
        }
        if parts.is_empty() {
            "no coding agents found".to_string()
        } else {
            parts.join(" · ")
        }
    }

    /// The second line of a Hosts row: where the config lives and what it is.
    fn host_row_detail(&self, client: &str) -> String {
        let mut parts = Vec::new();
        let path = self.host_config_path_active(client);
        if path.is_empty() {
            parts.push("no config".to_string());
        } else {
            parts.push(short_path(&path));
        }
        parts.push(format!("{} scope", self.host_scope_label(client)));
        let state = self.host_connect_state(client);
        if state == "connected" || state == "disabled" {
            parts.push(format!("profile {}", self.host_profile_text(client)));
        }
        if self.host_detected(client) == Some(false) {
            parts.push("not detected".to_string());
        }
        parts.join(" · ")
    }

    fn detail_view(&self) -> Option<DetailView> {
        if self.tab == Tab::Live {
            let event = self.live.selected_event()?;
            return Some(DetailView {
                title: event.tool.clone(),
                subtitle: format!(
                    "{} · {} · {}ms",
                    live::client_label(event),
                    event.status.as_str(),
                    event.latency_ms
                ),
                summary: match event.status {
                    live::LiveStatus::Ok => "The call finished without an error.".to_string(),
                    live::LiveStatus::Error => event
                        .error
                        .clone()
                        .unwrap_or_else(|| "The call failed.".to_string()),
                },
                fields: live::detail_fields(event, self.live.values_visible()),
                note: String::new(),
            });
        }
        if self.tab == Tab::Servers
            && let Some(name) = &self.install_name
        {
            let selected = self.rows().get(self.selected).cloned();
            let target = selected
                .as_deref()
                .and_then(ClientKind::from_name)
                .map(|kind| {
                    if self.install_targets.contains(&kind) {
                        "checked"
                    } else {
                        "not checked"
                    }
                })
                .unwrap_or("—");
            return Some(DetailView {
                title: format!("Install {name}"),
                subtitle: "choose target hosts".to_string(),
                summary: "Space checks or unchecks a host. Enter writes the selected entry into the checked host configs only.".to_string(),
                fields: vec![
                    ("Selected", selected.unwrap_or_else(|| "—".to_string())),
                    ("Target", target.to_string()),
                ],
                note: "esc cancels without writing anything.".to_string(),
            });
        }
        let name = self.rows().get(self.selected)?.clone();
        match self.tab {
            Tab::Servers => {
                if let Some(rows) = self.local_hosts(&name) {
                    let hosts: Vec<&str> = rows.iter().map(|row| row.host.as_str()).collect();
                    return Some(DetailView {
                        title: name.clone(),
                        subtitle: format!("host config · {} host(s)", rows.len()),
                        summary: format!(
                            "Found in {}. Memnoth did not install it.",
                            hosts.join(", ")
                        ),
                        fields: vec![
                            ("Enabled", self.agent_state_word(&name)),
                            ("State", format!("{} · host configs", self.local_state(&name, true))),
                            ("Switch", self.local_switch_hint(&name)),
                        ],
                        note: "space switches the agent's own copy · t switches these host configs · enter copies the path."
                            .to_string(),
                    });
                }
                if self.agent_server(&name).is_some() {
                    let server = self.agent_server(&name)?;
                    let endpoint = server
                        .url
                        .as_deref()
                        .or(server.command.as_deref())
                        .unwrap_or("—");
                    let args = if server.args.is_empty() {
                        "—".to_string()
                    } else {
                        server.args.join(" ")
                    };
                    let env = if server.env.is_empty() {
                        "—".to_string()
                    } else {
                        server.env.keys().cloned().collect::<Vec<_>>().join(", ")
                    };
                    return Some(DetailView {
                        title: name.clone(),
                        subtitle: if server.url.is_some() {
                            "memnoth agent · HTTP".to_string()
                        } else {
                            "memnoth agent · stdio".to_string()
                        },
                        summary:
                            "This server is connected to the agent itself, not to another host. \
                                  Its tools are reachable through `mcp_list` and `mcp_call`."
                                .to_string(),
                        fields: vec![
                            ("Endpoint", endpoint.to_string()),
                            ("Args", args),
                            ("Env", env),
                            ("Enabled", self.agent_enabled_cell(&name, true)),
                            (
                                "Config",
                                self.ctx
                                    .as_ref()
                                    .map(|ctx| crate::agent_mcp::path(ctx).display().to_string())
                                    .unwrap_or_else(|| "—".to_string()),
                            ),
                        ],
                        note:
                            "space or a click on Enabled switches this server for the agent's next \
                               turn. The agent can add servers from chat with mcp_add."
                                .to_string(),
                    });
                }
                CATALOG
                    .iter()
                    .find(|entry| entry.name == name)
                    .map(|entry| DetailView {
                        title: entry.name.to_string(),
                        subtitle: format!(
                            "{} · {} · checked {CATALOG_VERIFIED}",
                            entry.category,
                            entry.transport.label()
                        ),
                        summary: entry.summary.to_string(),
                        fields: vec![
                            ("Auth", entry.auth.detail_label().to_string()),
                            ("Install", entry.install.label()),
                            (
                                "Setup",
                                entry
                                    .setup
                                    .unwrap_or("no verified setup in this build")
                                    .to_string(),
                            ),
                            ("Docs", entry.docs.to_string()),
                        ],
                        note: format!(
                            "{} Enter chooses target hosts before writing anything; space connects it to the agent.",
                            entry.note
                        ),
                    })
            }
            Tab::Hosts => {
                let state = self.host_connect_state(&name);
                let detected = self.host_detected(&name);
                let summary = match state {
                    "connected" => "Memnoth's server is registered in this host's config.".to_string(),
                    "disabled" => {
                        "Memnoth is switched off here. Space or Enter turns it back on and writes the parked entry to the host config.".to_string()
                    }
                    "broken" => {
                        "Memnoth is registered here, but the binary its entry launches is not found — Enter repairs it by re-registering.".to_string()
                    }
                    "unreadable" => "The host config exists but could not be read.".to_string(),
                    _ if detected == Some(false) => {
                        let snippet = self.host_snippet(&name);
                        format!("Not detected on this machine. Paste this into its config:\n{snippet}")
                    }
                    _ => "No Memnoth entry in this host's config yet.".to_string(),
                };
                let scope = self.host_scope_label(&name);
                let mut fields = vec![
                    ("State", state.to_string()),
                    ("Enabled", self.enabled_cell(&name, true)),
                    ("Scope", scope.to_string()),
                    ("Profile", self.host_profile_text(&name)),
                ];
                let config_path = self.host_config_path_active(&name);
                if !config_path.is_empty() {
                    fields.push(("Config", config_path));
                }
                if let Some(detected) = detected {
                    fields.push(("Detected", if detected { "yes" } else { "no" }.to_string()));
                }
                fields.push(("Transport", self.host_transport_active(&name)));
                if ClientKind::from_name(&name) == Some(ClientKind::Claude)
                    && matches!(state, "connected" | "disabled")
                    && let Some(ctx) = &self.ctx
                {
                    fields.push((
                        "Switch target",
                        format!("this project only ({})", ctx.root.display()),
                    ));
                }
                if let Some(ctx) = &self.ctx {
                    fields.push(("Vault", short_path(&ctx.vault_path.display().to_string())));
                }
                fields.push(("MCP target", self.know_target.clone()));
                if let Some(last) = &self.know_last {
                    fields.push(("MCP upload", last.clone()));
                }
                if let (Some(ctx), Some(home), Some(kind)) = (
                    &self.ctx,
                    crate::mcp::clients::home_dir(),
                    ClientKind::from_name(&name),
                ) {
                    let workspace = self.host_scope_workspace(ctx, &name);
                    if let Some(launch) =
                        crate::mcp::clients::registered_launch(kind, &home, workspace.as_deref())
                    {
                        fields.push(("Launches", launch.argv.join(" ")));
                    }
                }
                if let Some(backup) = self.host_backup_text(&name) {
                    fields.push(("Backup", backup));
                }
                fields.push(("Switch", self.switch_hint(&name)));
                fields.push((
                    "Command",
                    format!("mn mcp add --local --profile code --clients {name}"),
                ));
                if let Some(kind) = ClientKind::from_name(&name) {
                    fields.push(("Restart", kind.restart_hint().to_string()));
                }
                if let Some(graph) = &self.graph_line {
                    fields.push(("Graph", graph.clone()));
                }
                if let Some(registration) = self.registrations.get(&name)
                    && registration.transport == ClientTransport::Stdio
                    && !registration.command_exists
                    && let Some(command) = registration.command.as_deref()
                {
                    fields.push((
                        "Stale",
                        format!(
                            "`{command}` not found — press enter to re-register, or run `mn mcp add --local --profile code --clients {name}`"
                        ),
                    ));
                }
                if let Some(field) = self.verify_field(&name) {
                    fields.push(field);
                } else if let Some(field) = self.probe_field(&name) {
                    fields.push(field);
                }
                let collisions = self.collisions(&name);
                if !collisions.is_empty() {
                    fields.push(("Other entries", collisions.join(", ")));
                }
                Some(DetailView {
                    title: name,
                    subtitle: format!("coding agent · {scope} scope · {state}"),
                    summary,
                    fields,
                    note: "Enter connects, repairs, or enables. Space turns it on/off (native switch, or a parked entry where the host has no switch field). v runs the full check. u uploads this host check to MCP. U uploads the full context snapshot. x disconnects only the memnoth entry. s toggles scope. i indexes this workspace.".to_string(),
                })
            }
            // Handled by the Live pre-branch above; the compiler cannot see
            // that, so the arm stays honest rather than unreachable code.
            Tab::Live => None,
        }
    }

    /// Plain text for the selected row, used by the tests that assert the
    /// facts without reading a styled buffer.
    #[cfg(test)]
    fn detail(&self) -> String {
        let Some(view) = self.detail_view() else {
            return match self.tab {
                Tab::Hosts => self.hosts_empty_line().into(),
                Tab::Servers => {
                    "No servers match. Press f for another filter or / to clear the query.".into()
                }
                Tab::Live => self.live.empty_message().unwrap_or_else(|| {
                    "No MCP traffic yet — connect a host in the Hosts tab.".to_string()
                }),
            };
        };
        let mut out = format!("{} · {}\n{}", view.title, view.subtitle, view.summary);
        for (label, value) in &view.fields {
            out.push_str(&format!("\n{label}: {value}"));
        }
        if !view.note.is_empty() {
            out.push('\n');
            out.push_str(&view.note);
        }
        if let Some(status) = &self.receipt_status {
            out.push_str(&format!("\n{}", format_receipt_chain_status(status)));
        }
        match self.tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    out.push_str(
                        "\npicker · space checks a host · enter writes the selected entry",
                    );
                } else if self.local_hosts(&view.title).is_some() {
                    out.push_str(
                        "\nlocal row · space toggles the agent copy · t switches host configs.",
                    );
                } else if self.agent_server(&view.title).is_some() {
                    out.push_str("\nspace toggles · enter copies the endpoint.");
                } else {
                    out.push_str(
                        "\ninstallable · enter chooses hosts first · not scanned by this build.",
                    );
                }
            }
            Tab::Hosts => {}
            Tab::Live => out.push_str("\nenter toggles detail · v toggles values."),
        }
        out
    }

    /// The cells of one visible row, with the state word or its glyph chosen
    /// for the current screen-reader mode.
    fn table_cells(&self, name: &str, plain: bool) -> Vec<String> {
        match self.tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    let checked = ClientKind::from_name(name)
                        .is_some_and(|kind| self.install_targets.contains(&kind));
                    return vec![
                        name.to_string(),
                        if checked { "checked" } else { "not checked" }.to_string(),
                    ];
                }
                if let Some(rows) = self.local_hosts(name) {
                    let hosts: Vec<&str> = rows.iter().map(|row| row.host.as_str()).collect();
                    return vec![
                        name.to_string(),
                        "host".to_string(),
                        hosts.join(", "),
                        self.agent_enabled_cell(name, plain),
                        self.local_state(name, plain),
                    ];
                }
                if let Some(server) = self.agent_server(name) {
                    return vec![
                        name.to_string(),
                        "agent".to_string(),
                        if server.url.is_some() {
                            "http"
                        } else {
                            "stdio"
                        }
                        .to_string(),
                        self.agent_enabled_cell(name, plain),
                        "agent list".to_string(),
                    ];
                }
                let entry = CATALOG.iter().find(|entry| entry.name == name);
                vec![
                    name.to_string(),
                    "suggested".to_string(),
                    entry
                        .map(|entry| entry.transport.label())
                        .unwrap_or("—")
                        .to_string(),
                    self.agent_enabled_cell(name, plain),
                    "not installed".to_string(),
                ]
            }
            Tab::Hosts => {
                let state = self.host_connect_state(name);
                vec![
                    name.to_string(),
                    if plain {
                        state.to_string()
                    } else {
                        format!("{} {state}", Self::host_connect_glyph(state))
                    },
                    self.host_scope_label(name).to_string(),
                    self.host_transport_active(name),
                    self.enabled_cell(name, plain),
                    {
                        let path = self.host_config_path_active(name);
                        if path.is_empty() {
                            "—".to_string()
                        } else {
                            path
                        }
                    },
                ]
            }
            // Rows on this tab are `client tool` labels (see `rows_for`); the
            // Live renderer draws the journal events directly and never
            // reaches this table. Rebuild the cells of the first shown event
            // carrying the label, for tests that walk the shared machinery.
            Tab::Live => match self
                .live
                .filtered()
                .iter()
                .find(|event| format!("{} {}", live::client_label(event), event.tool) == name)
            {
                Some(event) => vec![
                    live::format_hms(event.ts_ms, 0),
                    live::client_label(event).to_string(),
                    event.tool.clone(),
                    format!("{}ms", event.latency_ms),
                    if event.status.is_ok() {
                        "ok".to_string()
                    } else {
                        "error".to_string()
                    },
                ],
                None => vec![name.to_string()],
            },
        }
    }

    fn agent_server(&self, name: &str) -> Option<&ServerConfig> {
        self.agent_servers
            .iter()
            .find(|server| server.name.eq_ignore_ascii_case(name))
    }

    /// The agent's switch spelled out, for the detail panel: an `—` in the
    /// table reads as "off" unless something says what it means.
    fn agent_state_word(&self, name: &str) -> String {
        match self.agent_server(name) {
            Some(server) if server.enabled => "on — the agent may call it".to_string(),
            Some(_) => "off — on the agent's list, switched off".to_string(),
            None => "not connected to the agent".to_string(),
        }
    }

    /// The agent's own switch: the same word the host rows use, so one screen
    /// does not spell `on` two ways.
    fn agent_enabled_cell(&self, name: &str, plain: bool) -> String {
        match self.agent_server(name) {
            Some(server) if server.enabled && plain => "on".to_string(),
            Some(server) if !server.enabled && plain => "off".to_string(),
            Some(server) if server.enabled => "● on".to_string(),
            Some(_) => "○ off".to_string(),
            // A server the agent does not hold is off, not unknown: the agent
            // cannot call it, and `space` is the switch that changes that.
            None if plain => "off".to_string(),
            None => "○ off".to_string(),
        }
    }

    /// Wiring and enablement in one word, so the two never read as a
    /// contradiction: `on` / `off` / `no switch` for a wired host, `not wired`
    /// for one without an entry, and the read error when there is one.
    #[cfg(test)]
    fn server_cell(&self, name: &str, plain: bool) -> String {
        let state = self.host_state(name);
        let text = match state {
            "linked" => match self.host_row(name).and_then(|row| row.enabled) {
                Some(true) => "on",
                Some(false) => "off",
                None => "no switch",
            },
            "not linked" => "not wired",
            other => other,
        };
        if plain {
            text.to_string()
        } else {
            format!("{} {text}", self.host_glyph(name))
        }
    }

    /// On / off / `—`.
    ///
    /// A host with no config-level switch is not "on": its enablement lives in
    /// the host's own state, so the cell says so rather than guessing. Only a
    /// registered row can be switched, which is why an unregistered host reads
    /// `—` even on a host that supports the field.
    fn enabled_cell(&self, name: &str, plain: bool) -> String {
        let row = self.host_row(name);
        match row.and_then(|row| row.enabled) {
            Some(true) if plain => "on".to_string(),
            Some(false) if plain => "off".to_string(),
            Some(true) => "● on".to_string(),
            Some(false) => "○ off".to_string(),
            None if row.is_some_and(|row| row.registered) => "—".to_string(),
            None => "·".to_string(),
        }
    }

    /// The sentence that explains what `space` would do to this row.
    fn switch_hint(&self, name: &str) -> String {
        let Some(row) = self.host_row(name) else {
            return "—".to_string();
        };
        if !row.registered && !row.enabled.is_some_and(|enabled| !enabled) {
            return "nothing to switch until the host is wired".to_string();
        }
        match row.enabled {
            Some(true) => match ClientKind::from_name(name) {
                Some(ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode | ClientKind::Gemini) => {
                    "space turns it off: removes the entry from the host config and parks it in Memnoth".to_string()
                }
                _ => "space turns it off in the host's own config".to_string(),
            },
            Some(false) => "space turns it on and writes it back to the host config".to_string(),
            None => "space turns it off in the host's own config".to_string(),
        }
    }

    /// Flip the selected host's switch, or say why it cannot be flipped.
    ///
    /// The reload after a write is deliberate: the cell has to show what the
    /// file now says, not what this function hoped it said.
    fn toggle_enabled(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing to toggle; this section is empty.".into());
            return;
        };
        let Some(kind) = ClientKind::from_name(&name) else {
            self.note = Some(format!("{name} is not a host this build can edit."));
            return;
        };
        let Some(row) = self.host_row(&name) else {
            return;
        };
        let parked = row.detail.starts_with("disabled") && !row.registered;
        if !row.registered && !parked {
            self.note = Some(format!(
                "{name} has no Memnoth entry to switch. Enter on the Hosts tab wires it."
            ));
            return;
        }
        let current = row.enabled.unwrap_or(true);
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so the host config cannot be edited.".into());
            return;
        };
        let Some(home) = crate::mcp::clients::home_dir() else {
            self.note = Some("No home directory to locate the host config.".into());
            return;
        };
        let workspace = self.host_scope_workspace(&ctx, &name);
        match crate::mcp::clients::set_enabled(kind, &home, workspace.as_deref(), !current) {
            Ok(path) => {
                self.reload();
                self.reselect(&name);
                let parked_host = matches!(
                    kind,
                    ClientKind::Cursor | ClientKind::Zed | ClientKind::VSCode | ClientKind::Gemini
                );
                let title = if current && parked_host {
                    format!("{name} disabled · entry parked by Memnoth")
                } else if current {
                    format!("{name} disabled in its own config")
                } else {
                    format!("{name} enabled")
                };
                let mut oc = Outcome::done(title).wrote(short_path(&path));
                if let Some(hint) = ClientKind::from_name(&name).map(|kind| kind.restart_hint()) {
                    oc = oc.skipped(format!("{hint} to apply it"));
                }
                if current && parked_host {
                    oc = oc.skipped("space or enter writes the parked entry back");
                }
                self.outcome = Some(oc);
            }
            Err(error) => {
                self.note = Some(format!("{name}: could not switch it — {error:#}"));
            }
        }
    }

    /// The selected row as styled lines: name and kind, one sentence, then a
    /// label column and its values. Long values truncate; `u`/`p`/`enter`
    /// still copy the whole thing.
    fn detail_lines(&self, width: usize) -> Vec<Line<'static>> {
        let t = tokens();
        if let Some(outcome) = &self.outcome {
            return outcome_lines(outcome, width);
        }
        if let Some(note) = &self.note {
            return note
                .lines()
                .flat_map(|line| wrap_text(line, width))
                .map(|line| Line::from(Span::styled(line, Style::default().fg(t.warning))))
                .collect();
        }
        if let Some(status) = &self.receipt_status {
            let tone = match status {
                ReceiptChainStatus::Verified { .. } => t.success,
                ReceiptChainStatus::Broken { .. } => t.error,
                _ => t.warning,
            };
            return wrap_text(&format_receipt_chain_status(status), width)
                .into_iter()
                .map(|line| Line::from(Span::styled(line, Style::default().fg(tone))))
                .collect();
        }
        let Some(view) = self.detail_view() else {
            let message = match self.tab {
                Tab::Hosts => self.hosts_empty_line(),
                Tab::Servers => {
                    "No servers match. Press f for another filter or / to clear the query."
                }
                Tab::Live => "No MCP traffic yet — connect a host in the Hosts tab.",
            };
            return vec![Line::from(Span::styled(
                message,
                Style::default().fg(t.muted),
            ))];
        };
        let mut lines = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(
                view.title,
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("   {}", view.subtitle),
                Style::default().fg(t.muted),
            ),
        ]));
        for line in wrap_text(&view.summary, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(t.text))));
        }
        let label_width = view
            .fields
            .iter()
            .map(|(label, _)| label.chars().count())
            .max()
            .unwrap_or(0)
            .max(8);
        for (label, value) in &view.fields {
            let value_width = width.saturating_sub(label_width + 2);
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{label:<label_width$}"),
                    Style::default().fg(t.muted),
                ),
                Span::raw("  "),
                Span::styled(truncate(value, value_width), Style::default().fg(t.text)),
            ]));
        }
        for line in wrap_text(&view.note, width) {
            lines.push(Line::from(Span::styled(line, Style::default().fg(t.muted))));
        }
        // No per-tab footer here: the bottom bar already names the keys, and
        // this panel is only six lines tall so that the list keeps the screen.
        lines
    }

    /// Enter on a suggested entry: open a target picker instead of silently
    /// writing the same server into every detected host.
    fn start_install_picker(&mut self) -> bool {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to install; this section is empty.".into());
            return true;
        };
        if self.local_hosts(&name).is_some() || self.agent_server(&name).is_some() {
            return false;
        }
        let Some(entry) = CATALOG.iter().find(|entry| entry.name == name) else {
            return false;
        };
        if let Some(blocker) = catalog_blocker(entry) {
            self.outcome =
                Some(Outcome::warn(format!("{name} was not installed")).skipped(blocker));
            return true;
        }
        let detected: Vec<ClientKind> = self
            .detected
            .clone()
            .unwrap_or_default()
            .iter()
            .filter_map(|host| ClientKind::from_name(host))
            .collect();
        if detected.is_empty() {
            self.note = Some(format!(
                "{name} is not installed: no host application was detected. Open the Hosts tab to see what this machine has."
            ));
            return true;
        }
        self.install_targets = detected.clone();
        self.install_name = Some(name.clone());
        self.selected = 0;
        self.clear_note();
        self.note = Some(format!(
            "Choose hosts for {name}: space checks/unchecks · enter installs · esc cancels"
        ));
        true
    }

    fn finish_install_picker(&mut self) {
        let Some(name) = self.install_name.clone() else {
            return;
        };
        let Some(entry) = CATALOG.iter().find(|entry| entry.name == name) else {
            self.install_name = None;
            return;
        };
        let targets = self.install_targets.clone();
        if targets.is_empty() {
            self.note = Some(format!(
                "No target host is checked for {name}; space checks one first."
            ));
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so host configs cannot be written.".into());
            return;
        };
        let Some(home) = crate::mcp::clients::home_dir() else {
            self.note = Some("No home directory to locate host configs.".into());
            return;
        };
        let (written, failed) = self.install_into(&name, entry.install, &home, &ctx.root, &targets);
        self.install_name = None;
        self.install_targets.clear();
        self.reload();
        // Pick the installed server back up where it now sorts.
        if let Some(index) = self
            .rows()
            .iter()
            .position(|row| row.eq_ignore_ascii_case(&name))
        {
            self.selected = index;
        }
        let mut outcome = if written.is_empty() {
            Outcome::warn(format!("{name} was not installed in any host"))
        } else {
            Outcome::done(format!(
                "{name} installed in {} host config(s) · restart the host to load it",
                written.len()
            ))
        };
        for path in &written {
            outcome = outcome.wrote(path.clone());
        }
        for error in &failed {
            outcome = outcome.failed(error.clone());
        }
        if matches!(entry.auth, Access::OAuth | Access::Both) {
            outcome = outcome.skipped("the host asks for OAuth or a key on first use");
        }
        self.outcome = Some(outcome);
    }

    fn cancel_install_picker(&mut self) {
        if let Some(name) = self.install_name.take() {
            self.install_targets.clear();
            self.note = Some(format!("Install cancelled for {name}."));
        }
    }

    /// Write one catalog entry into the named hosts. Split from
    /// `install_selected` so the file effect is testable with a temp home,
    /// instead of only through whatever this machine happens to have.
    fn install_into(
        &self,
        name: &str,
        install: Install,
        home: &std::path::Path,
        workspace: &std::path::Path,
        kinds: &[ClientKind],
    ) -> (Vec<String>, Vec<String>) {
        if let Some(entry) = CATALOG.iter().find(|entry| entry.name == name)
            && let Some(blocker) = catalog_blocker(entry)
        {
            return (Vec::new(), vec![format!("{name}: {blocker}")]);
        }
        let registration = install.entry();
        let mut written = Vec::new();
        let mut failed = Vec::new();
        for kind in kinds {
            // The shared dispatch `mcp add` uses: Claude/OpenCode host CLIs,
            // Zed's JSONC writer, direct writers otherwise — with read-back
            // verification inside `add_named`.
            let status = crate::mcp::add_named(*kind, home, workspace, name, &registration, false);
            if status.ok && status.registered {
                written.push(format!("{} ({})", kind.name(), short_path(&status.path)));
            } else {
                failed.push(format!("{}: {}", kind.name(), status.detail));
            }
        }
        (written, failed)
    }

}
