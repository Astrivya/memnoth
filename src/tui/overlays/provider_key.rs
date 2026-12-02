//! The API-key field, shared by the two screens that can ask for one.
//!
//! `/connect` asks for a key to connect a provider. `/models` now asks for the
//! same key when Enter lands on a model whose provider has none — refusing there
//! and naming another screen was the friction: the person had already chosen a
//! model and had to leave, connect, and come back to choose it again.
//!
//! Both ask the same way, so the field lives here rather than twice: masked on
//! screen, a paste accepted whole, whitespace stripped (a trailing newline is a
//! 401 that looks like a bad key), and the secret written to the credential
//! store and nowhere else.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::connect::store_provider_key;
use crate::tui::theme::tokens;

/// What one keypress meant to the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyInput {
    /// Text changed; the field stays open.
    Edit,
    /// Enter with something typed: the key is stored.
    Stored,
    /// Enter with nothing typed: nothing was stored.
    Empty,
    /// Esc: the person backed out.
    Cancelled,
    /// The credential store refused. The field stays open, holding the text.
    Failed(String),
}

/// A masked key field for one provider.
#[derive(Debug, Clone)]
pub(crate) struct KeyForm {
    provider: String,
    display: String,
    text: String,
}

impl KeyForm {
    pub(crate) fn new(provider: impl Into<String>, display: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            display: display.into(),
            text: String::new(),
        }
    }

    pub(crate) fn provider(&self) -> &str {
        &self.provider
    }

    pub(crate) fn display(&self) -> &str {
        &self.display
    }

    /// The key as typed. Never rendered; the callers that draw this use
    /// [`KeyForm::masked`]. Read by the tests that pin what was collected.
    #[cfg(test)]
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.text.chars().count()
    }

    /// Bullets, one per character: the key is never on screen.
    pub(crate) fn masked(&self) -> String {
        "•".repeat(self.len())
    }

    pub(crate) fn push(&mut self, ch: char) {
        self.text.push(ch);
    }

    pub(crate) fn pop(&mut self) {
        self.text.pop();
    }

    /// A pasted key is the normal way to enter one.
    pub(crate) fn paste(&mut self, text: &str) {
        self.text
            .extend(text.chars().filter(|ch| !ch.is_whitespace()));
    }

    /// One keypress: text and backspace edit, enter stores, esc cancels.
    ///
    /// The store is called here rather than by each screen, so neither can
    /// invent its own validation: an empty key is refused before it reaches the
    /// credential store, and a failure hands the reason back to be shown.
    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> KeyInput {
        match key.code {
            KeyCode::Esc => KeyInput::Cancelled,
            KeyCode::Enter => {
                if self.is_empty() {
                    return KeyInput::Empty;
                }
                match store_provider_key(&self.provider, self.text.trim()) {
                    Ok(()) => {
                        self.text.clear();
                        KeyInput::Stored
                    }
                    Err(error) => KeyInput::Failed(format!("cannot store the key: {error:#}")),
                }
            }
            KeyCode::Backspace => {
                self.pop();
                KeyInput::Edit
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT) =>
            {
                self.push(ch);
                KeyInput::Edit
            }
            _ => KeyInput::Edit,
        }
    }

    /// Where the caret goes, given the row the masked text is drawn on and the
    /// column it starts at. Clamped to the row so a long key cannot push the
    /// caret off the screen.
    pub(crate) fn caret(&self, row: Rect, prefix: u16) -> Position {
        let dots = self
            .len()
            .min(row.width.saturating_sub(prefix) as usize) as u16;
        let x = (row.x + prefix + dots).min(row.x + row.width.saturating_sub(1));
        Position::new(x, row.y)
    }

    /// Draw the field as its own bordered prompt, for the screen that has room
    /// for one (`/models`). `/connect` draws it on its status row instead, from
    /// the same state.
    pub(crate) fn render(&self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        frame.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD),
            )
            .title(format!(" key for {} ", self.display))
            .title_style(Style::default().fg(t.text).add_modifier(Modifier::BOLD));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        let mut spans = Vec::new();
        if self.is_empty() {
            spans.push(Span::styled(
                "paste the key",
                Style::default().fg(t.muted),
            ));
        } else {
            spans.push(Span::styled(self.masked(), Style::default().fg(t.text)));
            spans.push(Span::styled(
                format!("  {} chars", self.len()),
                Style::default().fg(t.muted),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), inner);
        frame.set_cursor_position(self.caret(inner, 0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    /// What the field collects is the key, and what it shows is not.
    #[test]
    fn the_key_is_collected_and_shown_as_bullets() {
        let mut form = KeyForm::new("anthropic", "Anthropic (Claude)");
        assert!(form.is_empty());

        for ch in "sk-ant-123".chars() {
            assert_eq!(form.handle_key(key(KeyCode::Char(ch))), KeyInput::Edit);
        }
        assert_eq!(form.text(), "sk-ant-123");
        assert_eq!(form.len(), 10);
        assert_eq!(form.masked(), "•".repeat(10));
        assert!(!form.masked().contains("sk"), "the key never renders");

        assert_eq!(form.handle_key(key(KeyCode::Backspace)), KeyInput::Edit);
        assert_eq!(form.text(), "sk-ant-12");
    }

    /// A paste arrives whole, with the newline a clipboard adds stripped: a key
    /// with a newline in it is a 401 that looks like a bad key.
    #[test]
    fn a_pasted_key_loses_only_its_whitespace() {
        let mut form = KeyForm::new("openai", "OpenAI");
        form.paste(" sk-proj-123\n");
        assert_eq!(form.text(), "sk-proj-123");
    }

    /// Esc is a decision, not an edit: the caller closes the field and keeps
    /// nothing.
    #[test]
    fn escape_cancels_and_keeps_nothing() {
        let mut form = KeyForm::new("google", "Google");
        form.push('x');
        assert_eq!(form.handle_key(key(KeyCode::Esc)), KeyInput::Cancelled);
    }

    /// Enter on an empty field is refused before the credential store is
    /// touched, so a stray return cannot wipe a working key.
    #[test]
    fn enter_on_an_empty_field_stores_nothing() {
        let mut form = KeyForm::new("xai", "xAI");
        form.paste("   ");
        assert_eq!(form.handle_key(key(KeyCode::Enter)), KeyInput::Empty);
    }

    #[test]
    fn the_caret_sits_after_the_masked_text_and_stays_on_the_row() {
        let mut form = KeyForm::new("anthropic", "Anthropic");
        form.paste("abc");
        let caret = form.caret(Rect::new(4, 7, 40, 1), 5);
        assert_eq!(caret, Position::new(4 + 5 + 3, 7));

        let mut long = KeyForm::new("anthropic", "Anthropic");
        long.paste(&"k".repeat(400));
        let caret = long.caret(Rect::new(0, 0, 40, 1), 0);
        assert_eq!(caret.x, 39, "clamped to the last column");
    }
}
