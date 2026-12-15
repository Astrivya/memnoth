//! The Drafts tab of the review hub (`/inbox`, `/dreaming`) — pending
//! drafts, unapproved candidate memories awaiting a decision, from the
//! dreaming core receipt. (The tab reads Drafts, not Dreams: a draft here
//! is a memory not yet believed, and `/goal` is an unrelated surface.)
//!
//! The dreaming core is stateless: drafts arrive as JSON and a receipt
//! leaves, and nothing in this surface stores a draft between calls. So the
//! tab opens on whatever the line carried — a `drafts` array, or a full
//! core invocation (`{"action": …}`) whose receipt it renders — and says so
//! on screen. Enter on a pending row does not pretend to approve anything:
//! it drafts the approve command, drafts array included, into the composer
//! (the Vault surface's `take_prompt` pattern), where sending it runs the
//! same core the terminal verb runs. Tab switching belongs to the hub
//! (`inbox.rs`); this tab only ever sees its own keys.
//!
//! Keys: arrows and PgUp/PgDn move, Enter drafts the approve line for the
//! selected pending draft, Esc/q closes. Ctrl+C peels the layer in the host
//! (`dispatch_key_to_overlay_stack`), like every overlay. All state is words
//! (`pending`/`approved`), so the surface reads the same in Plain mode and
//! under `NO_COLOR`, where the tokens resolve to Reset and only the `>`
//! gutter and weight carry the selection.

use crossterm::event::{KeyCode, KeyEvent};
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

const USAGE: &str = "usage: /dreaming '<json>' — a drafts array, or one dreaming object \
({\"action\":\"recall|propose|approve\", …})";

/// Compatibility alias while the hub lands in stages; removed once the
/// factory and dispatch speak only `ReviewTab`/`ReviewOverlay`.
pub type DreamingOverlay = DreamsTab;

#[derive(Debug, Default)]
pub struct DreamsTab {
    visible: bool,
    input: Option<String>,
    /// Display rows, pending first. The JSON drafted on Enter is rebuilt
    /// from these, so the order a person saw is the order the core gets.
    rows: Vec<crate::dreaming::Draft>,
    selected: usize,
    note: Option<String>,
    prompt: Option<String>,
}

impl DreamsTab {
    /// An empty tab, used by the factory and the reachability test.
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

    /// `(pending, approved)` over the rows this tab loaded.
    pub(crate) fn counts(&self) -> (usize, usize) {
        let approved = self.rows.iter().filter(|row| row.approved).count();
        (self.rows.len() - approved, approved)
    }

