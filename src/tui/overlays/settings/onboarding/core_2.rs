impl OnboardingOverlay {
    /// The page number, right-aligned on the eyebrow row. `Set` has none: there
    /// is nowhere left to go.
    fn counter(&self) -> String {
        match self.stage {
            Stage::Set => String::new(),
            stage => format!("{} / 5", stage.order() + 1),
        }
    }

    /// The caret, if the field is open: after the last bullet, on the block row.
    fn key_row(&self, block_top: u16, x: u16, measure: u16) -> Option<ratatui::layout::Position> {
        let form = self.key.as_ref()?;
        Some(form.caret(Rect::new(x, block_top, measure, 1), 0))
    }

    fn selected_host(&self) -> Option<usize> {
        if self.hosts.is_empty() {
            None
        } else {
            Some(self.host_cursor.min(self.hosts.len() - 1))
        }
    }

    fn move_host(&mut self, delta: isize) {
        if self.hosts.is_empty() {
            return;
        }
        let count = self.hosts.len() as isize;
        self.host_cursor = ((self.host_cursor as isize + delta).rem_euclid(count)) as usize;
    }

    /// How many provider rows the ladder shows at once. The block is clipped
    /// to the space above the caption, so a short terminal reads fewer.
    const LADDER_WINDOW: usize = 7;

    fn page(&self, app: &App) -> Page {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let value = Style::default().fg(t.text);
        let root = app
            .ctx
            .as_ref()
            .map(|ctx| ctx.root.display().to_string())
            .unwrap_or_else(|| "this folder".to_string());

        let mut page = match self.stage {
            Stage::Trust => {
                let mut block = vec![Line::from(Span::styled(root.clone(), value))];
                let summary = self.place_summary(app);
                if !summary.is_empty() {
                    block.push(Line::from(Span::styled(summary, label)));
                }
                block.push(Line::from(""));
                for (word, text) in [
                    ("reads", "this folder · .git · your shell environment"),
                    ("writes", "the vault and config under your home directory"),
                    ("never", "another folder · another machine · a server"),
                ] {
                    block.push(Line::from(vec![
                        Span::styled(format!("{word:<10}"), label),
                        Span::styled(text.to_string(), label),
                    ]));
                }
                let mut caption = Vec::new();
                if self.show_rules {
                    caption = vec![
                        "reads outside this folder are denied; writes ask first".to_string(),
                        "sessions stay on disk; `mn doctor` shows what a run sends".to_string(),
                        "/permissions changes the denials, and nothing else".to_string(),
                    ];
                }
                Page {
                    eyebrow: "TRUST",
                    headline: "This folder, and nothing else.".to_string(),
                    body: vec![
                        "Mennoth remembers decisions across sessions. To do that it reads"
                            .to_string(),
                        "the code in front of you, and keeps what it learns in one store"
                            .to_string(),
                        "under your home directory.".to_string(),
                    ],
                    block,
                    caption,
                    action: "↵  continue".to_string(),
                    left: "e  the exact rules".to_string(),
                    right: "s skip page · esc exit tour".to_string(),
                }
            }
            Stage::Prove => Page {
                eyebrow: "PROVE IT",
                headline: "The proof costs nothing.".to_string(),
                body: vec![
                    "Two stores, and neither needs a model: what you believed and when".to_string(),
                    "it stopped being true, and what the code is now. The demo replays".to_string(),
                    "one decision through both.".to_string(),
                ],
                block: vec![
                    Line::from(Span::styled("mn demo", value)),
                    Line::from(""),
                    Line::from(Span::styled("  a cap of 3, true in March", label)),
                    Line::from(Span::styled(
                        "  replaced in June, with the reason recorded",
                        label,
                    )),
                    Line::from(Span::styled(
                        "  the commit that changed it, linked to both",
                        label,
                    )),
                ],
                caption: vec![
                    self.demo_error
                        .clone()
                        .unwrap_or_else(|| "no key · no network · about two seconds".to_string()),
                ],
                action: "↵  run it".to_string(),
                left: "tab  exits the tour".to_string(),
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Answer => self.answer_page(),
            Stage::Model => Page {
                eyebrow: "YOUR MODEL",
                headline: "One key, and it stays yours.".to_string(),
                body: vec![
                    "A turn needs one provider. The first line that is true is already".to_string(),
                    "selected — press enter. Nothing is copied or sent; a pasted key goes"
                        .to_string(),
                    "to your OS keyring, never to config.".to_string(),
                ],
                block: self.ladder_lines(Self::LADDER_WINDOW),
                caption: vec![if self.searching || !self.query.is_empty() {
                    format!("/{}  · esc clears", self.query)
                } else {
                    "/  search providers · change any time with /connect".to_string()
                }],
                action: "↵  use the selected line".to_string(),
                left: "↑↓  move".to_string(),
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Key => {
                let form = self.key.as_ref();
                let display = form
                    .map(|form| form.display().to_string())
                    .or_else(|| self.key_provider.map(str::to_string))
                    .unwrap_or_else(|| "this provider".to_string());
                let mut block = vec![
                    Line::from(Span::styled(
                        match form {
                            Some(form) if !form.is_empty() => {
                                format!("{}   {} chars", form.masked(), form.len())
                            }
                            _ => "paste the key".to_string(),
                        },
                        if form.is_some_and(|form| !form.is_empty()) {
                            value
                        } else {
                            label
                        },
                    )),
                    Line::from(Span::styled("─".repeat(46), Style::default().fg(t.accent))),
                    Line::from(""),
                ];
                let (mark, text, style) = match &self.probe {
                    Probe::Idle => ("", String::new(), label),
                    Probe::Testing => (
                        "◐",
                        "testing      one 10-token completion".to_string(),
                        label,
                    ),
                    Probe::Ready { detail } => ("✓", format!("ready     {detail}"), value),
                    Probe::Failed { detail } => (
                        "✗",
                        format!("rejected  {}", crate::output::ellipsize(detail, 60)),
                        Style::default().fg(t.error),
                    ),
                };
                if !text.is_empty() {
                    block.push(Line::from(vec![
                        Span::styled(format!("{mark} "), style),
                        Span::styled(text, style),
                    ]));
                }
                let mut caption = Vec::new();
                if let Some((_, note)) = &self.note {
                    caption.push(note.clone());
                } else {
                    caption.push(match self.probe {
                        Probe::Ready { .. } => {
                            "Stored in your OS keyring. Enter continues.".to_string()
                        }
                        Probe::Failed { .. } => {
                            "A rejected key comes back to this line, not to a failed turn."
                                .to_string()
                        }
                        _ => "A rejected key comes back to this line, not to a failed turn."
                            .to_string(),
                    });
                }
                Page {
                    eyebrow: "YOUR MODEL",
                    headline: format!("Paste the key for {display}."),
                    body: vec![
                        "It is masked here, kept in your OS keyring, and tested with one"
                            .to_string(),
                        "real 10-token completion before any turn uses it.".to_string(),
                    ],
                    block,
                    caption,
                    action: match self.probe {
                        Probe::Ready { .. } => "↵  continue".to_string(),
                        _ => "↵  store and test".to_string(),
                    },
                    // No `s` here: every letter belongs to the field, and a
                    // footer that promises a key the page cannot hear is a lie.
                    left: "←→  provider".to_string(),
                    right: "esc  back".to_string(),
                }
            }
            Stage::Code => Page {
                eyebrow: "YOUR CODE",
                headline: "Memory that has dates.".to_string(),
                body: vec![
                    "The vault keeps what was believed and when it stopped being true.".to_string(),
                    "The graph keeps what the code is right now. Both live on this disk,"
                        .to_string(),
                    "and together they answer what a model would guess.".to_string(),
                ],
                block: self.code_lines(),
                caption: vec!["Nothing leaves the disk.".to_string()],
                action: "↵  continue".to_string(),
                left: "s  skip both".to_string(),
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Agents => Page {
                eyebrow: "YOUR AGENTS",
                headline: "Let another agent read what this one knows.".to_string(),
                body: vec![
                    "MCP is how Claude Code, Cursor and the rest reach this vault.".to_string(),
                    "These are installed here — tick the ones to register.".to_string(),
                ],
                block: self.host_lines(),
                caption: vec![self.host_note.clone().unwrap_or_else(|| {
                    "A host gets this folder and this vault, and nothing else.".to_string()
                })],
                action: if self.hosts.is_empty() {
                    "↵  continue".to_string()
                } else {
                    "↵  register what is ticked".to_string()
                },
                left: if self.hosts.is_empty() {
                    "s  skip this step".to_string()
                } else {
                    "space  tick".to_string()
                },
                right: "s skip page · esc exit tour".to_string(),
            },
            Stage::Set => {
                let mut block = Vec::new();
                for (index, (command, blurb)) in self.handoff().into_iter().enumerate() {
                    block.push(Line::from(vec![
                        Span::styled(format!("{}  ", index + 1), label),
                        Span::styled(format!("{command:<16}"), value),
                        Span::styled(blurb, label),
                    ]));
                }
                if !self.skipped.is_empty() {
                    block.push(Line::from(""));
                    block.push(Line::from(Span::styled(
                        format!(
                            "skipped  {} — /onboarding, or the command beside it, any time",
                            self.skipped.join(", ")
                        ),
                        label,
                    )));
                }
                Page {
                    eyebrow: "SET",
                    headline: "That is the tour.".to_string(),
                    body: vec![
                        "Everything below is one command away, and /onboarding brings these"
                            .to_string(),
                        "pages back against whatever this machine looks like then.".to_string(),
                    ],
                    block,
                    caption: Vec::new(),
                    action: "↵  open the session".to_string(),
                    left: "?  every key this session answers".to_string(),
                    right: "esc  close".to_string(),
                }
            }
        };
        // Every page with a page behind it names the key that walks back. The
        // key sits in the same place on all of them, so "back" is learned once.
        // `Key` is exempt: there Esc is already the way back to the ladder.
        if !matches!(self.stage, Stage::Trust | Stage::Key) {
            page.right = format!("b  back  ·  {}", page.right);
        }
        page
    }

    fn answer_page(&self) -> Page {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let value = Style::default().fg(t.text);
        let mut block = Vec::new();
        if let Some((_, rows)) = &self.answer {
            for (name, text) in rows {
                block.push(Line::from(vec![
                    Span::styled(format!("{name:<16}"), label),
                    Span::styled(text.clone(), value),
                ]));
            }
        } else if let Some(error) = &self.demo_error {
            block.push(Line::from(Span::styled(
                crate::output::ellipsize(error, 68),
                Style::default().fg(t.error),
            )));
        }
        Page {
            eyebrow: "PROVE IT",
            headline: self
                .answer
                .as_ref()
                .map(|(question, _)| question.clone())
                .unwrap_or_else(|| "the demo could not read this vault".to_string()),
            body: Vec::new(),
            block,
            caption: if self.answer.is_some() {
                vec!["That answer came from this machine. A model would have guessed.".to_string()]
            } else {
                Vec::new()
            },
            action: "↵  continue".to_string(),
            left: "/why  ask this about your own code".to_string(),
            right: "s skip page · esc exit tour".to_string(),
        }
    }

    /// `612 files · not a git repository · no vault yet`, from what is on disk.
    fn place_summary(&self, app: &App) -> String {
        let Some(ctx) = app.ctx.as_ref() else {
            return String::new();
        };
        let git = if ctx.root.join(".git").exists() {
            "a git repository"
        } else {
            "not a git repository"
        };
        let vault = if ctx.vault_path.exists() {
            match (self.code.indexed, self.code.files) {
                (true, files) if files > 0 => format!("{files} files indexed"),
                _ => "vault ready".to_string(),
            }
        } else {
            "no vault yet".to_string()
        };
        format!("{git} · {vault}")
    }

    fn ladder_lines(&self, room: usize) -> Vec<Line<'static>> {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let mut lines = Vec::new();
        // A page that sets the provider must never be blank, even if it is
        // drawn before `on_open` has read the store: pasting and skipping are
        // always true.
        let fallback = [LadderRow::Paste, LadderRow::Skip];
        let rows: &[LadderRow] = if self.ladder.is_empty() {
            &fallback
        } else {
            &self.ladder
        };
        let visible: Vec<usize> = if self.ladder.is_empty() {
            vec![0, 1]
        } else {
            self.visible_indices()
        };
        if visible.is_empty() {
            return vec![Line::from(Span::styled(
                "no provider matches · esc clears the search",
                label,
            ))];
        }
        // One window on the catalogue, with a rail that shows where the window
        // sits in the whole list. Twenty presets must not push the action row
        // off a short terminal.
        let max = room.max(1);
        let at = visible
            .iter()
            .position(|index| *index == self.selected)
            .unwrap_or(0);
        let start = if visible.len() <= max {
            0
        } else {
            at.saturating_sub(max - 1).min(visible.len() - max)
        };
        let end = (start + max).min(visible.len());
        let thumb = if visible.len() > max {
            at * max / visible.len()
        } else {
            usize::MAX
        };
        for (slot, &index) in visible[start..end].iter().enumerate() {
            let row = &rows[index];
            let selected = index == self.selected;
            let marker = if selected { "▸" } else { " " };
            let rail = if visible.len() <= max {
                " "
            } else if slot == 0 && start > 0 {
                "▲"
            } else if slot + 1 == end - start && end < visible.len() {
                "▼"
            } else if slot == thumb {
                "█"
            } else {
                "┆"
            };
            let name = Style::default().fg(if selected { t.accent } else { t.text });
            let name = if selected {
                name.add_modifier(Modifier::BOLD)
            } else {
                name
            };
            lines.push(Line::from(vec![
                Span::styled(marker, Style::default().fg(t.accent)),
                Span::styled(format!("{rail} "), Style::default().fg(t.border)),
                Span::styled(format!("{:<22}", row.label()), name),
                Span::styled(row.detail(), label),
            ]));
        }
        lines
    }

    fn code_lines(&self) -> Vec<Line<'static>> {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        let mut lines = Vec::new();
        lines.push(Line::from(vec![
            Span::styled(
                if self.code.vault { "✓  " } else { "○  " },
                Style::default().fg(t.accent),
            ),
            Span::styled(format!("{:<11}", "vault"), label),
            Span::styled(
                if self.code.vault {
                    "created · on this disk"
                } else {
                    "missing · mn vault init"
                },
                label,
            ),
        ]));
        let graph = if !self.code.indexed {
            "not indexed yet · mn kg index".to_string()
        } else if self.code.files == 0 {
            "indexed · nothing to read here".to_string()
        } else {
            format!(
                "{} symbols from {} files",
                self.code.symbols, self.code.files
            )
        };
        lines.push(Line::from(vec![
            Span::styled(
                if self.code.indexed { "✓  " } else { "○  " },
                Style::default().fg(t.accent),
            ),
            Span::styled(format!("{:<11}", "graph"), label),
            Span::styled(graph, label),
        ]));
        if self.code.indexed {
            lines.push(Line::from(""));
            lines.push(Line::from(vec![
                Span::styled("then   ", label),
                Span::styled("/why retry-cap", Style::default().fg(t.text)),
                Span::styled("      the commit, the date, the reason", label),
            ]));
        }
        lines
    }

    fn host_lines(&self) -> Vec<Line<'static>> {
        let t = tokens();
        let label = Style::default().fg(t.muted);
        if self.hosts.is_empty() {
            return vec![
                Line::from(Span::styled("no host config found here", label)),
                Line::from(Span::styled("mn setup  adds one, or skip this step", label)),
            ];
        }
        self.hosts
            .iter()
            .enumerate()
            .map(|(index, host)| {
                let selected = index == self.host_cursor;
                let marker = if host.ticked { "▪  " } else { "▫  " };
                let name = if selected {
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.text)
                };
                Line::from(vec![
                    Span::styled(marker, Style::default().fg(t.accent)),
                    Span::styled(format!("{:<15}", host.display), name),
                    Span::styled(
                        if host.registered {
                            "registered · will be replaced"
                        } else {
                            "not registered"
                        },
                        label,
                    ),
                ])
            })
            .collect()
    }

    /// What the set page offers. Short on purpose: three is what a person can
    /// still hold after a tour, and every line names a command that exists.
    fn handoff(&self) -> Vec<(String, &'static str)> {
        let mut rows = vec![("mn doctor".to_string(), "what else needs a look")];
        if self.code.indexed {
            rows.push(("/why".to_string(), "ask your code why it is like this"));
        }
        rows.push(("/models".to_string(), "change model mid-session"));
        rows
    }
}
