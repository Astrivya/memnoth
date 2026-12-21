//! `/stats` — the machine's memory, graph, MCP activity and history on one
//! page.
//!
//! The shape follows the question a developer actually asks of a stats screen:
//! *how much have I done, when did I do it, what did it cost me in memory, and
//! is anything drifting?* The first tab is a poster; the other tabs are the
//! evidence behind it.
//!
//! Five rules keep it honest:
//!
//! * Every number is read from a file that already exists. Nothing is fetched,
//!   nothing is estimated, and a missing section says it is missing.
//! * The heatmap's cell is `messages + MCP calls`, both counts of recorded
//!   events. Edits, checkpoints, tokens and cost get their own rows; they are
//!   never folded into a score.
//! * A day with no evidence is drawn as an empty day, and a day that has not
//!   happened yet is blank rather than zero.
//! * Cost is the sum of receipts that carried a price, and the page says how
//!   many turns that covers.
//! * The page is keyboard-first: `tab` moves, arrows walk days, `w` changes the
//!   window, `r` re-reads the files.

use chrono::Datelike;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::stats::{self, DayActivity, Snapshot};
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};

const BOLD: Modifier = Modifier::BOLD;
const WEEKDAYS: [&str; 7] = ["M", "T", "W", "T", "F", "S", "S"];
const RANGES: [usize; 3] = [12, 26, 52];

/// The page's five questions. The order is the order of the tab bar and the
/// number keys, and nothing else reorders them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Activity,
    Memory,
    Mcp,
    Sessions,
}

impl Tab {
    const ALL: [Tab; 5] = [
        Tab::Overview,
        Tab::Activity,
        Tab::Memory,
        Tab::Mcp,
        Tab::Sessions,
    ];

    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|tab| *tab == self)
            .unwrap_or_default()
    }

    fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    fn prev(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Activity => "Activity",
            Tab::Memory => "Memory",
            Tab::Mcp => "MCP",
            Tab::Sessions => "Sessions",
        }
    }

    fn tagline(self) -> &'static str {
        match self {
            Tab::Overview => "the machine, remembered",
            Tab::Activity => "every day it showed up",
            Tab::Memory => "what it knows, and how fresh",
            Tab::Mcp => "what the tools were asked to do",
            Tab::Sessions => "conversations on disk",
        }
    }
}

#[derive(Debug)]
pub(crate) struct StatsOverlay {
    visible: bool,
    snapshot: Snapshot,
    tab: Tab,
    /// Preferred heatmap width in weeks. Drawing clamps it to the window.
    weeks: usize,
    /// The selected day, as days since 1970-01-01 in local time.
    cursor: i64,
}

impl StatsOverlay {
    pub(crate) fn new(snapshot: Snapshot) -> Self {
        let at_ms = if snapshot.at_ms > 0 {
            snapshot.at_ms
        } else {
            memnoth_session::now_ms()
        };
        Self {
            visible: false,
            snapshot,
            tab: Tab::Overview,
            weeks: 52,
            cursor: stats::local_day(at_ms),
        }
    }

    fn today(&self) -> i64 {
        let at_ms = if self.snapshot.at_ms > 0 {
            self.snapshot.at_ms
        } else {
            memnoth_session::now_ms()
        };
        stats::local_day(at_ms)
    }

    /// Move the selected day without leaving the window the heatmap draws.
    fn nudge(&mut self, delta: i64) {
        let today = self.today();
        let start =
            (today - (self.weeks as i64 * 7 - 1)).max(today - stats::HEATMAP_DAYS as i64 + 1);
        self.cursor = (self.cursor + delta).clamp(start, today);
    }

    fn cycle_weeks(&mut self) {
        let index = RANGES
            .iter()
            .position(|weeks| *weeks == self.weeks)
            .unwrap_or(RANGES.len() - 1);
        self.weeks = RANGES[(index + 1) % RANGES.len()];
        self.cursor = self.today();
    }

    fn refresh(&mut self, app: &App) {
        let Some(ctx) = &app.ctx else {
            return;
        };
        self.snapshot = stats::collect(ctx);
        self.cursor = self.today();
    }

    fn draw(&self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);
        frame.render_widget(Block::default().style(Style::default().bg(ground(t))), area);

