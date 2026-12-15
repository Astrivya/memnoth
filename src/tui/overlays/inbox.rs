//! `/inbox` — inferred memories awaiting a person's decision.
//!
//! The review-inbox core is stateless like the dreaming core: an inbox
//! arrives as JSON and a decision receipt leaves, and no row is believed
//! until a person decides. So this surface lists the rows the line carried
//! (pending first), and its keys do not decide anything on their own: `a`,
//! `d` and `u` draft the `/review-inbox` command — inbox JSON travelling
//! with it — into the composer, where sending it runs the verb and its
//! receipt answers in the transcript. The question-card shape is borrowed
//! for the affordances (a letter per action, named on the row's own key
//! line); the decision itself stays the person's, on a line they can read
//! and edit before it sends.
//!
//! Keys: arrows/PgUp/PgDn move, `a` approve, `d` decline, `u` undo (decided
//! rows only), Enter approves, Esc/q closes. Ctrl+C peels in the host.
//! Dispositions are words on every row, so Plain mode and `NO_COLOR` lose
//! nothing: colour only ever repeats what the word already said.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde_json::{Value, json};

use crate::output::ellipsize;
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind, strip_one_quote_layer};
use crate::tui::theme::tokens;

const USAGE: &str = "usage: /inbox '<json>' — an inbox array of {\"id\", \"disposition\"} rows \
(an optional \"content\" string is shown beside the id)";

#[derive(Debug, Clone)]
pub(crate) struct InboxRow {
    pub id: String,
    /// The claim as supplied, when the row carried one. Display only: the
    /// core decides on id + disposition, and the drafted line carries
    /// exactly those two fields.
    pub label: String,
    pub disposition: String,
}

#[derive(Debug, Default)]
pub struct InboxOverlay {
    visible: bool,
    input: Option<String>,
    rows: Vec<InboxRow>,
    selected: usize,
    note: Option<String>,
    prompt: Option<String>,
}

impl InboxOverlay {
    /// An empty overlay, used by the factory and the reachability test.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opened by the verb with the JSON half of the line already joined.
    pub fn with_input(input: Option<String>) -> Self {
        Self {
            input,
            ..Self::default()
        }
    }

    fn disposition_rank(disposition: &str) -> usize {
        match disposition {
            "pending" => 0,
            "approved" => 1,
            _ => 2,
        }
    }

