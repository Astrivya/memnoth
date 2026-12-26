//! Focus overlay: one child owns the composer.
//!
//! Child transcript, `composer -> <agent>` target chip, per-child draft and
//! scroll, `Esc` back to the exact parent state, `Tab`/`Shift+Tab` sibling
//! cycling, `Ctrl+↑` parent.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::tui::agents::ChildInfo;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};

/// Clip a hint to `width`, backing up to a word boundary when one exists so a
/// narrow terminal never cuts mid-word. The ellipsis occupies the last cell.
fn clip_line(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if text.chars().count() <= width {
        return text.to_string();
    }
    let keep = width.saturating_sub(1);
    let byte_limit = text
        .char_indices()
        .nth(keep)
        .map(|(index, _)| index)
        .unwrap_or(text.len());
    let prefix = &text[..byte_limit];
    let boundary = prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map(|(index, _)| index)
        .filter(|index| *index > 0);
    let value = match boundary {
        Some(index) => &text[..index],
        None => prefix,
    };
    format!("{}…", value.trim_end())
}

/// Visual tone for one transcript row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Accent,
    Success,
    Error,
    Warning,
    Muted,
}

fn tone_style(tone: Tone, t: crate::tui::theme::Tokens) -> Style {
    match tone {
        Tone::Accent => Style::default().fg(t.accent),
        Tone::Success => Style::default().fg(t.success),
        Tone::Error => Style::default().fg(t.error),
        Tone::Warning => Style::default().fg(t.warning),
        Tone::Muted => Style::default().fg(t.muted),
    }
}

/// One normalized row of the child's activity feed. The raw log stays intact;
/// this is presentation only, so a tool error reads as an error row instead of
/// a wall of monospaced prose.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActivityRow {
    glyph: &'static str,
    label: String,
    body: String,
    tone: Tone,
}

fn normalize_activity_line(line: &str) -> ActivityRow {
    let (raw_head, raw_body) = if let Some((head, body)) = line.split_once('\t') {
        (head, body)
    } else if let Some((head, body)) = line.split_once(':') {
        (head, body)
    } else {
        ("", line)
    };
    let event = raw_head.trim().to_ascii_lowercase();
    let body = raw_body.trim().to_string();
    match event.as_str() {
        "tool" | "tool.use" | "tool_use" => ActivityRow {
            glyph: "▸",
            label: "tool".to_string(),
            body,
            tone: Tone::Accent,
        },
        "done" | "tool.done" | "tool_done" | "completed" => ActivityRow {
            glyph: "✓",
            label: "done".to_string(),
            body,
            tone: Tone::Success,
        },
        "error" | "failed" | "failure" | "run.failed" => ActivityRow {
            glyph: "✗",
            label: "error".to_string(),
            body,
            tone: Tone::Error,
        },
        "returned" | "result" | "run.done" | "finished" => ActivityRow {
            glyph: "◆",
            label: "result".to_string(),
            body,
            tone: Tone::Success,
        },
        "start" | "started" | "spawn" | "run.start" | "run.spawn" => ActivityRow {
            glyph: "●",
            label: "start".to_string(),
            body,
            tone: Tone::Accent,
        },
        "steer" | "steered" | "steer.recorded" => ActivityRow {
            glyph: "↳",
            label: "steer".to_string(),
            body,
            tone: Tone::Warning,
        },
        "attention" | "question" | "attention.queued" | "permission" => ActivityRow {
            glyph: "!",
            label: "notice".to_string(),
            body,
            tone: Tone::Warning,
        },
        "run.cancelled" | "cancelled" | "stopped" => ActivityRow {
            glyph: "■",
            label: "stopped".to_string(),
            body,
            tone: Tone::Warning,
        },
        "" => ActivityRow {
            glyph: "·",
            label: String::new(),
            body,
            tone: if raw_body.trim_start().starts_with("returned:") {
                Tone::Success
            } else {
                Tone::Muted
            },
        },
        other => ActivityRow {
            glyph: "·",
            label: clip_line(other, 12),
            body,
            tone: Tone::Muted,
        },
    }
}