        if area.width < 48 || area.height < 14 {
            frame.render_widget(
                Paragraph::new(" /stats needs a wider window")
                    .style(Style::default().fg(t.muted).bg(ground(t))),
                area,
            );
            return;
        }

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(4),
                Constraint::Length(1),
            ])
            .split(area);

        self.header(frame, rows[0], t);
        self.tab_bar(frame, rows[1], t);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(area.width as usize),
                Style::default().fg(blend(t.canvas, t.border, 45)),
            ))),
            rows[2],
        );
        match self.tab {
            Tab::Overview => self.overview(frame, rows[3], t),
            Tab::Activity => self.activity(frame, rows[3], t),
            Tab::Memory => self.memory(frame, rows[3], t),
            Tab::Mcp => self.mcp(frame, rows[3], t),
            Tab::Sessions => self.sessions(frame, rows[3], t),
        }
        self.footer(frame, rows[4], t);
    }

    fn header(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(24), Constraint::Length(30)])
            .split(area);
        let title = Line::from(vec![
            Span::styled(
                " ◈ MEMNOTH ",
                Style::default()
                    .fg(t.canvas)
                    .bg(t.accent)
                    .add_modifier(BOLD),
            ),
            Span::styled(" /stats ", Style::default().fg(t.text).add_modifier(BOLD)),
            Span::styled(
                self.tab.tagline(),
                Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
            ),
        ]);
        frame.render_widget(Paragraph::new(title), cols[0]);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                range_label(self.today()),
                Style::default().fg(t.muted),
            )))
            .alignment(Alignment::Right),
            cols[1],
        );
    }

    fn tab_bar(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(40), Constraint::Length(10)])
            .split(area);
        let mut spans = Vec::new();
        for (index, tab) in Tab::ALL.iter().enumerate() {
            if index > 0 {
                spans.push(Span::styled(" ", Style::default()));
            }
            let style = if *tab == self.tab {
                Style::default()
                    .fg(t.canvas)
                    .bg(t.accent)
                    .add_modifier(BOLD)
            } else {
                Style::default().fg(t.muted)
            };
            spans.push(Span::styled(format!(" {} ", tab.label()), style));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), cols[0]);
        let pill = if self.tab == Tab::Activity {
            format!("{}W ", self.weeks)
        } else {
            "LOCAL ".to_string()
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                pill,
                Style::default()
                    .fg(blend(t.canvas, t.accent, 70))
                    .add_modifier(BOLD),
            )))
            .alignment(Alignment::Right),
            cols[1],
        );
    }

    fn footer(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let hints: &[(&str, &str)] = match self.tab {
            Tab::Activity => &[
                ("esc", "close"),
                ("tab", "switch"),
                ("1-5", "jump"),
                ("←→", "day"),
                ("↑↓", "week"),
                ("w", "range"),
                ("r", "refresh"),
            ],
            _ => &[
                ("esc", "close"),
                ("tab", "switch"),
                ("1-5", "jump"),
                ("r", "refresh"),
            ],
        };
        let mut spans = Vec::new();
        for (index, (key, description)) in hints.iter().enumerate() {
            if index > 0 {
                spans.push(Span::styled("  ", Style::default()));
            }
            // Key chips are accent ink + BOLD, never a selected_bg fill:
            // the fill belongs to no selection here, and at NO_COLOR the
            // bold key text is the whole cue.
            spans.push(Span::styled(
                format!(" {key} "),
                Style::default().fg(t.accent).add_modifier(BOLD),
            ));
            spans.push(Span::styled(
                format!(" {description}"),
                Style::default().fg(t.muted),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    // ── Overview ──────────────────────────────────────────────────────────

    fn overview(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let hero_height = if area.height < 20 { 7 } else { 9 };
        let mut constraints = vec![Constraint::Length(hero_height)];
        if area.height >= 20 {
            constraints.push(Constraint::Length(4));
        }
        constraints.push(Constraint::Min(3));
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);

        self.hero(frame, rows[0], t);
        if rows.len() == 3 {
            self.kpis(frame, rows[1], t);
            self.overview_panels(frame, rows[2], t);
        } else {
            self.overview_panels(frame, rows[1], t);
        }
    }

    fn hero(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let history = &self.snapshot.history;
        let vault = &self.snapshot.vault;
        let mcp = &self.snapshot.mcp;
        let (value, label, caption) = if history.tokens() > 0 {
            (
                history.tokens(),
                "TOKENS PROCESSED",
                format!(
                    "{} in · {} out · {} turns · {}",
                    compact(history.tokens_in),
                    compact(history.tokens_out),
                    compact(history.turns),
                    cost_caption(history)
                ),
            )
        } else if history.messages > 0 {
            (
                history.messages,
                "MESSAGES",
                format!(
                    "{} sessions · {} edits · {} checkpoints",
                    compact(history.sessions),
                    compact(history.edits),
                    compact(history.checkpoints)
                ),
            )
        } else if vault.entities > 0 {
            (
                vault.entities.max(0) as u64,
                "MEMORIES STORED",
                format!(
                    "{} relations · {} facts · {} on disk",
                    compact(vault.relations.max(0) as u64),
                    compact(vault.observations.max(0) as u64),
                    human_bytes(vault.bytes)
                ),
            )
        } else if mcp.calls > 0 {
            (
                mcp.calls,
                "MCP CALLS",
                format!(
                    "{} tools · {} errors · {} ms avg",
                    mcp.top_tools.len(),
                    compact(mcp.errors),
                    mcp.avg_ms
                ),
            )
        } else {
            (
                0,
                "NOTHING MEASURED YET",
                "ask a question, index the graph, or open an MCP server".to_string(),
            )
        };

        let mut lines = vec![Line::raw("")];
        for row in big_count(value) {
            lines.push(Line::from(Span::styled(
                row,
                Style::default().fg(t.accent).add_modifier(BOLD),
            )));
        }
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            spaced(label),
            Style::default().fg(t.text).add_modifier(BOLD),
        )));
        lines.push(Line::from(Span::styled(
            caption,
            Style::default().fg(t.muted),
        )));
        frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), area);
    }

    fn kpis(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let cards = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
            ])
            .split(area);
        let history = &self.snapshot.history;
        let mcp = &self.snapshot.mcp;
        kpi(
            frame,
            cards[0],
            t,
            history.active_days,
            "ACTIVE DAYS",
            &format!(
                "{} day streak now · {} best",
                history.current_streak, history.best_streak
            ),
            t.accent,
        );
        kpi(
            frame,
            cards[1],
            t,
            history.sessions,
            "SESSIONS",
            &format!(
                "{} messages · {} turns",
                compact(history.messages),
                compact(history.turns)
            ),
            t.success,
        );
        kpi(
            frame,
            cards[2],
            t,
            history.edits,
            "EDITS",
            &format!("{} checkpoints", compact(history.checkpoints)),
            t.warning,
        );
        let sub = if mcp.present {
            format!(
                "{} err · {} ok",
                compact(mcp.errors),
                success_label(mcp.calls, mcp.errors)
            )
        } else {
            "not recorded yet".to_string()
        };
        kpi(frame, cards[3], t, mcp.calls, "MCP CALLS", &sub, t.accent);
    }

    fn overview_panels(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        if area.height < 4 {
            return;
        }
        let wide = area.width >= 86;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(area);

        let heat_area = if wide { cols[0] } else { area };
        let block = panel("ACTIVITY · LAST 16 WEEKS", t, t.accent);
        let inner = block.inner(heat_area);
        frame.render_widget(block, heat_area);
        let weeks = ((inner.width.saturating_sub(2)) as usize).clamp(4, 16);
        let mut lines = heatmap_lines(t, &self.snapshot.history, self.today(), weeks, None, 1);
        lines.push(legend_line(t, 1));
        lines.push(Line::from(Span::styled(
            "  messages + MCP calls · local time",
            Style::default().fg(t.muted),
        )));
        frame.render_widget(Paragraph::new(lines), inner);

        if !wide {
            return;
        }
        let right = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(6), Constraint::Min(0)])
            .split(cols[1]);
        self.top_tools(frame, right[0], t);
        self.model_mix(frame, right[1], t);
    }

    fn top_tools(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("TOP TOOLS", t, t.warning);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.top_tools.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no MCP calls yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let bar_width = inner.width.saturating_sub(26).max(4) as usize;
        let mut lines = Vec::new();
        for (tool, count) in mcp.top_tools.iter().take(inner.height as usize) {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<12}", shorten(tool, 12)),
                    Style::default().fg(t.text),
                ),
                bar(*count, bar_width, t.warning),
                Span::styled(format!(" {count}"), Style::default().fg(t.muted)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn model_mix(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("MODEL MIX", t, t.success);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let models = &self.snapshot.history.models;
        if models.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no priced turns recorded",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let width = inner.width.saturating_sub(12).max(6) as usize;
        let mut lines = Vec::new();
        for row in models.iter().take(inner.height as usize) {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<width$}", shorten(&row.label, width), width = width),
                    Style::default().fg(t.text),
                ),
                Span::styled(
                    format!("{:>5} turns", compact(row.turns)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── Activity ──────────────────────────────────────────────────────────

    fn activity(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(12), Constraint::Min(4)])
            .split(area);

        let block = panel("ACTIVITY · MESSAGES + MCP CALLS", t, t.accent);
        let inner = block.inner(rows[0]);
        frame.render_widget(block, rows[0]);
        let weeks = ((inner.width.saturating_sub(2) / 2) as usize).clamp(1, self.weeks);
        let mut lines = heatmap_lines(
            t,
            &self.snapshot.history,
            self.today(),
            weeks,
            Some(self.cursor),
            2,
        );
        lines.push(legend_line(t, 2));
        if inner.height as usize > lines.len() {
            lines.push(Line::from(Span::styled(
                format!(
                    "  {} · one cell = messages + MCP calls · local time",
                    if weeks == self.weeks {
                        format!("last {weeks} weeks")
                    } else {
                        format!("{weeks} of {weeks} weeks fit")
                    }
                ),
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);

        self.day_detail(frame, rows[1], t);
    }

    fn day_detail(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        if area.height < 4 {
            return;
        }
        let wide = area.width >= 90;
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(46), Constraint::Percentage(54)])
            .split(area);
        let day = self.cursor;
        let activity = self.snapshot.history.day(day).cloned().unwrap_or_default();

        let block = panel(
            &format!(
                "{} · {}",
                stats::full_day_label(day).to_uppercase(),
                stats::weekday_name(day).to_uppercase()
            ),
            t,
            t.accent,
        );
        let inner = block.inner(cols[0]);
        frame.render_widget(block, cols[0]);
        let mut lines = vec![
            day_field("sessions", compact(activity.sessions), t),
            day_field("messages", compact(activity.messages), t),
            day_field("edits", compact(activity.edits), t),
            day_field("checkpoints", compact(activity.checkpoints), t),
            day_field("tokens", compact(activity.tokens), t),
            day_field(
                "mcp calls",
                if activity.mcp_errors > 0 {
                    format!(
                        "{} · {} err",
                        compact(activity.mcp_calls),
                        compact(activity.mcp_errors)
                    )
                } else {
                    compact(activity.mcp_calls)
                },
                t,
            ),
        ];
        if activity.cost_micros > 0 {
            lines.push(day_field("cost", money(activity.cost_micros), t));
        }
        lines.truncate(inner.height as usize);
        frame.render_widget(Paragraph::new(lines), inner);

        if !wide {
            return;
        }
        let block = panel("7-DAY PULSE · MESSAGES", t, t.success);
        let inner = block.inner(cols[1]);
        frame.render_widget(block, cols[1]);
        let bar_width = inner.width.saturating_sub(16).max(4) as usize;
        let mut lines = Vec::new();
        for offset in (0..7).rev() {
            let day = self.cursor - offset;
            let row = self.snapshot.history.day(day).cloned().unwrap_or_default();
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<7}", stats::day_label(day)),
                    Style::default().fg(if day == self.cursor { t.text } else { t.muted }),
                ),
                bar(row.messages, bar_width, t.success),
                Span::styled(
                    format!(" {}", compact(row.messages)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── Memory ────────────────────────────────────────────────────────────

    fn memory(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let wide = area.width >= 92;
        let stack = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Min(8), Constraint::Length(3)])
            .split(area);
        let panels = if wide {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(stack[0])
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(stack[0])
        };
        self.vault_panel(frame, panels[0], t);
        self.graph_panel(frame, panels[1], t);

        let block = panel("RECORDED WORK", t, t.accent);
        let inner = block.inner(stack[1]);
        frame.render_widget(block, stack[1]);
        let history = &self.snapshot.history;
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {} sessions", compact(history.sessions)),
                    Style::default().fg(t.text).add_modifier(BOLD),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} messages", compact(history.messages)),
                    Style::default().fg(t.text),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} edits", compact(history.edits)),
                    Style::default().fg(t.success),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} checkpoints", compact(history.checkpoints)),
                    Style::default().fg(t.warning),
                ),
                Span::styled(" · ", Style::default().fg(t.border)),
                Span::styled(
                    format!("{} turns", compact(history.turns)),
                    Style::default().fg(t.muted),
                ),
            ])),
            inner,
        );
    }

    fn vault_panel(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("TEMPORAL VAULT", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let vault = &self.snapshot.vault;
        let mut lines = Vec::new();
        if vault.present {
            let path_width = inner.width.saturating_sub(13).max(8) as usize;
            lines.push(field("path", &shorten_start(&vault.path, path_width), t));
            lines.push(field("size", &human_bytes(vault.bytes), t));
            for (label, value, color) in [
                ("entities", vault.entities.max(0) as u64, t.accent),
                ("relations", vault.relations.max(0) as u64, t.success),
                ("facts", vault.observations.max(0) as u64, t.warning),
            ] {
                lines.push(meter(label, value, inner.width, color, t));
            }
        } else {
            lines.push(Line::from(Span::styled(
                "  no vault yet",
                Style::default().fg(t.muted),
            )));
            lines.push(Line::from(Span::styled(
                "  memnoth vault init",
                Style::default().fg(t.text),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn graph_panel(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("CODE GRAPH", t, t.success);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let graph = &self.snapshot.graph;
        let mut lines = Vec::new();
        if graph.present {
            for (label, value, color) in [
                ("files", graph.files.max(0) as u64, t.success),
                ("symbols", graph.symbols.max(0) as u64, t.success),
                ("refs", graph.references.max(0) as u64, t.accent),
            ] {
                lines.push(meter(label, value, inner.width, color, t));
            }
            let freshness = if graph.stale_files > 0 {
                format!("{} stale files · /kg index", graph.stale_files)
            } else {
                "up to date".to_string()
            };
            lines.push(field("freshness", &freshness, t));
            if graph.built_at_ms > 0 {
                lines.push(field(
                    "built",
                    &ago(self.snapshot.at_ms.saturating_sub(graph.built_at_ms)),
                    t,
                ));
            }
        } else {
            lines.push(Line::from(Span::styled(
                "  not indexed yet",
                Style::default().fg(t.muted),
            )));
            lines.push(Line::from(Span::styled(
                "  /kg index",
                Style::default().fg(t.text),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── MCP ───────────────────────────────────────────────────────────────

    fn mcp(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let mcp = &self.snapshot.mcp;
        if !mcp.present {
            empty_state(
                frame,
                area,
                t,
                "◌",
                "NO MCP CALLS RECORDED",
                "start a server with `memnoth mcp serve`; the ledger fills in as tools are called",
            );
            return;
        }
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(4), Constraint::Min(4)])
            .split(area);
        let cards = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
                Constraint::Ratio(1, 4),
            ])
            .split(rows[0]);
        kpi(
            frame,
            cards[0],
            t,
            mcp.calls,
            "CALLS",
            &format!(
                "{} agents · {} tools",
                mcp.top_clients.len(),
                mcp.top_tools.len()
            ),
            t.accent,
        );
        kpi_value(
            frame,
            cards[1],
            t,
            &success_label(mcp.calls, mcp.errors),
            "SUCCESS",
            &format!("{} errors", compact(mcp.errors)),
            if mcp.errors == 0 {
                t.success
            } else {
                t.warning
            },
        );
        kpi_value(
            frame,
            cards[2],
            t,
            &format!("{} ms", mcp.p95_ms),
            "P95 LATENCY",
            &format!("avg {} ms", mcp.avg_ms),
            t.warning,
        );
        kpi_value(
            frame,
            cards[3],
            t,
            &mcp.last_ms
                .map(|last| ago(self.snapshot.at_ms.saturating_sub(last)))
                .unwrap_or_else(|| "never".to_string()),
            "LAST CALL",
            &format!("{} in last 24h", mcp.hourly24.iter().sum::<u64>()),
            t.accent,
        );

        let wide = rows[1].width >= 92;
        let body = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
            .split(rows[1]);
        let left_area = if wide { body[0] } else { rows[1] };
        let left = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(4),
                Constraint::Length(4),
                Constraint::Length(4),
            ])
            .split(left_area);
        self.mcp_tools(frame, left[0], t);
        self.mcp_clients(frame, left[1], t);
        self.mcp_pulse(frame, left[2], t);
        if wide {
            self.mcp_recent(frame, body[1], t);
        }
    }

    fn mcp_tools(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("ASKED, BY TOOL", t, t.warning);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.top_tools.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no calls yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let bar_width = inner.width.saturating_sub(28).max(4) as usize;
        let mut lines = Vec::new();
        for (tool, count) in mcp.top_tools.iter().take(inner.height as usize) {
            let share = if mcp.calls == 0 {
                0
            } else {
                ((*count as f64 / mcp.calls as f64) * 100.0).round() as u64
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<14}", shorten(tool, 14)),
                    Style::default().fg(t.text),
                ),
                bar(*count, bar_width, t.warning),
                Span::styled(
                    format!(" {:>4}  {share:>3}%", compact(*count)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn mcp_clients(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("BY CALLING AGENT", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.top_clients.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no callers yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let mut lines = Vec::new();
        for (client, count) in mcp.top_clients.iter().take(inner.height as usize) {
            let share = if mcp.calls == 0 {
                0
            } else {
                ((*count as f64 / mcp.calls as f64) * 100.0).round() as u64
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<16}", shorten(client, 16)),
                    Style::default().fg(t.text),
                ),
                Span::styled(
                    format!("{:>4}  {share:>3}%", compact(*count)),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn mcp_pulse(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("LAST 24 HOURS", t, t.success);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        let peak = mcp.hourly24.iter().copied().max().unwrap_or(0);
        let lines = vec![
            Line::from(vec![
                Span::styled("  ", Style::default()),
                sparkline(&mcp.hourly24, t.success),
            ]),
            Line::from(vec![
                Span::styled("  −24h", Style::default().fg(t.muted)),
                Span::styled("                      now", Style::default().fg(t.muted)),
                Span::styled(format!("     peak {peak}/h"), Style::default().fg(t.text)),
            ]),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn mcp_recent(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("RECENT CALLS", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        if mcp.recent.is_empty() {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "  no calls yet",
                    Style::default().fg(t.muted),
                ))),
                inner,
            );
            return;
        }
        let mut lines = Vec::new();
        for call in mcp.recent.iter().take(inner.height as usize) {
            let (glyph, color) = if call.ok {
                ("✓", t.success)
            } else {
                ("✗", t.error)
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {} ", clock(call.at_ms)),
                    Style::default().fg(t.muted),
                ),
                Span::styled(
                    format!("{glyph} {:<16}", shorten(&call.tool, 16)),
                    Style::default().fg(color),
                ),
                Span::styled(format!("{:>5} ms", call.ms), Style::default().fg(t.muted)),
            ]));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    // ── Sessions ──────────────────────────────────────────────────────────

    fn sessions(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let history = &self.snapshot.history;
        let block = panel("RECENT CONVERSATIONS", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if history.recent.is_empty() {
            frame.render_widget(
                Paragraph::new(vec![
                    Line::raw(""),
                    Line::from(Span::styled(
                        "  no conversations on disk yet",
                        Style::default().fg(t.text),
                    )),
                    Line::from(Span::styled(
                        "  saved sessions appear here; nothing leaves this machine",
                        Style::default().fg(t.muted),
                    )),
                ]),
                inner,
            );
            return;
        }

        let width = inner.width as usize;
        let date_w = 7usize;
        let msgs_w = 6usize;
        let tokens_w = 8usize;
        let model_w = 18usize.min(width.saturating_sub(28));
        let title_w = width
            .saturating_sub(date_w + msgs_w + tokens_w + model_w + 4)
            .max(10);
        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!("  {:<date_w$}", "WHEN", date_w = date_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("{:<title_w$}", "CONVERSATION", title_w = title_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("{:>msgs_w$}", "MSG", msgs_w = msgs_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("{:>tokens_w$}", "TOKENS", tokens_w = tokens_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
            Span::styled(
                format!("  {:<model_w$}", "MODEL", model_w = model_w),
                Style::default().fg(t.muted).add_modifier(BOLD),
            ),
        ])];
        let room = inner.height.saturating_sub(3) as usize;
        for row in history.recent.iter().take(room) {
            let when = row
                .modified_ms
                .checked_div(1_000)
                .filter(|_| row.modified_ms > 0)
                .map(|_| stats::day_label(stats::local_day(row.modified_ms)))
                .unwrap_or_else(|| "—".to_string());
            let title = if row.title.is_empty() {
                row.name.clone()
            } else {
                row.title.clone()
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  {:<date_w$}", shorten(&when, date_w), date_w = date_w),
                    Style::default().fg(t.muted),
                ),
                Span::styled(
                    format!("{:<title_w$}", shorten(&title, title_w), title_w = title_w),
                    Style::default().fg(t.text),
                ),
                Span::styled(
                    format!("{:>msgs_w$}", compact(row.messages), msgs_w = msgs_w),
                    Style::default().fg(t.success),
                ),
                Span::styled(
                    format!("{:>tokens_w$}", compact(row.tokens), tokens_w = tokens_w),
                    Style::default().fg(t.warning),
                ),
                Span::styled(
                    format!(
                        "  {:<model_w$}",
                        shorten(&row.model, model_w),
                        model_w = model_w
                    ),
                    Style::default().fg(t.muted),
                ),
            ]));
        }
        if history.truncated && inner.height as usize > lines.len() {
            lines.push(Line::from(Span::styled(
                format!(
                    "  … {} conversations on disk · newest {} read",
                    history.found, history.scanned
                ),
                Style::default().fg(t.muted),
            )));
        }
        lines.push(Line::from(vec![Span::styled(
            format!(
                "  {} conversations · {} messages · {} tokens",
                compact(history.sessions),
                compact(history.messages),
                compact(history.tokens())
            ),
            Style::default().fg(t.muted),
        )]));
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

impl Overlay for StatsOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Stats
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => OverlayAction::Close,
            KeyCode::Tab => {
                self.tab = self.tab.next();
                OverlayAction::None
            }
            KeyCode::BackTab => {
                self.tab = self.tab.prev();
                OverlayAction::None
            }
            KeyCode::Char(c @ '1'..='5') => {
                self.tab = Tab::ALL[(c as usize) - ('1' as usize)];
                OverlayAction::None
            }
            KeyCode::Char('h') => {
                self.tab = self.tab.prev();
                OverlayAction::None
            }
            KeyCode::Char('l') => {
                self.tab = self.tab.next();
                OverlayAction::None
            }
            KeyCode::Left if self.tab == Tab::Activity => {
                self.nudge(-1);
                OverlayAction::None
            }
            KeyCode::Right if self.tab == Tab::Activity => {
                self.nudge(1);
                OverlayAction::None
            }
            KeyCode::Up if self.tab == Tab::Activity => {
                self.nudge(-7);
                OverlayAction::None
            }
            KeyCode::Down if self.tab == Tab::Activity => {
                self.nudge(7);
                OverlayAction::None
            }
            KeyCode::Left => {
                self.tab = self.tab.prev();
                OverlayAction::None
            }
            KeyCode::Right => {
                self.tab = self.tab.next();
                OverlayAction::None
            }
            KeyCode::Char('w') => {
                self.cycle_weeks();
                OverlayAction::None
            }
            KeyCode::Char('r') => {
                self.refresh(app);
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        self.draw(frame, area);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("tab", "switch stats tab"),
            ("←→", "previous / next day (activity)"),
            ("w", "change heatmap range"),
            ("r", "re-read local stats"),
            ("esc", "close stats"),
        ]
    }
}

// ── Drawing helpers ───────────────────────────────────────────────────────

fn panel(title: &str, t: Tokens, color: Color) -> Block<'static> {
    Block::default()
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(color).add_modifier(BOLD),
        ))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(blend(t.border, color, 40)))
        .style(Style::default().bg(card_ground(t)))
}

fn kpi(frame: &mut Frame, area: Rect, t: Tokens, value: u64, label: &str, sub: &str, color: Color) {
    kpi_value(frame, area, t, &compact(value), label, sub, color);
}

#[allow(clippy::too_many_arguments)]
fn kpi_value(
    frame: &mut Frame,
    area: Rect,
    t: Tokens,
    value: &str,
    label: &str,
    sub: &str,
    color: Color,
) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(blend(t.border, color, 40)))
        .style(Style::default().bg(card_ground(t)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {value}  "),
                Style::default().fg(color).add_modifier(BOLD),
            ),
            Span::styled(label.to_string(), Style::default().fg(t.muted)),
        ]),
        Line::from(Span::styled(
            format!(" {sub}"),
            Style::default().fg(t.muted),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

fn field(label: &str, value: &str, t: Tokens) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {label:<11}"), Style::default().fg(t.muted)),
        Span::styled(value.to_string(), Style::default().fg(t.text)),
    ])
}

