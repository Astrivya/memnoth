//! Transcript pane: the main conversation view with scroll and follow modes.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, List, ListItem, ListState, Scrollbar, ScrollbarOrientation, ScrollbarState,
};

use crate::tui::app::{App, Entry, EntryRole};
use crate::tui::theme::tokens;

/// One entry's recorded time as `HH:MM`.
///
/// Local time, because this is read next to a wall clock rather than compared
/// across machines. A negative or zero `at_ms` (a session header with no time)
/// clamps to the epoch rather than panicking on a `Duration`.
fn clock(at_ms: i64) -> String {
    chrono::DateTime::<chrono::Local>::from(
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(at_ms.max(0) as u64),
    )
    .format("%H:%M")
    .to_string()
}

/// Whether a role is one of the four tool-call states.
fn is_tool_role(role: EntryRole) -> bool {
    matches!(
        role,
        EntryRole::Tool | EntryRole::ToolDone | EntryRole::ToolFailed | EntryRole::ToolInterrupted
    )
}

/// Roles that start a new thought in the transcript. A gap before one of these
/// is structure, not decoration: it says "a different thing happened here".
fn major_role(role: EntryRole) -> bool {
    matches!(
        role,
        EntryRole::User
            | EntryRole::Answer
            | EntryRole::Error
            | EntryRole::Agent
            | EntryRole::Compaction
    )
}

/// The state word a tool row carries in plain text.
///
/// It is part of the grammar, not decoration: under `NO_COLOR` every token
/// resolves to `Reset`, so the word is the only thing that says what happened.
fn state_word(role: EntryRole) -> &'static str {
    match role {
        EntryRole::Tool => "running",
        EntryRole::ToolDone => "completed",
        EntryRole::ToolFailed => "failed",
        EntryRole::ToolInterrupted => "interrupted",
        _ => "tool",
    }
}

/// The call portion of a tool entry, with any recorded state suffix removed.
///
/// `finish_tool_call` appends ` · completed · N chars` (or the failed variant)
/// to the call text; `interrupt_tool_calls` appends ` · interrupted …`. Those
/// words are *state*, not arguments, so they must not survive into the dedupe
/// key or the one-line summary.
fn tool_call_identity(text: &str) -> String {
    for marker in [" · completed · ", " · failed · ", " · interrupted"] {
        if let Some((call, _)) = text.split_once(marker) {
            return call.trim().to_string();
        }
    }
    text.trim().to_string()
}

/// Split a call into its tool name and the arguments that follow it.
fn split_call(call: &str) -> (&str, &str) {
    let cut = call
        .find(|ch: char| ch.is_whitespace() || ch == '{')
        .unwrap_or(call.len());
    (&call[..cut], call[cut..].trim())
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max || max == 0 {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    // Prefer a word boundary so a truncated command stays readable. A JSON
    // blob has no spaces; there the character cut is the only honest option.
    if let Some(at) = out.rfind(char::is_whitespace) {
        out.truncate(at);
    }
    out.push('…');
    out
}

/// A short, honest summary of a tool call's arguments.
///
/// Nothing is inferred: a path argument becomes `reading <path>`, a query
/// becomes `query: <text>`, and anything else is the argument text itself.
/// A bare tool name earns a fixed descriptor so the row always has two halves.
fn tool_summary(name: &str, args: &str) -> String {
    if let Some((_, rest)) = args.split_once("{\"path\":\"")
        && let Some(path) = rest.split('"').next()
        && !path.is_empty()
    {
        return format!("reading {path}");
    }
    if let Some((_, rest)) = args.split_once("{\"query\":\"")
        && let Some(query) = rest.split('"').next()
        && !query.is_empty()
    {
        return format!("query: {query}");
    }
    let plain = args.trim_matches(|ch| ch == '{' || ch == '}').trim();
    if !plain.is_empty() {
        return clip(plain, 40);
    }
    if name.starts_with("kg") {
        "code graph".to_string()
    } else if name.starts_with("vault") {
        "memory".to_string()
    } else {
        "tool call".to_string()
    }
}

/// Elapsed wall-clock time, rounded down, with no invented precision.
fn tool_age(elapsed_ms: i64) -> String {
    let secs = elapsed_ms.max(0) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {:02}s", secs / 60, secs % 60)
    }
}

