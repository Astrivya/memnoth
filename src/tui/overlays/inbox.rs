//! The review hub (`/inbox`, `/dreaming`) — three stateless review tabs and
//! one tab bar: Memories, Drafts, Consents. (Drafts, not Dreams: these are
//! unapproved candidate memories awaiting a decision — and `/goal`, the
//! session's completion condition, is an unrelated surface.)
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
//! The hub merges the old Inbox and Dreaming overlays and adds Consents.
//! Tab/`]` moves to the next tab, `[` to the previous (the evidence
//! overlay's precedent); keys then act on the active tab only — Memories
//! keeps a/d/u, Drafts keeps Enter-drafts-approve, Consents drafts a
//! `/consent-receipts '<json>'` line on Enter. Nothing in any tab persists
//! or decides anything: every key drafts a line into the composer, and the
//! tab bar says so. Each tab renders only what its line carried, and an
//! empty tab shows `0` with its usage hint instead of invented rows.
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
use crate::tui::overlays::dreaming::DreamsTab;
use crate::tui::overlays::{Overlay, OverlayAction, OverlayKind, strip_one_quote_layer};
use crate::tui::theme::tokens;

const USAGE: &str = "usage: /inbox '<json>' — an inbox array of {\"id\", \"disposition\"} rows \
(an optional \"content\" string is shown beside the id)";

/// Which review tab the hub opens on, and the order Tab walks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewTab {
    Memories,
    Dreams,
    Consents,
}

impl ReviewTab {
    pub const ALL: [ReviewTab; 3] = [ReviewTab::Memories, ReviewTab::Dreams, ReviewTab::Consents];

