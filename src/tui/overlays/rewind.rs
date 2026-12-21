//! `/rewind`: the sessions on this machine, and the turns of this one.
//!
//! Both lists are reads of things that exist: `SessionStore::list` is the same
//! listing `memnoth session list` prints, and the Turns tab is this session's
//! own transcript, already on screen.
//!
//! What was removed, and why: a Checkpoints tab (nothing creates a checkpoint,
//! so every row in it was invented), a Branches tab (same), and the resume /
//! delete / pin keys (no key here could perform them — deleting a session
//! file from a picker with no confirmation is the opposite of safe).
//!
//! Copy and edit are back because they can actually be performed: `c` hands the
//! selected turn's whole text to the system clipboard, and `e` refills the
//! composer with a turn the person typed. Neither gestures at a feature that
//! is not there: a non-`you` turn is refused in words rather than silently
//! ignored. Sending an edited message cuts the session back to just before the
//! original, after saving the whole conversation as a fork, so the model never
//! reads the old answer beside the new question and nothing is lost. `f` starts
//! a new conversation from a `you` turn: it keeps that turn and everything
//! before it, and the session is switched in place the way `/sessions` does.
//!
//! The Sessions tab only lists; opening one is `/sessions` or
//! `memnoth --resume <name>`. Only the run loop may swap the session it is
//! recording, which is why `f` hands its pick to the loop instead of switching
//! from here.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Tabs, Wrap};

use crate::session::SessionStore;
use crate::tui::app::{App, EntryRole, PendingEdit};
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};

/// A selected row is ink, not a fill: accent foreground plus bold, so no orange
/// band covers the text. Selection must still read with NO_COLOR, where every
/// token is Reset: reverse video is kept only for that no-colour branch, so the
/// cursor is never a fill and never disappears when the colours go.
fn selection(t: Tokens) -> Style {
    if t.colored() {
        Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::REVERSED)
    }
}

/// The turn's role word is drawn literally (`error`, `tool failed`, …), so
/// colour is a redundant cue that may disappear entirely under NO_COLOR.
fn role_color(role: &str, t: Tokens) -> Color {
    match role {
        "error" | "tool failed" => t.error,
        "tool done" => t.success,
        "you" | "answer" => t.text,
        _ => t.muted,
    }
}

#[derive(Debug, Default)]
pub struct RewindOverlay {
    visible: bool,
    tabs: Vec<RewindTab>,
    active_tab: usize,
    /// Sessions on disk, newest first.
    sessions: Vec<SessionEntry>,
    /// This session's transcript, oldest first.
    turns: Vec<TurnEntry>,
    /// Why a list is empty, when the reason is worth saying.
    note: Option<String>,
    selected: usize,
    list_state: ListState,
    detail_view: bool,
    detail_content: String,
    /// The last `c` / `e` outcome, drawn in the footer in place of the key
    /// hints. Cleared by the next key, so it is a receipt, not a permanent
    /// line, and never the only signal: the text says what happened.
    status: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RewindTab {
    Sessions,
    Turns,
}

#[derive(Debug, Clone)]
struct SessionEntry {
    name: String,
    title: String,
    model: String,
    created: String,
    message_count: usize,
    path: String,
    is_current: bool,
}

impl SessionEntry {
    /// The row's identity: the auto-generated title, never a bare `chat-N`.
    fn label(&self) -> String {
        crate::session::display_title(&self.title, &self.name, self.message_count)
    }
}

#[derive(Debug, Clone)]
struct TurnEntry {
    index: usize,
    role: &'static str,
    text: String,
}

impl TurnEntry {
    /// A turn the person typed. The role word is the same one the row draws,
    /// so "can this be edited" and "what does this row say" cannot disagree.
    fn is_user(&self) -> bool {
        self.role == "you"
    }
}

impl RewindOverlay {
    pub fn new() -> Self {
        let mut state = ListState::default();
        state.select(Some(0));
        Self {
            tabs: vec![RewindTab::Sessions, RewindTab::Turns],
            list_state: state,
            ..Default::default()
        }
    }