/// One deduplicated tool row: a call, its summary, a literal state word and,
/// only while running, the honest elapsed time. The status glyph is added by
/// `style_for` when the row is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolRow {
    role: EntryRole,
    call: String,
    summary: String,
    state: &'static str,
    age: Option<String>,
}

impl ToolRow {
    fn text(&self) -> String {
        let mut text = format!("{} — {} · {}", self.call, self.summary, self.state);
        if let Some(age) = &self.age {
            text.push_str(" · ");
            text.push_str(age);
        }
        text
    }
}

/// Collapse a consecutive run of the same call into one calm row.
///
/// The aggregate role keeps the most live state: a still-running call wins over
/// a settled one, and a failure wins over a plain success. Elapsed time is
/// computed only for a running row, so it is frozen the moment the call lands.
fn aggregate_role(run: &[&Entry]) -> EntryRole {
    if run.iter().any(|entry| entry.role == EntryRole::Tool) {
        EntryRole::Tool
    } else if run.iter().any(|entry| entry.role == EntryRole::ToolFailed) {
        EntryRole::ToolFailed
    } else if run
        .iter()
        .any(|entry| entry.role == EntryRole::ToolInterrupted)
    {
        EntryRole::ToolInterrupted
    } else {
        EntryRole::ToolDone
    }
}

/// Many different calls in one run become one activity row: counts by kind,
/// never a wall of one-line-per-event output. The raw calls stay in the entry
/// list for transcript search and the detail view; this is only the projection.
fn tool_group_row(run: &[&Entry], now_ms: i64) -> ToolRow {
    let role = aggregate_role(run);
    let mut reads = 0usize;
    let mut graph = 0usize;
    let mut memory = 0usize;
    let mut commands = 0usize;
    let mut other = 0usize;
    for entry in run {
        let identity = tool_call_identity(&entry.text);
        let (name, _) = split_call(&identity);
        if matches!(name, "fs_read" | "read_file" | "fs_list" | "glob_search") {
            reads += 1;
        } else if name.starts_with("kg") || name.starts_with("codegraph") {
            graph += 1;
        } else if name.starts_with("mem") || name.starts_with("vault") {
            memory += 1;
        } else if matches!(name, "bash" | "run_command" | "node" | "cmd") {
            commands += 1;
        } else {
            other += 1;
        }
    }
    let mut parts = vec![format!("tools ×{}", run.len())];
    for (label, count) in [
        ("reads", reads),
        ("graph", graph),
        ("memory", memory),
        ("commands", commands),
        ("other", other),
    ] {
        if count > 0 {
            parts.push(format!("{label} {count}"));
        }
    }
    let age = (role == EntryRole::Tool).then(|| {
        let started = run
            .iter()
            .find(|entry| entry.role == EntryRole::Tool)
            .map_or(run[0].at_ms, |entry| entry.at_ms);
        tool_age(now_ms.saturating_sub(started))
    });
    let mut text = parts.join(" · ");
    if let Some(age) = &age {
        text.push_str(" · ");
        text.push_str(age);
    }
    ToolRow {
        role,
        call: "activity".to_string(),
        summary: parts.join(" · "),
        state: state_word(role),
        age,
    }
}

fn tool_row(run: &[&Entry], now_ms: i64) -> ToolRow {
    let role = aggregate_role(run);
    let call_text = tool_call_identity(&run[0].text);
    let (name, args) = split_call(&call_text);
    let call = if run.len() > 1 {
        format!("{name} ×{}", run.len())
    } else {
        name.to_string()
    };
    let age = (role == EntryRole::Tool).then(|| {
        let started = run
            .iter()
            .find(|entry| entry.role == EntryRole::Tool)
            .map_or(run[0].at_ms, |entry| entry.at_ms);
        tool_age(now_ms.saturating_sub(started))
    });
    ToolRow {
        role,
        call,
        summary: tool_summary(name, args),
        state: state_word(role),
        age,
    }
}