fn activity_line(row: ActivityRow, t: crate::tui::theme::Tokens) -> Line<'static> {
    let mut spans = vec![Span::styled(
        format!("{} ", row.glyph),
        tone_style(row.tone, t),
    )];
    if !row.label.is_empty() {
        spans.push(Span::styled(
            format!("{:<8}", row.label),
            tone_style(row.tone, t).add_modifier(Modifier::BOLD),
        ));
    }
    let body_style = match row.tone {
        Tone::Error => Style::default().fg(t.error),
        Tone::Muted => Style::default().fg(t.muted),
        _ => Style::default().fg(t.text),
    };
    spans.push(Span::styled(row.body, body_style));
    Line::from(spans)
}

/// Focus: one child agent with its transcript and composer target chip.
#[derive(Debug)]
pub struct AgentFocus {
    visible: bool,
    child: Option<ChildInfo>,
    transcript: Vec<String>,
    /// Lines scrolled up from the newest row. `0` follows the tail.
    scroll: usize,
    /// Per-child draft text, kept when the view switches siblings.
    drafts: HashMap<String, String>,
    /// Per-child scroll offset, kept beside the draft.
    scrolls: HashMap<String, usize>,
    /// The parent composer state as it was when Focus opened, so `Esc`
    /// returns to exactly what was there — input, cursor, and scroll.
    saved_parent: Option<(String, usize, usize)>,
    /// Clamped maximum scroll and visible body height from the last draw.
    max_scroll: usize,
    body_height: usize,
}

impl AgentFocus {
    pub fn new() -> Self {
        Self {
            visible: false,
            child: None,
            transcript: Vec::new(),
            scroll: 0,
            drafts: HashMap::new(),
            scrolls: HashMap::new(),
            saved_parent: None,
            max_scroll: 0,
            body_height: 1,
        }
    }

    pub fn transcript(&self) -> &[String] {
        &self.transcript
    }

    pub fn with_child(mut self, child: ChildInfo) -> Self {
        self.child = Some(child);
        self
    }

    /// The draft for the child in view; empty when none was typed.
    fn draft(&self) -> String {
        self.child
            .as_ref()
            .and_then(|child| self.drafts.get(&child.agent_id).cloned())
            .unwrap_or_default()
    }

    /// Keep the current draft and scroll before the view moves.
    fn stash(&mut self) {
        if let Some(child) = &self.child {
            let draft = self.draft();
            self.drafts.insert(child.agent_id.clone(), draft);
            self.scrolls.insert(child.agent_id.clone(), self.scroll);
        }
    }

    /// Load one child: its roster row, its transcript from the JSONL, and the
    /// draft and scroll that child had before.
    fn load(&mut self, app: &mut App, id: &str) {
        self.transcript.clear();
        let rows = crate::tui::agents::roster(app);
        self.child = rows.into_iter().find(|child| child.agent_id == id);
        self.scroll = self.scrolls.get(id).copied().unwrap_or_default();
        let Some(child) = self.child.as_ref() else {
            self.transcript
                .push("this run is no longer in the roster".to_string());
            return;
        };
        if child.remote {
            // The provider owns this run; the mirrored activity is its
            // transcript on this side. Never print "no delegator" here.
            self.transcript = child.activity.clone();
            if self.transcript.is_empty() {
                self.transcript
                    .push("waiting for the child's first report".to_string());
            }
            return;
        }
        let Some(delegator) = app.delegator.as_ref() else {
            self.transcript.push("no delegator".to_string());
            return;
        };
        match delegator.read_log(id) {
            Ok(events) => {
                for event in &events {
                    self.transcript
                        .push(format!("{}\t{}", event.event, event.detail));
                }
            }
            Err(error) => self.transcript.push(format!("cannot read log: {error}")),
        }
        if self.transcript.is_empty() {
            self.transcript
                .push("no events yet — the run is pending, no executor has driven it".to_string());
        }
    }

    /// Siblings: children with the same parent, in spawn order.
    fn siblings(&self, app: &App) -> Vec<ChildInfo> {
        let Some(current) = &self.child else {
            return Vec::new();
        };
        let parent = current.parent_id.as_deref();
        let mut rows: Vec<ChildInfo> = crate::tui::agents::roster(app)
            .into_iter()
            .filter(|row| row.parent_id.as_deref() == parent)
            .collect();
        rows.sort_by_key(|row| row.spawn_seq);
        rows
    }