    /// The tab the cursor is on. `active_tab` is an index so `Tabs` can be
    /// handed it directly; this is the one place that index becomes a variant.
    fn tab(&self) -> RewindTab {
        self.tabs
            .get(self.active_tab)
            .copied()
            .unwrap_or(RewindTab::Sessions)
    }

    /// Read the sessions on disk and this session's transcript.
    fn load(&mut self, app: &App) {
        self.note = None;

        match app.ctx.as_ref() {
            Some(ctx) => {
                let store = SessionStore::new(&ctx.sessions_dir);
                self.sessions = store
                    .list()
                    .into_iter()
                    .map(|summary| SessionEntry {
                        is_current: summary.name == app.name,
                        created: chrono::DateTime::<chrono::Utc>::from_timestamp_millis(
                            summary.created_ms,
                        )
                        .map(|when| when.format("%Y-%m-%d %H:%M UTC").to_string())
                        .unwrap_or_else(|| "unknown".to_string()),
                        name: summary.name,
                        title: summary.title,
                        model: summary.model,
                        message_count: summary.messages,
                        path: summary.path,
                    })
                    .collect();
            }
            None => {
                self.sessions.clear();
                self.note = Some(
                    "no workspace context — the session list lives under the workspace's sessions \
                     directory"
                        .to_string(),
                );
            }
        }

        // This session's own transcript: the same rows the pane is drawing.
        self.turns = app
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| TurnEntry {
                index,
                role: match entry.role {
                    EntryRole::User => "you",
                    EntryRole::Answer => "answer",
                    EntryRole::Error => "error",
                    EntryRole::Info => "info",
                    EntryRole::Tool => "tool",
                    EntryRole::ToolDone => "tool done",
                    EntryRole::ToolFailed => "tool failed",
                    EntryRole::ToolInterrupted => "tool interrupted",
                    EntryRole::Thinking => "thinking",
                    EntryRole::Agent => "agent",
                    EntryRole::Compaction => "compaction",
                },
                text: entry.text.clone(),
            })
            .collect();

        self.clamp();
    }

    fn rows(&self) -> usize {
        match self.tab() {
            RewindTab::Sessions => self.sessions.len(),
            RewindTab::Turns => self.turns.len(),
        }
    }

    fn clamp(&mut self) {
        let len = self.rows();
        if len == 0 {
            self.selected = 0;
            self.list_state.select(None);
        } else {
            self.selected = self.selected.min(len - 1);
            self.list_state.select(Some(self.selected));
        }
    }

    fn select(&mut self, index: usize) {
        if self.rows() == 0 {
            return;
        }
        self.selected = index.min(self.rows() - 1);
        self.list_state.select(Some(self.selected));
    }

    /// The exact text `c` puts on the clipboard, or the reason it cannot.
    ///
    /// The list draws an [`ellipsize`]d row; the clipboard gets the turn whole,
    /// including the lines the row could not show.
    fn copy_text(&self) -> Result<(usize, String), String> {
        if self.tab() != RewindTab::Turns {
            return Err("copy works on the Turns tab — tab to it and pick a turn".to_string());
        }
        match self.turns.get(self.selected) {
            Some(turn) => Ok((turn.index, turn.text.clone())),
            None => Err("no turn is selected — there is nothing to copy".to_string()),
        }
    }

    fn copy_selected(&mut self) {
        let (index, text) = match self.copy_text() {
            Ok(target) => target,
            Err(reason) => {
                self.status = Some(reason);
                return;
            }
        };
        self.status = Some(match crate::auth::copy_to_clipboard(&text) {
            Ok(()) => format!(
                "copied #{} · {} characters to the clipboard",
                index,
                text.chars().count()
            ),
            // The tool's own words: on Linux it names the clipboard programs it
            // looked for, which is the only useful thing to say there.
            Err(error) => format!("clipboard unavailable: {error}"),
        });
    }