/// The transcript as rows: `(entry index, role, text)`.
///
/// Consecutive identical tool calls become one row with a `×N` count. Every
/// other entry keeps its own row and its own index, which is where the
/// timestamp and the selection anchor come from.
fn transcript_rows(entries: &[Entry], now_ms: i64) -> Vec<(usize, EntryRole, String)> {
    let mut rows = Vec::new();
    let mut index = 0;
    while index < entries.len() {
        if is_tool_role(entries[index].role) {
            let identity = tool_call_identity(&entries[index].text);
            let mut end = index + 1;
            while end < entries.len() && is_tool_role(entries[end].role) {
                end += 1;
            }
            let run: Vec<&Entry> = entries[index..end].iter().collect();
            let same_call = run
                .iter()
                .all(|entry| tool_call_identity(&entry.text) == identity);
            let row = if same_call {
                tool_row(&run, now_ms)
            } else {
                tool_group_row(&run, now_ms)
            };
            rows.push((index, row.role, row.text()));
            index = end;
        } else if entries[index].role == EntryRole::Error {
            // A failing delegated agent repeats the same reason on every line.
            // Keeping all of them buries the one answer the person needs.
            let text = &entries[index].text;
            let mut end = index + 1;
            while end < entries.len()
                && entries[end].role == EntryRole::Error
                && &entries[end].text == text
            {
                end += 1;
            }
            let count = end - index;
            let label = if count > 1 {
                format!("{text} ×{count}")
            } else {
                text.clone()
            };
            rows.push((index, EntryRole::Error, label));
            index = end;
        } else {
            rows.push((index, entries[index].role, entries[index].text.clone()));
            index += 1;
        }
    }
    rows
}

/// The slice of rows to build widgets for. A long session must not cost one
/// `ListItem` per row every frame: only the viewport plus a small overscan is
/// drawn, and the list's offset keeps the scrollbar and selection honest.
fn visible_range(scroll: usize, total: usize, height: usize, overscan: usize) -> (usize, usize) {
    if total == 0 {
        return (0, 0);
    }
    let start = scroll.min(total - 1).saturating_sub(overscan);
    let end = start
        .saturating_add(height.saturating_add(overscan.saturating_mul(2)).max(1))
        .min(total);
    (start, end)
}

/// Transcript pane showing the conversation history
#[derive(Debug, Default)]
pub struct TranscriptPane {
    pub visible: bool,
    pub list_state: ListState,
    pub scroll: usize,
    pub follow: bool,
    pub show_timestamps: bool,
    pub max_width: usize,
}

impl TranscriptPane {
    pub fn new() -> Self {
        let mut state = ListState::default();
        state.select(Some(0));
        Self {
            visible: true,
            list_state: state,
            scroll: 0,
            follow: true,
            show_timestamps: true,
            max_width: 120,
        }
    }