    fn counts(&self) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        for row in &self.rows {
            match row.disposition.as_str() {
                "pending" => counts.0 += 1,
                "approved" => counts.1 += 1,
                _ => counts.2 += 1,
            }
        }
        counts
    }

    fn load(&mut self) {
        let Some(raw) = &self.input else {
            self.note = Some(format!(
                "no inbox supplied — the review core holds no queue between calls, so this \
                 surface lists only what the line carries. {USAGE}"
            ));
            return;
        };
        let text = strip_one_quote_layer(raw.trim());
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(error) => {
                self.note = Some(format!("not JSON ({error}). {USAGE}"));
                return;
            }
        };
        let rows: Vec<Value> =
            if let Some(inbox) = value.get("inbox").filter(|inbox| inbox.is_array()) {
                inbox.as_array().cloned().unwrap_or_default()
            } else if let Some(array) = value.as_array() {
                array.clone()
            } else {
                self.note = Some(format!("no 'inbox' array in that JSON. {USAGE}"));
                return;
            };
        let mut parsed: Vec<InboxRow> = Vec::new();
        let mut skipped = 0usize;
        for row in &rows {
            match Self::parse_row(row) {
                Some(parsed_row) => parsed.push(parsed_row),
                None => skipped += 1,
            }
        }
        // Pending first: the rows still invisible to recall are the ones
        // this surface exists for; decided rows stay, auditable, below.
        parsed.sort_by_key(|row| Self::disposition_rank(&row.disposition));
        self.rows = parsed;
        self.selected = 0;
        let skipped_note = if skipped > 0 {
            format!(" · {skipped} row(s) could not be read and were skipped")
        } else {
            String::new()
        };
        self.note = Some(format!(
            "source: supplied inbox via the review-inbox core · a/d draft the decision \
             command in the prompt — sending it runs the stateless core{skipped_note}"
        ));
    }

    fn parse_row(row: &Value) -> Option<InboxRow> {
        let (id, disposition, label) = if let Some(object) = row.as_object() {
            let id = object.get("id")?.as_str()?.trim();
            if id.is_empty() {
                return None;
            }
            let disposition = object
                .get("disposition")
                .and_then(Value::as_str)
                .unwrap_or("pending");
            let label = ["content", "text", "claim"]
                .iter()
                .find_map(|key| object.get(*key).and_then(Value::as_str))
                .unwrap_or(id)
                .to_string();
            (id.to_string(), disposition.to_string(), label)
        } else if let Some(pair) = row.as_array() {
            if pair.len() != 2 {
                return None;
            }
            let id = pair[0].as_str()?;
            let disposition = pair[1].as_str()?;
            (id.to_string(), disposition.to_string(), id.to_string())
        } else {
            return None;
        };
        // An unrecognised state is kept as supplied, never normalised into
        // a belief: it ranks with the decided rows (see `disposition_rank`)
        // and its own word stays on screen for the person to recognise.
        let disposition = disposition.to_ascii_lowercase();
        Some(InboxRow {
            id,
            label,
            disposition,
        })
    }

    fn move_by(&mut self, delta: i64) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as i64 - 1;
        self.selected = (self.selected as i64 + delta).clamp(0, last) as usize;
    }

    /// The one line that decides: the real `/review-inbox` verb, with the
    /// whole inbox travelling because the core decides over a copy.
    fn decision_line(&mut self, action: &str, row: &InboxRow) -> Option<String> {
        if row.id.chars().any(|ch| ch.is_whitespace() || ch == '\'') {
            self.note = Some(format!(
                "id `{}` cannot travel on a drafted line — decide it from a terminal",
                row.id
            ));
            return None;
        }
        let inbox = Value::Array(
            self.rows
                .iter()
                .map(|row| json!({"id": row.id, "disposition": row.disposition}))
                .collect(),
        );
        Some(format!(
            "/review-inbox --action {action} --id {} --inbox '{inbox}'",
            row.id
        ))
    }

    /// `a`/`d` on a pending row, `u` on a decided one. Anything else is a
    /// note saying why the key did not draft, never a silent no-op.
    fn draft_decision(&mut self, action: &str) {
        let Some(row) = self.rows.get(self.selected).cloned() else {
            return;
        };
        let allowed = if action == "undo" {
            row.disposition != "pending"
        } else {
            row.disposition == "pending"
        };
        if !allowed {
            self.note = Some(match action {
                "undo" => format!("nothing to undo — {} is still pending", row.id),
                _ => format!(
                    "{} is already {} — u undoes that decision",
                    row.id, row.disposition
                ),
            });
            return;
        }
        // Take the note away again on success: the line in the composer is
        // the action now.
        self.note = None;
        self.prompt = self.decision_line(action, &row);
    }
}