    /// The selected `you` turn, or `None` after writing why not to the footer.
    ///
    /// `verb` is the key's word (`edit`, `fork`), so each refusal names what
    /// was refused — a refused key must never look like a dead screen.
    fn picked_user_turn(&mut self, app: &App, verb: &str) -> Option<PendingEdit> {
        if self.tab() != RewindTab::Turns {
            self.status = Some(format!(
                "{verb} works on the Turns tab — tab to it and pick a turn"
            ));
            return None;
        }
        let Some(turn) = self.turns.get(self.selected) else {
            self.status = Some(format!("no turn is selected — there is nothing to {verb}"));
            return None;
        };
        if !turn.is_user() {
            self.status = Some(format!(
                "only a `you` turn can be picked to {verb} — #{} is `{}`",
                turn.index, turn.role
            ));
            return None;
        }
        // Which message this is in the session file: found again by text and
        // by how many identical `you` lines came before it (see
        // `saved_turn_of` in `tui/mod.rs`).
        let occurrence = app.entries[..turn.index.min(app.entries.len())]
            .iter()
            .filter(|entry| entry.role == EntryRole::User && entry.text == turn.text)
            .count();
        Some(PendingEdit {
            entry: turn.index,
            text: turn.text.clone(),
            occurrence,
        })
    }

    /// `e`: hand a `you` turn back to the composer. The next submit cuts the
    /// session back to just before it (`edit_cut` in `tui/mod.rs`).
    fn edit_selected(&mut self, app: &mut App) -> Option<OverlayAction> {
        let picked = self.picked_user_turn(app, "edit")?;
        // Replacing the composer would delete a half-written line without a
        // word; an edit key is not worth losing a draft over.
        if !app.input.is_empty() {
            self.status = Some(format!(
                "the composer holds a draft — send or clear it before editing #{}",
                picked.entry
            ));
            return None;
        }
        app.input = picked.text.clone();
        app.cursor = app.input.chars().count();
        // Offers under the last answer described that answer, not this line.
        app.clear_follow_ups();
        app.pending_edit = Some(picked);
        Some(OverlayAction::Close)
    }

    /// `f`: start a new conversation from a `you` turn. The run loop writes the
    /// fork and opens it (`fork_at` in `tui/mod.rs`); this conversation is left
    /// as it is.
    fn fork_selected(&mut self, app: &mut App) -> Option<OverlayAction> {
        let picked = self.picked_user_turn(app, "fork")?;
        app.pending_fork = Some(picked);
        Some(OverlayAction::Close)
    }

    fn open_detail(&mut self) {
        self.detail_view = true;
        self.detail_content = match self.tab() {
            RewindTab::Sessions => match self.sessions.get(self.selected) {
                Some(session) => format!(
                    "{}\n\nmodel      {}\ncreated    {}\nmessages   {}\nfile       {}\n\n{}",
                    session.name,
                    if session.model.is_empty() {
                        "unknown (the file did not parse)"
                    } else {
                        session.model.as_str()
                    },
                    session.created,
                    session.message_count,
                    session.path,
                    if session.is_current {
                        "this is the session you are in."
                    } else {
                        "open it from a shell: `mn --resume <name>`.\n\
                         A session cannot be switched from inside one — the file being \
                         recorded is this one."
                    }
                ),
                None => "nothing selected".to_string(),
            },
            RewindTab::Turns => match self.turns.get(self.selected) {
                Some(turn) => format!("#{} · {}\n\n{}", turn.index, turn.role, turn.text),
                None => "nothing selected".to_string(),
            },
        };
    }