    /// Handle key events for the transcript pane
    pub fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> bool {
        if !self.visible {
            return false;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let _shift = key.modifiers.contains(KeyModifiers::SHIFT);

        match key.code {
            KeyCode::Up => {
                self.follow = false;
                if self.scroll > 0 {
                    self.scroll -= 1;
                    self.update_selection(app);
                }
                true
            }
            KeyCode::Down => {
                if self.scroll + 1 < app.entries.len().saturating_sub(1) {
                    self.scroll += 1;
                    self.update_selection(app);
                } else {
                    self.follow = true;
                    self.scroll = app.entries.len().saturating_sub(1);
                    self.update_selection(app);
                }
                true
            }
            KeyCode::PageUp => {
                self.follow = false;
                self.scroll = self.scroll.saturating_sub(20);
                self.update_selection(app);
                true
            }
            KeyCode::PageDown => {
                self.scroll = (self.scroll + 20).min(app.entries.len().saturating_sub(1));
                if self.scroll >= app.entries.len().saturating_sub(1) {
                    self.follow = true;
                }
                self.update_selection(app);
                true
            }
            KeyCode::Home => {
                self.follow = false;
                self.scroll = 0;
                self.update_selection(app);
                true
            }
            KeyCode::End => {
                self.follow = true;
                self.scroll = app.entries.len().saturating_sub(1);
                self.update_selection(app);
                true
            }
            KeyCode::Char('t') if ctrl => {
                self.show_timestamps = !self.show_timestamps;
                true
            }
            KeyCode::Char('f') if ctrl => {
                self.follow = !self.follow;
                if self.follow {
                    self.scroll = app.entries.len().saturating_sub(1);
                    self.update_selection(app);
                }
                true
            }
            _ => false,
        }
    }

    fn update_selection(&mut self, app: &App) {
        if !app.entries.is_empty() {
            self.list_state
                .select(Some(self.scroll.min(app.entries.len() - 1)));
        }
    }

    /// Render the transcript pane
    pub fn render(&mut self, frame: &mut Frame, area: Rect, app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        let rows = transcript_rows(&app.entries, crate::session::now_ms());
        // The deduped row list can be shorter than the entry list. Clamp here
        // so the highlight always lands on a row that was actually drawn.
        let selected = self.scroll.min(rows.len().saturating_sub(1));
        let list_height = area.height.saturating_sub(2) as usize;
        let (start, end) = visible_range(self.scroll, rows.len(), list_height, 4);
        let visible = &rows[start..end];
        self.list_state = self.list_state.clone().with_offset(start);
        self.list_state
            .select((!visible.is_empty()).then_some(selected.saturating_sub(start)));

        // Spoken turns, errors and agent summaries get one empty line before
        // them. Without it a long run of tool rows and failures reads as one
        // wall of text; the gap is the only boundary that survives NO_COLOR.
        let mut previous_role: Option<EntryRole> = None;
        let items: Vec<ListItem> = visible
            .iter()
            .enumerate()
            .map(|(offset, (entry_index, role, text))| {
                let i = start + offset;
                let entry = &app.entries[*entry_index];
                let style = if i == selected {
                    selected_style()
                } else {
                    Style::default()
                };

                let (role_style, role_glyph) = style_for(*role);
                let mut lines = Vec::new();
                if previous_role.is_some_and(|previous| previous != *role)
                    && (major_role(*role) || major_role(previous_role.unwrap()))
                {
                    lines.push(Line::raw(""));
                }
                previous_role = Some(*role);

                // Your messages sit on an ash-toned band, the way terminal
                // coding agents put user turns on a raised surface. It is one
                // token, never a raw colour, and only the user role gets it.
                let band = *role == EntryRole::User;
                let band_style = if band {
                    Style::default().bg(t.surface)
                } else {
                    Style::default()
                };
                let banded = |base: Style| {
                    if band { base.bg(t.surface) } else { base }
                };
                let width = self
                    .max_width
                    .min(area.width.saturating_sub(2) as usize)
                    .max(8);
                let pad = |used: usize| {
                    if band {
                        Span::styled(" ".repeat(width.saturating_sub(used)), band_style)
                    } else {
                        Span::raw("")
                    }
                };

                if self.show_timestamps {
                    let stamp = clock(entry.at_ms);
                    lines.push(Line::from(vec![
                        Span::styled(stamp.clone(), banded(Style::default().fg(t.muted))),
                        pad(stamp.chars().count()),
                    ]));
                }

                // A soft frame around answers, and a titled card around edits,
                // give the eye somewhere to land between tight tool rows.
                if *role == EntryRole::Answer {
                    lines.push(rule("◆ MEMNOTH", width, t, false));
                }
                let is_edit = entry
                    .tool_name
                    .as_deref()
                    .is_some_and(|name| name == "edit_file")
                    || text.trim_start().starts_with("edit_file ");
                if is_edit {
                    lines.push(rule("✎ EDIT", width, t, false));
                    if let Some(detail) = &entry.tool_detail {
                        for detail_line in detail.lines().take(5) {
                            lines.push(Line::from(Span::styled(
                                format!("│ {}", clip(detail_line, width.saturating_sub(3))),
                                Style::default().fg(t.text),
                            )));
                        }
                    }
                }

                let content_lines = wrap_text(text, width);
                for (line_idx, line) in content_lines.iter().enumerate() {
                    if line_idx == 0 {
                        let label = format!("{} ", role_label(*role));
                        let used = 2 + label.chars().count() + line.chars().count();
                        lines.push(Line::from(vec![
                            Span::styled(role_glyph, banded(role_style)),
                            Span::styled(" ", band_style),
                            Span::styled(label, banded(Style::default().fg(t.muted))),
                            Span::styled(line.to_string(), banded(style)),
                            pad(used),
                        ]));
                    } else {
                        lines.push(Line::from(vec![
                            Span::styled("  ", band_style),
                            Span::styled(line.to_string(), banded(style)),
                            pad(2 + line.chars().count()),
                        ]));
                    }
                }
                if *role == EntryRole::Answer || is_edit {
                    lines.push(rule("", width, t, true));
                }

                // Selection is carried by each span's ink above. No item-level
                // fill is applied, so no row paints a band behind its words.
                ListItem::new(lines)
            })
            .collect();

        let list = List::new(items)
            .block(Block::default().borders(Borders::ALL).title(format!(
                " Transcript {} ",
                if self.follow { "●" } else { "○" }
            )))
            .highlight_style(selected_style());

        // Calculate scrollbar state
        let mut scrollbar_state = ScrollbarState::default()
            .content_length(rows.len())
            .viewport_content_length(list_height)
            .position(self.scroll);

        frame.render_stateful_widget(list, area, &mut self.list_state);

        // Render scrollbar
        let scrollbar_area = Rect {
            x: area.x + area.width - 1,
            y: area.y + 1,
            width: 1,
            height: area.height.saturating_sub(2),
        };
        let scrollbar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some(" "))
            .thumb_symbol("▏")
            .thumb_style(Style::default().fg(t.accent).add_modifier(Modifier::DIM));
        frame.render_stateful_widget(scrollbar, scrollbar_area, &mut scrollbar_state);
    }
}