    fn move_sibling(&mut self, app: &mut App, forward: bool) {
        let Some(current) = self.child.clone() else {
            return;
        };
        let siblings = self.siblings(app);
        if siblings.len() < 2 {
            return;
        }
        let Some(index) = siblings
            .iter()
            .position(|row| row.agent_id == current.agent_id)
        else {
            return;
        };
        let next = if forward {
            (index + 1) % siblings.len()
        } else if index == 0 {
            siblings.len() - 1
        } else {
            index - 1
        };
        self.stash();
        let id = siblings[next].agent_id.clone();
        self.load(app, &id);
    }

    /// Restore the parent composer exactly as it was when Focus opened.
    fn restore_parent(&self, app: &mut App) {
        if let Some((input, cursor, scroll)) = &self.saved_parent {
            app.input = input.clone();
            app.cursor = *cursor;
            app.scroll = *scroll;
        }
    }

    fn scroll_older(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_add(lines).min(self.max_scroll);
    }

    fn scroll_newer(&mut self, lines: usize) {
        self.scroll = self.scroll.saturating_sub(lines);
    }
}

impl Default for AgentFocus {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay for AgentFocus {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Focus
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn on_open(&mut self, app: &mut App) {
        if self.saved_parent.is_none() {
            self.saved_parent = Some((app.input.clone(), app.cursor, app.scroll));
        }

        let rows = crate::tui::agents::roster(app);
        let chosen = app
            .focus_agent
            .clone()
            .or_else(|| rows.first().map(|child| child.agent_id.clone()));
        let Some(id) = chosen else {
            app.focus_attention = None;
            self.transcript
                .push("no child runs — /delegate <agent> <task> spawns one".to_string());
            return;
        };
        let stale_attention = app.focus_attention.as_ref().is_some_and(|attention_id| {
            !app.delegator.as_ref().is_some_and(|delegator| {
                delegator
                    .attention()
                    .iter()
                    .any(|request| request.id == *attention_id && request.run_id == id)
            })
        });
        if stale_attention {
            app.focus_attention = None;
        }
        self.load(app, &id);
    }