    /// A line explaining a screen that has no rows.
    fn state_text(&self) -> String {
        if let Some(note) = &self.note {
            return note.clone();
        }
        match self.tab() {
            RewindTab::Sessions => {
                "no sessions on disk yet — this one is written when its first answer lands"
                    .to_string()
            }
            RewindTab::Turns => "this session has no turns yet".to_string(),
        }
    }

    fn render_sessions(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let items: Vec<ListItem> = self
            .sessions
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let selected = i == self.selected;
                let row = if selected {
                    selection(t)
                } else {
                    Style::default()
                };
                // `● here` names the session this process is recording. It is
                // the current actionable marker, the one thing accent colours.
                let mark_style = if s.is_current { row.fg(t.accent) } else { row };
                let muted_style = if selected {
                    row
                } else {
                    Style::default().fg(t.muted)
                };

                let current_mark = if s.is_current { " ● here" } else { "" };
                // A person-chosen name stays visible as a subordinate fact;
                // generated `chat-N` filenames never take the title's place.
                let named = !s.name.is_empty()
                    && s.name != crate::session::DEFAULT_SESSION
                    && !crate::session::is_generated_chat_name(&s.name)
                    && s.label() != s.name;
                let lines = vec![
                    Line::from(vec![
                        Span::styled(s.label(), row),
                        Span::styled(current_mark, mark_style),
                        Span::styled(format!("  ({} msgs)", s.message_count), muted_style),
                    ]),
                    Line::from(vec![
                        Span::raw("    "),
                        Span::styled(
                            {
                                let mut facts = String::new();
                                if named {
                                    facts.push_str(&s.name);
                                    facts.push_str("  ");
                                }
                                facts.push_str(&s.created);
                                facts.push_str("  ");
                                facts.push_str(if s.model.is_empty() {
                                    "unreadable"
                                } else {
                                    s.model.as_str()
                                });
                                facts
                            },
                            muted_style,
                        ),
                    ]),
                ];
                ListItem::new(lines).style(row)
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.border))
                    .title(format!(" Sessions ({}) ", self.sessions.len())),
            )
            .highlight_style(selection(t).add_modifier(Modifier::BOLD));
        frame.render_stateful_widget(list, area, &mut self.list_state);
    }

    fn render_turns(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let items: Vec<ListItem> = self
            .turns
            .iter()
            .enumerate()
            .map(|(i, turn)| {
                let selected = i == self.selected;
                let row = if selected {
                    selection(t)
                } else {
                    Style::default()
                };
                let role_color = role_color(turn.role, t);

                // One drawn row per entry: a wrapped line would make the
                // selection highlight meaningless.
                let lines = vec![Line::from(vec![
                    Span::styled(
                        format!("#{} ", turn.index),
                        if selected {
                            row
                        } else {
                            Style::default().fg(t.muted)
                        },
                    ),
                    Span::styled(
                        format!("[{}] ", turn.role),
                        row.patch(Style::default().fg(role_color).add_modifier(Modifier::BOLD)),
                    ),
                    Span::styled(
                        ellipsize(&turn.text, 100),
                        if selected {
                            row
                        } else {
                            Style::default().fg(t.text)
                        },
                    ),
                ])];
                ListItem::new(lines).style(row)
            })
            .collect();

        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.border))
                    .title(format!(" This Session's Turns ({}) ", self.turns.len())),
            )
            .highlight_style(selection(t).add_modifier(Modifier::BOLD));
        frame.render_stateful_widget(list, area, &mut self.list_state);
    }
}

