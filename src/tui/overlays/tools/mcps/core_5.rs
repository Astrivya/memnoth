impl McpsOverlay {
    /// The Live tab body: statistics strip, client chips, the tail-ordered
    /// stream (oldest at top, newest at the bottom), the detail block, and
    /// the keys this tab actually answers. Statistics are computed over the
    /// retained window, not the filtered view, so filtering to one client
    /// never makes the totals pretend the other traffic vanished.
    #[allow(clippy::too_many_arguments)]
    fn render_live(
        &mut self,
        frame: &mut Frame,
        stats_area: Rect,
        chips_area: Rect,
        list_chunk: Rect,
        rule_area: Rect,
        detail_area: Rect,
        footer_area: Rect,
        plain: bool,
    ) {
        let t = tokens();
        self.toggle_zone = None;
        self.chip_zones.clear();

        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or(0);
        let offset_secs = chrono::Local::now().offset().local_minus_utc();

        // Statistics strip, over the retained window.
        let (spark, requests, hosts, errors, avg_ms, paused) = {
            let events = self.live.events();
            (
                live::sparkline(events, now_ms),
                live::requests_per_minute(events, now_ms),
                live::host_count(events),
                live::error_count(events),
                live::avg_latency_ms(events).round() as u64,
                !self.live.is_following(),
            )
        };
        let mut stats = format!(
            "{spark}  req/min {requests} · hosts {hosts} · errors {errors} · avg {avg_ms}ms"
        );
        if paused {
            stats.push_str(" · paused");
        }
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate(&stats, stats_area.width as usize),
                Style::default().fg(t.text),
            ))),
            stats_area,
        );

        // Client chips: All first, then one per named client. The selected
        // chip is marked in ink and, in plain mode, by a `>` — colour alone
        // is not a selection a screen reader can use.
        let active_filter = self.live.filter().map(str::to_string);
        let mut chip_spans = vec![Span::raw(" ")];
        let mut used: u16 = 1;
        for (filter, count) in self.live.chips() {
            let selected = filter == active_filter;
            let label = format!("[{} {}]", filter.as_deref().unwrap_or("All"), count);
            let marker_width = if plain && selected { 2 } else { 0 };
            let width = label.chars().count() as u16 + marker_width;
            if used + width > chips_area.width {
                break;
            }
            self.chip_zones.push((
                chips_area.y,
                chips_area.x + used,
                chips_area.x + used + width,
                filter.clone(),
            ));
            if plain && selected {
                chip_spans.push(Span::styled("> ", Style::default().fg(t.accent)));
            }
            let style = if selected {
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else {
                Style::default().fg(t.muted)
            };
            chip_spans.push(Span::styled(label, style));
            chip_spans.push(Span::raw(" "));
            used += width + 1;
        }
        frame.render_widget(Paragraph::new(Line::from(chip_spans)), chips_area);

        // The stream, newest at the bottom. Rows are materialised as owned
        // text first so the scroll bookkeeping can borrow freely below.
        let list_area = Rect::new(
            list_chunk.x,
            list_chunk.y,
            list_chunk.width.saturating_sub(1),
            list_chunk.height,
        );
        let scroll_area = Rect::new(
            list_chunk.x + list_chunk.width.saturating_sub(1),
            list_chunk.y,
            1,
            list_chunk.height,
        );
        let selected = self.live.selected();
        let rows: Vec<(String, bool, bool)> = self
            .live
            .filtered()
            .iter()
            .enumerate()
            .map(|(index, event)| {
                (
                    live::row_text(event, offset_secs),
                    index == selected,
                    !event.status.is_ok(),
                )
            })
            .collect();
        let mut lines = Vec::new();
        if rows.is_empty() {
            let message = self.live.empty_message().unwrap_or_else(|| {
                "No MCP traffic yet — connect a host in the Hosts tab.".to_string()
            });
            lines.push(Line::from(Span::styled(
                format!(
                    "  {}",
                    truncate(&message, (list_area.width as usize).saturating_sub(2))
                ),
                Style::default().fg(t.muted),
            )));
        }
        for (text, is_selected, is_error) in &rows {
            let marker = if *is_selected {
                if plain { "> " } else { "▸ " }
            } else {
                "  "
            };
            let style = if *is_selected {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else if *is_error {
                Style::default().fg(t.error)
            } else {
                Style::default().fg(t.text)
            };
            lines.push(Line::from(vec![
                Span::styled(
                    marker,
                    Style::default()
                        .fg(if *is_selected { t.accent } else { t.muted })
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    truncate(text, (list_area.width as usize).saturating_sub(2)),
                    style,
                ),
            ]));
        }
        let view_height = list_area.height as usize;
        let offset = if rows.len() <= view_height {
            0
        } else {
            selected
                .saturating_sub(view_height.saturating_sub(1))
                .min(rows.len() - view_height)
        };
        self.list_offset = offset as u16;
        if lines.is_empty() {
            lines.push(Line::from(""));
        }
        frame.render_widget(Paragraph::new(lines).scroll((offset as u16, 0)), list_area);
        if view_height > 0 && rows.len() > view_height {
            let mut state = ScrollbarState::new(rows.len())
                .position(offset)
                .viewport_content_length(view_height);
            let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .end_symbol(Some("▼"))
                .track_symbol(Some("│"))
                .thumb_symbol("█")
                .thumb_style(Style::default().fg(t.accent))
                .track_style(Style::default().fg(t.border))
                .begin_style(Style::default().fg(t.muted))
                .end_style(Style::default().fg(t.muted));
            frame.render_stateful_widget(scrollbar, scroll_area, &mut state);
        }

        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(rule_area.width as usize),
                Style::default().fg(t.border),
            ))),
            rule_area,
        );

        // Detail block, only when Enter opened it. Values ride along only
        // after `v`; a null preview then reads `values hidden by server`.
        let detail_lines: Vec<Line<'static>> = if self.live.detail_open() {
            match self.live.selected_event() {
                Some(event) => {
                    let fields = live::detail_fields(event, self.live.values_visible());
                    let label_width = fields
                        .iter()
                        .map(|(label, _)| label.chars().count())
                        .max()
                        .unwrap_or(8)
                        .max(8);
                    fields
                        .into_iter()
                        .map(|(label, value)| {
                            let value_width =
                                (detail_area.width as usize).saturating_sub(label_width + 2);
                            Line::from(vec![
                                Span::styled(
                                    format!("{label:<label_width$}"),
                                    Style::default().fg(t.muted),
                                ),
                                Span::raw("  "),
                                Span::styled(
                                    truncate(&value, value_width),
                                    Style::default().fg(t.text),
                                ),
                            ])
                        })
                        .collect()
                }
                None => vec![Line::from(Span::styled(
                    self.live.empty_message().unwrap_or_else(|| {
                        "No MCP traffic yet — connect a host in the Hosts tab.".to_string()
                    }),
                    Style::default().fg(t.muted),
                ))],
            }
        } else {
            vec![Line::from(Span::styled(
                "enter detail · v values",
                Style::default().fg(t.muted),
            ))]
        };
        frame.render_widget(Paragraph::new(detail_lines), detail_area);

        let get_hint =
            if self.token_state.wants_token() || matches!(self.token_state, TokenState::Minting) {
                " · g get token"
            } else {
                ""
            };
        let footer = if plain {
            format!(
                "up/down select · end follow · space pause · enter detail · v values{get_hint} · esc close"
            )
        } else {
            format!(
                "↑↓ select · end follow · space pause · enter detail · v values{get_hint} · esc close"
            )
        };
        frame.render_widget(
            Paragraph::new(footer)
                .style(Style::default().fg(t.muted))
                .alignment(Alignment::Center),
            footer_area,
        );
    }
}
/// The chain file for this vault, or `None` when the vault path has no parent.
fn receipt_chain_path(vault: &std::path::Path) -> Option<std::path::PathBuf> {
    if let Ok(explicit) = std::env::var(RECEIPT_CHAIN_PATH_ENV) {
        let explicit = explicit.trim();
        if !explicit.is_empty() {
            return Some(std::path::PathBuf::from(explicit));
        }
    }
    let parent = vault.parent()?;
    Some(parent.join("receipts").join("mcp-call-receipts.jsonl"))
}
/// Check the chain at `path` with the same verifier `mn doctor` uses, so this
/// overlay cannot disagree with the severity doctor reports. A missing file
/// is `NoLog`, never a verified empty chain. The verifier's `Broken` detail
/// is kept verbatim so the first bad link is named, not just its sequence.
fn verify_receipt_chain(path: &std::path::Path) -> ReceiptChainStatus {
    if !path.is_file() {
        return ReceiptChainStatus::NoLog;
    }
    match crate::doctor::receipt_chain_status(path) {
        crate::doctor::ReceiptChainStatus::Missing => ReceiptChainStatus::NoLog,
        crate::doctor::ReceiptChainStatus::Verified { count } => {
            ReceiptChainStatus::Verified { count }
        }
        crate::doctor::ReceiptChainStatus::Broken { detail } => {
            ReceiptChainStatus::Broken { detail }
        }
    }
}
/// The journal directory, `<memnoth home>/mcp`, resolved exactly as the
/// writer resolves its home (`MEMNOTH_HOME`, else `$HOME/.memnoth`, else
/// `%USERPROFILE%/.memnoth`): the TUI and the server are different
/// processes, so the path is part of the contract between them, not a
/// detail either side may re-derive differently.
fn live_journal_dir() -> Option<std::path::PathBuf> {
    if let Some(explicit) = std::env::var_os("MEMNOTH_HOME") {
        let explicit = std::path::PathBuf::from(explicit);
        if !explicit.as_os_str().is_empty() {
            return Some(explicit.join("mcp"));
        }
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(|home| std::path::PathBuf::from(home).join(".memnoth").join("mcp"))
}
/// `C:\Users\me\.codex\config.toml` → `~\.codex\config.toml`. The path is
/// still the whole path; only the part the reader already knows is dropped.
fn short_path(path: &str) -> String {
    if let Some(home) = crate::mcp::clients::home_dir() {
        let home = home.display().to_string();
        if let Some(rest) = path.strip_prefix(&home) {
            return format!("~{rest}");
        }
    }
    path.to_string()
}
/// `HH:MM` local for an RFC 3339 instant, the stats clock's shape, with the
/// same `--:--` for one the server sent in a form chrono cannot read.
fn expiry_hhmm(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
        .unwrap_or_else(|_| "--:--".to_string())
}
/// The customer console page that sells credits, built from the endpoint's
/// own origin: the console mounts at `/app` on that origin and the credits
/// card lives on its Usage page. An endpoint with no origin falls back to
/// the one console URL definition every other link uses.
fn credits_topup_url(endpoint: &str) -> String {
    if endpoint.is_empty() {
        return crate::context::console_url("usage");
    }
    let origin = match endpoint.find("://") {
        Some(scheme_end) => {
            let after_scheme = &endpoint[scheme_end + 3..];
            match after_scheme.find('/') {
                Some(host_end) => &endpoint[..scheme_end + 3 + host_end],
                None => endpoint.trim_end_matches('/'),
            }
        }
        None => endpoint.trim_end_matches('/'),
    };
    format!("{origin}/app/usage")
}
/// A table cell: truncated if needed, then padded so the next column starts
/// where the heading says it does.
fn fit(text: &str, width: usize) -> String {
    let cell = truncate(text, width);
    let used = cell.chars().count();
    format!("{cell}{}", " ".repeat(width.saturating_sub(used)))
}