/// Selection changes ink, not fill: bold accent text survives NO_COLOR and
/// theme switches, and no row paints a band behind its words.
fn selected_style() -> Style {
    let t = tokens();
    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
}

/// A thin rule with a label, or a closing rule when `label` is empty.
fn rule(label: &str, width: usize, t: crate::tui::theme::Tokens, closing: bool) -> Line<'static> {
    let text = if closing {
        format!("└{}┘", "─".repeat(width.saturating_sub(2)))
    } else {
        let used = label.chars().count() + 5;
        format!("┌─ {label} {}┐", "─".repeat(width.saturating_sub(used)))
    };
    Line::from(Span::styled(text, Style::default().fg(t.muted)))
}

/// A one-word author label. The glyph carries meaning, but a word survives
/// NO_COLOR, screen-reader mode and a terminal that cannot draw the glyph.
fn role_label(role: EntryRole) -> &'static str {
    match role {
        EntryRole::User => "you",
        EntryRole::Answer => "memnoth",
        EntryRole::Info => "info",
        EntryRole::Error => "error",
        EntryRole::Thinking => "thinking",
        EntryRole::Agent => "agent",
        EntryRole::Compaction => "compaction",
        EntryRole::Tool
        | EntryRole::ToolDone
        | EntryRole::ToolFailed
        | EntryRole::ToolInterrupted => "tool",
    }
}

/// Style for entry role. The tokens mirror the canonical mapping in `ui.rs`;
/// only the glyphs differ between the two transcript renderers.
fn style_for(role: EntryRole) -> (Style, &'static str) {
    let t = tokens();
    match role {
        EntryRole::User => (
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            "❯",
        ),
        EntryRole::Answer => (
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            "◆",
        ),
        EntryRole::Info => (
            Style::default().fg(t.muted).add_modifier(Modifier::BOLD),
            "ℹ",
        ),
        EntryRole::Error => (
            Style::default().fg(t.error).add_modifier(Modifier::BOLD),
            "✗",
        ),
        // The glyph is the state: running, then done in place.
        EntryRole::Tool => (Style::default().fg(t.accent), "▌"),
        EntryRole::ToolDone => (Style::default().fg(t.success), "✓"),
        EntryRole::ToolFailed => (Style::default().fg(t.error), "✗"),
        EntryRole::ToolInterrupted => (Style::default().fg(t.muted), "⊘"),
        EntryRole::Thinking => (
            Style::default().fg(t.muted).add_modifier(Modifier::ITALIC),
            "◇",
        ),
        EntryRole::Agent => (
            Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            "↳",
        ),
        EntryRole::Compaction => (
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            "▣ ",
        ),
    }
}

