//! `/stats` — the machine's memory, graph and MCP activity on one page.
//!
//! The numbers are read once when the page opens, from the vault, the code
//! graph, and the MCP server's append-only call ledger. Nothing here is a
//! marketing estimate: a missing section says it is missing, and a measured zero
//! is drawn as zero.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::stats::Snapshot;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::{Tokens, tokens};

#[derive(Debug)]
pub(crate) struct StatsOverlay {
    visible: bool,
    snapshot: Snapshot,
}

impl StatsOverlay {
    pub(crate) fn new(snapshot: Snapshot) -> Self {
        Self {
            visible: false,
            snapshot,
        }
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

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => OverlayAction::Close,
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        frame.render_widget(Clear, area);
        paint_ground(frame, area, t);

        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                // Five big-digit rows, a label and a detail line, plus borders.
                Constraint::Length(9),
                Constraint::Min(9),
                Constraint::Length(2),
            ])
            .split(area);

        let title = Line::from(vec![
            Span::styled(
                " ◈ MEMNOTH ",
                Style::default()
                    .fg(t.canvas)
                    .bg(t.accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "  /stats  ",
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "the machine, remembered",
                Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
            ),
        ]);
        frame.render_widget(Paragraph::new(title), rows[0]);

        let cards = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Ratio(1, 3),
                Constraint::Ratio(1, 3),
                Constraint::Ratio(1, 3),
            ])
            .split(rows[1]);
        self.hero(
            frame,
            cards[0],
            t,
            self.snapshot.vault.entities.max(0) as u64,
            "ENTITIES",
            &format!(
                "{} relations · {} facts",
                compact(self.snapshot.vault.relations),
                compact(self.snapshot.vault.observations)
            ),
            if self.snapshot.vault.present {
                t.accent
            } else {
                t.muted
            },
        );
        self.hero(
            frame,
            cards[1],
            t,
            self.snapshot.graph.symbols.max(0) as u64,
            "SYMBOLS",
            &format!(
                "{} files · {} refs",
                compact(self.snapshot.graph.files),
                compact(self.snapshot.graph.references)
            ),
            if self.snapshot.graph.present {
                t.success
            } else {
                t.muted
            },
        );
        self.hero(
            frame,
            cards[2],
            t,
            self.snapshot.mcp.calls,
            "MCP CALLS",
            &if self.snapshot.mcp.present {
                format!(
                    "{} err · {} ms avg",
                    compact(self.snapshot.mcp.errors as i64),
                    self.snapshot.mcp.avg_ms
                )
            } else {
                "no calls recorded yet".to_string()
            },
            if self.snapshot.mcp.present {
                t.warning
            } else {
                t.muted
            },
        );

        let panels = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(rows[2]);

        self.vault_and_graph(frame, panels[0], t);
        self.mcp(frame, panels[1], t);

        let footer = Line::from(vec![
            Span::styled(
                " esc ",
                Style::default().fg(t.selected_fg).bg(t.selected_bg),
            ),
            Span::styled(" close   ", Style::default().fg(t.muted)),
            Span::styled(" vault ", Style::default().fg(t.accent)),
            Span::styled("recall / history   ", Style::default().fg(t.muted)),
            Span::styled(" mcp ", Style::default().fg(t.warning)),
            Span::styled("calls land here", Style::default().fg(t.muted)),
        ]);
        frame.render_widget(Paragraph::new(footer).alignment(Alignment::Left), rows[3]);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![("esc", "close stats")]
    }
}

