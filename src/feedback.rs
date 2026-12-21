//! Feedback command: send feedback to memnoth cloud.
//!
//! Two front ends, one POST: `mn feedback send` for a script, and `/feedback`
//! for a person. The overlay is the reason this file has a renderer at all;
//! the CLI path is the reference for what a valid submission is.

use anyhow::{Context, Result};
use memnoth_cloud_client::{CloudClient, FeedbackDetails};
use serde_json::Value;

use crate::cli::{FeedbackArgs, FeedbackCommand, FeedbackSendArgs};
use crate::context::AppContext;
use crate::output::Outcome;

/// Longest message the form accepts. The server also validates; this is the
/// bound the editor can explain while a person is typing.
const MESSAGE_LIMIT: usize = 4000;

/// Run the feedback command.
pub fn run(ctx: &AppContext, args: &FeedbackArgs) -> Result<Outcome> {
    match &args.action {
        FeedbackCommand::Send(args) => send_feedback(ctx, args),
    }
}

/// The token a feedback post authenticates with: environment first, then the
/// credential store. Feedback is useful without an account, so a missing token
/// is not an error here — the server decides.
fn auth_token() -> Option<String> {
    memnoth_auth::account_key_sync()
}

/// `mn feedback send <message>` - POST /api/v1/feedback
pub fn send_feedback(_ctx: &AppContext, args: &FeedbackSendArgs) -> Result<Outcome> {
    let intent = match args.category.as_str() {
        "bug" => "bug",
        "feature" => "feature",
        _ => "note",
    };
    let details = FeedbackDetails {
        steps: None,
        expected: None,
        actual: None,
        surface: "cli".to_string(),
        version: args
            .include_context
            .then(|| env!("CARGO_PKG_VERSION").to_string()),
        os: args
            .include_context
            .then(|| format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)),
        session_id: None,
        repo: None,
    };
    let data = post_feedback(
        &args.message,
        &args.category,
        args.include_context,
        intent,
        "private",
        Some(&details),
    )?;

    let text = format!(
        "Feedback sent successfully (ID: {})",
        data.get("id").and_then(|v| v.as_str()).unwrap_or("unknown")
    );
    Ok(Outcome::new("feedback.send", text, data))
}

/// POST /api/v1/feedback and return the decoded reply.
///
/// Through the shared client rather than a hand-built request: this is a
/// mutating route behind the CSRF guard, so a bare `reqwest` POST was refused
/// `403 cross-origin request rejected` on every plane — the one path that
/// build a request itself instead of inheriting the client's headers. Going
/// through the client also means `MEMNOTH_CLOUD_URL` is honoured here like
/// everywhere else, rather than always reaching production.
fn post_feedback(
    message: &str,
    category: &str,
    include_context: bool,
    intent: &str,
    visibility: &str,
    details: Option<&FeedbackDetails>,
) -> Result<Value> {
    let mut client =
        CloudClient::from_env().context("cannot work out which control plane to reach")?;
    if let Some(token) = auth_token() {
        client.set_auth_token(token);
    }
    let result = match details {
        Some(details) => client.feedback_with_details(message, intent, visibility, details),
        None => client.feedback(message, category, include_context, intent, visibility),
    };
    result.context("the control plane refused the feedback")
}

/// Tallies a batch of feedback by the kind the control plane reports back.
/// Pure: no network, no state, no config — just a case-sensitive, exact-match
/// count of the labels. Anything that is not exactly `"accepted"` or
/// `"rejected"` lands in `other`, which keeps new/unknown kinds from being
/// silently dropped or miscounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeedbackCounts {
    pub accepted: usize,
    pub rejected: usize,
    pub other: usize,
}

/// Count `accepted` / `rejected` / `other` from a slice of kind labels.
pub fn feedback_counts(kinds: &[String]) -> FeedbackCounts {
    let mut counts = FeedbackCounts::default();
    for kind in kinds {
        match kind.as_str() {
            "accepted" => counts.accepted += 1,
            "rejected" => counts.rejected += 1,
            _ => counts.other += 1,
        }
    }
    counts
}

/// Render a batch of feedback labels as one line per label, in input order.
/// Pure: no network, no state, no clock. Each label is written verbatim —
/// never trimmed and never deduplicated — so blank labels stay as blank lines
/// and repeats stay as repeats. An empty batch reads `no feedback`.
pub fn render_feedback_lines(labels: &[String]) -> String {
    if labels.is_empty() {
        return "no feedback".to_string();
    }
    labels.join("\n")
}

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::tui::app::App;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind};
use crate::tui::theme::tokens;

