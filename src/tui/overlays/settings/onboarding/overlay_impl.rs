impl Overlay for OnboardingOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Onboarding
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.stage = Stage::Trust;
        // No store read here. `show` runs before `on_open` and is called from
        // paths that only want a visible overlay (the reachability test walks
        // every kind), so touching the credential store in it would put a
        // keyring read — and whatever HOME it resolves — in the middle of other
        // work. `on_open` reads the ladder; the page falls back to paste/skip if
        // it is drawn first.
        self.ladder.clear();
        self.selected = 0;
        self.query.clear();
        self.searching = false;
        self.key = None;
        self.key_provider = None;
        self.probe = Probe::Idle;
        self.pending_activate = None;
        self.answer = None;
        self.demo_error = None;
        self.hosts.clear();
        self.host_cursor = 0;
        self.host_note = None;
        self.show_rules = false;
        self.note = None;
        self.completed.clear();
        self.skipped.clear();
    }

    fn on_open(&mut self, app: &mut App) {
        self.rebuild_ladder();
        if let Some(ctx) = app.ctx.as_ref() {
            self.rebuild_hosts(ctx);
            self.refresh_code(ctx);
        }
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn on_provider_test(&mut self, result: &ProviderTestResult) {
        // Found by preset name, not by position: the tour asks about exactly
        // one provider at a time.
        if self.stage != Stage::Key || self.key_provider != Some(result.provider.as_str()) {
            return;
        }
        self.probe = if result.success {
            Probe::Ready {
                detail: result.message.clone(),
            }
        } else {
            Probe::Failed {
                detail: result.message.clone(),
            }
        };
        if result.success {
            self.pending_activate = known_providers()
                .into_iter()
                .find(|info| info.name == result.provider)
                .map(|info| info.name);
            return;
        }
        // A rejected key comes back to the line it was typed on: the field
        // reopens empty, so a typo is fixed in place instead of sending the
        // person back to the ladder to start over.
        if let Some(preset) = known_providers()
            .into_iter()
            .find(|info| info.name == result.provider)
        {
            self.key = Some(KeyForm::new(preset.name, preset.display_name));
            self.key_provider = Some(preset.name);
        }
    }

    fn on_tick(&mut self, app: &mut App) {
        let Some(name) = self.pending_activate.take() else {
            return;
        };
        if let Some(preset) = known_providers().into_iter().find(|info| info.name == name)
            && let Err(error) = Self::activate(app, &preset)
        {
            self.note = Some((true, error));
        }
    }

    fn handle_paste(&mut self, text: &str) -> bool {
        if let Some(form) = self.key.as_mut() {
            form.paste(text);
            return true;
        }
        false
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        // The field owns the keyboard while it is open: a key is text, and Esc
        // there means "back to the ladder", not "leave the tour".
        if let Some(mut form) = self.key.take() {
            match form.handle_key(key) {
                KeyInput::Edit => self.key = Some(form),
                KeyInput::Cancelled => {
                    self.stage = Stage::Model;
                    self.key_provider = None;
                    self.probe = Probe::Idle;
                    self.note = None;
                }
                KeyInput::Empty => {
                    self.note = Some((true, "empty key — nothing stored".to_string()));
                    self.key = Some(form);
                }
                KeyInput::Failed(error) => {
                    self.note = Some((true, error));
                    self.key = Some(form);
                }
                KeyInput::Stored => self.start_probe(app),
            }
            return OverlayAction::None;
        }

        // Search owns the keyboard while it is open: every letter belongs to
        // the query, including the ones that are movement keys elsewhere.
        if self.stage == Stage::Model && self.searching {
            match key.code {
                KeyCode::Esc => {
                    self.searching = false;
                    self.query.clear();
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    if self.query.is_empty() {
                        self.searching = false;
                    }
                    self.selected = self.visible_indices().first().copied().unwrap_or(0);
                }
                KeyCode::Up | KeyCode::Char('k') => self.move_ladder(-1),
                KeyCode::Down | KeyCode::Char('j') => self.move_ladder(1),
                KeyCode::Enter => {
                    self.searching = false;
                    return self.take_ladder_row(app);
                }
                KeyCode::Char(ch)
                    if !key
                        .modifiers
                        .contains(crossterm::event::KeyModifiers::CONTROL) =>
                {
                    self.query.push(ch);
                    self.selected = self.visible_indices().first().copied().unwrap_or(0);
                }
                _ => {}
            }
            return OverlayAction::None;
        }

        match key.code {
            KeyCode::Esc => return self.skip_rest(app),
            KeyCode::Char('s') if self.stage != Stage::Key => return self.skip_current(app),
            // `b` walks one page back, on every page that has one. It is never
            // a rewrite: a stop already reached stays reached, so walking back
            // to look at something costs nothing.
            KeyCode::Char('b') if !matches!(self.stage, Stage::Trust | Stage::Key) => {
                if let Some(previous) = self.stage.previous() {
                    self.stage = previous;
                    self.note = None;
                    if previous == Stage::Code
                        && let Some(ctx) = app.ctx.as_ref()
                    {
                        self.refresh_code(ctx);
                    }
                }
                return OverlayAction::None;
            }
            _ => {}
        }

        match self.stage {
            Stage::Trust => match key.code {
                KeyCode::Enter => {
                    self.record("trust");
                    self.stage = Stage::Prove;
                }
                KeyCode::Char('e') => self.show_rules = !self.show_rules,
                _ => {}
            },
            Stage::Prove => match key.code {
                KeyCode::Enter => match self.run_demo(app) {
                    Ok(()) => self.stage = Stage::Answer,
                    Err(error) => self.demo_error = Some(error),
                },
                KeyCode::Tab => {
                    // The prompt is where an example is edited before it runs;
                    // Tab moves the line there instead of running it.
                    app.input = "mn demo".to_string();
                    app.cursor = app.input.chars().count();
                    self.record("prove");
                    return self.close(app);
                }
                _ => {}
            },
            Stage::Answer => {
                if key.code == KeyCode::Enter {
                    self.record("prove");
                    self.stage = Stage::Model;
                }
            }
            Stage::Model => match key.code {
                KeyCode::Char('/') => {
                    self.searching = true;
                    self.query.clear();
                    self.selected = self.visible_indices().first().copied().unwrap_or(0);
                }
                KeyCode::Up | KeyCode::Char('k') => self.move_ladder(-1),
                KeyCode::Down | KeyCode::Char('j') => self.move_ladder(1),
                KeyCode::Left | KeyCode::Right => {
                    let delta = if key.code == KeyCode::Left { -1 } else { 1 };
                    if self.ladder.get(self.selected) == Some(&LadderRow::Paste) {
                        self.cycle_paste_provider(delta);
                    }
                }
                KeyCode::Enter => return self.take_ladder_row(app),
                _ => {}
            },
            Stage::Key => {
                if key.code == KeyCode::Enter && self.probe != Probe::Idle {
                    // Ready is the only way forward; a failure keeps the field
                    // and the reason on screen.
                    if matches!(self.probe, Probe::Ready { .. }) {
                        self.record("model");
                        self.stage = Stage::Code;
                        if let Some(ctx) = app.ctx.as_ref() {
                            self.refresh_code(ctx);
                        }
                    }
                }
            }
            Stage::Code => {
                if key.code == KeyCode::Enter {
                    self.record("code");
                    self.stage = Stage::Agents;
                }
            }
            Stage::Agents => match key.code {
                KeyCode::Char(' ') => {
                    if let Some(index) = self.selected_host() {
                        self.hosts[index].ticked = !self.hosts[index].ticked;
                    }
                }
                KeyCode::Up => self.move_host(-1),
                KeyCode::Down => self.move_host(1),
                KeyCode::Enter => {
                    self.register_hosts(app);
                    self.record("agents");
                    self.stage = Stage::Set;
                }
                _ => {}
            },
            Stage::Set => match key.code {
                KeyCode::Enter => return self.close(app),
                KeyCode::Char('?') => return OverlayAction::Push(OverlayKind::Help),
                _ => {}
            },
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        // The whole frame, every frame: this is a page, not a panel over one, so
        // nothing of the session behind it may show through a gap.
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        // Below the page floor the tour says so instead of drawing nothing:
        // a blank screen with a live keyboard reads as a hang, and esc still
        // exits the tour from here.
        if area.width < 40 || area.height < 14 {
            let note = "resize to at least 40×14 for the tour";
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    crate::output::ellipsize(note, area.width as usize),
                    Style::default().fg(t.muted),
                ))),
                area,
            );
            return;
        }

        // The column, never wider than 72 and never touching the edge: at 80
        // columns the old 72% measure was 57, so every authored line of body
        // wrapped and left its last word alone on a row. A short measure is a
        // typographic choice on a wide screen, not on a narrow one.
        let measure = (area.width.saturating_sub(8) as u32)
            .min(MEASURE as u32)
            .max(24) as u16;
        let measure = measure.min(area.width);
        let x = area.x + area.width.saturating_sub(measure) / 2;

        // The page band: the whole terminal up to `PAGE_ROWS`, centred past it.
        let page_h = area.height.min(PAGE_ROWS);
        let page_top = area.y + area.height.saturating_sub(page_h) / 2;
        let at = |percent: u32| -> u16 {
            let row = page_top + (page_h as u32 * percent / 100) as u16;
            row.min(page_top + page_h.saturating_sub(1))
        };

        // The hairline: one rule, five stations, and the station this page
        // belongs to is the only one in the accent. Behind it the rule is
        // quiet; ahead of it, dashed. A tick at every boundary means the count
        // can be read off the line without finding the number on the right.
        // The brand sits on the same row as the rule: one line of UI, no extra
        // vertical space. Dashed stations read as short marks instead of the
        // full-height bars a solid `│` draws on a terminal.
        let brand = "▌ memnoth ";
        let brand_width = brand.chars().count();
        let width = (area.width as usize).saturating_sub(brand_width);
        let stops = 5usize;
        let segment = width / stops;
        let current = self.stage.order().min(stops - 1);
        let mut rule: Vec<Span> = Vec::with_capacity(stops + 1);
        rule.push(Span::styled("▌ ", Style::default().fg(t.accent)));
        rule.push(Span::styled(
            "memnoth ",
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        ));
        for index in 0..stops {
            let from = index * segment;
            let to = if index + 1 == stops {
                width
            } else {
                (index + 1) * segment
            };
            let mut cells = to.saturating_sub(from);
            if index > 0 {
                rule.push(Span::styled("┆", Style::default().fg(t.border)));
                cells = cells.saturating_sub(1);
            }
            let (glyph, style) = if index == current {
                ("━", Style::default().fg(t.accent))
            } else if index < current {
                ("━", Style::default().fg(t.muted))
            } else {
                ("─", Style::default().fg(t.border))
            };
            rule.push(Span::styled(glyph.repeat(cells), style));
        }
        frame.render_widget(
            Paragraph::new(Line::from(rule)),
            Rect::new(area.x, area.y, area.width, 1),
        );

        let page = self.page(app);

        // Eyebrow, and the one number on the screen, at the far right. The
        // label is set solid and bold: inserted spaces made eight letters read
        // as eight words, and a single block glyph gives the line an anchor
        // the eye finds before it reads. The number carries the accent; the
        // total stays quiet beside it.
        let eyebrow = at(EYEBROW_ROW);
        if eyebrow > area.y {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("▌ ", Style::default().fg(t.accent)),
                    Span::styled(
                        page.eyebrow,
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                ])),
                Rect::new(x, eyebrow, measure, 1),
            );
            let counter = self.counter();
            if let Some((here, total)) = counter.split_once(' ') {
                frame.render_widget(
                    Paragraph::new(Line::from(vec![
                        Span::styled(
                            here.to_string(),
                            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!(" {total}"), Style::default().fg(t.muted)),
                    ]))
                    .alignment(Alignment::Right),
                    Rect::new(x, eyebrow, measure, 1),
                );
            }
        }

        // Headline: one sentence, the only bold text besides the selection.
        let headline = at(HEADLINE_ROW);
        if headline > area.y {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    page.headline,
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                )))
                .wrap(Wrap { trim: true }),
                Rect::new(x, headline, measure, 1),
            );
        }

        // Body: why, in at most three lines that fit the measure.
        let body_top = at(BODY_ROW);
        // The block follows the body instead of trusting a baseline: on a
        // narrow page the body wraps, and a fixed row would print the two over
        // each other.
        let body_rows = wrapped_rows(&page.body, measure as usize) as u16;
        let block_top = at(BLOCK_ROW).max(body_top + body_rows + 1);
        if body_top > area.y && block_top > body_top {
            let lines: Vec<Line> = page
                .body
                .into_iter()
                .map(|line| Line::from(Span::styled(line, Style::default().fg(t.muted))))
                .collect();
            frame.render_widget(
                Paragraph::new(lines).wrap(Wrap { trim: false }),
                Rect::new(x, body_top, measure, block_top - body_top),
            );
        }

        // The block: what this page actually shows.
        if block_top > area.y {
            let room = at(CAPTION_ROW).saturating_sub(block_top).max(1);
            frame.render_widget(
                Paragraph::new(page.block),
                Rect::new(x, block_top, measure, room),
            );
        }

        if let Some(field_row) = self.key_row(block_top, x, measure) {
            // A ruled field, not a box: the line under the mask is the caret's
            // home and the only accent on this page.
            frame.set_cursor_position(field_row);
        }

        // Caption and note share the row above the action, so a line arriving
        // never moves the page.
        let caption_top = at(CAPTION_ROW);
        let caption_lines: Vec<Line> = page
            .caption
            .into_iter()
            .map(|line| Line::from(Span::styled(line, Style::default().fg(t.muted))))
            .collect();
        if !caption_lines.is_empty() {
            let room = at(ACTION_ROW).saturating_sub(caption_top).max(1);
            frame.render_widget(
                Paragraph::new(caption_lines).wrap(Wrap { trim: false }),
                Rect::new(x, caption_top, measure, room),
            );
        }

        // The action, always the same row and always one line.
        let action = at(ACTION_ROW);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                page.action,
                Style::default().fg(t.text),
            ))),
            Rect::new(x, action, measure, 1),
        );

        // Keys live in one place: the modifiers on the left, the way out pinned
        // to the far right of the measure. On a narrow page the right half
        // keeps only its last clause — the way out — rather than colliding
        // with the left: a footer that overlaps itself is unreadable at the
        // one size where the keys matter most.
        let footer = page_top + page_h.saturating_sub(1);
        if footer > action {
            let right =
                if page.left.chars().count() + page.right.chars().count() + 2 > measure as usize {
                    page.right
                        .rsplit(" · ")
                        .next()
                        .unwrap_or(page.right.as_str())
                } else {
                    page.right.as_str()
                };
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    page.left,
                    Style::default().fg(t.muted),
                ))),
                Rect::new(x, footer, measure, 1),
            );
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    right,
                    Style::default().fg(t.muted),
                )))
                .alignment(Alignment::Right),
                Rect::new(x, footer, measure, 1),
            );
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("enter", "continue, or act on the selected line"),
            ("/", "search the provider list on the model page"),
            ("↑↓", "move through the provider list"),
            ("b", "the previous page"),
            ("s", "skip this stage"),
            ("esc", "leave the tour; nothing is written except the skip"),
            ("?", "every key this session answers"),
        ]
    }
}