    pub fn label(self) -> &'static str {
        match self {
            ReviewTab::Memories => "Memories",
            ReviewTab::Dreams => "Drafts",
            ReviewTab::Consents => "Consents",
        }
    }

    fn next(self) -> ReviewTab {
        match self {
            ReviewTab::Memories => ReviewTab::Dreams,
            ReviewTab::Dreams => ReviewTab::Consents,
            ReviewTab::Consents => ReviewTab::Memories,
        }
    }

    fn prev(self) -> ReviewTab {
        match self {
            ReviewTab::Memories => ReviewTab::Consents,
            ReviewTab::Dreams => ReviewTab::Memories,
            ReviewTab::Consents => ReviewTab::Dreams,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct InboxRow {
    pub id: String,
    /// The claim as supplied, when the row carried one. Display only: the
    /// core decides on id + disposition, and the drafted line carries
    /// exactly those two fields.
    pub label: String,
    pub disposition: String,
}

/// Compatibility alias while the hub lands in stages; removed once the
/// factory and dispatch speak only `ReviewOverlay`.
pub type InboxOverlay = MemoriesTab;

/// The Memories tab's state: the inbox rows and the decision drafting.
#[derive(Debug, Default)]
pub struct MemoriesTab {
    visible: bool,
    input: Option<String>,
    rows: Vec<InboxRow>,
    selected: usize,
    note: Option<String>,
    prompt: Option<String>,
}

impl MemoriesTab {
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

    fn disposition_rank(disposition: &str) -> usize {
        match disposition {
            "pending" => 0,
            "approved" => 1,
            _ => 2,
        }
    }

    /// `(pending, approved, other)` over the rows this tab loaded.
    pub(crate) fn counts(&self) -> (usize, usize, usize) {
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

    pub(crate) fn load(&mut self) {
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
        } else {
            let pair = row.as_array()?;
            (pair.len() == 2).then_some(())?;
            let id = pair[0].as_str()?;
            let disposition = pair[1].as_str()?;
            (id.to_string(), disposition.to_string(), id.to_string())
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

    /// The drafted line, handed over once. The hub drains this after the key.
    pub(crate) fn take_prompt(&mut self) -> Option<String> {
        self.prompt.take()
    }

    /// This tab's keys only. Tab switching is the hub's, handled before
    /// delegation, so `Tab`/`]`/`[` never reach here.
    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> OverlayAction {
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

    pub(crate) fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        vec![
            ("tab / ]", "next review tab"),
            ("[", "previous review tab"),
            ("up / down", "move row"),
            ("a / enter", "draft the approve command"),
            ("d", "draft the decline command"),
            ("u", "draft the undo command (decided rows)"),
            ("esc", "close"),
        ]
    }
}

impl Overlay for MemoriesTab {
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
        MemoriesTab::take_prompt(self)
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        MemoriesTab::handle_key(self, key)
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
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
        self.render_body(frame, inner);
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        MemoriesTab::help_text(self)
    }
}

impl MemoriesTab {
    /// The tab's body inside whatever frame the hub gives it: source note,
    /// rows, key line. No border of its own — the hub owns the frame.
    pub(crate) fn render_body(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(area);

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

        let keys = "tab/] next · [ prev · a approve · d decline · u undo · esc close";
        frame.render_widget(
            Paragraph::new(ellipsize(keys, chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }
}

const CONSENTS_USAGE: &str = "usage: /inbox consents '<json>' — a consents array of \
{\"subject\", \"scope\", …} rows, or one consent-receipt object";

/// One rendered line of the Consents tab: a label and its detail, both words
/// on screen so Plain mode loses nothing.
#[derive(Debug, Clone)]
struct ConsentLine {
    label: String,
    detail: String,
}

/// The Consents tab's state: the supplied consent JSON, rendered as rows
/// (array) or key/value lines (receipt object). Enter drafts the whole
/// payload — wrapped as `{"consents": …}` when it arrived as an array — as
/// a `/consent-receipts '<json>'` line, which is exactly the one-positional
/// JSON-object shape `Verb::ConsentReceipts` parses (`mn consent-receipts
/// '<json>'`, action defaulting to `check`). Nothing here decides or
/// stores anything: sending the drafted line runs the verb.
#[derive(Debug, Default)]
pub(crate) struct ConsentsTab {
    input: Option<String>,
    lines: Vec<ConsentLine>,
    /// Receipts supplied: the array length, or 1 for a receipt object. This
    /// is the tab-bar count; `lines` is what the arrows walk.
    receipts: usize,
    payload: Option<Value>,
    selected: usize,
    note: Option<String>,
    prompt: Option<String>,
}

impl ConsentsTab {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_input(input: Option<String>) -> Self {
        Self {
            input,
            ..Self::default()
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.receipts
    }

    fn scalar_text(value: &Value) -> String {
        match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }

    /// One array element as a line: subject first when there is one, then
    /// the scope/revocation words the core decides on.
    fn array_line(index: usize, row: &Value) -> ConsentLine {
        let Some(object) = row.as_object() else {
            return ConsentLine {
                label: format!("row {index}"),
                detail: row.to_string(),
            };
        };
        let label = ["subject", "scope", "id"]
            .iter()
            .find_map(|key| object.get(*key).and_then(Value::as_str))
            .map(str::to_string)
            .unwrap_or_else(|| format!("consent {index}"));
        let mut parts: Vec<String> = Vec::new();
        for key in ["subject", "scope", "revoked_at_ms", "revoked", "action"] {
            if let Some(value) = object.get(key) {
                if !value.is_null() {
                    parts.push(format!("{key} {}", Self::scalar_text(value)));
                }
            }
        }
        ConsentLine {
            label,
            detail: parts.join(" · "),
        }
    }

    pub(crate) fn load(&mut self) {
        let Some(raw) = &self.input else {
            self.note = Some(format!(
                "no consents supplied — consent receipts are stateless here, so this tab \
                 lists only what the line carries. {CONSENTS_USAGE}"
            ));
            return;
        };
        let text = strip_one_quote_layer(raw.trim());
        let value: Value = match serde_json::from_str(text) {
            Ok(value) => value,
            Err(error) => {
                self.note = Some(format!("not JSON ({error}). {CONSENTS_USAGE}"));
                return;
            }
        };
        match &value {
            Value::Array(rows) => {
                self.receipts = rows.len();
                self.lines = rows
                    .iter()
                    .enumerate()
                    .map(|(i, row)| Self::array_line(i, row))
                    .collect();
            }
            Value::Object(entries) => {
                self.receipts = 1;
                self.lines = entries
                    .iter()
                    .map(|(key, value)| ConsentLine {
                        label: key.clone(),
                        detail: Self::scalar_text(value),
                    })
                    .collect();
            }
            _ => {
                self.note = Some(format!(
                    "expected a consents array or a receipt object. {CONSENTS_USAGE}"
                ));
                return;
            }
        }
        self.payload = Some(value);
        self.selected = 0;
        self.note = Some(
            "source: supplied consents via the consent-receipts core · enter drafts the \
             /consent-receipts line in the prompt — sending it runs the verb, and nothing \
             is stored by this surface"
                .to_string(),
        );
    }

    fn move_by(&mut self, delta: i64) {
        if self.lines.is_empty() {
            return;
        }
        let last = self.lines.len() as i64 - 1;
        self.selected = (self.selected as i64 + delta).clamp(0, last) as usize;
    }

    /// Enter's promise: draft the payload exactly as supplied (array wrapped
    /// in the object the verb insists on). A payload carrying a single quote
    /// cannot travel on a drafted line honestly, so it says so instead.
    fn draft_receipts(&mut self) {
        let Some(payload) = &self.payload else {
            self.note = Some(format!("nothing to draft — {CONSENTS_USAGE}"));
            return;
        };
        let object = match payload {
            Value::Array(_) => json!({ "consents": payload.clone() }),
            other => other.clone(),
        };
        let text = object.to_string();
        if text.contains('\'') {
            self.note = Some(
                "that JSON carries a single quote and cannot travel on a drafted line — \
                 run it from a terminal instead"
                    .to_string(),
            );
            return;
        }
        self.note = None;
        self.prompt = Some(format!("/consent-receipts '{text}'"));
    }

    pub(crate) fn take_prompt(&mut self) -> Option<String> {
        self.prompt.take()
    }

    pub(crate) fn handle_key(&mut self, key: KeyEvent) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') if !ctrl => return OverlayAction::Close,
            KeyCode::Up => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::PageUp => self.move_by(-5),
            KeyCode::PageDown => self.move_by(5),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => {
                self.selected = self.lines.len().saturating_sub(1);
            }
            KeyCode::Enter if !ctrl => {
                self.draft_receipts();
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
            ("enter", "draft the /consent-receipts command"),
            ("esc", "close"),
        ]
    }

    pub(crate) fn render_body(&mut self, frame: &mut Frame, area: Rect) {
        let t = tokens();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(0),
                Constraint::Length(1),
            ])
            .split(area);

        let note = self.note.clone().unwrap_or_else(|| {
            if self.lines.is_empty() {
                "no consents — see the usage line".to_string()
            } else {
                "enter drafts the consent-receipts command for the supplied consents".to_string()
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
            .lines
            .iter()
            .enumerate()
            .skip(start)
            .take(visible)
            .map(|(index, line)| {
                let gutter = if index == self.selected { "> " } else { "  " };
                let width = chunks[1].width.saturating_sub(24) as usize;
                let text = format!("{gutter}{} {}", line.label, ellipsize(&line.detail, width));
                let style = if index == self.selected {
                    Style::default()
                        .fg(t.accent)
                        .add_modifier(Modifier::REVERSED)
                } else {
                    Style::default().fg(t.text)
                };
                Line::from(Span::styled(text, style))
            })
            .collect();
        let body = if lines.is_empty() {
            vec![Line::from(Span::styled(
                "  nothing to list — no consents were supplied",
                Style::default().fg(t.muted),
            ))]
        } else {
            lines
        };
        frame.render_widget(Paragraph::new(body), chunks[1]);

        let keys = "tab/] next · [ prev · up/down · enter draft · esc close";
        frame.render_widget(
            Paragraph::new(ellipsize(keys, chunks[2].width as usize))
                .style(Style::default().fg(t.muted)),
            chunks[2],
        );
    }
}

/// The review hub: one frame, three tabs. `OverlayKind::Inbox` and
/// `OverlayKind::Dreaming` both open it (Dreaming defaults to the Drafts
/// tab); its own kind is `Inbox`, so the footer names it once.
#[derive(Debug)]
pub struct ReviewOverlay {
    visible: bool,
    active: ReviewTab,
    memories: MemoriesTab,
    dreams: DreamsTab,
    consents: ConsentsTab,
}

impl Default for ReviewOverlay {
    fn default() -> Self {
        Self::with_tab(ReviewTab::Memories)
    }
}

impl ReviewOverlay {
    /// An empty hub on the Memories tab, used by the factory.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_tab(active: ReviewTab) -> Self {
        Self {
            visible: false,
            active,
            memories: MemoriesTab::new(),
            dreams: DreamsTab::new(),
            consents: ConsentsTab::new(),
        }
    }

    /// Opened by the verb with the JSON half of the line already joined, for
    /// the tab it named. The other tabs load empty: their usage notes are
    /// the honest answer, never rows borrowed from this tab's payload.
    pub fn with_input(active: ReviewTab, input: Option<String>) -> Self {
        let mut hub = Self::with_tab(active);
        match active {
            ReviewTab::Memories => hub.memories = MemoriesTab::with_input(input),
            ReviewTab::Dreams => hub.dreams = DreamsTab::with_input(input),
            ReviewTab::Consents => hub.consents = ConsentsTab::with_input(input),
        }
        hub
    }

    fn counts(&self) -> [(ReviewTab, usize); 3] {
        [
            (ReviewTab::Memories, self.memories.rows.len()),
            (
                ReviewTab::Dreams,
                self.dreams.counts().0 + self.dreams.counts().1,
            ),
            (ReviewTab::Consents, self.consents.count()),
        ]
    }

    fn switch(&mut self, tab: ReviewTab) {
        self.active = tab;
    }
}

impl Overlay for ReviewOverlay {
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
        self.memories.load();
        self.dreams.load();
        self.consents.load();
    }

    fn hide(&mut self) {
        self.visible = false;
    }

    fn take_prompt(&mut self) -> Option<String> {
        match self.active {
            ReviewTab::Memories => self.memories.take_prompt(),
            ReviewTab::Dreams => self.dreams.take_prompt(),
            ReviewTab::Consents => self.consents.take_prompt(),
        }
    }

    fn handle_key(&mut self, key: KeyEvent, _app: &mut App) -> OverlayAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Tab | KeyCode::Char(']') if !ctrl => {
                self.switch(self.active.next());
                return OverlayAction::None;
            }
            KeyCode::Char('[') if !ctrl => {
                self.switch(self.active.prev());
                return OverlayAction::None;
            }
            _ => {}
        }
        match self.active {
            ReviewTab::Memories => self.memories.handle_key(key),
            ReviewTab::Dreams => self.dreams.handle_key(key),
            ReviewTab::Consents => self.consents.handle_key(key),
        }
    }

    fn render(&mut self, frame: &mut Frame, area: Rect, _app: &App) {
        let t = tokens();
        frame.render_widget(Clear, area);
        frame.render_widget(
            Block::default().title(" Review ").borders(Borders::ALL),
            area,
        );
        let inner = area.inner(ratatui::layout::Margin {
            vertical: 1,
            horizontal: 1,
        });
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(1), Constraint::Min(0)])
            .split(inner);

        let mut spans: Vec<Span> = Vec::new();
        for (tab, count) in self.counts() {
            let here = tab == self.active;
            let style = if here {
                Style::default()
                    .fg(t.accent)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default().fg(t.muted)
            };
            spans.push(Span::styled(format!(" {} ({count}) ", tab.label()), style));
            spans.push(Span::raw(" "));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), chunks[0]);

        match self.active {
            ReviewTab::Memories => self.memories.render_body(frame, chunks[1]),
            ReviewTab::Dreams => self.dreams.render_body(frame, chunks[1]),
            ReviewTab::Consents => self.consents.render_body(frame, chunks[1]),
        }
    }

    fn help_text(&self) -> Vec<(&'static str, &'static str)> {
        // Every tab's help already leads with the tab-switching rows.
        match self.active {
            ReviewTab::Memories => self.memories.help_text(),
            ReviewTab::Dreams => self.dreams.help_text(),
            ReviewTab::Consents => self.consents.help_text(),
        }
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

    fn inbox() -> MemoriesTab {
        let mut overlay = MemoriesTab::with_input(Some(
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
        let action = overlay.handle_key(key(KeyCode::Char('a')));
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
        // Row 0 is pending: u has nothing to undo.
        assert_eq!(
            overlay.handle_key(key(KeyCode::Char('u'))),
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
            overlay.handle_key(key(KeyCode::Char('a'))),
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
            overlay.handle_key(key(KeyCode::Char('u'))),
            OverlayAction::Close
        );
        let draft = overlay.take_prompt().expect("u drafts a line");
        assert!(draft.contains("--action undo"), "{draft}");
    }

    #[test]
    fn bare_opening_is_a_usage_note_not_fake_rows() {
        let mut overlay = MemoriesTab::new();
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

    fn render_text(overlay: &mut ReviewOverlay) -> String {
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
        text
    }

    fn hub_on(tab: ReviewTab, input: Option<String>) -> ReviewOverlay {
        let mut hub = ReviewOverlay::with_input(tab, input);
        hub.show();
        hub.on_open(&mut App::new("s", false));
        hub
    }

    #[test]
    fn tab_bar_names_every_tab_with_counts_and_honest_zeroes() {
        let mut hub = hub_on(
            ReviewTab::Memories,
            Some(
                r#"[{"id":"inferred/cache","disposition":"pending"},{"id":"inferred/stack","disposition":"approved"}]"#
                    .to_string(),
            ),
        );
        let text = render_text(&mut hub);
        assert!(text.contains("Review"), "{text}");
        assert!(text.contains("Memories (2)"), "{text}");
        assert!(text.contains("Drafts (0)"), "{text}");
        assert!(text.contains("Consents (0)"), "{text}");
        assert!(text.contains("[pending] inferred/cache"), "{text}");
        assert!(text.contains("esc close"), "key hint was clipped: {text}");
    }

    #[test]
    fn tab_and_brackets_cycle_the_tabs_in_both_directions() {
        let mut hub = hub_on(ReviewTab::Memories, None);
        let mut app = App::new("s", false);
        for (code, want) in [
            (KeyCode::Tab, ReviewTab::Dreams),
            (KeyCode::Char(']'), ReviewTab::Consents),
            (KeyCode::Tab, ReviewTab::Memories),
            (KeyCode::Char('['), ReviewTab::Consents),
            (KeyCode::Char('['), ReviewTab::Dreams),
        ] {
            assert_eq!(
                hub.handle_key(key(code), &mut app),
                OverlayAction::None,
                "switching tabs never closes the hub"
            );
            assert_eq!(hub.active, want, "{code:?}");
        }
    }

    #[test]
    fn keys_act_on_the_active_tab_only() {
        // On the Drafts tab, `a` is the Memories tab's approve — here it
        // must do nothing; Enter drafts the dreaming approve line.
        let mut hub = hub_on(
            ReviewTab::Dreams,
            Some(r#"{"drafts":[{"id":"dream/0001","content":"first thought"}]}"#.to_string()),
        );
        let mut app = App::new("s", false);
        assert_eq!(
            hub.handle_key(key(KeyCode::Char('a')), &mut app),
            OverlayAction::None
        );
        assert_eq!(hub.take_prompt(), None);
        assert_eq!(
            hub.handle_key(key(KeyCode::Enter), &mut app),
            OverlayAction::Close
        );
        let draft = hub.take_prompt().expect("enter drafts a line");
        assert!(draft.starts_with("/dreaming '"), "{draft}");
    }

    #[test]
    fn consents_array_renders_and_enter_drafts_the_receipts_line() {
        let mut hub = hub_on(
            ReviewTab::Consents,
            Some(r#"[{"subject":"agent","scope":"vault.read"}]"#.to_string()),
        );
        let text = render_text(&mut hub);
        assert!(text.contains("Consents (1)"), "{text}");
        assert!(text.contains("agent"), "{text}");
        assert!(text.contains("vault.read"), "{text}");
        let mut app = App::new("s", false);
        assert_eq!(
            hub.handle_key(key(KeyCode::Enter), &mut app),
            OverlayAction::Close
        );
        let draft = hub.take_prompt().expect("enter drafts a line");
        assert!(
            draft.starts_with("/consent-receipts '{"),
            "the verb takes one JSON object: {draft}"
        );
        assert!(draft.contains(r#""consents":"#), "{draft}");
        assert!(draft.contains(r#""subject":"agent""#), "{draft}");
        assert_eq!(hub.take_prompt(), None, "a prompt is handed over once");
    }

    #[test]
    fn consents_receipt_object_renders_as_key_value_lines() {
        let mut hub = hub_on(
            ReviewTab::Consents,
            Some(r#"{"action":"list","subject":"agent","checked":true}"#.to_string()),
        );
        let text = render_text(&mut hub);
        assert!(text.contains("Consents (1)"), "{text}");
        assert!(text.contains("action"), "{text}");
        assert!(text.contains("list"), "{text}");
        assert!(text.contains("subject"), "{text}");
        // The object travels as supplied: it already is the verb's shape.
        let mut app = App::new("s", false);
        assert_eq!(
            hub.handle_key(key(KeyCode::Enter), &mut app),
            OverlayAction::Close
        );
        let draft = hub.take_prompt().expect("enter drafts a line");
        assert!(draft.starts_with("/consent-receipts '{"), "{draft}");
        assert!(draft.contains(r#""action":"list""#), "{draft}");
    }

    #[test]
    fn bare_hub_is_usage_notes_not_fake_rows() {
        let mut hub = hub_on(ReviewTab::Consents, None);
        let text = render_text(&mut hub);
        assert!(text.contains("Consents (0)"), "{text}");
        assert!(text.contains("no consents supplied"), "{text}");
    }
}
