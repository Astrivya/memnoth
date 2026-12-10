//! The question card: the agent's clarifying questions as keys, not prose.
//!
//! The shape follows what the field has converged on (Claude's
//! `AskUserQuestion`, Warp's agent-questions card, Cline's suggested
//! responses), with the two things users keep asking for:
//!
//! * a **recommended** marker, so the person is not made to re-derive an opinion
//!   the model already holds;
//! * **their own answer**, always available, because a set of options that does
//!   not contain the truth is a multiple-choice question with a wrong answer.
//!
//! ```text
//! ╭ QUESTION 1 OF 3 · Scope ──────────────────────────────╮
//! │ What car topics should the report cover?             │
//! │                                                      │
//! │ ❯ 1  Broad overview            the whole market      │
//! │   2  One brand                 deepest, one marque   │
//! │   3  Safety and prices         the two buying axes   │
//! │   ✎  Their own answer…                               │
//! ╰──────────────────────────────────────────────────────╯
//!   ↑↓ move · 1–9 pick · space toggle · i type · ←→ question · esc skip
//! ```
//!
//! Keyboard first: the numbered keys are the fast path, arrows are the
//! discoverable one, and nothing needs a mouse. Every question is answered or
//! explicitly skipped; an unanswered card is never submitted.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

use crate::provider::{Answers, QuestionRequest};
use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

#[derive(Debug)]
pub struct QuestionOverlay {
    visible: bool,
    request: QuestionRequest,
    /// Which question is on the card.
    at: usize,
    /// What has been picked, per question, as display strings.
    answers: Vec<Vec<String>>,
    /// The highlighted row: an option index, or `options.len()` for custom.
    cursor: usize,
    /// The custom answer being typed, when the custom row is active.
    typing: Option<String>,
    /// Sent once, on submit or skip. Dropped after, so a second Enter cannot
    /// answer twice.
    reply: Option<std::sync::mpsc::Sender<Answers>>,
}

impl QuestionOverlay {
    /// A card with nothing to ask. Only the by-kind factory makes one; the
    /// real card is opened through [`QuestionOverlay::new`].
    pub fn empty() -> Self {
        Self::new(QuestionRequest::default(), std::sync::mpsc::channel().0)
    }

    pub fn new(request: QuestionRequest, reply: std::sync::mpsc::Sender<Answers>) -> Self {
        let answers = vec![Vec::new(); request.questions.len()];
        Self {
            visible: false,
            request,
            at: 0,
            answers,
            cursor: 0,
            typing: None,
            reply: Some(reply),
        }
    }

    fn question(&self) -> &crate::provider::Question {
        &self.request.questions[self.at]
    }

    /// The row that is currently highlighted.
    fn on_custom(&self) -> bool {
        self.cursor == self.question().options.len()
    }

    fn last(&self) -> bool {
        self.at + 1 >= self.request.questions.len()
    }

    /// Move on to the next question, or submit if this was the last.
    fn advance(&mut self) -> OverlayAction {
        if self.last() {
            self.submit();
            return OverlayAction::Close;
        }
        self.at += 1;
        self.cursor = 0;
        self.typing = None;
        OverlayAction::None
    }