/// Feedback overlay state for TUI.
#[derive(Debug, Default)]
pub struct FeedbackOverlay {
    visible: bool,
    message: String,
    cursor: usize,
    /// Optional sections between the first sentence and the public preview.
    /// They are never required, and an empty section is not sent at all.
    steps: String,
    expected: String,
    actual: String,
    detail_focus: DetailField,
    detail_cursors: [usize; 3],
    /// The progressive detail step, before the preview.
    details: bool,
    category: FeedbackCategory,
    include_context: bool,
    /// `private` keeps the message with the operators; `public` is the person's
    /// request to publish it as a GitHub issue. The server stores the request;
    /// publication itself is an operator action.
    visibility: Visibility,
    /// The preview of what a public issue would contain. No POST happens while
    /// this is true.
    preview: bool,
    status: FeedbackStatus,
    /// The reply channel of an in-flight POST, drained in [`Overlay::on_tick`]
    /// so the frame never blocks on the network.
    reply: Option<std::sync::mpsc::Receiver<std::result::Result<Value, String>>>,
    /// Frames spent submitting, for the one animation this screen owns.
    ticks: usize,
    /// Whether one `Esc` has already asked to throw the draft away.
    ///
    /// A draft is the only thing this screen holds, so the key that leaves it
    /// is the one key that has to ask twice.
    discard_armed: bool,
    /// Set after a successful send: `c` copies the ticket id.
    copied: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DetailField {
    #[default]
    Steps,
    Expected,
    Actual,
}

impl DetailField {
    fn index(self) -> usize {
        match self {
            Self::Steps => 0,
            Self::Expected => 1,
            Self::Actual => 2,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Steps => Self::Expected,
            Self::Expected => Self::Actual,
            Self::Actual => Self::Actual,
        }
    }

    fn previous(self) -> Self {
        match self {
            Self::Steps => Self::Steps,
            Self::Expected => Self::Steps,
            Self::Actual => Self::Expected,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Visibility {
    #[default]
    Private,
    Public,
}

impl Visibility {
    fn as_str(self) -> &'static str {
        match self {
            Self::Private => "private",
            Self::Public => "public",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FeedbackCategory {
    #[default]
    General,
    Bug,
    Feature,
    Performance,
    UI,
}

impl FeedbackCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            FeedbackCategory::General => "general",
            FeedbackCategory::Bug => "bug",
            FeedbackCategory::Feature => "feature",
            FeedbackCategory::Performance => "performance",
            FeedbackCategory::UI => "ui",
        }
    }

    /// The one-line hint that tells a person which bucket to choose. A bare
    /// word like "ui" is a guess; the hint is the answer.
    fn hint(&self) -> &'static str {
        match self {
            FeedbackCategory::General => "anything that does not fit below",
            FeedbackCategory::Bug => "something broke or answered wrongly",
            FeedbackCategory::Feature => "something you want next",
            FeedbackCategory::Performance => "slow, heavy, or hot",
            FeedbackCategory::UI => "layout, keys, readability",
        }
    }

    pub fn all() -> [FeedbackCategory; 5] {
        [
            FeedbackCategory::General,
            FeedbackCategory::Bug,
            FeedbackCategory::Feature,
            FeedbackCategory::Performance,
            FeedbackCategory::UI,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum FeedbackStatus {
    #[default]
    Editing,
    Submitting,
    Success(String),
    Error(String),
}

impl FeedbackOverlay {
    pub fn new() -> Self {
        Self {
            // Context is on by default and named in the form; a person can
            // turn it off, but the default must not be a silent omission.
            include_context: true,
            ..Self::default()
        }
    }

    /// `/issue` and `/bug` open the same card, already pointed at the public
    /// tracker. Nothing is published until the preview is confirmed.
    pub fn for_issue() -> Self {
        Self {
            category: FeedbackCategory::Bug,
            visibility: Visibility::Public,
            ..Self::new()
        }
    }

    /// Start a POST on its own thread. The overlay keeps drawing; `on_tick`
    /// takes the answer. `post_feedback` is blocking, which is exactly why it
    /// must not run on the frame.
    fn submit_feedback(&mut self) {
        let message = self.message.trim().to_string();
        if message.is_empty() {
            self.status = FeedbackStatus::Error("Write a sentence first.".to_string());
            return;
        }
        if message.chars().count() > MESSAGE_LIMIT {
            self.status = FeedbackStatus::Error(format!(
                "Keep it under {MESSAGE_LIMIT} characters ({} now).",
                message.chars().count()
            ));
            return;
        }

        self.status = FeedbackStatus::Submitting;
        self.ticks = 0;
        self.copied = false;
        self.preview = false;
        let category = self.category.as_str().to_string();
        let include_context = self.include_context;
        let optional = |text: &str| {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        };
        let details = FeedbackDetails {
            steps: optional(&self.steps),
            expected: optional(&self.expected),
            actual: optional(&self.actual),
            surface: "tui".to_string(),
            version: include_context.then(|| env!("CARGO_PKG_VERSION").to_string()),
            os: include_context
                .then(|| format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)),
            session_id: None,
            repo: None,
        };
        let intent = match self.category {
            FeedbackCategory::Bug => "bug",
            FeedbackCategory::Feature => "feature",
            _ => "note",
        }
        .to_string();
        let visibility = self.visibility.as_str().to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = post_feedback(
                &message,
                &category,
                include_context,
                &intent,
                &visibility,
                Some(&details),
            )
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
        });
        self.reply = Some(rx);
    }

    /// Characters, not bytes: the limit is a promise to the person typing.
    fn char_count(&self) -> usize {
        self.message.chars().count()
    }

    fn insert_text(&mut self, text: &str) {
        let room = MESSAGE_LIMIT.saturating_sub(self.char_count());
        if room == 0 {
            return;
        }
        let accepted: String = text.chars().take(room).collect();
        let at = self.cursor.min(self.message.len());
        self.message.insert_str(at, &accepted);
        self.cursor = at + accepted.len();
    }

    fn detail_text(&self, field: DetailField) -> &String {
        match field {
            DetailField::Steps => &self.steps,
            DetailField::Expected => &self.expected,
            DetailField::Actual => &self.actual,
        }
    }

    fn detail_text_mut(&mut self, field: DetailField) -> &mut String {
        match field {
            DetailField::Steps => &mut self.steps,
            DetailField::Expected => &mut self.expected,
            DetailField::Actual => &mut self.actual,
        }
    }

    fn insert_detail(&mut self, text: &str) {
        let field = self.detail_focus;
        let index = field.index();
        let current = self.detail_text(field).chars().count();
        let accepted: String = text
            .chars()
            .take(MESSAGE_LIMIT.saturating_sub(current))
            .collect();
        if accepted.is_empty() {
            return;
        }
        let at = self.detail_cursors[index].min(self.detail_text(field).len());
        self.detail_text_mut(field).insert_str(at, &accepted);
        self.detail_cursors[index] = at + accepted.len();
    }

    fn detail_move_left(&mut self) {
        let index = self.detail_focus.index();
        let mut cursor = self.detail_cursors[index];
        if cursor > 0 {
            cursor -= 1;
            while !self.detail_text(self.detail_focus).is_char_boundary(cursor) {
                cursor -= 1;
            }
        }
        self.detail_cursors[index] = cursor;
    }

    fn detail_move_right(&mut self) {
        let index = self.detail_focus.index();
        let len = self.detail_text(self.detail_focus).len();
        let mut cursor = self.detail_cursors[index];
        if cursor < len {
            cursor += 1;
            while !self.detail_text(self.detail_focus).is_char_boundary(cursor) {
                cursor += 1;
            }
        }
        self.detail_cursors[index] = cursor;
    }

    fn handle_detail_key(&mut self, key: KeyEvent) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => self.details = false,
            KeyCode::Enter if alt => self.insert_detail("\n"),
            KeyCode::Enter => {
                if self.detail_focus == DetailField::Actual {
                    self.details = false;
                    self.preview = true;
                } else {
                    self.detail_focus = self.detail_focus.next();
                }
            }
            KeyCode::Tab | KeyCode::Down => {
                if self.detail_focus != DetailField::Actual {
                    self.detail_focus = self.detail_focus.next();
                }
            }
            KeyCode::BackTab | KeyCode::Up => self.detail_focus = self.detail_focus.previous(),
            KeyCode::Char(ch) if !ctrl => self.insert_detail(&ch.to_string()),
            KeyCode::Backspace => {
                let index = self.detail_focus.index();
                if self.detail_cursors[index] > 0 {
                    self.detail_move_left();
                    let at = self.detail_cursors[index];
                    self.detail_text_mut(self.detail_focus).remove(at);
                }
            }
            KeyCode::Delete => {
                let index = self.detail_focus.index();
                let at = self.detail_cursors[index];
                if at < self.detail_text(self.detail_focus).len() {
                    self.detail_text_mut(self.detail_focus).remove(at);
                }
            }
            KeyCode::Left => self.detail_move_left(),
            KeyCode::Right => self.detail_move_right(),
            KeyCode::Home => self.detail_cursors[self.detail_focus.index()] = 0,
            KeyCode::End => {
                self.detail_cursors[self.detail_focus.index()] =
                    self.detail_text(self.detail_focus).len();
            }
            _ => {}
        }
        OverlayAction::None
    }

    fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            while !self.message.is_char_boundary(self.cursor) {
                self.cursor -= 1;
            }
        }
    }

    fn move_right(&mut self) {
        if self.cursor < self.message.len() {
            self.cursor += 1;
            while !self.message.is_char_boundary(self.cursor) {
                self.cursor += 1;
            }
        }
    }

    /// The title the public preview shows. One line, capped, with the surface
    /// in front so the tracker can tell a CLI report from a web one.
    fn issue_title(&self) -> String {
        let first = self
            .message
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("feedback");
        let mut title: String = first.chars().take(78).collect();
        if title.chars().count() < first.chars().count() {
            title.push('…');
        }
        format!("[CLI] {title}")
    }

    /// The context sentence the toggle promises. It names the facts, not just
    /// a boolean, so "include context" is a decision and not a mystery.
    fn context_line() -> String {
        format!(
            "memnoth {} · {} {} · model and session shape — never your messages",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        )
    }

    /// Nothing has been written yet, so there is nothing to lose: `Esc` may close
    /// without asking.
    fn draft_is_untouched(&self) -> bool {
        // Category and destination default differently for `/issue`, but an
        // empty card is still an empty card: one Esc leaves it.
        self.message.is_empty()
            && self.include_context
            && self.steps.is_empty()
            && self.expected.is_empty()
            && self.actual.is_empty()
            && !self.details
    }

    fn cycle_category(&mut self, forward: bool) {
        // A public destination only accepts a bug or a feature. Cycling into
        // `general`, `performance` or `ui` while public used to submit the row
        // with intent `note`, which the control plane refuses with a 400 after
        // the preview had already promised to publish.
        let categories = if self.visibility == Visibility::Public {
            vec![FeedbackCategory::Bug, FeedbackCategory::Feature]
        } else {
            FeedbackCategory::all().to_vec()
        };
        let current = categories
            .iter()
            .position(|category| *category == self.category)
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % categories.len()
        } else {
            (current + categories.len() - 1) % categories.len()
        };
        self.category = categories[next];
    }
}