    /// Parse one draft row the way the core insists on: an id and a content
    /// string, `approved` a boolean when present.
    fn parse_row(row: &Value) -> Result<crate::dreaming::Draft, String> {
        let id = row["id"]
            .as_str()
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| "a draft row needs a non-blank 'id'".to_string())?;
        let content = row["content"]
            .as_str()
            .ok_or_else(|| "a draft row needs a 'content' string".to_string())?;
        let approved = match row.get("approved") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => return Err("a draft row's 'approved' must be a boolean".to_string()),
        };
        Ok(crate::dreaming::Draft {
            id: id.to_string(),
            content: content.to_string(),
            approved,
        })
    }

    pub(crate) fn load(&mut self) {
        let Some(raw) = &self.input else {
            self.note = Some(format!(
                "no drafts supplied — the dreaming core holds no state between calls, so \
                 this surface shows only what the line carries. {USAGE}"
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
        // A full core invocation: run it and render its receipt, exactly as
        // the terminal verb answers. Recall receipts carry `recallable`
        // (approved only); propose/approve receipts carry every draft.
        if value.get("action").is_some() {
            match crate::dreaming::run(&value) {
                Ok(receipt) => {
                    let key = if receipt.get("drafts").is_some() {
                        "drafts"
                    } else {
                        "recallable"
                    };
                    let parsed = receipt[key].as_array().map(|rows| {
                        rows.iter()
                            .map(Self::parse_row)
                            .collect::<Result<Vec<_>, _>>()
                    });
                    match parsed {
                        Some(Ok(mut drafts)) => {
                            // Recall rows omit `approved`; approved is their
                            // membership in that list, which the core defines.
                            if key == "recallable" {
                                for draft in &mut drafts {
                                    draft.approved = true;
                                }
                            }
                            self.set_rows(drafts);
                            let effect = receipt["effect"]
                                .as_str()
                                .map(|effect| format!(" — {effect}"))
                                .unwrap_or_default();
                            let hidden = receipt["hidden"].as_u64().unwrap_or(0);
                            let hidden_note = if hidden > 0 {
                                format!(" · {hidden} hidden from recall")
                            } else {
                                String::new()
                            };
                            self.note = Some(format!(
                                "source: dreaming core receipt (action {}){effect}{hidden_note}",
                                receipt["action"].as_str().unwrap_or("?")
                            ));
                        }
                        _ => {
                            self.note =
                                Some("the dreaming receipt carried no readable drafts".to_string());
                        }
                    }
                }
                Err(error) => self.note = Some(format!("{error:#}")),
            }
            return;
        }
        // A bare digest: a drafts array, or an object holding one. The
        // recall core runs over the same rows so the hidden count on screen
        // is the gate's answer, not this surface's arithmetic.
        let rows: Vec<Value> =
            if let Some(drafts) = value.get("drafts").filter(|drafts| drafts.is_array()) {
                drafts.as_array().cloned().unwrap_or_default()
            } else if let Some(array) = value.as_array() {
                array.clone()
            } else {
                self.note = Some(format!("no 'drafts' array in that JSON. {USAGE}"));
                return;
            };
        let mut drafts = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            match Self::parse_row(row) {
                Ok(draft) => drafts.push(draft),
                Err(error) => {
                    self.note = Some(format!("drafts[{index}]: {error}"));
                    return;
                }
            }
        }
        let hidden = crate::dreaming::run(&json!({
            "action": "recall",
            "drafts": crate::dreaming::render_drafts(&drafts),
        }))
        .ok()
        .and_then(|receipt| receipt["hidden"].as_u64())
        .unwrap_or(0);
        self.set_rows(drafts);
        self.note = Some(format!(
            "source: supplied drafts via the dreaming core · {hidden} hidden from recall \
             until approved — nothing is stored by this surface"
        ));
    }

    /// Pending first, stable within each state, so the rows awaiting a
    /// decision are the first ones the arrows reach.
    fn set_rows(&mut self, mut drafts: Vec<crate::dreaming::Draft>) {
        drafts.sort_by_key(|draft| draft.approved);
        self.rows = drafts;
        self.selected = 0;
    }

    fn move_by(&mut self, delta: i64) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as i64 - 1;
        let next = (self.selected as i64 + delta).clamp(0, last);
        self.selected = next as usize;
    }

    /// Enter's promise: draft the approve command for a pending row into
    /// the composer. The drafts array travels with it because the core is
    /// stateless; sending the line is what approves, and the receipt that
    /// comes back reopens this surface showing the gate open.
    fn draft_approve(&mut self) {
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        if row.approved {
            self.note = Some(format!("{} is already approved", row.id));
            return;
        }
        let line = json!({
            "action": "approve",
            "id": row.id,
            "drafts": crate::dreaming::render_drafts(&self.rows),
        })
        .to_string();
        self.prompt = Some(format!("/dreaming '{line}'"));
    }

    /// The drafted line, handed over once. The hub drains this after the key.
    pub(crate) fn take_prompt(&mut self) -> Option<String> {
        self.prompt.take()
    }

    /// This tab's keys only. Tab switching is the hub's, handled before
    /// delegation, so `Tab`/`]`/`[` never reach here.
    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> OverlayAction {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return OverlayAction::Close,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-5),
            KeyCode::PageDown => self.move_by(5),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => {
                self.selected = self.rows.len().saturating_sub(1);
            }
            KeyCode::Enter => {
                self.draft_approve();
                if self.prompt.is_some() {
                    return OverlayAction::Close;
                }
            }
            _ => {}
        }
        OverlayAction::None
    }

    pub(crate) fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("tab / ]", "next review tab"),
            ("[", "previous review tab"),
            ("up / down", "move row"),
            ("pgup / pgdn", "jump five rows"),
            ("enter", "draft the approve command"),
            ("esc", "close"),
        ]
    }
}

impl Overlay for DreamsTab {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Dreaming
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
        self.take_prompt()
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        DreamsTab::handle_key(self, key)
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        frame.render_widget(Clear, area);
        let (pending, approved) = self.counts();
        let title = if self.rows.is_empty() {
            " Drafts ".to_string()
        } else {
            format!(" Drafts · {} pending · {} approved ", pending, approved)
        };
        frame.render_widget(Block::default().title(title).borders(Borders::ALL), area);
        let inner = area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        });
        self.render_body(frame, inner);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        DreamsTab::help_text(self)
    }
}

