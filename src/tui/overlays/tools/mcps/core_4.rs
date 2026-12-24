impl McpsOverlay {
    /// The text `Enter` copies, with the sentence that says what happened.
    fn copy_target(&self) -> Option<(String, String)> {
        let name = self.rows().get(self.selected)?.clone();
        match self.tab {
            Tab::Servers => {
                if self.install_name.is_some() {
                    return None;
                }
                if let Some(rows) = self.local_hosts(&name) {
                    let configs: Vec<&str> = rows
                        .iter()
                        .filter_map(|row| self.host_path(&row.host))
                        .filter(|path| !path.is_empty())
                        .collect();
                    if !configs.is_empty() {
                        return Some((
                            configs.join("\n"),
                            format!("Config path copied for locally wired {name}."),
                        ));
                    }
                }
                if let Some(server) = self.agent_server(&name) {
                    return Some((
                        server
                            .url
                            .clone()
                            .or_else(|| server.command.clone())
                            .unwrap_or_default(),
                        format!("Endpoint copied for {name}."),
                    ));
                }
                let entry = CATALOG.iter().find(|e| e.name == name)?;
                match entry.setup {
                    Some(setup) => Some((
                        setup.to_string(),
                        format!(
                            "Setup copied for {name} — run it yourself; Memnoth does not install third-party servers."
                        ),
                    )),
                    None => Some((
                        entry.docs.to_string(),
                        format!("Docs URL copied for {name}."),
                    )),
                }
            }
            Tab::Hosts => Some((
                format!("mn mcp add --local --profile code --clients {name}"),
                format!("Command copied — run it in a terminal to finish linking {name}"),
            )),
            // Enter toggles the detail block here; there is no path or URL
            // behind a journal line for the clipboard to carry.
            Tab::Live => None,
        }
    }

    /// Enter on the Connect-host tab: actually register Memnoth with the
    /// selected host through `mcp::add` (local stdio), not a clipboard copy
    /// of the command. The outcome is set *after* the reload, which clears
    /// notes — reporting before it made every success vanish.
    fn connect_host_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to connect; this section is empty.".into());
            return;
        };
        if self.host_connect_state(&name) == "disabled" {
            self.toggle_enabled();
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no host can be connected.".into());
            return;
        };
        self.register_host(&name, &ctx, None);
    }

    fn register_host(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
    ) {
        let Some(kind) = ClientKind::from_name(name) else {
            self.note = Some(format!("{name} is not a host this build can write."));
            return;
        };
        let workspace = self.host_scope_workspace(ctx, name);
        let outcome = crate::mcp::add_local_to_client(
            ctx,
            kind,
            memnoth_capability::Profile::Code,
            workspace.as_deref(),
            false,
            home_override.clone(),
        );
        self.reload();
        self.reselect(name);
        match outcome {
            Ok(status) if status.ok && status.registered => {
                let scope = self.host_scope_label(name);
                let mut oc =
                    Outcome::done(format!("{name} connected · profile code · {scope} scope"))
                        .wrote(format!("{} ({})", status.client, short_path(&status.path)));
                if self.host_detected(name) == Some(false) {
                    oc = oc.skipped("host not detected on this machine — wrote its config anyway");
                }
                if let Some(hint) = ClientKind::from_name(name).map(|kind| kind.restart_hint()) {
                    oc = oc.skipped(format!("{hint} to load it"));
                }
                self.outcome = Some(oc);
                // A written entry is a claim, not a connection: verify it on
                // a worker thread, exactly as `v` does.
                if home_override.is_none() {
                    self.spawn_verify(name, ctx, None, true);
                }
            }
            Ok(status) => {
                self.outcome = Some(
                    Outcome::warn(format!("{name} was not connected"))
                        .failed(format!("{}: {}", status.client, status.detail)),
                );
            }
            Err(error) => {
                self.note = Some(format!("Could not connect {name}: {error:#}"));
            }
        }
    }

    /// Launch one host's verify handshake on a worker thread and park the
    /// receiver for the render drain, the same shape as the `d` probe.
    /// `quiet` keeps a just-written connect outcome on screen.
    fn spawn_verify(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
        quiet: bool,
    ) {
        if self.verify_rx.is_some() {
            if !quiet {
                self.note = Some("A verify is already running.".into());
            }
            return;
        }
        let Some(kind) = ClientKind::from_name(name) else {
            return;
        };
        let workspace = self.host_scope_workspace(ctx, name);
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.verify_rx = Some(rx);
        self.verifies.remove(name);
        if !quiet {
            self.note = Some(format!("Verifying {name}…"));
        }
        std::thread::spawn(move || {
            let _ = tx.send(crate::mcp::verify_host(
                &ctx,
                kind,
                workspace.as_deref(),
                home_override,
            ));
        });
    }

    /// `v` on the Connect-host tab: verify the selected host's written
    /// command answers an initialize and lists its tools.
    fn verify_host_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to verify; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no host can be verified.".into());
            return;
        };
        self.spawn_verify(&name, &ctx, None, false);
    }

    /// `x` on the Connect-host tab: remove only Memnoth's entry from this
    /// host (at the preferred scope, and at the other scope for a host that
    /// supports both, so a moved registration never strands a copy).
    fn disconnect_host_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to disconnect; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no host can be disconnected.".into());
            return;
        };
        self.disconnect_host(&name, &ctx, None);
    }

    fn disconnect_host(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
    ) {
        let Some(kind) = ClientKind::from_name(name) else {
            self.note = Some(format!("{name} is not a host this build can write."));
            return;
        };
        let home = home_override.clone().or_else(crate::mcp::clients::home_dir);
        // Every scope that actually holds the entry gets a removal; a scope
        // with no entry is not reported as a second, empty success.
        let mut scopes: Vec<Option<std::path::PathBuf>> =
            vec![self.host_scope_workspace(ctx, name)];
        if kind.supports_project_scope() {
            let other = if scopes[0].is_some() {
                None
            } else {
                Some(ctx.root.clone())
            };
            scopes.push(other);
        }
        let mut lines: Vec<(OutcomeMark, String)> = Vec::new();
        let mut removed_any = false;
        for workspace in scopes {
            let present = match &home {
                Some(home) => {
                    crate::mcp::clients::status_for_workspace(kind, home, workspace.as_deref(), "")
                        .registered
                }
                None => true,
            };
            if !present {
                continue;
            }
            match crate::mcp::remove_from_client(
                ctx,
                kind,
                workspace.as_deref(),
                home_override.clone(),
            ) {
                Ok(status) if status.ok && !status.registered => {
                    removed_any = true;
                    lines.push((
                        OutcomeMark::Wrote,
                        format!("{}: {}", status.client, status.detail),
                    ));
                }
                Ok(status) => lines.push((
                    OutcomeMark::Failed,
                    format!("{}: {}", status.client, status.detail),
                )),
                Err(error) => lines.push((OutcomeMark::Failed, format!("{name}: {error:#}"))),
            }
        }
        self.verifies.remove(name);
        self.reload();
        self.reselect(name);
        let restart = kind.restart_hint();
        let mut oc = if removed_any {
            Outcome::done(format!(
                "{name} disconnected — only its memnoth entry was removed"
            ))
            .skipped(format!("{restart} to unload it"))
        } else if lines.iter().any(|(mark, _)| *mark == OutcomeMark::Failed) {
            Outcome::warn(format!("{name} was not fully disconnected"))
        } else {
            Outcome::done(format!("{name} was not registered anywhere"))
        };
        for (mark, text) in lines {
            oc = match mark {
                OutcomeMark::Wrote => oc.wrote(text),
                OutcomeMark::Skipped => oc.skipped(text),
                OutcomeMark::Failed => oc.failed(text),
            };
        }
        self.outcome = Some(oc);
    }

    /// `s` on the Connect-host tab: move this host between project and user
    /// scope. Hosts with no project config file say so instead of toggling
    /// a label that changes nothing.
    fn toggle_host_scope_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to rescope; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so scope cannot be changed.".into());
            return;
        };
        self.toggle_host_scope(&name, &ctx, None);
    }

    fn toggle_host_scope(
        &mut self,
        name: &str,
        ctx: &AppContext,
        home_override: Option<std::path::PathBuf>,
    ) {
        let Some(kind) = ClientKind::from_name(name) else {
            return;
        };
        if !kind.supports_project_scope() {
            self.note = Some(format!("global only for {name}"));
            return;
        }
        let was_project = self.host_project_pref(name);
        let home = home_override.clone().or_else(crate::mcp::clients::home_dir);
        let was_workspace: Option<std::path::PathBuf> = if was_project {
            Some(ctx.root.clone())
        } else {
            None
        };
        let registered_there = match &home {
            Some(home) => {
                crate::mcp::clients::status_for_workspace(kind, home, was_workspace.as_deref(), "")
                    .registered
            }
            None => false,
        };
        self.host_project_scope
            .insert(name.to_string(), !was_project);
        let now = self.host_scope_label(name);
        if !registered_there {
            self.reload();
            self.reselect(name);
            self.note = Some(format!(
                "{name} will connect at {now} scope — press enter to write it there"
            ));
            return;
        }
        // Registered at the old scope: move it — remove there, write here —
        // rather than flipping a preference the file on disk disagrees with.
        let removed = crate::mcp::remove_from_client(
            ctx,
            kind,
            was_workspace.as_deref(),
            home_override.clone(),
        );
        let now_workspace = self.host_scope_workspace(ctx, name);
        let written = crate::mcp::add_local_to_client(
            ctx,
            kind,
            memnoth_capability::Profile::Code,
            now_workspace.as_deref(),
            false,
            home_override.clone(),
        );
        self.verifies.remove(name);
        self.reload();
        self.reselect(name);
        let mut oc = match (&removed, &written) {
            (Ok(r), Ok(w)) if r.ok && w.ok && w.registered => {
                Outcome::done(format!("{name} moved to {now} scope · profile code"))
            }
            _ => Outcome::warn(format!("{name} did not fully move to {now} scope")),
        };
        if let Ok(status) = &removed {
            oc = oc.wrote(format!("removed: {}", short_path(&status.path)));
        }
        if let Ok(status) = &written {
            oc = if status.registered {
                oc.wrote(format!("wrote: {}", short_path(&status.path)))
            } else {
                oc.failed(format!("write: {}", status.detail))
            };
        }
        if let Err(error) = &written {
            oc = oc.failed(format!("write: {error:#}"));
        }
        self.outcome = Some(oc);
        if home_override.is_none() && written.is_ok_and(|status| status.ok && status.registered) {
            self.spawn_verify(name, ctx, None, true);
        }
    }

    /// `u` on Hosts: publish the selected host's full check to the MCP surface.
    fn upload_selected_host_check(&mut self, app: &mut App) {
        if self.know_rx.is_some() {
            self.note = Some("An MCP upload is already running.".into());
            return;
        }
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to upload; this section is empty.".into());
            return;
        };
        let Some(kind) = ClientKind::from_name(&name) else {
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no check can be uploaded.".into());
            return;
        };
        if !app.signed_in() {
            self.note = Some(
                "MCP upload needs cloud sign-in. Signing in now; press u again when ready.".into(),
            );
            crate::tui::start_login(app, &ctx);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.know_rx = Some(rx);
        self.note = Some(format!("Checking and uploading {name} to MCP…"));
        std::thread::spawn(move || {
            let result = crate::mcp::upload_host_check(&ctx, kind)
                .map(|receipt| {
                    (
                        format!("{name} uploaded to MCP"),
                        format!(
                            "{} · handshake {} · profile {}",
                            receipt.id, receipt.handshake.status, receipt.tool_profile
                        ),
                    )
                })
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `U` on Hosts: publish the full `/mcps` context snapshot (all hosts plus
    /// local server names/state) for the selected project scope.
    fn upload_context_snapshot(&mut self, app: &mut App) {
        if self.know_rx.is_some() {
            self.note = Some("An MCP upload is already running.".into());
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so no MCP context can be uploaded.".into());
            return;
        };
        if !app.signed_in() {
            self.note = Some(
                "MCP upload needs cloud sign-in. Signing in now; press U again when ready.".into(),
            );
            crate::tui::start_login(app, &ctx);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.know_rx = Some(rx);
        self.note = Some("Uploading MCP context…".into());
        std::thread::spawn(move || {
            let result = crate::mcp::upload_context_snapshot(&ctx)
                .map(|snapshot| {
                    (
                        "MCP context uploaded".to_string(),
                        format!(
                            "{} hosts · {} servers · {} · {}",
                            snapshot.hosts.len(),
                            snapshot.servers.len(),
                            snapshot.project.as_deref().unwrap_or("org-wide"),
                            snapshot.id
                        ),
                    )
                })
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `A` on Hosts: pull web-queued MCP changes for this device, apply them
    /// locally and report results back to the MCP page.
    fn apply_remote_actions(&mut self, app: &mut App) {
        if self.know_rx.is_some() {
            self.note = Some("An MCP upload or apply is already running.".into());
            return;
        }
        let Some(ctx) = self.ctx.clone() else {
            self.note =
                Some("No workspace context, so no queued MCP changes can be applied.".into());
            return;
        };
        if !app.signed_in() {
            self.note = Some("Applying web changes needs cloud sign-in.".into());
            crate::tui::start_login(app, &ctx);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.know_rx = Some(rx);
        self.note = Some("Applying MCP changes queued from the web…".into());
        std::thread::spawn(move || {
            let result = crate::mcp::apply_remote_actions(&ctx)
                .map(|report| {
                    let title = if report.applied == 0 && report.failed == 0 && report.skipped == 0
                    {
                        "No web MCP changes pending".to_string()
                    } else if report.applied == 0 && report.failed == 0 {
                        format!("MCP apply · {} pending for another project", report.skipped)
                    } else {
                        format!(
                            "MCP apply · {} applied · {} failed{}",
                            report.applied,
                            report.failed,
                            if report.skipped > 0 {
                                format!(" · {} for another project", report.skipped)
                            } else {
                                String::new()
                            }
                        )
                    };
                    let detail = report
                        .results
                        .iter()
                        .map(|row| {
                            format!(
                                "{} {} {}: {}",
                                if row.ok { "ok" } else { "failed" },
                                row.kind,
                                row.target,
                                row.detail
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" · ");
                    (
                        title,
                        if detail.is_empty() {
                            format!("device {}", report.device_key)
                        } else {
                            detail
                        },
                    )
                })
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `i` on the Connect-host tab: index this workspace in-process, on a
    /// worker thread, through the same `kg::index` the CLI verb calls.
    fn index_workspace_selected(&mut self) {
        let Some(ctx) = self.ctx.clone() else {
            self.note = Some("No workspace context, so nothing can be indexed.".into());
            return;
        };
        if self.index_rx.is_some() {
            self.note = Some("An index is already running.".into());
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.index_rx = Some(rx);
        self.note = Some("Indexing this workspace…".into());
        std::thread::spawn(move || {
            let result = crate::kg::index(&ctx, false, true, &mut |_| {})
                .map(|report| (report.files, report.symbols))
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
    }

    /// `X` on the Servers tab: remove the selected server from the agent's
    /// own list, case-insensitively, reported after the reload.
    fn remove_agent_selected(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            self.note = Some("Nothing here to remove; this section is empty.".into());
            return;
        };
        let Some(ctx) = self.ctx.clone() else {
            self.note =
                Some("No workspace context, so the agent's MCP list cannot be edited.".into());
            return;
        };
        let canonical = self
            .agent_server(&name)
            .map(|server| server.name.clone())
            .unwrap_or_else(|| name.clone());
        match crate::agent_mcp::remove_at(&crate::agent_mcp::path(&ctx), &canonical) {
            Ok(true) => {
                self.reload();
                self.outcome = Some(
                    Outcome::done(format!("{canonical} removed from the agent's list")).wrote(
                        short_path(&crate::agent_mcp::path(&ctx).display().to_string()),
                    ),
                );
            }
            Ok(false) => {
                self.reload();
                self.note = Some(format!("{canonical} is not on the agent's list."));
            }
            Err(error) => {
                self.note = Some(format!("{canonical}: could not remove it — {error:#}"));
            }
        }
    }

    /// `u`: the vendor page for the selected catalog entry.
    fn docs_target(&self) -> Option<String> {
        let name = self.rows().get(self.selected)?.clone();
        CATALOG
            .iter()
            .find(|e| e.name == name)
            .map(|e| e.docs.to_string())
    }

    /// `p`: the config file the selected host row was read from.
    fn path_target(&self) -> Option<String> {
        let name = self.rows().get(self.selected)?.clone();
        self.host_path(&name)
            .filter(|path| !path.is_empty())
            .map(str::to_string)
    }

    /// `v`: verify the call-receipt chain stored beside this vault. The
    /// chain records this server's own `tools/call` dispatches, so the
    /// selected row does not filter it — the vault context resolves the
    /// path and the whole chain is checked.
    fn check_receipt_chain(&mut self) {
        self.clear_note();
        let Some(ctx) = self.ctx.clone() else {
            self.receipt_status = Some(ReceiptChainStatus::NoContext);
            return;
        };
        let Some(path) = receipt_chain_path(&ctx.vault_path) else {
            self.receipt_status = Some(ReceiptChainStatus::NoContext);
            return;
        };
        self.receipt_status = Some(verify_receipt_chain(&path));
    }

    /// `Space` switches the row's Enabled cell: a host's own enable flag on the
    /// Connect tab, and the agent's own list everywhere else, so one key means
    /// one thing on every tab.
    ///
    /// It writes only the field the host documents, never a second config, and
    /// never claims to start or stop a process: a running host is restarted by
    /// its owner, and the note says what was written so the claim is checkable.
    fn space(&mut self) {
        match self.tab {
            // On Live, space is the follow toggle the footer promises.
            Tab::Live => self.live.toggle_pause(),
            Tab::Hosts => self.toggle_enabled(),
            Tab::Servers => {
                if self.install_name.is_some() {
                    self.toggle_install_target();
                    return;
                }
                let Some(name) = self.rows().get(self.selected).cloned() else {
                    self.note = Some("Nothing here to switch; this section is empty.".into());
                    return;
                };
                self.toggle_agent_switch(&name);
            }
        }
    }

    fn toggle_install_target(&mut self) {
        let Some(name) = self.rows().get(self.selected).cloned() else {
            return;
        };
        let Some(kind) = ClientKind::from_name(&name) else {
            return;
        };
        if let Some(index) = self
            .install_targets
            .iter()
            .position(|target| *target == kind)
        {
            self.install_targets.remove(index);
        } else {
            self.install_targets.push(kind);
        }
        self.note = Some(format!(
            "Targets: {}",
            if self.install_targets.is_empty() {
                "none checked".to_string()
            } else {
                self.install_targets
                    .iter()
                    .map(|kind| kind.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
    }

    /// Move the selection by `delta` rows, wrapping, and drop the note that
    /// described the row it was on.
    fn step(&mut self, delta: isize) {
        // The Live stream does not wrap and scrolling up pauses following;
        // both facts live in `LiveState`, so the shared wrap-around walk
        // steps aside for this tab.
        if self.tab == Tab::Live {
            self.clear_note();
            self.live.move_by(delta);
            return;
        }
        let len = self.rows().len();
        self.clear_note();
        self.selected = if len == 0 {
            0
        } else {
            (self.selected as isize + delta).rem_euclid(len as isize) as usize
        };
    }

    /// Scroll the key page, clamped to the content the last frame measured.
    fn scroll_help(&mut self, delta: isize) {
        let max = self.help_max_scroll as isize;
        self.help_scroll = (self.help_scroll as isize + delta).clamp(0, max) as u16;
    }

    /// Whether a token is available, derived from the state rather than
    /// stored beside it: the environment read and a mint here are two doors
    /// to the same fact, and a second bool is how they drifted apart.
    #[cfg(test)]
    fn token_present(&self) -> bool {
        self.token_state.is_present()
    }

    /// Apply one finished mint. Pure: the worker, the channel and the login
    /// chaining all live elsewhere, so the three answers (minted, no
    /// credits, anything else) can be asserted without a network.
    fn apply_mint_result(
        &mut self,
        result: Result<memnoth_cloud_client::McpTokenResponse, memnoth_cloud_client::CloudError>,
    ) {
        match result {
            Ok(response) => {
                if !response.endpoint.is_empty() {
                    self.endpoint = response.endpoint.clone();
                }
                self.token_state = TokenState::Ready {
                    expires_hhmm: expiry_hhmm(&response.expires_at),
                    token: response.token,
                    endpoint: response.endpoint,
                };
            }
            Err(memnoth_cloud_client::CloudError::CreditsExhausted(_)) => {
                self.token_state = TokenState::Failed(format!(
                    "no credits — top up at {}",
                    credits_topup_url(&self.endpoint)
                ));
            }
            Err(error) => {
                let first = error
                    .to_string()
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                let first = if first.is_empty() {
                    "mint failed".to_string()
                } else {
                    first
                };
                self.token_state =
                    TokenState::Failed(format!("{} · press g to retry", truncate(&first, 56)));
            }
        }
    }

    /// Ask for a hosted token: mint it now when signed in, or start the
    /// device sign-in and let its success site start the mint. `g` is the
    /// key (`t` already switches host configs on the Catalog tab); the
    /// `[get token]` span is the same ask for a mouse.
    fn request_token(&mut self, app: &mut App) {
        match &self.token_state {
            TokenState::Ready { .. } => {
                self.note = Some("A hosted MCP token is already set on this screen.".into());
                return;
            }
            TokenState::Minting => {
                self.note = Some("Minting a hosted MCP token…".into());
                return;
            }
            TokenState::Missing | TokenState::Failed(_) => {}
        }
        self.token_state = TokenState::Minting;
        if app.signed_in() {
            if app.start_mcp_token_mint() || app.mcp_token_inflight {
                self.note = Some("Minting a hosted MCP token…".into());
            } else {
                self.token_state =
                    TokenState::Failed("could not start mint · press g to retry".into());
            }
            return;
        }
        app.mint_token_after_login = true;
        if app.login_busy {
            self.note = Some("Sign-in already in progress — the token follows it.".into());
        } else if let Some(ctx) = self.ctx.clone().or_else(|| app.ctx.clone()) {
            crate::tui::start_login(app, &ctx);
            self.note = Some("Sign in to mint a hosted MCP token…".into());
        } else {
            self.note = Some("Press g again after signing in with /login.".into());
        }
    }

    /// The endpoint and token state in one sentence, used by tests and the
    /// Wired-era detail assertions.
    #[cfg(test)]
    fn endpoint_line(&self) -> String {
        let endpoint = if self.endpoint.is_empty() {
            "no endpoint configured"
        } else {
            self.endpoint.as_str()
        };
        let token = match &self.token_state {
            TokenState::Ready { expires_hhmm, .. } if !expires_hhmm.is_empty() => {
                format!("token set · expires {expires_hhmm}")
            }
            TokenState::Ready { .. } => "token set".to_string(),
            TokenState::Minting => "minting…".to_string(),
            TokenState::Failed(message) => message.clone(),
            TokenState::Missing => "no token".to_string(),
        };
        format!("{endpoint} · {token}")
    }

    /// Point the Live reader at the journal the MCP server writes. Called
    /// on open, before the first poll; a state that already tails a
    /// directory keeps its retained window and offsets.
    fn ensure_live_dir(&mut self) {
        if self.live.dir().is_none()
            && let Some(dir) = live_journal_dir()
        {
            self.live = LiveState::new(dir);
        }
    }

    fn copy(&mut self, app: &mut App) {
        let Some((text, message)) = self.copy_target() else {
            // Enter on an empty list did nothing at all, with no way to tell
            // the key from a dead screen.
            self.note =
                Some("Nothing here to copy. This section is empty; tab switches section.".into());
            return;
        };
        match crate::auth::copy_to_clipboard(&text) {
            Ok(()) => app.notify(message, std::time::Duration::from_secs(4)),
            Err(error) => self.note = Some(format!("{text}\nClipboard unavailable: {error}")),
        }
    }

}