    fn on_tick(&mut self, app: &mut App) {
        let Some(id) = self.child.as_ref().map(|child| child.agent_id.clone()) else {
            return;
        };
        // A live child updates in place; a settled one only needs a reload when
        // its status or usage changed.
        let before = self.child.as_ref().map(|child| (child.status, child.usage));
        let scroll = self.scroll;
        self.load(app, &id);
        let after = self.child.as_ref().map(|child| (child.status, child.usage));
        self.scroll = if before == after { scroll } else { 0 };
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.restore_parent(app);
                app.focus_attention = None;
                OverlayAction::Close
            }
            KeyCode::Enter => {
                // Sending the draft steers the child: the note lands in its
                // log, and the draft clears for the next one.
                let draft = self.draft();
                let trimmed = draft.trim().to_string();
                if !trimmed.is_empty() && self.child.as_ref().is_some_and(|child| child.remote) {
                    self.transcript
                        .push("read-only run — its provider owns the child".to_string());
                } else if !trimmed.is_empty()
                    && let Some(child) = self.child.clone()
                    && let Some(delegator) = app.delegator.as_mut()
                {
                    match delegator.steer(&child.agent_id, &trimmed) {
                        Ok(()) => {
                            if let Some(attention_id) = app.focus_attention.take()
                                && delegator.attention().iter().any(|request| {
                                    request.id == attention_id && request.run_id == child.agent_id
                                })
                            {
                                let _ = delegator.take_attention(&attention_id);
                            }
                            self.stash_draft_clear(app);
                        }
                        Err(error) => {
                            self.transcript.push(format!("steer failed: {error}"));
                        }
                    }
                }
                OverlayAction::None
            }
            KeyCode::Backspace => {
                let mut draft = self.draft();
                draft.pop();
                self.set_draft(draft);
                OverlayAction::None
            }
            KeyCode::Tab => {
                self.move_sibling(app, true);
                OverlayAction::None
            }
            KeyCode::BackTab => {
                self.move_sibling(app, false);
                OverlayAction::None
            }
            KeyCode::Up if ctrl => {
                // Parent: the run that spawned this one, or the root.
                if let Some(parent_id) = self
                    .child
                    .as_ref()
                    .and_then(|child| child.parent_id.clone())
                {
                    self.stash();
                    self.load(app, &parent_id);
                }
                OverlayAction::None
            }
            KeyCode::Up => {
                // Scroll is an offset from the bottom: up walks into history.
                self.scroll_older(1);
                OverlayAction::None
            }
            KeyCode::Down => {
                self.scroll_newer(1);
                OverlayAction::None
            }
            KeyCode::PageUp => {
                self.scroll_older(self.body_height.max(1));
                OverlayAction::None
            }
            KeyCode::PageDown => {
                self.scroll_newer(self.body_height.max(1));
                OverlayAction::None
            }
            KeyCode::Home => {
                self.scroll = self.max_scroll;
                OverlayAction::None
            }
            KeyCode::End => {
                self.scroll = 0;
                OverlayAction::None
            }
            KeyCode::Char('x') if !ctrl => {
                // Stop this child only; parent and siblings keep running.
                if let Some(child) = self.child.clone()
                    && let Some(delegator) = app.delegator.as_mut()
                {
                    match delegator.stop_one(&child.agent_id) {
                        Ok(true) => {
                            self.transcript.push(format!(
                                "stopped {} — parent and siblings untouched",
                                child.agent_id
                            ));
                        }
                        Ok(false) => self
                            .transcript
                            .push(format!("{} is already stopped", child.agent_id)),
                        Err(error) => self.transcript.push(format!("stop failed: {error}")),
                    }
                    self.load(app, &child.agent_id);
                }
                OverlayAction::None
            }
            KeyCode::Char('r') if !ctrl => {
                if let Some(child) = self.child.clone()
                    && let Some(delegator) = app.delegator.as_mut()
                {
                    match delegator.revive(&child.agent_id) {
                        Ok(()) => self
                            .transcript
                            .push(format!("revived {} — log and history kept", child.agent_id)),
                        Err(error) => self.transcript.push(format!("revive failed: {error}")),
                    }
                    self.load(app, &child.agent_id);
                }
                OverlayAction::None
            }
            KeyCode::Char('i') if ctrl => {
                // Interrupt: the whole subtree stops, not one child.
                if let Some(child) = self.child.clone()
                    && let Some(delegator) = app.delegator.as_mut()
                {
                    match delegator.cancel(&child.agent_id) {
                        Ok(stopped) => self.transcript.push(format!(
                            "interrupted {} — {stopped} run(s) stopped",
                            child.agent_id
                        )),
                        Err(error) => self.transcript.push(format!("interrupt failed: {error}")),
                    }
                    self.load(app, &child.agent_id);
                }
                OverlayAction::None
            }
            KeyCode::Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                let mut draft = self.draft();
                draft.push(ch);
                self.set_draft(draft);
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn handle_mouse(&mut self, mouse: MouseEvent, _app: &mut App) -> OverlayAction {
        match mouse.kind {
            MouseEventKind::ScrollUp => self.scroll_older(3),
            MouseEventKind::ScrollDown => self.scroll_newer(3),
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = crate::tui::theme::tokens();
        crate::tui::theme::clear_with(frame, area, t.surface);
        if area.width < 8 || area.height < 4 {
            return;
        }
        let pad_x = if area.width >= 20 { 2 } else { 0 };
        let pad_y = if area.height >= 8 { 1 } else { 0 };
        let inner = Rect {
            x: area.x + pad_x,
            y: area.y + pad_y,
            width: area.width.saturating_sub(pad_x * 2),
            height: area.height.saturating_sub(pad_y * 2),
        };

        let status_color = match self.child.as_ref().map(|child| child.status) {
            Some(crate::tui::agents::AgentStatus::Done) => t.success,
            Some(crate::tui::agents::AgentStatus::Failed) => t.error,
            Some(crate::tui::agents::AgentStatus::Running) => t.accent,
            Some(crate::tui::agents::AgentStatus::Waiting) => t.warning,
            _ => t.muted,
        };
        let role = self
            .child
            .as_ref()
            .map(|child| child.role.clone())
            .unwrap_or_else(|| "agent".to_string());

        let mut header: Vec<Line<'static>> = Vec::new();
        match &self.child {
            Some(child) => {
                let status_glyph = child.status.glyph();
                let status_label = child.status.label();
                header.push(Line::from(vec![
                    Span::styled(
                        "◆ ",
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        role.clone(),
                        Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("   {status_glyph} {status_label}"),
                        Style::default().fg(status_color),
                    ),
                    Span::styled(
                        format!("   ·   {}", self.usage_text()),
                        Style::default().fg(t.muted),
                    ),
                ]));
                header.push(Line::from(vec![
                    Span::styled("assignment  ", Style::default().fg(t.muted)),
                    Span::styled(child.task.clone(), Style::default().fg(t.text)),
                ]));
                if let Some(current) = &child.current {
                    header.push(Line::from(vec![
                        Span::styled("now         ", Style::default().fg(t.muted)),
                        Span::styled(current.clone(), Style::default().fg(t.text)),
                    ]));
                }
                let mut meta = vec![format!("run {}", clip_line(&child.agent_id, 18))];
                meta.push(format!("depth {}", child.depth));
                if let Some(model) = &child.model {
                    meta.push(format!("model {}", clip_line(model, 24)));
                }
                if child.remote {
                    meta.push("read-only".to_string());
                } else if child.worktree.is_some() {
                    meta.push("isolated worktree".to_string());
                } else {
                    meta.push("steerable".to_string());
                }
                header.push(Line::from(Span::styled(
                    meta.join("  ·  "),
                    Style::default().fg(t.muted),
                )));
            }
            None => {
                header.push(Line::from(Span::styled(
                    "◆ agent   ·   idle",
                    Style::default().fg(t.muted),
                )));
            }
        }
        let header_height = Paragraph::new(header.clone())
            .wrap(Wrap { trim: true })
            .line_count(inner.width) as u16;
        let header_height = header_height
            .clamp(1, 7)
            .min(inner.height.saturating_sub(2));
        let footer_height = 1u16.min(inner.height.saturating_sub(header_height));
        let composer_height = 3u16.min(inner.height.saturating_sub(header_height + footer_height));
        let body_height = inner
            .height
            .saturating_sub(header_height + composer_height + footer_height)
            .max(1);
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_height),
                Constraint::Length(body_height),
                Constraint::Length(composer_height),
                Constraint::Length(footer_height),
            ])
            .split(inner);
        frame.render_widget(Paragraph::new(header).wrap(Wrap { trim: true }), chunks[0]);