fn meter(label: &str, value: u64, width: u16, color: Color, t: Tokens) -> Line<'static> {
    let bar_width = width.saturating_sub(28).max(4) as usize;
    Line::from(vec![
        Span::styled(format!("  {label:<11}"), Style::default().fg(t.muted)),
        bar(value, bar_width, color),
        Span::styled(
            format!(" {:>8}", compact(value)),
            Style::default().fg(t.text),
        ),
    ])
}

fn day_field(label: &str, value: String, t: Tokens) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {label:<13}"), Style::default().fg(t.muted)),
        Span::styled(value, Style::default().fg(t.text)),
    ])
}

fn empty_state(frame: &mut Frame, area: Rect, t: Tokens, glyph: &str, title: &str, hint: &str) {
    let lines = vec![
        Line::raw(""),
        Line::from(Span::styled(
            format!("   {glyph}"),
            Style::default().fg(t.accent).add_modifier(BOLD),
        )),
        Line::raw(""),
        Line::from(Span::styled(
            format!("  {title}"),
            Style::default().fg(t.text).add_modifier(BOLD),
        )),
        Line::from(Span::styled(
            format!("  {hint}"),
            Style::default().fg(t.muted),
        )),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

/// Five glyph rows of block numerals. A compact suffix keeps a large count in
/// one hero line instead of wrapping the poster.
fn big_count(value: u64) -> Vec<String> {
    const HEIGHT: usize = 5;
    let text = if value >= 1_000_000_000 {
        format!("{:.1}B", value as f64 / 1_000_000_000.0)
    } else if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 10_000 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    };
    let mut rows = vec![String::new(); HEIGHT];
    for (index, ch) in text.chars().enumerate() {
        let glyph = glyph_for(ch);
        for (row, part) in rows.iter_mut().zip(glyph) {
            if index > 0 {
                row.push(' ');
            }
            row.push_str(part);
        }
    }
    rows
}

fn glyph_for(ch: char) -> [&'static str; 5] {
    match ch {
        '0' => ["███", "█ █", "█ █", "█ █", "███"],
        '1' => [" █ ", "██ ", " █ ", " █ ", "███"],
        '2' => ["███", "  █", "███", "█  ", "███"],
        '3' => ["███", "  █", "███", "  █", "███"],
        '4' => ["█ █", "█ █", "███", "  █", "  █"],
        '5' => ["███", "█  ", "███", "  █", "███"],
        '6' => ["███", "█  ", "███", "█ █", "███"],
        '7' => ["███", "  █", "  █", "  █", "  █"],
        '8' => ["███", "█ █", "███", "█ █", "███"],
        '9' => ["███", "█ █", "███", "  █", "███"],
        '.' => ["   ", "   ", "   ", "   ", " █ "],
        'K' => ["█ █", "██ ", "█ █", "█ █", "█ █"],
        'M' => ["█ █", "███", "█ █", "█ █", "█ █"],
        'B' => ["██ ", "█ █", "██ ", "█ █", "██ "],
        _ => ["   ", "   ", "   ", "   ", "   "],
    }
}

fn spaced(label: &str) -> String {
    let mut out = String::with_capacity(label.len() * 2);
    for (index, ch) in label.chars().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    out
}

/// A GitHub-style calendar: weeks are columns, Monday is the top row.
fn heatmap_lines(
    t: Tokens,
    history: &stats::HistoryStats,
    today: i64,
    weeks: usize,
    select: Option<i64>,
    cell_width: usize,
) -> Vec<Line<'static>> {
    let weeks = weeks.max(1);
    let mut start = today - (weeks as i64 * 7 - 1);
    start -= stats::weekday_index(stats::date_for_day(start)) as i64;
    let cols = (((today - start) / 7) + 1).max(1) as usize;

    let max = history
        .days
        .iter()
        .filter(|day| day.day >= start && day.day <= today)
        .map(DayActivity::weight)
        .max()
        .unwrap_or(0);

    // Month names sit over the first column of each month.
    let mut month_cells = vec![' '; cols * cell_width];
    let mut last_month = 0u32;
    let mut label_end = 0usize;
    for col in 0..cols {
        let monday = stats::date_for_day(start + col as i64 * 7);
        if monday.month() == last_month {
            continue;
        }
        last_month = monday.month();
        let abbrev = stats::month_abbr(monday.month());
        let x = col * cell_width;
        if x > 0 && x < label_end + 2 {
            continue;
        }
        for (offset, ch) in abbrev.chars().enumerate() {
            if let Some(cell) = month_cells.get_mut(x + offset) {
                *cell = ch;
            }
        }
        label_end = x + abbrev.chars().count();
    }
    let mut lines = vec![Line::from(Span::styled(
        format!("  {}", month_cells.into_iter().collect::<String>()),
        Style::default().fg(t.muted),
    ))];

    for (row, label) in WEEKDAYS.iter().enumerate() {
        let mut spans = vec![Span::styled(
            format!("{label} "),
            Style::default().fg(t.muted),
        )];
        for col in 0..cols {
            let day = start + col as i64 * 7 + row as i64;
            let span = if day > today {
                Span::styled(" ".repeat(cell_width), Style::default())
            } else {
                let value = history.day(day).map(DayActivity::weight).unwrap_or(0);
                let level = heat_level(value, max);
                if select == Some(day) {
                    Span::styled(
                        heat_glyph(cell_width, level.max(1)),
                        Style::default()
                            .fg(ground(t))
                            .bg(t.accent)
                            .add_modifier(BOLD),
                    )
                } else if value == 0 {
                    Span::styled(
                        heat_glyph(cell_width, 0),
                        Style::default().fg(blend(ground(t), t.border, 55)),
                    )
                } else {
                    Span::styled(
                        heat_glyph(cell_width, level),
                        Style::default().fg(heat_color(t, level)),
                    )
                }
            };
            spans.push(span);
        }
        lines.push(Line::from(spans));
    }
    lines
}

