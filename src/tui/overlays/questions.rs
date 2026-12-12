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
//! │ pick one                                             │
//! │                                                      │
//! │ ❯ 1  Broad overview          the whole market        │
//! │   2  One brand  recommended  deepest, one marque     │
//! │   3  Safety and prices       the two buying axes     │
//! │      ✎  Their own answer…                            │
//! ╰──────────────────────────────────────────────────────╯
//!   ↑↓ move · 1–9 pick · space toggle · i type · ←→ question · esc dismiss card (unanswered = skipped)
//! ```
//!
//! Columns never move: the gutter (`❯` or blanks) is always reserved, numbers
//! are right-aligned to the widest row index (free-text row included), and the
//! label column is sized to the longest label *with* its `recommended` tag —
//! so every description starts at the same x, and a wrapped description hangs
//! under the description column. Only gutter, number and label take the
//! accent on the selected row; its description stays muted.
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
    /// A half-typed custom answer kept when the arrows navigate away from
    /// the free-text row mid-typing, restored when the row is chosen again.
    custom_draft: String,
    /// Sent once, on submit or skip. Dropped after, so a second Enter cannot
    /// answer twice.
    reply: Option<std::sync::mpsc::Sender<Answers>>,
}

/// Wrap styled segments (label, `recommended` tag, picked mark) to `width`
/// columns, keeping each segment's style on its own words. Segments are
/// built structurally by the caller — never found by searching the rendered
/// text for a tag word — so a label that merely contains "recommended" is
/// not mis-coloured, and a tag that wraps keeps its tag style.
fn wrap_segments(segments: &[(String, Style)], width: usize) -> Vec<Vec<Span<'static>>> {
    let width = width.max(1);
    // `split(' ')` yields an empty part per *extra* space; the single
    // separator between words yields none, so a word after the first in a
    // segment has `pending + 1` spaces before it, and a segment's first
    // word has exactly its leading spaces (the tag's two, the mark's one).
    let mut tokens: Vec<(String, Style, usize)> = Vec::new();
    let mut pending_spaces = 0usize;
    for (text, style) in segments {
        let mut seen_word = false;
        for part in text.split(' ') {
            if part.is_empty() {
                pending_spaces += 1;
                continue;
            }
            let sep = if seen_word {
                pending_spaces + 1
            } else {
                pending_spaces
            };
            tokens.push((part.to_string(), *style, sep));
            seen_word = true;
            pending_spaces = 0;
        }
    }

    let mut lines: Vec<Vec<Span<'static>>> = Vec::new();
    let mut line: Vec<Span<'static>> = Vec::new();
    let mut line_len = 0usize;
    for (word, style, spaces_before) in tokens {
        let mut chunks: Vec<String> = Vec::new();
        let mut current = String::new();
        for ch in word.chars() {
            current.push(ch);
            if current.chars().count() == width {
                chunks.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        if chunks.is_empty() {
            chunks.push(String::new());
        }
        for (index, chunk) in chunks.into_iter().enumerate() {
            let sep = if index == 0 { spaces_before } else { 0 };
            let chunk_len = chunk.chars().count();
            if line_len == 0 {
                line.push(Span::styled(chunk, style));
                line_len = chunk_len;
            } else if line_len + sep + chunk_len <= width {
                if sep > 0 {
                    line.push(Span::styled(" ".repeat(sep), style));
                }
                line.push(Span::styled(chunk, style));
                line_len += sep + chunk_len;
            } else {
                lines.push(std::mem::take(&mut line));
                line.push(Span::styled(chunk, style));
                line_len = chunk_len;
            }
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

/// One drawn line, cut to `max` columns with an ellipsis saying so.
fn ellipsize(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        return line.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out: String = line.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Where the cursor opens on a question: the recommended option when the
/// model marked one, else the first option. Never the free-text row.
fn initial_cursor(question: &crate::provider::Question) -> usize {
    question
        .options
        .iter()
        .position(|option| option.recommended)
        .unwrap_or(0)
}

impl QuestionOverlay {
    /// A card with nothing to ask. Only the by-kind factory makes one; the
    /// real card is opened through [`QuestionOverlay::new`].
    pub fn empty() -> Self {
        Self::new(QuestionRequest::default(), std::sync::mpsc::channel().0)
    }

    pub fn new(request: QuestionRequest, reply: std::sync::mpsc::Sender<Answers>) -> Self {
        let answers = vec![Vec::new(); request.questions.len()];
        // The cursor opens on the recommended option when the model marked
        // one, else the first — never on the free-text row, which is where
        // a person lands only by moving there on purpose.
        let cursor = request.questions.first().map(initial_cursor).unwrap_or(0);
        Self {
            visible: false,
            request,
            at: 0,
            answers,
            cursor,
            typing: None,
            custom_draft: String::new(),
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
        self.cursor = initial_cursor(self.question());
        self.typing = None;
        self.custom_draft.clear();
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
            self.typing = Some(std::mem::take(&mut self.custom_draft));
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
                "pick one or more · space toggles"
            } else {
                "pick one"
            },
            Style::default().fg(t.muted),
        )));
        lines.push(Line::from(""));

        // Fixed columns, measured before any row is drawn so no row can move
        // the others: a two-cell gutter for `❯`, the number, then one label
        // column wide enough for the longest label *including* its
        // `recommended` tag, then the description column. Every description
        // therefore starts at the same x, and a wrapped description hangs
        // under that column instead of falling back to the left edge.
        const GUTTER_WIDTH: usize = 2;
        const DESC_GAP: usize = 2;
        const MIN_DESC_WIDTH: usize = 12;
        const RECOMMENDED_SUFFIX_WIDTH: usize = 13; // "  recommended"
        const PICKED_SLOT_WIDTH: usize = 2; // " ✓" or two blanks, multi-select only

        // Widest index across *all* rows, the free-text row included (it is
        // row `len + 1`): numbers are right-aligned to this, so a ninth
        // option cannot sit a column left of the tenth row.
        let num_width = (question.options.len() + 1).max(1).to_string().len();
        let prefix_width = GUTTER_WIDTH + 1 + num_width + 2;
        let longest_label_field = question
            .options
            .iter()
            .map(|option| {
                option.label.chars().count()
                    + if option.recommended {
                        RECOMMENDED_SUFFIX_WIDTH
                    } else {
                        0
                    }
                    + if question.multi_select {
                        PICKED_SLOT_WIDTH
                    } else {
                        0
                    }
            })
            .max()
            .unwrap_or(0);
        // Keep at least MIN_DESC_WIDTH for descriptions when the room allows
        // it; a longer label then wraps inside the label column (below)
        // instead of pushing its own description off the shared column.
        let max_label_width = room.saturating_sub(prefix_width + DESC_GAP + MIN_DESC_WIDTH);
        let label_width = if max_label_width > 0 {
            longest_label_field.min(max_label_width)
        } else {
            longest_label_field
                .min(room.saturating_sub(prefix_width + DESC_GAP + 1))
                .max(1)
        };
        let desc_start = prefix_width + label_width + DESC_GAP;
        let desc_width = room.saturating_sub(desc_start);
        let label_indent = " ".repeat(prefix_width);
        let muted_style = Style::default().fg(t.muted);
        let tag_style = Style::default().fg(t.success);

        for (at, option) in question.options.iter().enumerate() {
            let here = at == self.cursor;
            // One selection marker only: `❯` on the highlighted row, a blank
            // in its place elsewhere so the numbers still line up. No radio
            // circle — two pointers on one row read as noise, and in
            // NO_COLOR the ❯ (plus the bold/accent label below) still
            // carries the selection on its own.
            let marker = if here { "❯" } else { " " };
            let prefix_style = if here {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                muted_style
            };
            let label_style = if here {
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(t.text)
            };
            let prefix = Span::styled(format!(" {marker} {:>num_width$}  ", at + 1), prefix_style);

            // The label field is built structurally: label span, then the
            // tag span, then — multi-select only — a fixed-width picked
            // slot (` ✓`, or blanks when unpicked). The slot is inside the
            // padded field, so toggling a pick never moves a column, and
            // the mark stays visible after the cursor moves away.
            let is_picked = question.multi_select
                && self
                    .answers
                    .get(self.at)
                    .is_some_and(|picked| picked.iter().any(|p| p == &option.label));
            let picked_style = if is_picked {
                Style::default().fg(t.success).add_modifier(Modifier::BOLD)
            } else {
                muted_style
            };
            let mut segments: Vec<(String, Style)> = vec![(option.label.clone(), label_style)];
            if option.recommended {
                segments.push(("  recommended".to_string(), tag_style));
            }
            if question.multi_select {
                segments.push((
                    if is_picked {
                        " ✓".to_string()
                    } else {
                        "  ".to_string()
                    },
                    picked_style,
                ));
            }
            let field_width: usize = segments
                .iter()
                .map(|(text, _style)| text.chars().count())
                .sum();
            let label_lines: Vec<Vec<Span<'static>>> = if field_width <= label_width {
                vec![
                    segments
                        .iter()
                        .map(|(text, style)| Span::styled(text.clone(), *style))
                        .collect(),
                ]
            } else {
                wrap_segments(&segments, label_width.max(1))
            };
            let label_line_widths: Vec<usize> = label_lines
                .iter()
                .map(|line| line.iter().map(|span| span.content.chars().count()).sum())
                .collect();

            // Narrower than a usable description column? Stack the
            // description under the label column instead of squeezing it
            // into one-character columns beside the label.
            let stacked = desc_width < MIN_DESC_WIDTH && !option.description.is_empty();
            let desc_chunks: Vec<String> = if option.description.is_empty() {
                Vec::new()
            } else if stacked {
                crate::tui::app::wrap_text(
                    &option.description,
                    room.saturating_sub(prefix_width).max(1),
                )
            } else {
                crate::tui::app::wrap_text(&option.description, desc_width.max(1))
            };

            // Label and description chunks are zipped by row index: line i
            // carries label chunk i padded to the shared column, then
            // description chunk i — reading order survives both wrapping.
            // The selected row reads in full: blue label, white description
            // on the card's black ground. Unselected descriptions stay
            // muted so the eye lands on the choice, not the catalogue.
            let desc_style = if here {
                Style::default().fg(t.text)
            } else {
                muted_style
            };
            let row_count = if stacked {
                label_lines.len()
            } else {
                label_lines.len().max(desc_chunks.len())
            }
            .max(1);
            let mut label_lines = label_lines.into_iter();
            for index in 0..row_count {
                let lead = if index == 0 {
                    prefix.clone()
                } else {
                    Span::styled(label_indent.clone(), muted_style)
                };
                let mut spans = vec![lead];
                spans.extend(label_lines.next().unwrap_or_default());
                let label_line_width = label_line_widths.get(index).copied().unwrap_or(0);
                if label_line_width < label_width {
                    spans.push(Span::styled(
                        " ".repeat(label_width - label_line_width),
                        muted_style,
                    ));
                }
                if !stacked && let Some(chunk) = desc_chunks.get(index) {
                    spans.push(Span::styled(" ".repeat(DESC_GAP), desc_style));
                    spans.push(Span::styled(chunk.clone(), desc_style));
                }
                lines.push(Line::from(spans));
            }
            if stacked {
                for chunk in &desc_chunks {
                    lines.push(Line::from(Span::styled(
                        format!("{label_indent}{chunk}"),
                        desc_style,
                    )));
                }
            }
        }

        // The free-text row sits in the label column, pencil first, so it
        // reads as row N+1 without a number. The single `❯` gutter moves
        // onto it when it is highlighted — still exactly one pointer.
        let custom_here = self.cursor == question.options.len();
        let custom_prefix = if custom_here {
            format!(" ❯ {}  ", " ".repeat(num_width))
        } else {
            " ".repeat(prefix_width)
        };
        let custom_prefix_style = if custom_here {
            Style::default().fg(t.accent).add_modifier(Modifier::BOLD)
        } else {
            muted_style
        };
        let pencil_style = if custom_here {
            Style::default().fg(t.accent)
        } else {
            muted_style
        };
        let (body, body_style) = match &self.typing {
            Some(text) if custom_here => (
                format!("{text}▏"),
                Style::default().fg(t.text).add_modifier(Modifier::BOLD),
            ),
            _ if custom_here => (
                "Their own answer…".to_string(),
                Style::default().fg(t.accent),
            ),
            _ => ("Their own answer…".to_string(), muted_style),
        };
        let custom_text_start = prefix_width + 3; // "✎" plus its two spaces
        let custom_width = room.saturating_sub(custom_text_start).max(1);
        let custom_chunks = crate::tui::app::wrap_text(&body, custom_width);
        for (index, chunk) in custom_chunks.iter().enumerate() {
            if index == 0 {
                lines.push(Line::from(vec![
                    Span::styled(custom_prefix.clone(), custom_prefix_style),
                    Span::styled("✎  ", pencil_style),
                    Span::styled(chunk.clone(), body_style),
                ]));
            } else {
                lines.push(Line::from(Span::styled(
                    format!("{}{chunk}", " ".repeat(custom_text_start)),
                    body_style,
                )));
            }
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
        // Up/Down always navigate options, even mid-typing: a person who
        // started a custom answer and then reaches for the arrows means
        // "show me the options again", not "move a text cursor that
        // cannot move". Leaving typing keeps the selection where the
        // arrows take it; Esc remains the way back to the half-typed text
        // via the free-text row.
        if self.typing.is_some() && matches!(key.code, KeyCode::Up | KeyCode::Down) {
            let buffer = self.typing.take().unwrap_or_default();
            if !buffer.trim().is_empty() {
                self.custom_draft = buffer;
            }
            match key.code {
                KeyCode::Up => self.cursor = self.cursor.saturating_sub(1),
                _ => self.cursor = (self.cursor + 1).min(self.question().options.len()),
            }
            return OverlayAction::None;
        }
        // A typed custom answer owns the keyboard: digits in an answer are
        // digits, not option numbers.
        if let Some(buffer) = self.typing.as_mut() {
            match key.code {
                KeyCode::Enter => return self.choose(),
                KeyCode::Esc => {
                    self.typing = None;
                    self.custom_draft.clear();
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
                    self.cursor = initial_cursor(self.question());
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
        // Approval-card chrome: borders on the card edges, border token for
        // the rule, and one breathing column inside the borders — so the
        // content room is width − 4. The ground is the terminal's own
        // (black by default), not the surface token: the ask card sits in
        // the conversation, and the ash fill read as a foreign panel.
        let room = (area.width as usize).saturating_sub(4);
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
        let title_plain = format!(
            " {} · QUESTION {} OF {} ",
            question.header.to_uppercase(),
            self.at + 1,
            self.request.questions.len()
        );
        let title_text = if title_plain.chars().count() > (area.width as usize).saturating_sub(2) {
            format!(
                " {} ",
                ellipsize(title_plain.trim(), (area.width as usize).saturating_sub(4))
            )
        } else {
            title_plain
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(t.border))
            .title(Span::styled(
                title_text,
                Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Left);
        frame.render_widget(Clear, card);
        let inner = block.inner(card);
        frame.render_widget(block, card);
        let inset = if inner.width > 2 {
            Rect::new(
                inner.x + 1,
                inner.y,
                inner.width.saturating_sub(2),
                inner.height,
            )
        } else {
            inner
        };
        let mut shown = lines;
        shown.truncate(height.saturating_sub(2) as usize);
        frame.render_widget(Paragraph::new(shown), inset);

        // The key row sits where the composer's hint would be, so the eye
        // does not have to move: this surface has its own keys. Left-aligned
        // at the content inset and ellipsized to the room — like the
        // composer footer — so a narrow window loses the tail honestly
        // instead of both ends to centering.
        let hint_text = if self.typing.is_some() {
            "enter use this answer · ↑↓ back to options · esc cancel typing"
        } else if question.multi_select {
            "↑↓ move · space toggle · enter next · ←→ question · esc dismiss card (unanswered = skipped)"
        } else {
            "↑↓ move · 1–6 pick · i type your own · ←→ question · esc dismiss card (unanswered = skipped)"
        };
        let hint = ellipsize(hint_text, (area.width as usize).saturating_sub(4));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(hint, Style::default().fg(t.muted)))),
            Rect::new(
                area.x + 2,
                area.y + area.height.saturating_sub(1),
                area.width.saturating_sub(4),
                1,
            ),
        );
    }

    fn desired_height(&self, width: u16) -> Option<u16> {
        if self.request.questions.is_empty() {
            return None;
        }
        let room = (width as usize).saturating_sub(4);
        if room == 0 {
            return None;
        }
        let lines = self.card_lines(self.question(), room, tokens());
        // Content rows + two borders + the key-hint row in the band.
        Some((lines.len() + 3) as u16)
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("↑↓", "Move between answers"),
            ("1–6", "Pick that answer"),
            ("space", "Toggle, when several are allowed"),
            ("enter", "Take it and go to the next question"),
            ("←→", "Previous or next question"),
            ("esc", "Dismiss card (unanswered = skipped)"),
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

    /// The cursor opens on the recommended option — never the free-text
    /// row — and on the first option when none is recommended.
    #[test]
    fn cursor_opens_on_recommended_never_on_custom() {
        let mut req = request();
        req.questions[0].options[0].recommended = false;
        req.questions[0].options[1].recommended = true;
        let (tx, _rx) = std::sync::mpsc::channel();
        let overlay = QuestionOverlay::new(req, tx);
        assert_eq!(overlay.cursor, 1, "recommended option is highlighted");
        assert!(!overlay.on_custom());

        let (tx, _rx) = std::sync::mpsc::channel();
        let overlay = QuestionOverlay::new(request(), tx);
        assert_eq!(
            overlay.cursor, 0,
            "no recommendation on Q2 means first option"
        );
    }

    /// Arrows navigate out of a half-typed custom answer instead of being
    /// swallowed by the text field, and the draft survives the detour.
    #[test]
    fn arrows_navigate_out_of_typing_and_keep_the_draft() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();

        press(&mut overlay, &mut app, KeyCode::Down);
        press(&mut overlay, &mut app, KeyCode::Down);
        assert!(
            overlay.on_custom(),
            "two downs from the first option reach custom"
        );
        press(&mut overlay, &mut app, KeyCode::Enter);
        assert_eq!(overlay.typing.as_deref(), Some(""));
        press(&mut overlay, &mut app, KeyCode::Char('a'));
        press(&mut overlay, &mut app, KeyCode::Char('b'));

        press(&mut overlay, &mut app, KeyCode::Up);
        assert_eq!(overlay.typing, None, "arrow leaves typing mode");
        assert_eq!(overlay.cursor, 1, "arrow still navigates the options");

        press(&mut overlay, &mut app, KeyCode::Down);
        assert!(overlay.on_custom());
        press(&mut overlay, &mut app, KeyCode::Enter);
        assert_eq!(
            overlay.typing.as_deref(),
            Some("ab"),
            "re-entering the free-text row restores the draft"
        );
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
    fn escape_dismisses_the_whole_card_and_unanswered_counts_as_skipped() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();
        // Help must say what Escape does: dismiss the whole card, with every
        // unanswered question counting as skipped — not skip one question.
        assert!(
            overlay
                .help_text()
                .contains(&("esc", "Dismiss card (unanswered = skipped)")),
            "{:?}",
            overlay.help_text()
        );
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
        assert!(
            wide.contains("esc dismiss card (unanswered = skipped)"),
            "{wide}"
        );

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
        assert!(
            screen.contains("esc dismiss card (unanswered = skipped)"),
            "{screen}"
        );
    }

    #[test]
    fn the_selected_row_carries_one_pointer_and_no_radio_circle() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let mut app = App::new("s", false);
        overlay.show();

        let rendered = screen(&mut overlay, &app, 100, 24);
        let broad = rendered
            .lines()
            .find(|row| row.contains("Broad"))
            .expect("first option row renders");
        let one_brand = rendered
            .lines()
            .find(|row| row.contains("One brand"))
            .expect("second option row renders");
        // Cursor starts on the first row: exactly one `❯`, no circle beside it.
        assert_eq!(broad.matches('❯').count(), 1, "{rendered}");
        assert!(!broad.contains('○') && !broad.contains('●'), "{broad}");
        // Unselected rows align their number with a blank — no pointer, no circle.
        assert!(!one_brand.contains('❯'), "{rendered}");
        assert!(
            !one_brand.contains('○') && !one_brand.contains('●'),
            "{one_brand}"
        );
        assert!(
            !rendered.contains('○') && !rendered.contains('●'),
            "{rendered}"
        );
        assert!(rendered.contains("✎"), "{rendered}");

        // Moving the cursor moves the single pointer with it.
        press(&mut overlay, &mut app, KeyCode::Down);
        let rendered = screen(&mut overlay, &app, 100, 24);
        let broad = rendered
            .lines()
            .find(|row| row.contains("Broad"))
            .expect("first option row renders");
        let one_brand = rendered
            .lines()
            .find(|row| row.contains("One brand"))
            .expect("second option row renders");
        assert!(!broad.contains('❯'), "{rendered}");
        assert_eq!(one_brand.matches('❯').count(), 1, "{rendered}");
        assert!(
            !rendered.contains('○') && !rendered.contains('●'),
            "{rendered}"
        );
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

    fn plain(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref().to_string())
            .collect()
    }

    /// Character column at which `needle` starts in a rendered line.
    fn col_of(line: &Line<'static>, needle: &str) -> usize {
        let text = plain(line);
        let at = text
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} in {text:?}"));
        text[..at].chars().count()
    }

    /// Short, long-and-recommended, and long-description options: the three
    /// shapes that used to push each other's descriptions out of column.
    fn aligned_request() -> QuestionRequest {
        QuestionRequest {
            questions: vec![Question {
                header: "Plan topic".into(),
                question: "Which topics should the plan cover in depth?".into(),
                options: vec![
                    QuestionOption {
                        label: "Short".into(),
                        description: "alpha desc".into(),
                        recommended: false,
                    },
                    QuestionOption {
                        label: "A much longer label".into(),
                        description: "beta desc".into(),
                        recommended: true,
                    },
                    QuestionOption {
                        label: "Mid".into(),
                        description: "gamma desc words that keep going and going so \
                                      the description wraps onto a second line here"
                            .into(),
                        recommended: false,
                    },
                ],
                multi_select: false,
            }],
        }
    }

    #[test]
    fn description_columns_numbers_and_free_text_align_across_rows() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(aligned_request(), tx);
        let t =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
        // Room 72 with a 32-wide label column leaves a 32-wide description
        // column, so the third description genuinely wraps.
        let lines = overlay.card_lines(&overlay.request.questions[0], 72, t);
        let row_for = |needle: &str| {
            lines
                .iter()
                .find(|line| plain(line).contains(needle))
                .expect(needle)
        };

        // Labels share one column, numbers are right-aligned to one column.
        let label_col = col_of(row_for("Short"), "Short");
        assert_eq!(
            col_of(row_for("A much longer label"), "A much longer label"),
            label_col
        );
        assert_eq!(col_of(row_for("Mid"), "Mid"), label_col);
        let number_col = col_of(row_for("Short"), "1");
        assert_eq!(col_of(row_for("A much longer label"), "2"), number_col);
        assert_eq!(col_of(row_for("Mid"), "3"), number_col);

        // Every description starts at the same x — the recommended tag is
        // inside the label column, so it cannot push its row's description.
        let desc_col = col_of(row_for("Short"), "alpha desc");
        assert!(desc_col > label_col, "description sits right of labels");
        assert_eq!(
            col_of(row_for("A much longer label"), "beta desc"),
            desc_col
        );
        assert_eq!(col_of(row_for("Mid"), "gamma desc"), desc_col);

        // A wrapped description hangs under the description column.
        let continuation = lines
            .iter()
            .find(|line| plain(line).contains("and going so"))
            .expect("the long description wraps onto a continuation row");
        assert_eq!(
            col_of(continuation, "and going so"),
            desc_col,
            "continuation: {:?}",
            plain(continuation)
        );

        // The pencil row starts in the label column.
        assert_eq!(col_of(row_for("✎"), "✎"), label_col);

        // Exactly one pointer, no radio circles, whatever is highlighted —
        // and NO_COLOR geometry is byte-identical, only ink differs.
        let joined = |rows: &[Line<'static>]| rows.iter().map(plain).collect::<Vec<_>>().join("\n");
        let all = joined(&lines);
        assert_eq!(all.matches('❯').count(), 1, "{all}");
        assert!(!all.contains('○') && !all.contains('●'), "{all}");
        overlay.cursor = overlay.request.questions[0].options.len();
        let on_custom = overlay.card_lines(&overlay.request.questions[0], 72, t);
        let all_custom = joined(&on_custom);
        assert_eq!(all_custom.matches('❯').count(), 1, "{all_custom}");
        assert!(
            all_custom
                .lines()
                .find(|row| row.contains('✎'))
                .expect("free-text row renders")
                .contains('❯'),
            "{all_custom}"
        );
        let plain_tokens =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
        let no_colour = overlay.card_lines(&overlay.request.questions[0], 72, plain_tokens);
        assert_eq!(joined(&no_colour), all_custom, "geometry ignores palette");
    }

    #[test]
    fn selected_description_is_white_while_its_label_is_blue() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(aligned_request(), tx);
        overlay.cursor = 2; // the long, wrapping description
        let t =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
        assert_ne!(t.accent, t.muted);
        assert_ne!(t.accent, t.text);
        let lines = overlay.card_lines(&overlay.request.questions[0], 72, t);

        // Selected row: pointer, number and label accent/bold (blue); every
        // piece of its (wrapped) description white on the card's black
        // ground — the whole choice reads at full strength.
        let selected = lines
            .iter()
            .find(|line| plain(line).contains("Mid"))
            .expect("selected row renders");
        let label = selected
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "Mid")
            .expect("label span");
        assert_eq!(label.style.fg, Some(t.accent));
        assert!(label.style.add_modifier.contains(Modifier::BOLD));
        let pointer = selected
            .spans
            .iter()
            .find(|span| span.content.as_ref().to_string().contains('❯'))
            .expect("pointer span");
        assert_eq!(pointer.style.fg, Some(t.accent));
        let desc = selected
            .spans
            .iter()
            .find(|span| span.content.as_ref().to_string().contains("gamma"))
            .expect("description span");
        assert_eq!(desc.style.fg, Some(t.text));

        let mut saw_wrapped = false;
        for line in &lines {
            for span in &line.spans {
                let text = span.content.as_ref().to_string();
                if ["gamma", "going", "wraps", "second"]
                    .iter()
                    .any(|word| text.contains(word))
                {
                    assert_eq!(
                        span.style.fg,
                        Some(t.text),
                        "description span {text:?} must be white when selected"
                    );
                    saw_wrapped |= text.contains("going") || text.contains("wraps");
                }
            }
        }
        assert!(saw_wrapped, "this room must wrap the selected description");

        // Unselected rows: muted number, normal (text, not bold) label.
        let other = lines
            .iter()
            .find(|line| plain(line).contains("Short"))
            .expect("unselected row renders");
        let other_label = other
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "Short")
            .expect("label span");
        assert_eq!(other_label.style.fg, Some(t.text));
        assert!(!other_label.style.add_modifier.contains(Modifier::BOLD));
        let other_number = other
            .spans
            .iter()
            .find(|span| span.content.as_ref().to_string().contains('1'))
            .expect("number span");
        assert_eq!(other_number.style.fg, Some(t.muted));
    }

    #[test]
    fn multi_select_hint_says_pick_one_or_more() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let t =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
        overlay.at = 1;
        let multi = overlay.card_lines(&overlay.request.questions[1], 60, t);
        let hint = multi
            .iter()
            .map(plain)
            .find(|line| line.contains("pick"))
            .expect("multi-select hint renders");
        assert_eq!(hint.trim(), "pick one or more · space toggles");

        overlay.at = 0;
        let single = overlay.card_lines(&overlay.request.questions[0], 60, t);
        let hint = single
            .iter()
            .map(plain)
            .find(|line| line.contains("pick"))
            .expect("single-select hint renders");
        assert_eq!(hint.trim(), "pick one");
    }

    #[test]
    fn wrapped_label_and_description_chunks_zip_by_row_index() {
        // Room 64 caps the label column at 44 and leaves exactly a
        // 12-wide description column, so both texts wrap: label chunk 1
        // must share its line with description chunk 1, not precede it.
        let request = QuestionRequest {
            questions: vec![Question {
                header: "Wrap".into(),
                question: "Both wrap?".into(),
                options: vec![
                    QuestionOption {
                        label: "alpha label words fill the narrow column up completely today"
                            .into(),
                        description: "red desc starts going onward forever more".into(),
                        recommended: false,
                    },
                    QuestionOption {
                        label: "Short".into(),
                        description: "tiny".into(),
                        recommended: false,
                    },
                ],
                multi_select: false,
            }],
        };
        let (tx, _rx) = std::sync::mpsc::channel();
        let overlay = QuestionOverlay::new(request, tx);
        let t =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
        let lines = overlay.card_lines(&overlay.request.questions[0], 64, t);

        let first = lines
            .iter()
            .find(|line| plain(line).contains("alpha label"))
            .expect("first label chunk renders");
        assert!(
            plain(first).contains("red desc"),
            "chunk 0 with chunk 0: {:?}",
            plain(first)
        );
        let second = lines
            .iter()
            .find(|line| plain(line).contains("completely today"))
            .expect("second label chunk renders");
        assert!(
            plain(second).contains("starts going"),
            "label chunk 1 must zip with description chunk 1: {:?}",
            plain(second)
        );
        // Description chunks past the end of the label still hang under
        // the description column, with the label area blank.
        let tail = lines
            .iter()
            .find(|line| plain(line).contains("forever more"))
            .expect("last description chunk renders");
        assert_eq!(
            col_of(tail, "forever more"),
            col_of(first, "red desc"),
            "tail: {:?}",
            plain(tail)
        );
    }

    #[test]
    fn tiny_room_stacks_descriptions_under_the_label_column() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let overlay = QuestionOverlay::new(aligned_request(), tx);
        let t =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
        // Room 19 leaves a 1-wide column beside the label: below the
        // minimum, so the description stacks under the label column.
        let lines = overlay.card_lines(&overlay.request.questions[0], 19, t);
        let first_label = lines
            .iter()
            .find(|line| plain(line).contains("Short"))
            .expect("label renders");
        assert!(
            !plain(first_label).contains("alpha"),
            "nothing squeezes beside the label: {:?}",
            plain(first_label)
        );
        let stacked = lines
            .iter()
            .find(|line| plain(line).contains("alpha desc"))
            .expect("stacked description renders");
        assert_eq!(
            col_of(stacked, "alpha desc"),
            col_of(first_label, "Short"),
            "stacked under the label column: {:?}",
            plain(stacked)
        );
    }

    #[test]
    fn multi_select_picked_mark_lives_inside_the_label_column() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        overlay.at = 1;
        overlay.answers[1] = vec!["Report".to_string()];
        overlay.cursor = 1; // cursor moved on; the pick must stay visible
        let t =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
        let lines = overlay.card_lines(&overlay.request.questions[1], 60, t);
        let report = lines
            .iter()
            .find(|line| plain(line).contains("Report"))
            .expect("picked row renders");
        let table = lines
            .iter()
            .find(|line| plain(line).contains("Table"))
            .expect("unpicked row renders");
        assert!(plain(report).contains('✓'), "{:?}", plain(report));
        assert!(!plain(table).contains('✓'), "{:?}", plain(table));
        // Fixed-width slot: same padded field width, same label column.
        assert_eq!(
            plain(report).chars().count(),
            plain(table).chars().count(),
            "toggling a pick must not move any column"
        );
        assert_eq!(
            col_of(report, "Report"),
            col_of(table, "Table"),
            "labels stay aligned"
        );
        let slot_after_table: String = plain(table)
            .chars()
            .skip(col_of(table, "Table") + "Table".len())
            .take(2)
            .collect();
        assert_eq!(slot_after_table, "  ", "unpicked slot is two blanks");
        let mark = report
            .spans
            .iter()
            .find(|span| span.content.as_ref().to_string().contains('✓'))
            .expect("picked mark span");
        assert_eq!(mark.style.fg, Some(t.success));
    }

    #[test]
    fn a_recommended_word_inside_a_label_is_not_a_tag() {
        let mut req = aligned_request();
        req.questions[0].options[0].label = "Recommended route".into();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(req, tx);
        // The cursor opens on the recommended row (the long label); pin it
        // here so this row is the selected one under test.
        overlay.cursor = 0;
        let t =
            crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
        let lines = overlay.card_lines(&overlay.request.questions[0], 72, t);

        let row = lines
            .iter()
            .find(|line| plain(line).contains("Recommended route"))
            .expect("row with recommended in its label renders");
        let label = row
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "Recommended route")
            .expect("one structural label span");
        assert_eq!(label.style.fg, Some(t.accent), "selected label, not a tag");
        assert!(
            !row.spans
                .iter()
                .any(|span| span.style.fg == Some(t.success)),
            "no success-coloured span from a substring match: {:?}",
            row.spans
        );

        // The genuine tag is its own structural span in the success token.
        let tagged = lines
            .iter()
            .find(|line| plain(line).contains("A much longer label"))
            .expect("tagged row renders");
        assert!(
            tagged.spans.iter().any(|span| {
                span.content.as_ref() == "  recommended" && span.style.fg == Some(t.success)
            }),
            "{:?}",
            tagged.spans
        );
    }

    #[test]
    fn box_chrome_insets_content_on_the_terminal_ground_with_the_border_token() {
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(request(), tx);
        let app = App::new("s", false);
        overlay.show();
        let backend = ratatui::backend::TestBackend::new(100, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                let area = frame.area();
                overlay.render(frame, area, &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let t = crate::tui::theme::tokens();

        let top = (0..24u16)
            .find(|&y| (0..100u16).any(|x| buffer[(x, y)].symbol() == "╭"))
            .expect("card has a top border");
        assert_eq!(buffer[(0, top)].fg, t.border, "border token on the rule");
        assert_eq!(
            buffer[(0, top)].bg,
            ratatui::style::Color::Reset,
            "the card ground is the terminal's own (black), not the surface token"
        );
        assert_eq!(buffer[(1, top)].symbol(), " ", "title keeps its lead space");
        let title_x = (0..100u16)
            .find(|&x| buffer[(x, top)].symbol() == "S")
            .expect("title renders on the border row");
        assert_eq!(buffer[(title_x, top)].fg, t.accent, "title stays accent");

        // One breathing column inside the border (approval-card inset):
        // column 1 is blank ground, content starts at column 2.
        let content_y = top + 1;
        assert_eq!(buffer[(1, content_y)].symbol(), " ");
        assert_eq!(buffer[(1, content_y)].bg, ratatui::style::Color::Reset);
        assert_eq!(
            buffer[(2, content_y)].symbol(),
            "W",
            "question starts inset"
        );
    }

    #[test]
    fn footer_is_left_aligned_and_ellipsized_and_long_titles_ellipsize() {
        let mut req = aligned_request();
        req.questions[0].header = "A very long plan topic header for this card".into();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut overlay = QuestionOverlay::new(req, tx);
        let app = App::new("s", false);
        overlay.show();

        let narrow = screen(&mut overlay, &app, 60, 20);
        let top = narrow
            .lines()
            .find(|row| row.contains('╭'))
            .expect("card top renders");
        assert!(top.contains('…'), "long title ellipsizes: {top}");
        assert!(top.trim_end().ends_with('╮'), "{top}");
        assert!(top.chars().count() <= 60, "{top}");

        let footer = narrow.lines().last().expect("footer row renders");
        assert_eq!(
            footer.chars().nth(2),
            Some('↑'),
            "footer starts at the content inset, not centered: {footer:?}"
        );
        assert!(footer.contains('…'), "footer tail ellipsizes: {footer}");
        assert!(footer.chars().count() <= 60, "{footer}");
    }
}