impl StatsOverlay {
    #[allow(clippy::too_many_arguments)]
    fn hero(
        &self,
        frame: &mut Frame,
        area: Rect,
        t: Tokens,
        value: u64,
        label: &str,
        detail: &str,
        color: ratatui::style::Color,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(blend(t.border, color, 45)))
            .style(Style::default().bg(card_ground(t)));
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let mut lines = big_number(value)
            .into_iter()
            .map(|row| {
                Line::from(Span::styled(
                    row,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ))
            })
            .collect::<Vec<_>>();
        lines.push(Line::from(Span::styled(
            format!(" {label}"),
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(Span::styled(
            format!(" {detail}"),
            Style::default().fg(t.muted),
        )));
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn vault_and_graph(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("TEMPORAL VAULT", t, t.accent);
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let vault = &self.snapshot.vault;
        let graph = &self.snapshot.graph;
        let mut lines = Vec::new();
        if vault.present {
            let path_width = inner.width.saturating_sub(13).max(8) as usize;
            lines.push(field("path", &shorten_start(&vault.path, path_width), t));
            lines.push(field(
                "size",
                &format!("{} · {}", compact(vault.entities), human_bytes(vault.bytes)),
                t,
            ));
            lines.push(Line::from(vec![
                Span::styled("  entities  ", Style::default().fg(t.muted)),
                bar(vault.entities as u64, 24, t.accent),
                Span::styled(
                    format!(" {}", compact(vault.entities)),
                    Style::default().fg(t.text),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled("  relations ", Style::default().fg(t.muted)),
                bar(vault.relations as u64, 24, t.success),
                Span::styled(
                    format!(" {}", compact(vault.relations)),
                    Style::default().fg(t.text),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled("  facts     ", Style::default().fg(t.muted)),
                bar(vault.observations as u64, 24, t.warning),
                Span::styled(
                    format!(" {}", compact(vault.observations)),
                    Style::default().fg(t.text),
                ),
            ]));
        } else {
            lines.push(Line::from(Span::styled(
                "  no vault yet — `memnoth vault init`",
                Style::default().fg(t.muted),
            )));
        }

        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "  CODE GRAPH",
            Style::default().fg(t.success).add_modifier(Modifier::BOLD),
        )));
        if graph.present {
            lines.push(field(
                "indexed",
                &format!(
                    "{} files · {} symbols · {} refs",
                    compact(graph.files),
                    compact(graph.symbols),
                    compact(graph.references)
                ),
                t,
            ));
            lines.push(field(
                "freshness",
                &if graph.stale_files > 0 {
                    format!("{} files stale — /kg index", graph.stale_files)
                } else {
                    "up to date".to_string()
                },
                t,
            ));
        } else {
            lines.push(Line::from(Span::styled(
                "  not indexed — /kg index",
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }

    fn mcp(&self, frame: &mut Frame, area: Rect, t: Tokens) {
        let block = panel("MCP ACTIVITY", t, t.warning);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mcp = &self.snapshot.mcp;
        let mut lines = Vec::new();
        if mcp.present {
            lines.push(field(
                "calls",
                &format!(
                    "{} · {} errors · {} ms avg",
                    compact(mcp.calls as i64),
                    compact(mcp.errors as i64),
                    mcp.avg_ms
                ),
                t,
            ));
            lines.push(field(
                "last",
                &mcp.last_ms
                    .map(|last| ago(self.snapshot.at_ms - last))
                    .unwrap_or_else(|| "never".to_string()),
                t,
            ));
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                "  LAST 12 HOURS",
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(vec![
                Span::styled("  ", Style::default()),
                spark(&mcp.hourly, t),
            ]));
            lines.push(Line::raw(""));
            lines.push(Line::from(Span::styled(
                "  TOP TOOLS",
                Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
            )));
            for (tool, count) in &mcp.top_tools {
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  {:<14}", shorten(tool, 14)),
                        Style::default().fg(t.text),
                    ),
                    bar(*count, 12, t.warning),
                    Span::styled(format!(" {count}"), Style::default().fg(t.muted)),
                ]));
            }
            if mcp.top_tools.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  no calls yet",
                    Style::default().fg(t.muted),
                )));
            }
        } else {
            lines.push(Line::from(Span::styled(
                "  no MCP calls recorded yet",
                Style::default().fg(t.muted),
            )));
            lines.push(Line::from(Span::styled(
                "  start a server with `memnoth mcp serve`",
                Style::default().fg(t.muted),
            )));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn panel(title: &str, t: Tokens, color: ratatui::style::Color) -> Block<'static> {
    Block::default()
        .title(Span::styled(
            format!(" {title} "),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(blend(t.border, color, 45)))
        .style(Style::default().bg(card_ground(t)))
}

/// The page ground. A dark palette gets true black, not a tinted wash; a light
/// palette keeps its own canvas so its dark text stays readable.
fn paint_ground(frame: &mut Frame, area: Rect, t: Tokens) {
    frame.render_widget(Block::default().style(Style::default().bg(ground(t))), area);
}

fn ground(t: Tokens) -> Color {
    match t.canvas {
        Color::Rgb(r, g, b) if (r as u16 + g as u16 + b as u16) < 384 => Color::Rgb(0, 0, 0),
        _ => t.canvas,
    }
}

/// Cards are black on a dark palette; the border and the number carry the theme
/// colour instead of a coloured fill behind the text.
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

fn field(label: &str, value: &str, t: Tokens) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {label:<10}"), Style::default().fg(t.muted)),
        Span::styled(value.to_string(), Style::default().fg(t.text)),
    ])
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

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