impl Overlay for FeedbackOverlay {
    fn kind(&self) -> OverlayKind {
        OverlayKind::Feedback
    }

    fn is_visible(&self) -> bool {
        self.visible
    }

    fn show(&mut self) {
        self.visible = true;
        self.status = FeedbackStatus::Editing;
        self.discard_armed = false;
        self.preview = false;
        self.details = false;
        self.reply = None;
        self.ticks = 0;
        self.copied = false;
        // A draft survives closing and reopening: `Esc` twice is deliberate,
        // and losing the text to an accidental reopen is not.
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn on_tick(&mut self, app: &mut App) {
        if !self.visible {
            return;
        }
        if self.status == FeedbackStatus::Submitting {
            self.ticks = self.ticks.wrapping_add(1);
        }
        let Some(rx) = &self.reply else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(data)) => {
                let id = data
                    .get("id")
                    .and_then(|value| value.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                self.status = FeedbackStatus::Success(id);
                self.message.clear();
                self.steps.clear();
                self.expected.clear();
                self.actual.clear();
                self.cursor = 0;
                self.detail_cursors = [0; 3];
                self.details = false;
                self.reply = None;
                app.notify(
                    "Feedback sent — thank you",
                    std::time::Duration::from_secs(4),
                );
            }
            Ok(Err(error)) => {
                self.status = FeedbackStatus::Error(error);
                self.reply = None;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.status = FeedbackStatus::Error("the send thread stopped".to_string());
                self.reply = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        if !self.visible {
            return OverlayAction::None;
        }

        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);

        if self.details {
            return self.handle_detail_key(key);
        }

        // Arming a discard survives exactly one keypress: the second `Esc` is the
        // confirmation, anything else withdraws the question.
        if key.code != KeyCode::Esc {
            self.discard_armed = false;
        }

        match &self.status {
            FeedbackStatus::Submitting => return OverlayAction::None,
            FeedbackStatus::Success(id) => {
                return match key.code {
                    KeyCode::Esc | KeyCode::Enter => OverlayAction::Close,
                    // Sending one piece of feedback is often the moment a
                    // second one comes to mind. Start a clean draft in place
                    // instead of making the person close and reopen the form.
                    KeyCode::Char('n' | 'N') => {
                        self.status = FeedbackStatus::Editing;
                        self.message.clear();
                        self.steps.clear();
                        self.expected.clear();
                        self.actual.clear();
                        self.cursor = 0;
                        self.detail_cursors = [0; 3];
                        self.detail_focus = DetailField::Steps;
                        self.details = false;
                        self.preview = false;
                        self.copied = false;
                        OverlayAction::None
                    }
                    KeyCode::Char('c' | 'C') => {
                        if crate::auth::copy_to_clipboard(id).is_ok() {
                            self.copied = true;
                        }
                        OverlayAction::None
                    }
                    _ => OverlayAction::None,
                };
            }
            FeedbackStatus::Error(_) => {
                return match key.code {
                    KeyCode::Esc => {
                        self.status = FeedbackStatus::Editing;
                        OverlayAction::None
                    }
                    KeyCode::Enter => {
                        self.status = FeedbackStatus::Editing;
                        self.submit_feedback();
                        OverlayAction::None
                    }
                    _ => OverlayAction::None,
                };
            }
            FeedbackStatus::Editing => {}
        }

        match key.code {
            KeyCode::Esc => {
                if self.preview {
                    self.preview = false;
                    return OverlayAction::None;
                }
                if self.draft_is_untouched() || self.discard_armed {
                    return OverlayAction::Close;
                }
                self.discard_armed = true;
            }
            KeyCode::Char('p' | 'P') if ctrl => {
                self.visibility = match self.visibility {
                    Visibility::Private => {
                        // Only a bug or a feature request can become an issue.
                        // Choosing public from another category moves the
                        // category rather than lying about it.
                        if !matches!(
                            self.category,
                            FeedbackCategory::Bug | FeedbackCategory::Feature
                        ) {
                            self.category = FeedbackCategory::Bug;
                        }
                        Visibility::Public
                    }
                    Visibility::Public => Visibility::Private,
                };
            }
            // Tab is the category key, not a hidden focus ring: the row is
            // the only choice on the form, so one press must move it.
            KeyCode::Tab => self.cycle_category(true),
            KeyCode::BackTab => self.cycle_category(false),
            KeyCode::Char('e' | 'E') if ctrl => self.include_context = !self.include_context,
            KeyCode::Enter if alt => self.insert_text("\n"),
            KeyCode::Enter => {
                // Enter is the send key everywhere: Ctrl+Enter is not
                // distinguishable on several terminals, and a form whose only
                // send key silently does nothing is worse than a plain one.
                if self.visibility == Visibility::Public && !self.preview {
                    // Public reports get one calm, optional step between the
                    // sentence and the preview: what you did, what you expected,
                    // what happened. Empty sections are skipped, not required.
                    self.details = true;
                    self.detail_focus = DetailField::Steps;
                } else {
                    self.submit_feedback();
                }
            }
            KeyCode::Char('c' | 'C') if ctrl => {}
            KeyCode::Char(ch) if !ctrl => self.insert_text(&ch.to_string()),
            KeyCode::Backspace => {
                if self.cursor > 0 {
                    self.move_left();
                    self.message.remove(self.cursor);
                }
            }
            KeyCode::Delete => {
                if self.cursor < self.message.len() {
                    self.message.remove(self.cursor);
                }
            }
            KeyCode::Left => self.move_left(),
            KeyCode::Right => self.move_right(),
            KeyCode::Up => self.cycle_category(false),
            KeyCode::Down => self.cycle_category(true),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.message.len(),
            _ => {}
        }

        OverlayAction::None
    }

    fn handle_paste(&mut self, text: &str) -> bool {
        if !self.visible || self.status != FeedbackStatus::Editing {
            return false;
        }
        if self.details {
            self.insert_detail(text);
        } else {
            self.insert_text(text);
        }
        true
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        if area.width < 30 || area.height < 8 {
            return;
        }
        // The frame underneath is the chat. Without this clear every empty
        // cell in this card is whatever was already there — that is how the
        // composer and the Status rail used to show through the form.
        crate::tui::theme::clear_with(frame, area, crate::tui::theme::tokens().surface);

        let t = tokens();
        let card_width = area.width.saturating_sub(4).min(84);
        let card_height = area.height.saturating_sub(2).min(22);
        let card = Rect::new(
            area.x + (area.width - card_width) / 2,
            area.y + (area.height - card_height) / 2,
            card_width,
            card_height,
        );

        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(t.accent))
            .title(Line::from(vec![
                Span::styled(
                    " feedback ",
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::styled("· sent to the memnoth team", Style::default().fg(t.muted)),
            ]));
        let inner = block.inner(card);
        frame.render_widget(block, card);
        if inner.height < 4 {
            return;
        }

        if self.details {
            self.render_details(frame, inner);
            return;
        }
        if self.preview {
            self.render_preview(frame, inner);
            return;
        }

        let [
            hint_area,
            category_area,
            message_area,
            destination_area,
            context_area,
            status_area,
        ] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner);

        frame.render_widget(
            Paragraph::new("What worked, what broke, or what you want next.")
                .style(Style::default().fg(t.muted)),
            hint_area,
        );

        // Category chips. The selected one is marked and reversed; the hint
        // below the row explains it in words, so colour is not the only signal.
        let mut chips = vec![Span::raw(" ")];
        for (index, category) in FeedbackCategory::all().iter().enumerate() {
            let selected = *category == self.category;
            let label = format!(" {} {} ", index + 1, category.as_str());
            chips.push(Span::styled(
                label,
                if selected {
                    Style::default()
                        .fg(t.selected_fg)
                        .bg(t.selected_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(t.muted)
                },
            ));
            chips.push(Span::raw(" "));
        }
        chips.push(Span::styled(
            format!("· {}", self.category.hint()),
            Style::default().fg(t.muted),
        ));
        frame.render_widget(Paragraph::new(Line::from(chips)), category_area);

        // The editor. The counter and the limit are always visible, not a
        // surprise on submit.
        let message_border = Style::default().fg(t.accent);
        let (before, after) = self
            .message
            .split_at(self.cursor.min(self.message.len()).min(self.message.len()));
        let shown: Line = if self.message.is_empty() {
            Line::from(vec![
                Span::styled("│", Style::default().fg(t.accent)),
                Span::styled(
                    " start with what you did, then what happened",
                    Style::default().fg(t.muted),
                ),
            ])
        } else {
            Line::from(vec![
                Span::raw(before),
                Span::styled(
                    "▏",
                    Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                ),
                Span::raw(after),
            ])
        };
        let counter = format!("{}/{}", self.char_count(), MESSAGE_LIMIT);
        let message = Paragraph::new(shown)
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(message_border)
                    .title(Line::from(vec![
                        Span::styled(" message ", Style::default().fg(t.muted)),
                        Span::styled(counter, Style::default().fg(t.muted)),
                    ])),
            )
            .wrap(Wrap { trim: false });
        // Keep the caret's row visible: count the newlines before it, which is
        // exact for the one-line-per-paragraph shape this editor produces.
        let cursor_row = self.message[..self.cursor.min(self.message.len())]
            .matches('\n')
            .count() as u16;
        let visible = message_area.height.saturating_sub(2).max(1);
        let scroll = cursor_row.saturating_sub(visible.saturating_sub(1));
        frame.render_widget(message.scroll((scroll, 0)), message_area);

        let destination = match self.visibility {
            Visibility::Private => Line::from(vec![
                Span::styled(" destination  ", Style::default().fg(t.muted)),
                Span::styled(
                    "(•) private",
                    Style::default().fg(t.text).add_modifier(Modifier::BOLD),
                ),
                Span::styled("   ( ) public issue", Style::default().fg(t.muted)),
                Span::styled("   · ctrl+p", Style::default().fg(t.muted)),
            ]),
            Visibility::Public => Line::from(vec![
                Span::styled(" destination  ", Style::default().fg(t.muted)),
                Span::styled(" ( ) private", Style::default().fg(t.muted)),
                Span::styled(
                    "   (•) public issue",
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "   · preview first · needs sign-in",
                    Style::default().fg(t.muted),
                ),
            ]),
        };
        frame.render_widget(Paragraph::new(destination), destination_area);

        let mark = if self.include_context { "x" } else { " " };
        let context = Line::from(vec![
            Span::styled(
                format!(" [{mark}] include environment "),
                Style::default().fg(t.text),
            ),
            Span::styled(Self::context_line(), Style::default().fg(t.muted)),
        ]);
        frame.render_widget(Paragraph::new(context), context_area);

        let (status, style) = match &self.status {
            FeedbackStatus::Editing if self.discard_armed => (
                " esc again discards this draft".to_string(),
                Style::default().fg(t.warning),
            ),
            FeedbackStatus::Editing => (
                format!(
                    " {} · tab category · ctrl+p destination · ctrl+e context · enter {} · {} chars",
                    self.category.as_str(),
                    if self.visibility == Visibility::Public {
                        "details"
                    } else {
                        "send"
                    },
                    if self.char_count() > MESSAGE_LIMIT {
                        "over the limit"
                    } else {
                        "ready"
                    }
                ),
                Style::default().fg(t.muted),
            ),
            FeedbackStatus::Submitting => (
                format!(" sending{}", ".".repeat((self.ticks / 4) % 4 + 1)),
                Style::default().fg(t.accent),
            ),
            FeedbackStatus::Success(id) => {
                let what = if self.visibility == Visibility::Public {
                    "sent · public request recorded"
                } else {
                    "sent"
                };
                let line = if self.copied {
                    format!(" {what} · id {id} · n writes another · esc closes")
                } else {
                    format!(" {what} · id {id} · n another · c copies it · esc closes")
                };
                (line, Style::default().fg(t.success))
            }
            FeedbackStatus::Error(error) => (
                format!(" not sent · {error}   ·   enter retry   ·   esc edit"),
                Style::default().fg(t.warning),
            ),
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(status, style))),
            status_area,
        );
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        if self.details {
            return vec![
                ("enter", "continue / preview"),
                ("tab", "next section"),
                ("esc", "back to message"),
            ];
        }
        if self.preview {
            return vec![("enter", "publish"), ("esc", "edit")];
        }
        match &self.status {
            FeedbackStatus::Editing => vec![
                ("enter", "send / preview"),
                ("tab", "category"),
                ("ctrl+p", "private / public issue"),
                ("ctrl+e", "context"),
                ("alt+enter", "new line"),
                ("esc", "close (twice if a draft)"),
            ],
            FeedbackStatus::Submitting => vec![("…", "sending")],
            FeedbackStatus::Success(_) => {
                vec![("n", "write another"), ("c", "copy id"), ("esc", "close")]
            }
            FeedbackStatus::Error(_) => vec![("enter", "retry"), ("esc", "edit")],
        }
    }
}