impl Overlay for InboxOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Inbox
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
    }

    fn on_open(&mut self, _app: &mut App) {
        self.load();
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn take_prompt(&mut self) -> Option<String> {
        self.prompt.take()
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') if !ctrl => return OverlayAction::Close,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-5),
            KeyCode::PageDown => self.move_by(5),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => {
                self.selected = self.rows.len().saturating_sub(1);
            }
            KeyCode::Enter => {
                self.draft_decision("approve");
                if self.prompt.is_some() {
                    return OverlayAction::Close;
                }
            }
            KeyCode::Char('a') if !ctrl => {
                self.draft_decision("approve");
                if self.prompt.is_some() {
                    return OverlayAction::Close;
                }
            }
            KeyCode::Char('d') if !ctrl => {
                self.draft_decision("decline");
                if self.prompt.is_some() {
                    return OverlayAction::Close;
                }
            }
            KeyCode::Char('u') if !ctrl => {
                self.draft_decision("undo");
                if self.prompt.is_some() {
                    return OverlayAction::Close;
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        frame.render_widget(Clear, area);
        let (pending, approved, declined) = self.counts();
        let title = if self.rows.is_empty() {
            " Review Inbox ".to_string()
        } else {
            format!(
                " Review Inbox · {pending} pending · {approved} approved · {declined} declined "
            )
        };
        frame.render_widget(Block::default().title(title).borders(Borders::ALL), area);
        let inner = area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(inner);

        let note = self.note.clone().unwrap_or_else(|| {
            if self.rows.is_empty() {
                "no inbox rows — see the usage line".to_string()
            } else {
                "a drafts the approve command · d decline · u undo a decision".to_string()
            }
        });
        frame.render_widget(
            Paragraph::new(ellipsize(&note, chunks[0].width as usize * 2))
                .wrap(Wrap { trim: true })
                .style(Style::default().fg(t.muted)),
            chunks[0],
        );

        let visible = chunks[1].height as usize;
        let start = self.selected.saturating_sub(visible.saturating_sub(1));
        let lines: Vec<Line> = self
            .rows
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(index, row)| {
                let gutter = if index == self.selected { "> " } else { "  " };
                let width = chunks[1].width.saturating_sub(26) as usize;
                let text = format!(
                    "{gutter}[{}] {} {}",
                    row.disposition,
                    row.id,
                    ellipsize(&row.label, width)
                );
                let style = if index == self.selected {
                    Style::default()
                        .fg(t.accent)
                        .add_modifier(Modifier::REVERSED)
                } else if row.disposition == "pending" {
                    Style::default().fg(t.text)
                } else {
                    Style::default().fg(t.muted)
                };
                Line::from(Span::styled(text, style))
            })
            .collect();
        let body = if lines.is_empty() {
            vec![Line::from(Span::styled(
                "  nothing pending — no inbox rows were supplied",
                Style::default().fg(t.muted),
            ))]
        } else {
            lines
        };
        frame.render_widget(Paragraph::new(body), chunks[1]);

        let keys = "up/down row · a approve · d decline · u undo · esc close";
        frame.render_widget(
            Paragraph::new(ellipsize(keys, chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("up / down", "move row"),
            ("a / enter", "draft the approve command"),
            ("d", "draft the decline command"),
            ("u", "draft the undo command (decided rows)"),
            ("esc", "close"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn inbox() -> InboxOverlay {
        let mut overlay = InboxOverlay::with_input(Some(
            r#"[{"id":"inferred/stack","disposition":"approved"},{"id":"inferred/cache","disposition":"pending","content":"cache key includes tenant"}]"#
                .to_string(),
        ));
        overlay.show();
        overlay.on_open(&mut App::new("s", false));
        overlay
    }

    #[test]
    fn pending_rows_come_first_and_counts_are_on_the_title() {
        let overlay = inbox();
        assert_eq!(overlay.counts(), (1, 1, 0));
        assert_eq!(overlay.rows[0].id, "inferred/cache");
        assert_eq!(overlay.rows[0].label, "cache key includes tenant");
    }

    #[test]
    fn a_drafts_the_real_review_inbox_line_and_closes() {
        let mut overlay = inbox();
        let mut app = App::new("s", false);
        let action = overlay.handle_key(key(KeyCode::Char('a')), &mut app);
        assert_eq!(action, OverlayAction::Close);
        let draft = overlay.take_prompt().expect("a drafts a line");
        assert!(
            draft.starts_with("/review-inbox --action approve --id inferred/cache --inbox '"),
            "{draft}"
        );
        assert!(
            draft.contains(r#""disposition":"pending""#),
            "the inbox travels with the line: {draft}"
        );
        assert_eq!(overlay.take_prompt(), None, "a prompt is handed over once");
    }

    #[test]
    fn decided_rows_refuse_a_second_decision_and_pending_refuses_undo() {
        let mut overlay = inbox();
        let mut app = App::new("s", false);
        // Row 0 is pending: u has nothing to undo.
        assert_eq!(
            overlay.handle_key(key(KeyCode::Char('u')), &mut app),
            OverlayAction::None
        );
        assert_eq!(overlay.take_prompt(), None);
        assert!(
            overlay
                .note
                .as_deref()
                .unwrap_or("")
                .contains("nothing to undo"),
            "{:?}",
            overlay.note
        );
        // Row 1 is approved: a would be a second decision.
        overlay.selected = 1;
        assert_eq!(
            overlay.handle_key(key(KeyCode::Char('a')), &mut app),
            OverlayAction::None
        );
        assert_eq!(overlay.take_prompt(), None);
        assert!(
            overlay
                .note
                .as_deref()
                .unwrap_or("")
                .contains("already approved"),
            "{:?}",
            overlay.note
        );
        // …but u drafts the undo for it.
        assert_eq!(
            overlay.handle_key(key(KeyCode::Char('u')), &mut app),
            OverlayAction::Close
        );
        let draft = overlay.take_prompt().expect("u drafts a line");
        assert!(draft.contains("--action undo"), "{draft}");
    }

    #[test]
    fn bare_opening_is_a_usage_note_not_fake_rows() {
        let mut overlay = InboxOverlay::new();
        overlay.show();
        overlay.on_open(&mut App::new("s", false));
        assert!(overlay.rows.is_empty());
        assert!(
            overlay
                .note
                .as_deref()
                .unwrap_or("")
                .contains("no inbox supplied"),
            "{:?}",
            overlay.note
        );
    }

    #[test]
    fn renders_eighty_by_twentyfour_with_keys_visible() {
        let mut overlay = inbox();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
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
        assert!(text.contains("Review Inbox"), "{text}");
        assert!(text.contains("[pending] inferred/cache"), "{text}");
        assert!(text.contains("esc close"), "key hint was clipped: {text}");
    }
}