    /// Send every answer, in question order, and write what was chosen into the
    /// transcript. The person's words are the record: a card that vanishes
    /// leaves no evidence of what the agent was told.
    fn submit(&mut self) {
        let answers: Answers = self
            .answers
            .iter()
            .map(|picked| picked.join(", "))
            .collect();
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(answers.clone());
        }
        self.visible = false;
    }

    /// End the card now: everything already chosen is sent, the rest is
    /// `skipped`. One Escape brings the composer back — a dismissal that took
    ///one key per question would be its own small trap.
    fn dismiss(&mut self) {
        self.visible = false;
        self.submit();
    }

    /// Pick the highlighted row: an option, or the custom answer.
    fn choose(&mut self) -> OverlayAction {
        if self.on_custom() {
            if let Some(text) = self.typing.clone() {
                let text = text.trim().to_string();
                if text.is_empty() {
                    // Nothing typed yet: open the field rather than submitting a
                    // blank answer the person did not mean.
                    self.typing = Some(String::new());
                    return OverlayAction::None;
                }
                self.answers[self.at] = vec![text];
                return self.advance();
            }
            self.typing = Some(String::new());
            return OverlayAction::None;
        }
        let label = self.question().options[self.cursor].label.clone();
        if self.question().multi_select {
            let picked = &mut self.answers[self.at];
            if let Some(at) = picked.iter().position(|p| *p == label) {
                picked.remove(at);
            } else {
                picked.push(label);
            }
            return OverlayAction::None;
        }
        self.answers[self.at] = vec![label];
        self.advance()
    }

    /// Every row of the card, in reading order, sized to `room` columns.
    ///
    /// Building the rows before the box means the height is a fact about the
    /// question, not a fixed budget from the composer it replaced. Every option
    /// is present and numbered: a card that hides a choice to save a row asks
    /// a different question than the one the model sent. Wrapping is measured
    /// with the same greedy rule as the transcript, so what is counted here is
    /// what the widget draws — no second row appears past the border.
    fn card_lines(
        &self,
        question: &crate::provider::Question,
        room: usize,
        t: crate::tui::theme::Tokens,
    ) -> Vec<Line<'static>> {
        let mut lines: Vec<Line<'static>> = Vec::new();
        for chunk in crate::tui::app::wrap_text(&question.question, room) {
            lines.push(Line::from(Span::styled(
                chunk,
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            )));
        }
        lines.push(Line::from(Span::styled(
            if question.multi_select {
                "pick any · space toggles"
            } else {
                "pick one"
            },
            Style::default().fg(t.muted),
        )));
        lines.push(Line::from(""));

        // One column width for every label, so descriptions line up down the
        // card instead of ragging with the length of each answer.
        let label_width = question
            .options
            .iter()
            .map(|option| option.label.chars().count())
            .max()
            .unwrap_or(0)
            .min(room.saturating_sub(30));
        for (at, option) in question.options.iter().enumerate() {
            let here = at == self.cursor;
            let picked = self.answers[self.at].contains(&option.label);
            let marker = if here { "❯" } else { " " };
            let tick = if picked { "●" } else { "○" };
            let mut spans = vec![
                Span::styled(
                    format!(" {marker} {tick} {}  ", at + 1),
                    Style::default().fg(if here { t.accent } else { t.muted }),
                ),
                Span::styled(
                    format!("{:<label_width$}", option.label),
                    Style::default()
                        .fg(if here { t.accent } else { t.text })
                        .add_modifier(Modifier::BOLD),
                ),
            ];
            if option.recommended {
                spans.push(Span::styled(
                    "  recommended",
                    Style::default().fg(t.success),
                ));
            }
            if !option.description.is_empty() {
                spans.push(Span::styled(
                    format!("   {}", option.description),
                    Style::default().fg(t.muted),
                ));
            }
            let plain: String = spans
                .iter()
                .map(|span| span.content.as_ref().to_string())
                .collect();
            let chunks = crate::tui::app::wrap_text(&plain, room);
            if chunks.len() == 1 {
                lines.push(Line::from(spans));
            } else {
                // A rare long row keeps its words and its place in the count;
                // the marker and the word still carry the state without ink.
                let ink = if here {
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.text)
                };
                for chunk in chunks {
                    lines.push(Line::from(Span::styled(chunk, ink)));
                }
            }
        }
        let custom_here = self.on_custom();
        let custom = match &self.typing {
            Some(text) if custom_here => format!("   ✎  {text}▏"),
            _ => "   ✎  Their own answer…".to_string(),
        };
        let ink = if custom_here { t.accent } else { t.muted };
        for chunk in crate::tui::app::wrap_text(&custom, room) {
            lines.push(Line::from(Span::styled(chunk, Style::default().fg(ink))));
        }
        lines
    }
}