impl FeedbackOverlay {
    fn render_details(&mut self, frame: &mut Frame, inner: Rect) {
        let t = tokens();
        let [hint_area, steps_area, expected_area, actual_area, foot_area] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(3),
            Constraint::Length(1),
        ])
        .areas(inner);
        frame.render_widget(
            Paragraph::new(
                "A little more detail helps the report get fixed. All three are optional.",
            )
            .style(Style::default().fg(t.muted)),
            hint_area,
        );
        for (field, area, title) in [
            (DetailField::Steps, steps_area, " steps · what you did "),
            (
                DetailField::Expected,
                expected_area,
                " expected · what should happen ",
            ),
            (DetailField::Actual, actual_area, " actual · what happened "),
        ] {
            let active = self.detail_focus == field;
            let text = self.detail_text(field);
            let cursor = self.detail_cursors[field.index()].min(text.len());
            let shown = if active {
                let (before, after) = text.split_at(cursor);
                Line::from(vec![
                    Span::raw(before),
                    Span::styled(
                        "▏",
                        Style::default().fg(t.accent).add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(after),
                ])
            } else {
                Line::from(text.as_str())
            };
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if active { t.accent } else { t.muted }))
                .title(Line::from(vec![
                    Span::styled(title, Style::default().fg(t.muted)),
                    Span::styled(
                        if text.trim().is_empty() {
                            ""
                        } else {
                            " · added "
                        },
                        Style::default().fg(t.success),
                    ),
                ]));
            frame.render_widget(
                Paragraph::new(shown)
                    .block(block)
                    .wrap(Wrap { trim: false }),
                area,
            );
        }
        let next = if self.detail_focus == DetailField::Actual {
            "enter previews the issue"
        } else {
            "enter continues"
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!(" {next} "), Style::default().fg(t.text)),
                Span::styled(
                    "· tab next · esc back · empty is fine",
                    Style::default().fg(t.muted),
                ),
            ])),
            foot_area,
        );
    }

    fn render_preview(&mut self, frame: &mut Frame, inner: Rect) {
        let t = tokens();
        let [title_area, meta_area, body_area, foot_area] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .areas(inner);

        frame.render_widget(
            Paragraph::new(self.issue_title())
                .wrap(Wrap { trim: false })
                .style(Style::default().fg(t.text).add_modifier(Modifier::BOLD)),
            title_area,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("labels  ", Style::default().fg(t.muted)),
                Span::styled(
                    format!("{}, from-cli, needs-triage", self.category.as_str()),
                    Style::default().fg(t.muted),
                ),
            ])),
            meta_area,
        );
        let mut body = self.message.trim().to_string();
        for (title, text) in [
            ("Steps to reproduce", &self.steps),
            ("Expected", &self.expected),
            ("Actual", &self.actual),
        ] {
            if !text.trim().is_empty() {
                body.push_str(&format!("\n\n## {title}\n\n{}", text.trim()));
            }
        }
        body.push_str(&format!(
            "\n\n—\nmemnoth {} · {} {}{}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            if self.include_context {
                " · model and session shape"
            } else {
                ""
            }
        ));
        frame.render_widget(
            Paragraph::new(body)
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .border_style(Style::default().fg(t.warning))
                        .title(" public issue preview "),
                )
                .wrap(Wrap { trim: false }),
            body_area,
        );
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    " This text becomes public. ",
                    Style::default().fg(t.warning).add_modifier(Modifier::BOLD),
                ),
                Span::styled("enter publishes · esc edits", Style::default().fg(t.muted)),
            ])),
            foot_area,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn app() -> App {
        App::new("s", false)
    }

    #[test]
    fn feedback_counts_mixed_including_case_variants() {
        let kinds = ["accepted", "rejected", "accepted", "pending", "Accepted"].map(String::from);
        assert_eq!(
            feedback_counts(&kinds),
            FeedbackCounts {
                accepted: 2,
                rejected: 1,
                other: 2,
            },
            "matching is case-sensitive: capitalised Accepted is other"
        );
    }

    #[test]
    fn feedback_counts_empty_is_all_zero() {
        assert_eq!(feedback_counts(&[]), FeedbackCounts::default());
    }

    #[test]
    fn feedback_counts_unknown_kinds_are_other() {
        let kinds = ["", "PENDING", "accepted ", "rejected!"].map(String::from);
        assert_eq!(
            feedback_counts(&kinds),
            FeedbackCounts {
                accepted: 0,
                rejected: 0,
                other: 4,
            },
            "whitespace and near-misses are never a match"
        );
    }

    #[test]
    fn render_feedback_lines_is_verbatim_and_order_preserving() {
        let cases: &[(&str, &[&str], &str)] = &[
            ("empty", &[], "no feedback"),
            ("single", &["accepted"], "accepted"),
            (
                "mixed",
                &["accepted", "rejected", "pending"],
                "accepted\nrejected\npending",
            ),
            ("duplicates", &["bug", "bug", "bug"], "bug\nbug\nbug"),
            // No trim: a blank label is a blank line and spaces survive.
            ("blank labels", &["", "accepted", "  "], "\naccepted\n  "),
            (
                "unicode",
                &["café", "東京", "✅ done"],
                "café\n東京\n✅ done",
            ),
        ];
        for (name, labels, expected) in cases {
            let labels: Vec<String> = labels.iter().map(|label| (*label).to_string()).collect();
            assert_eq!(render_feedback_lines(&labels), *expected, "case: {name}");
        }
    }

    fn opened() -> FeedbackOverlay {
        let mut overlay = FeedbackOverlay::new();
        overlay.show();
        overlay
    }

    #[test]
    fn one_escape_keeps_a_typed_draft_and_the_second_discards_it() {
        let mut app = app();
        let mut overlay = opened();
        overlay.message = "the graph forgets my macros".to_string();
        overlay.cursor = overlay.message.len();

        let first = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert_eq!(
            first,
            OverlayAction::None,
            "one esc must not destroy a draft"
        );
        assert!(overlay.discard_armed);
        assert_eq!(overlay.message, "the graph forgets my macros");

        let second = overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert_eq!(
            second,
            OverlayAction::Close,
            "the second esc is the confirmation"
        );
    }

    #[test]
    fn an_untouched_draft_closes_on_the_first_escape() {
        let mut app = app();
        let mut overlay = opened();

        assert_eq!(
            overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
            OverlayAction::Close
        );
    }

    #[test]
    fn typing_after_an_escape_withdraws_the_confirmation() {
        let mut app = app();
        let mut overlay = opened();
        overlay.message = "hello".to_string();
        overlay.cursor = overlay.message.len();

        overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert!(overlay.discard_armed);

        overlay.handle_key(KeyEvent::from(KeyCode::Char('!')), &mut app);
        assert!(!overlay.discard_armed, "typing is not a confirmation");
        assert_eq!(
            overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
            OverlayAction::None,
            "the arming starts over instead of firing on the next esc"
        );
    }

    #[test]
    fn reopening_keeps_the_draft_instead_of_wiping_it() {
        let mut overlay = opened();
        overlay.message = "half a thought".to_string();
        overlay.hide();
        overlay.show();
        assert_eq!(overlay.message, "half a thought");
    }

    #[test]
    fn empty_submit_explains_itself_and_sends_nothing() {
        let mut app = app();
        let mut overlay = opened();
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        assert!(matches!(overlay.status, FeedbackStatus::Error(ref e) if e.contains("Write")));
        assert!(overlay.reply.is_none());
    }

    #[test]
    fn the_counter_refuses_rather_than_truncating_silently() {
        let mut overlay = opened();
        overlay.message = "x".repeat(MESSAGE_LIMIT);
        overlay.cursor = overlay.message.len();
        overlay.insert_text("more");
        assert_eq!(overlay.char_count(), MESSAGE_LIMIT);
        assert_eq!(overlay.message.chars().last(), Some('x'));
    }

    #[test]
    fn the_card_clears_the_screen_instead_of_letting_the_chat_show_through() {
        let backend = TestBackend::new(60, 18);
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut app = app();
        let mut overlay = opened();
        overlay.message = "the form is readable".to_string();

        terminal
            .draw(|frame| {
                // Paint the frame's own content first, the way the chat does.
                frame.render_widget(Paragraph::new("CHAT SHOULD NOT LEAK"), frame.area());
                overlay.render(frame, frame.area(), &app);
            })
            .expect("draw");

        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(
            !text.contains("CHAT SHOULD NOT LEAK"),
            "the modal must own every cell it covers: {text}"
        );
        assert!(text.contains("feedback"), "{text}");
        assert!(text.contains("the form is readable"), "{text}");
        let _ = &mut app;
    }

    #[test]
    fn an_issue_review_opens_public_and_previews_before_any_post() {
        let mut app = app();
        let mut overlay = FeedbackOverlay::for_issue();
        overlay.show();
        assert_eq!(overlay.visibility, Visibility::Public);
        assert_eq!(overlay.category, FeedbackCategory::Bug);

        overlay.message = "the graph forgets macros".to_string();
        overlay.cursor = overlay.message.len();
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        assert!(
            overlay.details,
            "public reports get the optional detail step first"
        );
        assert!(
            !overlay.preview,
            "public must never post on the first enter"
        );
        assert!(overlay.reply.is_none());

        for _ in 0..3 {
            overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        }
        assert!(overlay.preview, "three empty sections lead to the preview");
        assert!(overlay.reply.is_none());

        assert_eq!(
            overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
            OverlayAction::None,
            "esc leaves the preview, not the form"
        );
        assert!(!overlay.preview);
        assert_eq!(overlay.message, "the graph forgets macros");
    }

    #[test]
    fn the_optional_detail_step_edits_each_section_and_reaches_the_preview() {
        let mut app = app();
        let mut overlay = FeedbackOverlay::for_issue();
        overlay.show();
        overlay.message = "the graph forgets macros".to_string();
        overlay.cursor = overlay.message.len();

        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        assert!(overlay.details);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('r')), &mut app);
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('e')), &mut app);
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        overlay.handle_key(KeyEvent::from(KeyCode::Char('a')), &mut app);
        overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);

        assert_eq!(overlay.steps, "r");
        assert_eq!(overlay.expected, "e");
        assert_eq!(overlay.actual, "a");
        assert!(overlay.preview);
        assert!(!overlay.details);

        assert_eq!(
            overlay.handle_key(KeyEvent::from(KeyCode::Esc), &mut app),
            OverlayAction::None
        );
        assert_eq!(overlay.message, "the graph forgets macros");
        assert_eq!(overlay.steps, "r");
    }

    #[test]
    fn public_is_only_offered_for_bugs_and_features() {
        let mut app = app();
        let mut overlay = opened();
        assert_eq!(overlay.category, FeedbackCategory::General);
        let toggle = KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL);
        overlay.handle_key(toggle, &mut app);
        assert_eq!(overlay.visibility, Visibility::Public);
        assert_eq!(
            overlay.category,
            FeedbackCategory::Bug,
            "general cannot be public, so choosing public moves the category"
        );
    }

    #[test]
    fn tab_while_public_keeps_the_destination_publishable() {
        let mut app = app();
        let mut overlay = FeedbackOverlay::for_issue();
        overlay.show();

        for _ in 0..4 {
            overlay.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
            assert_eq!(overlay.visibility, Visibility::Public);
            assert!(
                matches!(
                    overlay.category,
                    FeedbackCategory::Bug | FeedbackCategory::Feature
                ),
                "a public request cannot carry category {:?}",
                overlay.category
            );
        }
    }

    #[test]
    fn a_sent_ticket_can_be_followed_by_another_without_closing() {
        let mut app = app();
        let mut overlay = opened();
        overlay.status = FeedbackStatus::Success("fb_123".to_string());
        overlay.message = "old".to_string();
        overlay.cursor = 3;

        let action = overlay.handle_key(KeyEvent::from(KeyCode::Char('n')), &mut app);
        assert_eq!(action, OverlayAction::None, "n stays in the form");
        assert_eq!(overlay.status, FeedbackStatus::Editing);
        assert!(overlay.message.is_empty());
        assert_eq!(overlay.cursor, 0);

        overlay.handle_key(KeyEvent::from(KeyCode::Char('s')), &mut app);
        assert_eq!(overlay.message, "s", "the new draft accepts typing");
    }

    #[test]
    fn tab_walks_the_categories_and_backtab_walks_back() {
        let mut app = app();
        let mut overlay = opened();
        overlay.message = "typing keeps working".to_string();
        overlay.cursor = overlay.message.len();

        overlay.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
        assert_eq!(overlay.category, FeedbackCategory::Bug);
        overlay.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
        assert_eq!(overlay.category, FeedbackCategory::Feature);
        overlay.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
        assert_eq!(overlay.category, FeedbackCategory::Bug);
        // Tab must never swallow message text or append to it.
        assert_eq!(overlay.message, "typing keeps working");
    }

    #[test]
    fn ctrl_e_toggles_the_context_line_and_space_stays_a_space() {
        let mut app = app();
        let mut overlay = opened();
        overlay.handle_key(KeyEvent::from(KeyCode::Char(' ')), &mut app);
        assert_eq!(overlay.message, " ");
        assert!(overlay.include_context, "space is text, not the toggle");

        let toggle = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        overlay.handle_key(toggle, &mut app);
        assert!(!overlay.include_context);
    }
}