fn legend_line(t: Tokens, cell_width: usize) -> Line<'static> {
    let mut spans = vec![Span::styled("  less ", Style::default().fg(t.muted))];
    for level in 1..=4 {
        spans.push(Span::styled(
            heat_glyph(cell_width, level),
            Style::default().fg(heat_color(t, level)),
        ));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled("more", Style::default().fg(t.muted)));
    Line::from(spans)
}

fn heat_level(value: u64, max: u64) -> u8 {
    if value == 0 || max == 0 {
        return 0;
    }
    ((value.saturating_mul(4)).div_ceil(max)).clamp(1, 4) as u8
}

fn heat_glyph(cell_width: usize, level: u8) -> String {
    let level = level.min(4) as usize;
    if cell_width >= 2 {
        if level == 0 {
            "··".to_string()
        } else {
            "██".to_string()
        }
    } else {
        ["·", "░", "▒", "▓", "█"][level].to_string()
    }
}

fn heat_color(t: Tokens, level: u8) -> Color {
    let base = ground(t);
    match level {
        0 => blend(base, t.border, 55),
        1 => blend(base, t.accent, 28),
        2 => blend(base, t.accent, 48),
        3 => blend(base, t.accent, 72),
        _ => t.accent,
    }
}

fn sparkline(values: &[u64], color: Color) -> Span<'static> {
    const GLYPHS: [&str; 8] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
    let max = values.iter().copied().max().unwrap_or(0).max(1);
    let text: String = values
        .iter()
        .map(|value| GLYPHS[((*value * 7) / max) as usize])
        .collect();
    Span::styled(text, Style::default().fg(color))
}