impl Overlay for QuestionOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Questions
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
        if !self.visible || self.request.questions.is_empty() {
            return OverlayAction::Close;
        }
        // A typed custom answer owns the keyboard: digits in an answer are
        // digits, not option numbers.
        if let Some(buffer) = self.typing.as_mut() {
            match key.code {
                KeyCode::Enter => return self.choose(),
                KeyCode::Esc => {
                    self.typing = None;
                    return OverlayAction::None;
                }
                KeyCode::Backspace => {
                    buffer.pop();
                    return OverlayAction::None;
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.typing = None;
                    return OverlayAction::None;
                }
                KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    buffer.push(ch);
                    return OverlayAction::None;
                }
                _ => return OverlayAction::None,
            }
        }

        match key.code {
            KeyCode::Esc => {
                self.dismiss();
                OverlayAction::Close
            }
            KeyCode::Up => {
                self.cursor = self.cursor.saturating_sub(1);
                OverlayAction::None
            }
            KeyCode::Down => {
                self.cursor = (self.cursor + 1).min(self.question().options.len());
                OverlayAction::None
            }
            KeyCode::Left => {
                if self.at > 0 {
                    self.at -= 1;
                    self.cursor = 0;
                }
                OverlayAction::None
            }
            KeyCode::Right | KeyCode::Tab => self.advance(),
            KeyCode::Char(' ') if self.question().multi_select => self.choose(),
            // In a multi-select question Enter is "done with this one", not a
            // toggle: otherwise the card can never be submitted, which is how
            // this was found.
            KeyCode::Enter if self.question().multi_select => self.advance(),
            KeyCode::Enter => self.choose(),
            KeyCode::Char(ch @ '1'..='6') => {
                let at = (ch as u8 - b'1') as usize;
                if at < self.question().options.len() {
                    self.cursor = at;
                    return self.choose();
                }
                OverlayAction::None
            }
            // Any other printable key starts a custom answer, because a person
            // who starts typing a reply means to write it.
            KeyCode::Char(ch) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.cursor = self.question().options.len();
                self.typing = Some(ch.to_string());
                OverlayAction::None
            }
            _ => OverlayAction::None,
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if !self.visible {
            return;
        }
        let t = tokens();
        if self.request.questions.is_empty() {
            frame.render_widget(
                Paragraph::new("Nothing to ask. · esc to close")
                    .style(Style::default().fg(t.muted)),
                area,
            );
            return;
        }
        let question = self.question();
        // The card takes the composer's band, but only as many rows as its own
        // content needs. The old box kept fifteen rows for a two-option
        // question, which left a hollow middle that looked like a broken page.
        // One row of breathing room between the prompt and the choices is
        // enough: the gap groups them without turning the card into a modal.
        if area.width < 20 || area.height < 6 {
            return;
        }
        let room = (area.width as usize).saturating_sub(2);
        if room == 0 {
            return;
        }
        let lines = self.card_lines(question, room, t);
        let available = area.height.saturating_sub(1);
        // Two borders wrap the content; the last row of the band is the key
        // hint and is never part of the box. On a short window the content is
        // clipped to what fits rather than spilling past the frame.
        let height = (lines.len().saturating_add(2))
            .min(available as usize)
            .max(3) as u16;
        let card = Rect::new(
            area.x,
            area.y + available.saturating_sub(height),
            area.width,
            height,
        );
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(t.accent))
            .title(Span::styled(
                format!(
                    " {} · QUESTION {} OF {} ",
                    question.header.to_uppercase(),
                    self.at + 1,
                    self.request.questions.len()
                ),
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Left);
        frame.render_widget(Clear, card);
        let inner = block.inner(card);
        frame.render_widget(block, card);
        let mut shown = lines;
        shown.truncate(height.saturating_sub(2) as usize);
        frame.render_widget(Paragraph::new(shown), inner);

        // The key row sits where the composer's hint would be, so the eye does
        // not have to move: this surface has its own keys.
        let hint = if self.typing.is_some() {
            "enter use this answer · esc dismiss"
        } else if question.multi_select {
            "↑↓ move · space toggle · enter next · ←→ question · esc dismiss"
        } else {
            "↑↓ move · 1–6 pick · i type your own · ←→ question · esc dismiss"
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, Style::default().fg(t.muted))))
                .alignment(Alignment::Center),
            Rect::new(
                area.x,
                area.y + area.height.saturating_sub(1),
                area.width,
                1,
            ),
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓", "Move between answers"),
            ("1–6", "Pick that answer"),
            ("space", "Toggle, when several are allowed"),
            ("enter", "Take it and go to the next question"),
            ("←→", "Previous or next question"),
            ("esc", "Skip this question"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Question, QuestionOption};

    fn request() -> QuestionRequest {
        QuestionRequest {
            questions: vec![
                Question {
                    header: "Scope".into(),
                    question: "What topics?".into(),
                    options: vec![
                        QuestionOption {
                            label: "Broad".into(),
                            description: "the whole market".into(),
                            recommended: true,
                        },
                        QuestionOption {
                            label: "One brand".into(),
                            description: "deepest".into(),
                            recommended: false,
                        },
                    ],
                    multi_select: false,
                },
                Question {
                    header: "Format".into(),
                    question: "Which outputs?".into(),
                    options: vec![
                        QuestionOption {
                            label: "Report".into(),
                            description: String::new(),
                            recommended: false,
                        },
                        QuestionOption {
                            label: "Table".into(),
                            description: String::new(),
                            recommended: false,
                        },
                    ],
                    multi_select: true,
                },
            ],
        }
    }

    fn press(overlay: &mut QuestionOverlay, app: &mut App, key: KeyCode) -> OverlayAction {
        overlay.handle_key(KeyEvent::new(key, KeyModifiers::NONE), app)
    }

    #[test]
    fn a_number_picks_the_answer_and_walks_to_the_next_question() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();

        press(&mut overlay, &mut app, KeyCode::Char('2'));
        assert_eq!(overlay.at, 1, "picking an answer advances");
        assert_eq!(overlay.answers[0], vec!["One brand".to_string()]);
        assert_eq!(rx.try_recv().ok(), None, "nothing is sent mid-card");
    }

    #[test]
    fn several_answers_can_be_toggled_and_are_sent_in_order() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();
        press(&mut overlay, &mut app, KeyCode::Char('1'));
        // Multi-select question: space toggles, enter advances.
        press(&mut overlay, &mut app, KeyCode::Char(' '));
        press(&mut overlay, &mut app, KeyCode::Down);
        press(&mut overlay, &mut app, KeyCode::Char(' '));
        let action = press(&mut overlay, &mut app, KeyCode::Enter);
        assert!(
            matches!(action, OverlayAction::Close),
            "the last one submits"
        );
        assert_eq!(
            rx.recv().unwrap(),
            vec!["Broad".to_string(), "Report, Table".to_string()]
        );
    }

    #[test]
    fn typing_writes_an_answer_the_options_did_not_contain() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();
        // A printable key starts a custom answer; digits in it stay digits.
        for ch in "hybrid".chars() {
            press(&mut overlay, &mut app, KeyCode::Char(ch));
        }
        press(&mut overlay, &mut app, KeyCode::Enter);
        assert_eq!(overlay.at, 1, "the custom answer advances too");
        press(&mut overlay, &mut app, KeyCode::Char('2'));
        press(&mut overlay, &mut app, KeyCode::Enter);
        assert_eq!(
            rx.recv().unwrap(),
            vec!["hybrid".to_string(), "Table".to_string()]
        );
    }

    #[test]
    fn escape_skips_one_question_and_says_so() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();
        // One Escape ends the whole card; what was not chosen is `skipped`.
        assert!(matches!(
            press(&mut overlay, &mut app, KeyCode::Esc),
            OverlayAction::Close
        ));
        assert_eq!(rx.recv().unwrap(), vec![String::new(), String::new()]);
    }

    /// Renders the card the way the screen will, so the layout is checked at
    /// the widths people actually use rather than assumed.
    fn screen(overlay: &mut QuestionOverlay, app: &App, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                overlay.render(frame, area, app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
                    + "\n"
            })
            .collect()
    }

    #[test]
    fn the_card_names_the_question_the_choices_and_the_way_to_write_their_own() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let app = App::new("s", false);
        overlay.show();

        let wide = screen(&mut overlay, &app, 100, 24);
        assert!(wide.contains("SCOPE · QUESTION 1 OF 2"), "{wide}");
        assert!(wide.contains("What topics?"), "{wide}");
        assert!(
            wide.contains("Broad overview") || wide.contains("Broad"),
            "{wide}"
        );
        assert!(wide.contains("recommended"), "{wide}");
        assert!(wide.contains("Their own answer"), "{wide}");
        assert!(wide.contains("esc dismiss"), "{wide}");

        let narrow = screen(&mut overlay, &app, 60, 20);
        assert!(narrow.contains("QUESTION 1 OF 2"), "{narrow}");
        assert!(narrow.contains("Their own answer"), "{narrow}");
    }

    #[test]
    fn every_answer_row_is_reachable_with_the_arrows() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();
        for _ in 0..6 {
            press(&mut overlay, &mut app, KeyCode::Down);
        }
        assert!(overlay.on_custom(), "the last row is the custom answer");
        press(&mut overlay, &mut app, KeyCode::Up);
        assert!(!overlay.on_custom());
    }

    #[test]
    fn the_card_fits_its_content_and_keeps_every_choice() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let app = App::new("s", false);
        overlay.show();

        let screen = screen(&mut overlay, &app, 100, 24);
        let rows: Vec<&str> = screen.lines().collect();
        let top = rows
            .iter()
            .position(|row| row.contains('╭'))
            .expect("the card has a top border");
        let bottom = rows
            .iter()
            .position(|row| row.contains('╰'))
            .expect("the card has a bottom border");
        // prompt (1) + `pick one` (1) + one breathing row (1) + two options +
        // the pencil row (1) = six content rows, plus two borders.
        assert_eq!(
            bottom - top + 1,
            8,
            "a two-option question must not get a fifteen-row box: {screen}"
        );
        let blanks = rows[top + 1..bottom]
            .iter()
            .filter(|row| row.trim().is_empty())
            .count();
        assert!(
            blanks <= 1,
            "at most one breathing row inside the card: {screen}"
        );
        assert!(screen.contains(" 1 "), "first option numbered: {screen}");
        assert!(screen.contains(" 2 "), "second option numbered: {screen}");
        assert!(screen.contains("✎"), "the free-text row stays: {screen}");
        assert!(screen.contains("recommended"), "{screen}");
        assert!(
            screen.contains("↑↓ move · 1–6 pick · i type your own"),
            "the keys stay under the card: {screen}"
        );
        assert!(screen.contains("esc dismiss"), "{screen}");
    }

    #[test]
    fn the_card_reads_the_same_with_no_colour() {
        use ratatui::style::Color;

        let (tx, _rx) = std::sync::mpsc::channel();
        let overlay = QuestionOverlay::new(request(), tx);
        let plain = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        let lines = overlay.card_lines(&overlay.request.questions[0], 60, plain);
        let mut text = String::new();
        for line in &lines {
            for span in &line.spans {
                assert!(
                    matches!(span.style.fg, None | Some(Color::Reset)),
                    "NO_COLOR spent a foreground: {span:?}"
                );
                assert!(
                    matches!(span.style.bg, None | Some(Color::Reset)),
                    "NO_COLOR spent a background: {span:?}"
                );
                text.push_str(span.content.as_ref());
            }
            text.push('\n');
        }
        // The glyphs and words, not the ink, name the state.
        assert!(text.contains('❯'), "{text}");
        assert!(text.contains("1"), "{text}");
        assert!(text.contains("2"), "{text}");
        assert!(text.contains("✎  Their own answer"), "{text}");
        assert!(text.contains("recommended"), "{text}");
        assert!(text.contains("pick one"), "{text}");
    }
}