/// Break text into lines of at most `width` characters.
fn wrap_text(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();

    for word in text.split_whitespace() {
        if current.len() + word.len() + 1 > width && !current.is_empty() {
            lines.push(current);
            current = String::new();
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;

    #[test]
    fn no_raw_colours_in_production_render_code() {
        let source = include_str!("transcript.rs");
        let production = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            !production.contains("Color::"),
            "production render code must use semantic tokens, not raw Color::"
        );
    }

    #[test]
    fn role_styles_use_tokens_and_keep_their_glyphs() {
        let t = tokens();
        let expected = [
            (EntryRole::User, t.accent, "❯"),
            (EntryRole::Answer, t.text, "◆"),
            (EntryRole::Info, t.muted, "ℹ"),
            (EntryRole::Error, t.error, "✗"),
            (EntryRole::Tool, t.accent, "▌"),
            (EntryRole::ToolDone, t.success, "✓"),
            (EntryRole::ToolFailed, t.error, "✗"),
            (EntryRole::ToolInterrupted, t.muted, "⊘"),
            (EntryRole::Thinking, t.muted, "◇"),
            (EntryRole::Agent, t.text, "↳"),
        ];
        for (role, color, glyph) in expected {
            let (style, got_glyph) = style_for(role);
            assert_eq!(got_glyph, glyph, "the glyph is the meaning: {role:?}");
            assert_eq!(style.fg, Some(color), "role ink: {role:?}");
        }
        // Weight and italics are the colour-independent half of the meaning.
        for role in [
            EntryRole::User,
            EntryRole::Answer,
            EntryRole::Info,
            EntryRole::Error,
        ] {
            assert!(
                style_for(role).0.add_modifier.contains(Modifier::BOLD),
                "spoken roles stay bold: {role:?}"
            );
        }
        assert!(
            style_for(EntryRole::Thinking)
                .0
                .add_modifier
                .contains(Modifier::ITALIC)
        );
    }

    #[test]
    fn selection_changes_ink_not_fill() {
        let t = tokens();
        let selected = selected_style();
        assert_eq!(selected.fg, Some(t.accent));
        assert_eq!(selected.bg, None, "no selected-bg band");
        assert!(selected.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn every_colour_in_the_rendered_pane_comes_from_the_tokens() {
        // A different test may switch the global palette while this one runs,
        // so allow the token set of *every* palette, not just the one sampled
        // before the draw. The claim is "only tokens ever reach the pane", not
        // "one particular palette did".
        let mut allowed = vec![Color::Reset];
        for palette in crate::tui::theme::Palette::all() {
            let t = crate::tui::theme::Tokens::for_palette(*palette);
            allowed.extend([
                t.canvas,
                t.surface,
                t.text,
                t.muted,
                t.border,
                t.accent,
                t.success,
                t.warning,
                t.error,
                t.selected_bg,
                t.selected_fg,
            ]);
        }
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "a question".to_string());
        app.push(EntryRole::ToolDone, "a finished tool".to_string());
        let mut pane = TranscriptPane::new();
        let backend = TestBackend::new(60, 10);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| pane.render(frame, Rect::new(0, 0, 60, 10), &app))
            .expect("draw must not fail");
        for cell in terminal.backend().buffer().content() {
            assert!(
                allowed.contains(&cell.fg) && allowed.contains(&cell.bg),
                "a colour outside the token set reached the pane: {cell:?}"
            );
        }
    }

    const NOW: i64 = 1_800_000_000_000;

    fn entry(role: EntryRole, text: &str, at_ms: i64) -> Entry {
        Entry {
            agent_failed: false,
            agent_run_id: None,
            role,
            text: text.to_string(),
            at_ms,
            live: false,
            expanded: false,
            group_expanded: false,
            group_touched: false,
            duration_ms: None,
            stats: None,
            turn_detail: None,
            tool_call_id: None,
            tool_detail: None,
            tool_name: None,
            card: None,
            follow_ups: Vec::new(),
        }
    }

    #[test]
    fn tool_rows_read_as_glyph_name_summary_and_literal_state() {
        let call = entry(
            EntryRole::Tool,
            "kg_search {\"query\":\"auth\"}",
            NOW - 4_000,
        );
        let row = tool_row(&[&call], NOW);
        assert_eq!(row.role, EntryRole::Tool);
        assert_eq!(row.text(), "kg_search — query: auth · running · 4s");

        let (_, glyph) = style_for(EntryRole::Tool);
        assert_eq!(glyph, "▌", "the running glyph still leads the row");

        let done = entry(
            EntryRole::ToolDone,
            "kg_search {\"query\":\"auth\"} · completed · 12 chars",
            NOW - 4_000,
        );
        assert_eq!(
            tool_row(&[&done], NOW).text(),
            "kg_search — query: auth · completed",
            "the recorded state word is not duplicated"
        );
        let failed = entry(
            EntryRole::ToolFailed,
            "bash git push · failed · 3 chars",
            NOW,
        );
        assert_eq!(tool_row(&[&failed], NOW).text(), "bash — git push · failed");
        let interrupted = entry(
            EntryRole::ToolInterrupted,
            "bash git status · interrupted (result not observed)",
            NOW,
        );
        assert_eq!(
            tool_row(&[&interrupted], NOW).text(),
            "bash — git status · interrupted"
        );
    }

    #[test]
    fn consecutive_identical_calls_collapse_to_one_counted_row() {
        let run = vec![
            entry(
                EntryRole::ToolDone,
                "bash git status · completed · 4 chars",
                NOW,
            ),
            entry(
                EntryRole::ToolDone,
                "bash git status · completed · 9 chars",
                NOW,
            ),
            entry(
                EntryRole::ToolDone,
                "bash git status · completed · 2 chars",
                NOW,
            ),
        ];
        let refs: Vec<&Entry> = run.iter().collect();
        let row = tool_row(&refs, NOW);
        assert_eq!(
            row.call, "bash ×3",
            "different result sizes are the same call"
        );
        assert_eq!(row.text(), "bash ×3 — git status · completed");

        let mut entries = vec![entry(EntryRole::User, "check status", NOW)];
        entries.extend(run);
        entries.push(entry(EntryRole::Answer, "clean", NOW));
        let rows = transcript_rows(&entries, NOW);
        assert_eq!(rows.len(), 3, "three tool calls take one row");
        assert_eq!(rows[1].2, "bash ×3 — git status · completed");
    }

    #[test]
    fn only_the_viewport_is_built_for_long_transcripts() {
        assert_eq!(visible_range(0, 1_000, 20, 4), (0, 28));
        assert_eq!(visible_range(500, 1_000, 20, 4), (496, 524));
        assert_eq!(visible_range(999, 1_000, 20, 4), (995, 1_000));
        assert_eq!(visible_range(0, 0, 20, 4), (0, 0));
    }

    #[test]
    fn mixed_tool_runs_become_one_activity_row() {
        let entries = [
            entry(EntryRole::ToolDone, "fs_read {\"path\":\"a.rs\"}", NOW),
            entry(EntryRole::ToolDone, "kg_search {\"query\":\"x\"}", NOW),
            entry(EntryRole::ToolDone, "bash git status", NOW),
            entry(EntryRole::ToolDone, "mem_search {\"query\":\"y\"}", NOW),
        ];
        let refs: Vec<&Entry> = entries.iter().collect();
        let row = tool_group_row(&refs, NOW);
        assert_eq!(row.call, "activity");
        assert!(row.summary.contains("tools ×4"), "{row:?}");
        assert!(row.summary.contains("reads 1"), "{row:?}");
        assert!(row.summary.contains("graph 1"), "{row:?}");
        assert!(row.summary.contains("commands 1"), "{row:?}");
        assert!(row.summary.contains("memory 1"), "{row:?}");
    }

    #[test]
    fn author_labels_survive_without_colour() {
        assert_eq!(role_label(EntryRole::User), "you");
        assert_eq!(role_label(EntryRole::Answer), "memnoth");
        assert_eq!(role_label(EntryRole::Agent), "agent");
        assert_eq!(role_label(EntryRole::Error), "error");
    }

    #[test]
    fn repeated_failures_collapse_to_one_counted_row() {
        let entries = vec![
            entry(EntryRole::Error, "agent failed: 24 rounds", NOW),
            entry(EntryRole::Error, "agent failed: 24 rounds", NOW + 1),
            entry(EntryRole::Error, "agent failed: 24 rounds", NOW + 2),
            entry(EntryRole::Error, "a different failure", NOW + 3),
        ];
        let rows = transcript_rows(&entries, NOW);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].2, "agent failed: 24 rounds ×3");
        assert_eq!(rows[1].2, "a different failure");
    }

    #[test]
    fn truncation_prefers_a_word_boundary() {
        assert_eq!(
            clip("run dir /b && echo ===PLANS===", 20),
            "run dir /b && echo…"
        );
        assert_eq!(clip("kg_search", 4), "kg_…");
    }

    #[test]
    fn spoken_turns_and_errors_get_a_visual_break() {
        for role in [
            EntryRole::User,
            EntryRole::Answer,
            EntryRole::Error,
            EntryRole::Agent,
        ] {
            assert!(major_role(role), "{role:?} begins a new thought");
        }
        for role in [
            EntryRole::Tool,
            EntryRole::ToolDone,
            EntryRole::Info,
            EntryRole::Thinking,
        ] {
            assert!(!major_role(role), "{role:?} is part of the same thought");
        }
    }

    #[test]
    fn elapsed_comes_from_at_ms_and_is_frozen_on_completion() {
        let running = entry(
            EntryRole::Tool,
            "vault recall {\"path\":\"x\"}",
            NOW - 9_000,
        );
        let row = tool_row(&[&running], NOW);
        assert_eq!(row.age.as_deref(), Some("9s"));
        assert_eq!(row.text(), "vault — reading x · running · 9s");

        let settled = entry(
            EntryRole::ToolDone,
            "vault recall {\"path\":\"x\"} · completed · 1 chars",
            NOW - 9_000,
        );
        let settled_row = tool_row(&[&settled], NOW);
        assert_eq!(
            settled_row.age, None,
            "no clock keeps ticking after the result"
        );
        assert_eq!(settled_row.text(), "vault — reading x · completed");

        assert_eq!(tool_age(125_000), "2m 05s");
        assert_eq!(tool_age(-5), "0s");
    }

    #[test]
    fn selected_tool_row_has_ink_but_no_background_band() {
        let mut app = App::new("s", false);
        app.push(
            EntryRole::Tool,
            "kg_search {\"query\":\"auth\"}".to_string(),
        );
        // No user row here: user turns deliberately sit on an ash band.
        let mut pane = TranscriptPane::new();
        pane.scroll = 0;
        let backend = TestBackend::new(70, 12);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| pane.render(frame, Rect::new(0, 0, 70, 12), &app))
            .expect("draw must not fail");
        let cells = terminal.backend().buffer().content();
        for cell in cells {
            assert_eq!(cell.bg, Color::Reset, "no row paints a fill: {cell:?}");
        }
        let text: String = cells.iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("kg_search — query: auth"), "{text}");
        assert!(text.contains("running"), "{text}");
        // The palette can be switched by another test while this one runs, so
        // assert the invariant (ink, never a fill) rather than a sampled colour.
        assert!(selected_style().fg.is_some());
        assert_eq!(selected_style().bg, None);
    }

    #[test]
    fn user_turn_has_an_ash_band_and_the_answer_has_a_frame() {
        // Hold the shared palette lock across sample, draw and assert: a
        // palette-switching test landing mid-draw paints another surface.
        let _guard = crate::tui::theme::palette_test_guard();
        let t = tokens();
        let mut app = App::new("s", false);
        app.push(EntryRole::User, "a question".to_string());
        app.push(EntryRole::Answer, "an answer".to_string());
        let mut pane = TranscriptPane::new();
        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).expect("test terminal");
        terminal
            .draw(|frame| pane.render(frame, Rect::new(0, 0, 80, 20), &app))
            .expect("draw");
        let cells = terminal.backend().buffer().content();
        assert!(
            cells.iter().any(|cell| cell.bg == t.surface),
            "the user turn needs an ash-toned band"
        );
        let text: String = cells.iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("┌─ ◆ MEMNOTH"), "{text}");
        assert!(text.contains("└"), "the answer frame closes: {text}");
    }

    #[test]
    fn no_color_keeps_the_glyph_and_the_state_word() {
        let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        assert_eq!(t.accent, Color::Reset);
        assert_eq!(t.success, Color::Reset);
        assert_eq!(t.error, Color::Reset);

        let call = entry(
            EntryRole::ToolFailed,
            "bash git push · failed · 3 chars",
            NOW,
        );
        let row = tool_row(&[&call], NOW);
        // Colour is gone; the glyph and the literal word are not.
        assert_eq!(style_for(row.role).1, "✗");
        assert!(row.text().contains("failed"), "{:?}", row.text());
    }
}