fn bar(value: u64, width: usize, color: Color) -> Span<'static> {
    let filled = value.min(width as u64) as usize;
    Span::styled(
        format!("{}{}", "▰".repeat(filled), "▱".repeat(width - filled)),
        Style::default().fg(color),
    )
}

/// The page ground. A dark palette gets true black, not a tinted wash; a light
/// palette keeps its own canvas so its dark text stays readable.
fn ground(t: Tokens) -> Color {
    match t.canvas {
        Color::Rgb(r, g, b) if (r as u16 + g as u16 + b as u16) < 384 => Color::Rgb(0, 0, 0),
        _ => t.canvas,
    }
}

fn card_ground(t: Tokens) -> Color {
    match t.canvas {
        Color::Rgb(r, g, b) if (r as u16 + g as u16 + b as u16) < 384 => Color::Rgb(0, 0, 0),
        _ => t.surface,
    }
}

/// Mix `tint` into `base`. Non-RGB colours pass through unchanged, so every
/// palette keeps working even if a terminal reports an indexed colour.
fn blend(base: Color, tint: Color, percent: u8) -> Color {
    let (Color::Rgb(br, bg, bb), Color::Rgb(tr, tg, tb)) = (base, tint) else {
        return base;
    };
    let p = percent.min(100) as u32;
    let mix = |b: u8, t: u8| ((b as u32 * (100 - p) + t as u32 * p) / 100) as u8;
    Color::Rgb(mix(br, tr), mix(bg, tg), mix(bb, tb))
}