fn compact(value: i64) -> String {
    if value.abs() >= 1_000_000 {
        format!("{:.1}m", value as f64 / 1_000_000.0)
    } else if value.abs() >= 1_000 {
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

fn bar(value: u64, width: usize, color: ratatui::style::Color) -> Span<'static> {
    let filled = (value.min(width as u64)) as usize;
    Span::styled(
        format!("{}{}", "▰".repeat(filled), "▱".repeat(width - filled)),
        Style::default().fg(color),
    )
}

fn spark(hourly: &[u64; 12], t: Tokens) -> Span<'static> {
    const GLYPHS: [&str; 8] = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇"];
    let max = hourly.iter().copied().max().unwrap_or(0).max(1);
    let text: String = hourly
        .iter()
        .map(|value| GLYPHS[((*value * 7) / max) as usize])
        .collect();
    Span::styled(text, Style::default().fg(t.success))
}

/// Three columns per digit, five rows tall. Large numbers are the one place a
/// terminal can borrow the weight of a dashboard without a bitmap font.
fn big_number(value: u64) -> Vec<String> {
    const HEIGHT: usize = 5;
    const DIGITS: [[&str; HEIGHT]; 10] = [
        ["███", "█ █", "█ █", "█ █", "███"],
        [" █ ", "██ ", " █ ", " █ ", "███"],
        ["███", "  █", "███", "█  ", "███"],
        ["███", "  █", "███", "  █", "███"],
        ["█ █", "█ █", "███", "  █", "  █"],
        ["███", "█  ", "███", "  █", "███"],
        ["███", "█  ", "███", "█ █", "███"],
        ["███", "  █", "  █", "  █", "  █"],
        ["███", "█ █", "███", "█ █", "███"],
        ["███", "█ █", "███", "  █", "███"],
    ];
    let digits = value.to_string();
    let mut rows = vec![String::new(); HEIGHT];
    for (index, ch) in digits.chars().enumerate() {
        let glyph = DIGITS[ch.to_digit(10).unwrap_or(0) as usize];
        for (row, part) in rows.iter_mut().zip(glyph) {
            if index > 0 {
                row.push(' ');
            }
            row.push_str(part);
        }
    }
    rows.iter().map(|row| format!(" {row}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_is_five_rows_of_a_three_wide_glyph() {
        let rows = big_number(0);
        assert_eq!(rows.len(), 5);
        assert!(rows[0].contains("███"));
    }

    #[test]
    fn a_sparkline_keeps_one_glyph_per_hour() {
        let t = tokens();
        let spark = spark(&[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11], t);
        assert_eq!(spark.content.chars().count(), 12);
    }

    #[test]
    fn renders_the_three_panels_with_their_detail_lines() {
        let mut snapshot = Snapshot {
            at_ms: 1_000_000,
            ..Snapshot::default()
        };
        snapshot.vault.present = true;
        snapshot.vault.path = "C:/Users/me/.memnoth/vault.db".into();
        snapshot.vault.entities = 128;
        snapshot.vault.relations = 64;
        snapshot.vault.observations = 32;
        snapshot.graph.present = true;
        snapshot.graph.files = 40;
        snapshot.graph.symbols = 900;
        snapshot.mcp.present = true;
        snapshot.mcp.calls = 12;
        snapshot.mcp.errors = 2;
        snapshot.mcp.top_tools = vec![("kg_search".into(), 7)];

        let mut overlay = StatsOverlay::new(snapshot);
        overlay.show();
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30))
            .expect("test terminal");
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
        assert!(text.contains("TEMPORAL VAULT"), "vault panel missing");
        assert!(text.contains("CODE GRAPH"), "graph panel missing");
        assert!(text.contains("MCP ACTIVITY"), "mcp panel missing");
        assert!(
            text.contains("2 err") && text.contains("0 ms avg"),
            "the MCP detail line was clipped: {text}"
        );
        assert!(text.contains("kg_search"), "top tool missing");
        assert!(
            text.contains("esc") && text.contains("close"),
            "key hint was clipped"
        );
    }
}