impl Overlay for RewindOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Rewind
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.active_tab = 0;
        self.selected = 0;
        self.detail_view = false;
        self.detail_content.clear();
        self.status = None;
    }

    /// Reading needs the app: the session's paths and its transcript.
    fn on_open(&mut self, app: &mut App) {
        self.load(app);
    }

    fn hide(&mut self) {
        self.visible = false;
        self.detail_view = false;
        self.status = None;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // Any key retires the last receipt; `c` / `e` may set a new one below.
        self.status = None;

        match key.code {
            KeyCode::Esc => {
                if self.detail_view {
                    self.detail_view = false;
                    self.detail_content.clear();
                } else {
                    return OverlayAction::Close;
                }
            }
            KeyCode::Tab => {
                if !self.detail_view && !self.tabs.is_empty() {
                    self.active_tab = (self.active_tab + 1) % self.tabs.len();
                    self.selected = 0;
                    self.clamp();
                }
            }
            KeyCode::BackTab => {
                if !self.detail_view && !self.tabs.is_empty() {
                    self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                    self.selected = 0;
                    self.clamp();
                }
            }
            KeyCode::Up => {
                if !self.detail_view && self.selected > 0 {
                    self.select(self.selected - 1);
                }
            }
            KeyCode::Down => {
                if !self.detail_view && self.selected + 1 < self.rows() {
                    self.select(self.selected + 1);
                }
            }
            KeyCode::PageUp => {
                if !self.detail_view {
                    self.select(self.selected.saturating_sub(10));
                }
            }
            KeyCode::PageDown => {
                if !self.detail_view {
                    self.select(self.selected.saturating_add(10));
                }
            }
            KeyCode::Home => {
                if !self.detail_view {
                    self.select(0);
                }
            }
            KeyCode::End => {
                if !self.detail_view {
                    self.select(self.rows().saturating_sub(1));
                }
            }
            KeyCode::Enter => {
                if !self.detail_view {
                    self.open_detail();
                }
            }
            // `r` rereads both lists. The screen changing is the answer; a
            // transcript line for every press would be noise.
            KeyCode::Char('r') if !ctrl => {
                self.load(app);
                self.detail_view = false;
                self.detail_content.clear();
            }
            KeyCode::Char('c') if !ctrl && !self.detail_view => self.copy_selected(),
            KeyCode::Char('e') if !ctrl && !self.detail_view => {
                if let Some(action) = self.edit_selected(app) {
                    return action;
                }
            }
            KeyCode::Char('f') if !ctrl && !self.detail_view => {
                if let Some(action) = self.fork_selected(app) {
                    return action;
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }

        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        let t = tokens();

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Tabs
                Constraint::Min(0),    // Content
                // Three rows, not two: a bordered box of height two has no
                // interior left, so its hint (and now its status) line was
                // drawn into nothing.
                Constraint::Length(3), // Help / status footer
            ])
            .split(area);

        let tab_titles: Vec<&str> = self
            .tabs
            .iter()
            .map(|tab| match tab {
                RewindTab::Sessions => "Sessions",
                RewindTab::Turns => "Turns",
            })
            .collect();
        let tabs = Tabs::new(tab_titles)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(t.border))
                    .title(" Rewind "),
            )
            .select(self.active_tab)
            .style(Style::default().fg(t.muted))
            .highlight_style(selection(t).add_modifier(Modifier::BOLD));
        frame.render_widget(tabs, chunks[0]);

        if self.detail_view {
            let detail = Paragraph::new(self.detail_content.clone())
                .style(Style::default().fg(t.text))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(t.border))
                        .title(" Detail "),
                )
                .wrap(Wrap { trim: false });
            frame.render_widget(detail, chunks[1]);
        } else if self.rows() == 0 {
            let note = Paragraph::new(self.state_text())
                .style(Style::default().fg(t.muted))
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(t.border))
                        .title(match self.tab() {
                            RewindTab::Sessions => " Sessions ",
                            RewindTab::Turns => " This Session's Turns ",
                        }),
                )
                .wrap(Wrap { trim: true });
            frame.render_widget(note, chunks[1]);
        } else {
            match self.tab() {
                RewindTab::Sessions => self.render_sessions(frame, chunks[1]),
                RewindTab::Turns => self.render_turns(frame, chunks[1]),
            }
        }

        // The footer is one line: a status replaces the hints it is answering,
        // and the next key brings the hints back.
        let (footer, footer_style) = match (self.detail_view, self.status.as_deref()) {
            (true, _) => ("esc: back".to_string(), Style::default().fg(t.muted)),
            (false, Some(status)) => (status.to_string(), Style::default().fg(t.text)),
            (false, None) => (
                "↑↓: move · enter: detail · c: copy · e: edit · f: fork · tab: next tab · r: reread · esc: close"
                    .to_string(),
                Style::default().fg(t.muted),
            ),
        };
        let help = Paragraph::new(footer).style(footer_style).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(t.border)),
        );
        frame.render_widget(help, chunks[2]);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("/rewind", "Sessions on disk, and this session's turns"),
            ("Tab / Shift+Tab", "Switch Sessions / Turns"),
            ("↑/↓", "Move"),
            ("Enter", "Detail"),
            ("C", "Copy the selected turn's text"),
            ("E", "Edit a `you` turn in the composer"),
            ("F", "Fork a new conversation from a `you` turn"),
            ("R", "Reread"),
            ("Esc", "Close / back from detail"),
        ]
    }
}