        // Transcript card: a quiet border and event-aware rows make the child
        // read as a real activity feed. Wrapping, scroll offset and line count
        // all use the same Paragraph so PageUp/PageDown and Home/End land on
        // exact visual lines instead of guessing from raw event count.
        let event_count = self.transcript.len();
        let body_block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.border))
            .title(Line::from(vec![
                Span::styled(
                    " activity ",
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!(
                        " {event_count} event{} ",
                        if event_count == 1 { "" } else { "s" }
                    ),
                    Style::default().fg(t.muted),
                ),
            ]));
        let body_inner = body_block.inner(chunks[1]);
        frame.render_widget(body_block, chunks[1]);

        if body_inner.width == 0 || body_inner.height == 0 {
            return;
        }
        let mut transcript: Vec<Line<'static>> = self
            .transcript
            .iter()
            .map(|line| activity_line(normalize_activity_line(line), t))
            .collect();
        if transcript.is_empty() {
            transcript.push(Line::from(Span::styled(
                "waiting for the child's first report",
                Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
            )));
        }
        let paragraph = Paragraph::new(transcript).wrap(Wrap { trim: false });
        let line_count = paragraph.line_count(body_inner.width);
        let max_scroll = line_count.saturating_sub(body_inner.height as usize);
        self.max_scroll = max_scroll;
        self.body_height = (body_inner.height as usize).max(1);
        self.scroll = self.scroll.min(max_scroll);
        let top = max_scroll.saturating_sub(self.scroll);
        frame.render_widget(
            paragraph.scroll(((top.min(u16::MAX as usize)) as u16, 0)),
            body_inner,
        );

        let read_only = self.child.as_ref().is_some_and(|child| child.remote);
        let prompt_color = if read_only { t.muted } else { t.accent };
        let separator = Line::from(Span::styled(
            "─".repeat(chunks[2].width as usize),
            Style::default().fg(t.border),
        ));
        let input_line = if read_only {
            Line::from(vec![
                Span::styled("  ›  ", Style::default().fg(t.border)),
                Span::styled(
                    "read-only run — its provider owns this child; steering is unavailable",
                    Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
                ),
            ])
        } else {
            let draft = self.draft();
            Line::from(vec![
                Span::styled(
                    "  ›  ",
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled(draft, Style::default().fg(t.text)),
                Span::styled("▌", Style::default().fg(prompt_color)),
            ])
        };
        let chip_line = Line::from(vec![
            Span::styled("  ", Style::default().fg(t.muted)),
            Span::styled(self.composer_chip(), Style::default().fg(t.muted)),
        ]);
        let composer = vec![separator, input_line, chip_line];
        frame.render_widget(Paragraph::new(composer), chunks[2]);

        let base_footer = self.footer_hint();
        let footer_text = if self.max_scroll > 0 {
            format!(
                "{base_footer}  ·  rows {}/{}",
                (top + 1).min(line_count.max(1)),
                line_count.max(1)
            )
        } else {
            base_footer.to_string()
        };
        frame.render_widget(
            Paragraph::new(clip_line(&footer_text, chunks[3].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[3],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("Esc/q", "return to exact parent state"),
            ("Tab / Shift+Tab", "sibling"),
            ("Ctrl+↑", "parent"),
            ("↑↓ / PgUp/PgDn", "scroll transcript"),
            ("Home / End", "oldest / newest"),
            ("type + Enter", "steer this child"),
            ("x", "stop"),
            ("r", "revive"),
            ("Ctrl+i", "interrupt subtree"),
        ]
    }
}

impl AgentFocus {
    /// One line for the header: measured or estimated tokens, turns, tools and
    /// active time. A missing value is `—`, never a fabricated zero.
    fn usage_text(&self) -> String {
        let Some(child) = &self.child else {
            return "usage —".to_string();
        };
        let mut parts = Vec::new();
        if let Some(usage) = child.usage {
            parts.push(format!(
                "{}{} tok",
                if usage.estimated { "~" } else { "" },
                crate::tui::app::compact_tokens(usage.tokens)
            ));
            parts.push(format!("{} turns", usage.turns));
            parts.push(format!("{} tools", usage.tool_calls));
        }
        if let Some(started) = child.started_ms {
            let end = child.finished_ms.unwrap_or_else(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
                    .unwrap_or(started)
            });
            let ms = end.saturating_sub(started).max(0);
            parts.push(if ms < 1_000 {
                format!("{ms}ms")
            } else if ms < 60_000 {
                format!("{:.1}s", ms as f64 / 1_000.0)
            } else {
                format!("{}m {:02}s", ms / 60_000, (ms / 1_000) % 60)
            });
        }
        if parts.is_empty() {
            "usage —".to_string()
        } else {
            parts.join(" · ")
        }
    }

    fn composer_chip(&self) -> String {
        match &self.child {
            Some(child) if child.remote => format!("read-only · {}", child.role),
            Some(child) => format!("message · {}", child.role),
            None => "no child selected".to_string(),
        }
    }

    /// One short line of the keys that matter in this view; the full key list
    /// stays in `help_text`.
    fn footer_hint(&self) -> &'static str {
        match &self.child {
            Some(child) if child.remote => {
                "read-only  ·  Esc deck  ·  Tab sibling  ·  ↑↓ scroll  ·  PgUp/PgDn page"
            }
            Some(_) => "Enter steer  ·  Esc deck  ·  Tab sibling  ·  ↑↓ scroll  ·  PgUp/PgDn page",
            None => "Esc deck",
        }
    }

    fn set_draft(&mut self, draft: String) {
        if let Some(child) = &self.child {
            self.drafts.insert(child.agent_id.clone(), draft);
        }
    }

    fn stash_draft_clear(&mut self, app: &mut App) {
        let id = self
            .child
            .as_ref()
            .map(|child| child.agent_id.clone())
            .unwrap_or_default();
        self.drafts.insert(id.clone(), String::new());
        self.transcript
            .push("steered — note recorded, draft cleared".to_string());
        self.load(app, &id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn remote_child(activity: Vec<String>) -> ChildInfo {
        ChildInfo {
            agent_id: "run-1".to_string(),
            parent_id: None,
            root_id: None,
            session_id: None,
            role: "scout".to_string(),
            task: "map the session endpoints".to_string(),
            status: crate::tui::agents::AgentStatus::Done,
            spawn_seq: 1,
            depth: 1,
            model: None,
            worktree: None,
            unread: true,
            remote: true,
            activity,
            usage: Some(crate::provider::SubagentUsage {
                tokens: 2_140,
                usd: 0.0,
                turns: 2,
                tool_calls: 2,
                estimated: true,
            }),
            started_ms: Some(1_000),
            finished_ms: Some(2_800),
            current: None,
        }
    }

    fn render_to_string(focus: &mut AgentFocus, app: &App, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| focus.render(frame, frame.area(), app))
            .expect("draw child chat");
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn successful_response_clears_only_the_request_being_answered() {
        let temp = tempfile::tempdir().expect("temporary agent directory");
        let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
        let child = delegator
            .root(None, "review", "inspect the change")
            .expect("child run");
        let request = delegator
            .queue_attention(&child.agent_id, "question", "Which API should I check?")
            .expect("attention request");

        let mut app = App::new("s", false);
        app.delegator = Some(delegator);
        app.focus_agent = Some(child.agent_id.clone());
        app.focus_attention = Some(request.id.clone());
        let mut focus = AgentFocus::new();
        focus.on_open(&mut app);
        focus.set_draft("Check the session API.".to_string());

        focus.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);

        assert!(app.delegator.as_ref().unwrap().attention().is_empty());
        assert!(app.focus_attention.is_none());
        assert!(
            app.delegator
                .as_ref()
                .unwrap()
                .read_log(&child.agent_id)
                .unwrap()
                .iter()
                .any(|event| event.event == "steer")
        );
    }

    #[test]
    fn backing_out_keeps_the_request_pending_and_forgets_answer_target() {
        let temp = tempfile::tempdir().expect("temporary agent directory");
        let mut delegator = memnoth_agent::Delegator::new(temp.path().join("agents"));
        let child = delegator
            .root(None, "review", "inspect the change")
            .expect("child run");
        let request = delegator
            .queue_attention(&child.agent_id, "question", "Which API should I check?")
            .expect("attention request");

        let mut app = App::new("s", false);
        app.delegator = Some(delegator);
        app.focus_agent = Some(child.agent_id.clone());
        app.focus_attention = Some(request.id.clone());
        let mut focus = AgentFocus::new();
        focus.on_open(&mut app);

        assert!(matches!(
            focus.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app),
            OverlayAction::Close
        ));

        assert!(app.focus_attention.is_none());
        assert_eq!(app.delegator.as_ref().unwrap().attention(), &[request]);
    }

    #[test]
    fn focus_reads_like_a_chat_and_names_the_child_spend() {
        let child = remote_child(vec!["returned: mapped 4 endpoints".to_string()]);
        let mut focus = AgentFocus::new().with_child(child);
        focus.transcript = vec!["returned: mapped 4 endpoints".to_string()];
        let app = App::new("s", false);
        let text = render_to_string(&mut focus, &app, 120, 30);
        assert!(text.contains("◆ scout"), "{text}");
        assert!(text.contains("assignment"), "{text}");
        assert!(text.contains("~2.1k tok"), "{text}");
        assert!(text.contains("read-only"), "{text}");
        assert!(text.contains("mapped 4 endpoints"), "{text}");
        assert!(text.contains("result"), "{text}");
    }

    #[test]
    fn focus_scrolls_wrapped_rows_and_clamps_at_both_ends() {
        let activity = (0..40)
            .map(|index| {
                format!(
                    "tool: search_text · query: rust-{index} {}",
                    "long detail ".repeat(8)
                )
            })
            .collect();
        let child = remote_child(activity);
        let mut focus = AgentFocus::new().with_child(child);
        focus.transcript = focus.child.as_ref().unwrap().activity.clone();
        let mut app = App::new("s", false);
        let _ = render_to_string(&mut focus, &app, 80, 20);
        assert!(focus.max_scroll > 4, "wrapped transcript must overflow");
        assert_eq!(focus.scroll, 0);

        focus.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &mut app);
        assert_eq!(focus.scroll, 1);
        focus.handle_key(KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE), &mut app);
        assert!(focus.scroll > 1);
        focus.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE), &mut app);
        assert_eq!(focus.scroll, focus.max_scroll);
        focus.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &mut app);
        assert_eq!(focus.scroll, 0);
        focus.handle_key(
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
            &mut app,
        );
        assert_eq!(focus.scroll, 0);

        let mut wheel = MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        focus.handle_mouse(wheel, &mut app);
        assert_eq!(focus.scroll, 3);
        focus.max_scroll = 2;
        focus.scroll = 2;
        wheel.kind = MouseEventKind::ScrollDown;
        focus.handle_mouse(wheel, &mut app);
        assert_eq!(focus.scroll, 0, "newer scroll clamps at zero");
    }
}