impl DreamsTab {
    /// The tab's body inside whatever frame the hub gives it: source note,
    /// rows, key line. No border of its own — the hub owns the frame.
    pub(crate) fn render_body(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // source / receipt note
                Constraint::Min(0),    // rows
                Constraint::Length(1), // keys
            ])
            .split(area);

        let note = self.note.clone().unwrap_or_else(|| {
            if self.rows.is_empty() {
                "no drafts — see the usage line".to_string()
            } else {
                "enter drafts the approve command for the selected pending draft".to_string()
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
                let state = if row.approved { "approved" } else { "pending" };
                let width = chunks[1].width.saturating_sub(24) as usize;
                let text = format!(
                    "{gutter}[{state}] {} {}",
                    row.id,
                    ellipsize(&row.content, width)
                );
                let style = if index == self.selected {
                    Style::default()
                        .fg(t.accent)
                        .add_modifier(Modifier::REVERSED)
                } else if row.approved {
                    Style::default().fg(t.muted)
                } else {
                    Style::default().fg(t.text)
                };
                Line::from(Span::styled(text, style))
            })
            .collect();
        let body = if lines.is_empty() {
            vec![Line::from(Span::styled(
                "  nothing to list — no drafts were supplied",
                Style::default().fg(t.muted),
            ))]
        } else {
            lines
        };
        frame.render_widget(Paragraph::new(body), chunks[1]);

        let keys = "tab/] next · [ prev · up/down · enter approve · esc close";
        frame.render_widget(
            Paragraph::new(ellipsize(keys, chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn digest() -> DreamsTab {
        let mut overlay = DreamsTab::with_input(Some(
            r#"{"drafts":[{"id":"dream/0002","content":"second thought","approved":true},{"id":"dream/0001","content":"first thought"}]}"#
                .to_string(),
        ));
        overlay.show();
        overlay.on_open(&mut App::new("s", false));
        overlay
    }

    #[test]
    fn supplied_drafts_list_pending_first_with_honest_counts() {
        let overlay = digest();
        assert_eq!(overlay.counts(), (1, 1));
        assert_eq!(overlay.rows[0].id, "dream/0001", "pending rows come first");
        let note = overlay.note.as_deref().unwrap_or("");
        assert!(note.contains("hidden from recall"), "{note}");
        assert!(note.contains("nothing is stored"), "{note}");
    }

    #[test]
    fn enter_drafts_the_approve_command_once_and_closes() {
        let mut overlay = digest();
        let action = overlay.handle_key(key(KeyCode::Enter));
        assert_eq!(action, OverlayAction::Close);
        let draft = overlay.take_prompt().expect("enter drafts a line");
        assert!(draft.starts_with("/dreaming '"), "{draft}");
        assert!(draft.contains(r#""action":"approve""#), "{draft}");
        assert!(draft.contains(r#""id":"dream/0001""#), "{draft}");
        assert_eq!(overlay.take_prompt(), None, "a prompt is handed over once");
    }

    #[test]
    fn an_approved_row_has_no_enter_to_give() {
        let mut overlay = digest();
        overlay.selected = 1;
        let action = overlay.handle_key(key(KeyCode::Enter));
        assert_eq!(action, OverlayAction::None);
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
    }

    #[test]
    fn the_core_receipt_shape_renders_too() {
        // `{"action": …}` is the terminal verb's own shape: the receipt it
        // returns is what this surface renders, drafts and all.
        let mut overlay = DreamsTab::with_input(Some(
            r#"{"action":"recall","drafts":[{"id":"dream/0001","content":"kept","approved":true},{"id":"dream/0002","content":"held"}]}"#
                .to_string(),
        ));
        overlay.show();
        overlay.on_open(&mut App::new("s", false));
        assert_eq!(overlay.counts(), (0, 1));
        assert!(
            overlay.note.as_deref().unwrap_or("").contains("1 hidden"),
            "{:?}",
            overlay.note
        );
    }

    #[test]
    fn bare_opening_is_a_usage_note_not_fake_rows() {
        let mut overlay = DreamsTab::new();
        overlay.show();
        overlay.on_open(&mut App::new("s", false));
        assert!(overlay.rows.is_empty());
        assert!(
            overlay
                .note
                .as_deref()
                .unwrap_or("")
                .contains("no drafts supplied"),
            "{:?}",
            overlay.note
        );
        // Navigation on an empty list must not panic or move.
        for code in [KeyCode::Down, KeyCode::Up, KeyCode::PageDown, KeyCode::End] {
            assert_eq!(overlay.handle_key(key(code)), OverlayAction::None);
        }
        assert_eq!(overlay.selected, 0);
    }

    #[test]
    fn renders_eighty_by_twentyfour_with_keys_visible() {
        let mut overlay = digest();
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
        assert!(text.contains("Drafts"), "{text}");
        assert!(text.contains("[pending] dream/0001"), "{text}");
        assert!(text.contains("esc close"), "key hint was clipped: {text}");
    }
}