/// One drawn line, cut to the pane's width.
fn ellipsize(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        return line.to_string();
    }
    let mut out: String = line.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(index: usize, role: &'static str, text: &str) -> TurnEntry {
        TurnEntry {
            index,
            role,
            text: text.to_string(),
        }
    }

    #[test]
    fn only_the_tabs_this_overlay_can_fill_exist() {
        let overlay = RewindOverlay::new();
        assert_eq!(
            overlay.tabs,
            vec![RewindTab::Sessions, RewindTab::Turns],
            "checkpoints and branches were invented by the old screen"
        );
    }

    #[test]
    fn an_empty_session_list_is_words_not_an_empty_table() {
        let overlay = RewindOverlay::new();
        assert!(overlay.state_text().contains("no sessions on disk"));
    }

    /// The overlay opens on Sessions — the tab with rows a person can act on —
    /// so a test about turns has to say which tab it is looking at.
    fn on_turns(turns: Vec<TurnEntry>) -> RewindOverlay {
        let mut overlay = RewindOverlay::new();
        overlay.active_tab = overlay
            .tabs
            .iter()
            .position(|tab| *tab == RewindTab::Turns)
            .expect("a Turns tab exists");
        overlay.turns = turns;
        overlay.clamp();
        overlay
    }

    #[test]
    fn turns_come_from_the_transcript_that_is_on_screen() {
        let mut overlay = on_turns(vec![
            turn(0, "you", "/help"),
            turn(1, "answer", "the commands are below"),
        ]);
        overlay.select(1);
        overlay.open_detail();
        assert!(overlay.detail_view);
        assert!(overlay.detail_content.contains("the commands are below"));
        assert!(overlay.detail_content.contains("answer"));
    }

    #[test]
    fn selection_stops_at_the_last_row() {
        let mut overlay = on_turns(vec![turn(0, "you", "a"), turn(1, "you", "b")]);
        overlay.select(7);
        assert_eq!(overlay.selected, 1);
        overlay.select(0);
        assert_eq!(overlay.selected, 0);
    }

    #[test]
    fn a_title_with_a_newline_still_draws_one_row() {
        assert_eq!(ellipsize("first line\nsecond", 40), "first line");
        assert_eq!(ellipsize("abcdef", 4), "abc…");
    }

    #[test]
    fn selection_stays_visible_without_colour() {
        let plain = selection(Tokens::for_palette(crate::tui::theme::Palette::NoColor));
        assert_eq!(plain.fg, None);
        assert_eq!(plain.bg, None);
        assert!(
            plain.add_modifier.contains(Modifier::REVERSED),
            "reverse video is the only thing marking the row when colour is gone"
        );

        let t = Tokens::for_palette(crate::tui::theme::Palette::Dark);
        let themed = selection(t);
        // Ink-only: accent foreground + bold, never a selected_bg band.
        assert_eq!(
            themed.fg,
            Some(t.accent),
            "selection is accent ink, not near-black selected_fg"
        );
        assert_eq!(themed.bg, None, "a selected row must have no fill");
        assert!(
            themed.add_modifier.contains(Modifier::BOLD),
            "bold carries the selection in ink"
        );
    }

    #[test]
    fn turn_roles_are_semantic_and_never_the_only_signal() {
        let plain = Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        for role in ["you", "answer", "error", "tool", "tool done", "tool failed"] {
            assert_eq!(
                role_color(role, plain),
                Color::Reset,
                "{role} must have no colour under NO_COLOR"
            );
        }

        let t = Tokens::for_palette(crate::tui::theme::Palette::Dark);
        assert_eq!(role_color("error", t), t.error);
        assert_eq!(role_color("tool failed", t), t.error);
        assert_eq!(role_color("tool done", t), t.success);
        assert_eq!(role_color("you", t), t.text);
        assert_eq!(role_color("answer", t), t.text);
        assert_eq!(role_color("tool", t), t.muted);
    }

    fn draw(overlay: &mut RewindOverlay, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
        let app = App::new("s", false);
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("draw must not fail");
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    /// Failure and completion are written out, not encoded in a colour, so a
    /// reader with every token Reset still knows what each turn was.
    #[test]
    fn turn_roles_are_written_out_in_the_rendered_frame() {
        let mut overlay = on_turns(vec![
            turn(0, "error", "the model refused"),
            turn(1, "tool failed", "exit code 1"),
            turn(2, "tool done", "ok"),
        ]);
        overlay.visible = true;
        let text = draw(&mut overlay, 90, 20);
        assert!(text.contains("[error]"), "{text}");
        assert!(text.contains("[tool failed]"), "{text}");
        assert!(text.contains("[tool done]"), "{text}");
        assert!(text.contains("the model refused"), "{text}");
    }

    #[test]
    fn session_rows_keep_their_facts_in_words() {
        let mut overlay = RewindOverlay::new();
        overlay.visible = true;
        overlay.sessions.push(SessionEntry {
            name: "demo".into(),
            title: String::new(),
            model: String::new(),
            created: "2026-11-23 10:00 UTC".into(),
            message_count: 2,
            path: "/tmp/demo.json".into(),
            is_current: true,
        });
        overlay.clamp();
        let text = draw(&mut overlay, 90, 20);
        assert!(text.contains("demo"), "{text}");
        assert!(text.contains("here"), "{text}");
        assert!(text.contains("2 msgs"), "{text}");
        assert!(text.contains("unreadable"), "{text}");
        assert!(text.contains("2026-11-23 10:00 UTC"), "{text}");
    }

    /// `c` hands the clipboard the turn itself, not the drawn row: the row is
    /// cut at 100 characters and flattened to one line, and a copy of that
    /// would be a copy of the display rather than of the message.
    #[test]
    fn copy_takes_the_selected_turn_whole() {
        let mut overlay = on_turns(vec![
            turn(0, "you", "first"),
            turn(1, "answer", "line one\nline two"),
        ]);
        overlay.select(1);
        assert_eq!(
            overlay.copy_text(),
            Ok((1, "line one\nline two".to_string()))
        );

        overlay.select(0);
        assert_eq!(overlay.copy_text(), Ok((0, "first".to_string())));
    }

    /// Sessions rows are files, not turns: there is no text to copy, and the
    /// footer says so instead of copying a name the person did not pick.
    #[test]
    fn copy_off_the_turns_tab_is_refused_in_words() {
        let overlay = RewindOverlay::new();
        let reason = overlay.copy_text().expect_err("sessions are not copyable");
        assert!(reason.contains("Turns tab"), "{reason}");
    }

    #[test]
    fn edit_on_a_turn_the_person_did_not_type_is_refused_in_words() {
        let mut overlay = on_turns(vec![turn(0, "answer", "the model said this")]);
        overlay.visible = true;
        let mut app = App::new("s", false);

        let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('e')), &mut app);

        assert!(
            matches!(action, OverlayAction::None),
            "the screen stays open"
        );
        assert!(
            app.input.is_empty(),
            "a refusal must not touch the composer"
        );
        let status = overlay
            .status
            .as_deref()
            .expect("a refused key writes why it refused");
        assert!(status.contains("only a `you` turn"), "{status}");
        assert!(
            status.contains("answer"),
            "the status names the role: {status}"
        );
    }

    #[test]
    fn edit_puts_the_selected_message_into_the_composer() {
        let mut overlay = on_turns(vec![turn(0, "you", "explain the parser\nplease")]);
        overlay.visible = true;
        let mut app = App::new("s", false);

        let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('e')), &mut app);

        assert!(
            matches!(action, OverlayAction::Close),
            "the composer is behind the overlay, so the overlay gets out of the way"
        );
        assert_eq!(app.input, "explain the parser\nplease");
        assert_eq!(
            app.cursor,
            app.input.chars().count(),
            "the cursor sits at the end of the restored text"
        );
        assert!(overlay.status.is_none(), "a rescued turn needs no warning");
        assert_eq!(
            app.pending_edit
                .as_ref()
                .map(|edit| (edit.entry, edit.occurrence)),
            Some((0, 0)),
            "the next submit knows which message it replaces"
        );
    }

    /// An edit replaces what is in the composer, so a draft is the one thing
    /// this key must not silently eat.
    #[test]
    fn edit_never_replaces_a_draft() {
        let mut overlay = on_turns(vec![turn(0, "you", "an old message")]);
        overlay.visible = true;
        let mut app = App::new("s", false);
        app.input = "half a thought".to_string();
        app.cursor = 4;

        let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('e')), &mut app);

        assert!(matches!(action, OverlayAction::None));
        assert_eq!(app.input, "half a thought");
        assert_eq!(app.cursor, 4);
        let status = overlay
            .status
            .as_deref()
            .expect("the refusal is written out");
        assert!(status.contains("draft"), "{status}");
    }

    #[test]
    fn fork_hands_the_picked_message_to_the_run_loop() {
        let mut overlay = on_turns(vec![turn(0, "you", "try it another way")]);
        overlay.visible = true;
        let mut app = App::new("s", false);
        app.input = "a draft".to_string();

        let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('f')), &mut app);

        assert!(matches!(action, OverlayAction::Close));
        assert_eq!(
            app.pending_fork.as_ref().map(|pick| pick.text.as_str()),
            Some("try it another way")
        );
        assert_eq!(app.input, "a draft", "a fork leaves the composer alone");
        assert!(app.pending_edit.is_none());
    }

    #[test]
    fn fork_on_a_turn_the_person_did_not_type_is_refused_in_words() {
        let mut overlay = on_turns(vec![turn(0, "answer", "the model said this")]);
        overlay.visible = true;
        let mut app = App::new("s", false);

        let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('f')), &mut app);

        assert!(matches!(action, OverlayAction::None));
        assert!(app.pending_fork.is_none());
        let status = overlay
            .status
            .as_deref()
            .expect("the refusal is written out");
        assert!(status.contains("to fork"), "{status}");
    }

    #[test]
    fn the_copy_receipt_is_drawn_where_the_hints_were() {
        let mut overlay = on_turns(vec![turn(0, "you", "/help")]);
        overlay.visible = true;
        overlay.status = Some("copied #0 · 5 characters to the clipboard".into());

        let text = draw(&mut overlay, 90, 20);

        assert!(text.contains("copied #0"), "{text}");
        assert!(
            !text.contains("r: reread"),
            "the receipt takes the footer line the hints were on: {text}"
        );
    }
}