fn range_label(today: i64) -> String {
    let first = today - (stats::HEATMAP_DAYS as i64 - 1);
    let a = stats::date_for_day(first);
    let b = stats::date_for_day(today);
    if a.year() == b.year() {
        format!(
            "{} – {} {}",
            stats::month_abbr(a.month()),
            stats::month_abbr(b.month()),
            b.year()
        )
    } else {
        format!(
            "{} {} – {} {}",
            stats::month_abbr(a.month()),
            a.year(),
            stats::month_abbr(b.month()),
            b.year()
        )
    }
}

/// No calls is not a 100% success rate; it is an absence of evidence.
fn success_label(calls: u64, errors: u64) -> String {
    if calls == 0 {
        return "—".to_string();
    }
    let rate = calls.saturating_sub(errors).saturating_mul(100) / calls;
    format!("{rate}%")
}

fn cost_caption(history: &stats::HistoryStats) -> String {
    if history.priced_turns == 0 {
        "cost not priced".to_string()
    } else {
        format!("{} priced locally", money(history.cost_micros))
    }
}

fn money(micros: u64) -> String {
    format!("${:.2}", micros as f64 / 1_000_000.0)
}

fn compact(value: u64) -> String {
    if value >= 1_000_000 {
        format!("{:.1}m", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{:.1}k", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

fn human_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn ago(ms: i64) -> String {
    let secs = ms.max(0) / 1_000;
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3_600 {
        format!("{}m ago", secs / 60)
    } else if secs < 86_400 {
        format!("{}h ago", secs / 3_600)
    } else {
        format!("{}d ago", secs / 86_400)
    }
}

fn clock(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%H:%M")
                .to_string()
        })
        .unwrap_or_else(|| "--:--".to_string())
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

/// Keep the end of a path, where the file name is, rather than the drive root.
fn shorten_start(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let skip = text.chars().count().saturating_sub(max.saturating_sub(1));
    let mut out = String::from("…");
    out.extend(text.chars().skip(skip));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn fixture() -> Snapshot {
        let now = memnoth_session::now_ms();
        let today = stats::local_day(now);
        let days: Vec<DayActivity> = (0..stats::HEATMAP_DAYS)
            .map(|offset| {
                let day = today - (stats::HEATMAP_DAYS as i64 - 1) + offset as i64;
                let messages = if offset % 11 == 0 {
                    0
                } else {
                    (offset % 9) as u64
                };
                DayActivity {
                    day,
                    messages,
                    mcp_calls: (offset % 4) as u64,
                    sessions: u64::from(messages > 0),
                    edits: u64::from(offset % 13 == 0),
                    ..DayActivity::default()
                }
            })
            .collect();
        let mut snapshot = Snapshot {
            at_ms: now,
            vault: stats::VaultStats {
                present: true,
                path: "C:/Users/me/.memnoth/vault.db".into(),
                entities: 128,
                relations: 64,
                observations: 32,
                bytes: 2_048_000,
            },
            graph: stats::GraphStats {
                present: true,
                files: 40,
                symbols: 900,
                references: 4_200,
                stale_files: 2,
                built_at_ms: now - 3_600_000,
            },
            mcp: stats::McpStats {
                present: true,
                calls: 12,
                errors: 2,
                avg_ms: 6,
                p95_ms: 18,
                last_ms: Some(now - 60_000),
                top_tools: vec![("kg_search".into(), 7), ("mem_search".into(), 3)],
                top_clients: vec![("claude-code".into(), 9), ("cursor".into(), 3)],
                hourly: [0; 12],
                hourly24: [0; 24],
                daily: Default::default(),
                recent: vec![stats::McpCall {
                    schema: 2,
                    call_id: "mcp-1-0".into(),
                    client: "claude-code".into(),
                    client_version: Some("2.1.0".into()),
                    workspace: Some("deadbeef".into()),
                    at_ms: now - 60_000,
                    tool: "kg_search".into(),
                    ok: false,
                    ms: 18,
                }],
            },
            ..Snapshot::default()
        };
        snapshot.history = stats::HistoryStats {
            present: true,
            sessions: 12,
            messages: 340,
            edits: 28,
            checkpoints: 9,
            turns: 41,
            tokens_in: 120_000,
            tokens_out: 30_000,
            cost_micros: 4_200_000,
            priced_turns: 30,
            active_days: 9,
            current_streak: 3,
            best_streak: 7,
            first_ms: now - 90 * 24 * 3_600_000,
            days,
            models: vec![stats::ModelRow {
                label: "anthropic/claude-sonnet-4-5".into(),
                turns: 30,
                tokens: 120_000,
                cost_micros: 3_000_000,
            }],
            recent: vec![stats::RecentSession {
                name: "payments".into(),
                title: "fix the login redirect".into(),
                model: "claude-sonnet-4-5".into(),
                modified_ms: now - 60_000,
                messages: 12,
                tokens: 4_200,
            }],
            found: 12,
            scanned: 12,
            ..stats::HistoryStats::default()
        };
        snapshot
    }

    fn render(overlay: &mut StatsOverlay, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        let app = App::new("s", false);
        terminal
            .draw(|frame| overlay.render(frame, frame.area(), &app))
            .expect("render");
        let buffer = terminal.backend().buffer();
        let mut text = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                text.push_str(buffer[(x, y)].symbol());
            }
        }
        text
    }

    #[test]
    fn the_overview_draws_a_hero_tabs_and_kpis() {
        let mut overlay = StatsOverlay::new(fixture());
        overlay.show();
        let text = render(&mut overlay, 120, 32);
        for expected in [
            "MEMNOTH",
            "/stats",
            "Overview",
            "Activity",
            "Memory",
            "Sessions",
            "ACTIVE DAYS",
            "MCP CALLS",
            "TOP TOOLS",
            "kg_search",
            "esc",
        ] {
            assert!(
                text.contains(expected),
                "overview missing {expected:?}: {text}"
            );
        }
        // The hero is block numerals, not a plain number.
        assert!(text.contains("███"), "the hero did not draw: {text}");
    }

    #[test]
    fn the_activity_tab_draws_a_heatmap_and_a_selected_day() {
        let mut overlay = StatsOverlay::new(fixture());
        overlay.show();
        overlay.tab = Tab::Activity;
        let text = render(&mut overlay, 120, 32);
        for expected in ["less", "more", "7-DAY PULSE", "messages"] {
            assert!(
                text.contains(expected),
                "activity missing {expected:?}: {text}"
            );
        }
        assert!(
            text.contains(&stats::full_day_label(overlay.today()).to_uppercase()),
            "the selected day was not named: {text}"
        );
    }

    #[test]
    fn the_memory_tab_names_both_stores() {
        let mut overlay = StatsOverlay::new(fixture());
        overlay.show();
        overlay.tab = Tab::Memory;
        let text = render(&mut overlay, 120, 32);
        assert!(text.contains("TEMPORAL VAULT"), "{text}");
        assert!(text.contains("CODE GRAPH"), "{text}");
        assert!(text.contains("128"), "entities missing: {text}");
        assert!(text.contains("stale"), "freshness missing: {text}");
    }

    #[test]
    fn the_mcp_tab_keeps_errors_and_tools_visible() {
        let mut overlay = StatsOverlay::new(fixture());
        overlay.show();
        overlay.tab = Tab::Mcp;
        let text = render(&mut overlay, 120, 32);
        for expected in [
            "CALLS",
            "SUCCESS",
            "2 errors",
            "kg_search",
            "BY CALLING AGENT",
            "claude-code",
        ] {
            assert!(text.contains(expected), "mcp missing {expected:?}: {text}");
        }
    }

    #[test]
    fn the_sessions_tab_lists_a_conversation() {
        let mut overlay = StatsOverlay::new(fixture());
        overlay.show();
        overlay.tab = Tab::Sessions;
        let text = render(&mut overlay, 120, 32);
        assert!(text.contains("RECENT CONVERSATIONS"), "{text}");
        assert!(text.contains("fix the login redirect"), "{text}");
    }

    #[test]
    fn number_and_tab_keys_move_between_the_five_pages() {
        let mut overlay = StatsOverlay::new(fixture());
        let mut app = App::new("s", false);
        assert_eq!(overlay.tab, Tab::Overview);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('3')), &mut app);
        assert_eq!(overlay.tab, Tab::Memory);
        overlay.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
        assert_eq!(overlay.tab, Tab::Mcp);
        overlay.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
        assert_eq!(overlay.tab, Tab::Memory);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('5')), &mut app);
        assert_eq!(overlay.tab, Tab::Sessions);
        let action = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert_eq!(action, OverlayAction::Close);
    }

    #[test]
    fn arrows_walk_days_and_never_leave_the_window() {
        let mut overlay = StatsOverlay::new(fixture());
        let mut app = App::new("s", false);
        overlay.tab = Tab::Activity;
        let today = overlay.today();
        overlay.handle_key(KeyEvent::from(KeyCode::Left), &mut app);
        assert_eq!(overlay.cursor, today - 1);
        overlay.handle_key(KeyEvent::from(KeyCode::Up), &mut app);
        assert_eq!(overlay.cursor, today - 8);
        for _ in 0..200 {
            overlay.handle_key(KeyEvent::from(KeyCode::Right), &mut app);
        }
        assert_eq!(overlay.cursor, today, "the cursor cannot enter the future");
        for _ in 0..400 {
            overlay.handle_key(KeyEvent::from(KeyCode::Left), &mut app);
        }
        assert!(
            overlay.cursor >= today - (52 * 7 - 1),
            "the cursor left the 52-week window"
        );
    }

    #[test]
    fn the_range_key_cycles_and_resets_the_cursor() {
        let mut overlay = StatsOverlay::new(fixture());
        let mut app = App::new("s", false);
        assert_eq!(overlay.weeks, 52);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('w')), &mut app);
        assert_eq!(overlay.weeks, 12);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('w')), &mut app);
        assert_eq!(overlay.weeks, 26);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('w')), &mut app);
        assert_eq!(overlay.weeks, 52);
    }

    #[test]
    fn an_empty_page_still_opens_and_says_so() {
        let mut overlay = StatsOverlay::new(Snapshot::default());
        overlay.show();
        let text = render(&mut overlay, 100, 28);
        assert!(
            text.contains("N O T H I N G   M E A S U R E D   Y E T"),
            "{text}"
        );
        assert!(
            overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut App::new("s", false))
                == OverlayAction::Close
        );
    }

    #[test]
    fn compact_numbers_use_one_decimal_and_a_suffix() {
        assert_eq!(compact(999), "999");
        assert_eq!(compact(1_500), "1.5k");
        assert_eq!(compact(2_400_000), "2.4m");
    }

    #[test]
    fn the_hero_keeps_five_rows_for_any_count() {
        for value in [0, 7, 1_234, 9_999_999] {
            assert_eq!(big_count(value).len(), 5);
        }
        assert!(big_count(9_999_999)[0].contains('M') || big_count(9_999_999)[0].contains("██"));
    }

    #[test]
    fn a_sparkline_keeps_one_glyph_per_bucket() {
        let spark = sparkline(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], Color::Green);
        assert_eq!(spark.content.chars().count(), 10);
    }
}
