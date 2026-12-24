//! One line of input for a directory verb that needs an argument.
//!
//! This replaces the modal command list. The page stays visible, the verb is
//! named, the value is prefilled when the page already knows it, and `Esc`
//! cancels. The command line remains the one implementation of every operation:
//! the form builds the same slash line the menu used to and hands it to the
//! composer.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::tui::app::App;
use crate::tui::overlays::OverlayAction;
use crate::tui::overlays::directory::DirectoryTab;
use crate::tui::overlays::directory_actions::{Action, Input, MenuContext, Prefill, Risk, table};
use crate::tui::theme::tokens;

#[derive(Debug, Default)]
pub(crate) struct ActionForm {
    action: Option<&'static Action>,
    text: String,
    confirm: bool,
    notice: Option<String>,
}

impl ActionForm {
    pub(crate) fn is_open(&self) -> bool {
        self.action.is_some()
    }

    pub(crate) fn close(&mut self) {
        *self = Self::default();
    }

    /// Start `command` on `tab`. A verb with no argument runs immediately; one
    /// with an argument opens the inline field; a destructive verb asks first.
    pub(crate) fn begin(
        &mut self,
        tab: DirectoryTab,
        command: &str,
        usage: &str,
        ctx: &MenuContext,
        app: &mut App,
    ) -> OverlayAction {
        let Some(action) = table(tab)
            .iter()
            .find(|action| action.command == command && action.usage == usage)
        else {
            return OverlayAction::None;
        };
        self.action = Some(action);
        self.text = prefill(action.input, tab, ctx);
        self.confirm = action.risk == Risk::Destructive;
        self.notice = None;
        if matches!(action.input, Input::None) && !self.confirm {
            return self.submit(app);
        }
        OverlayAction::None
    }

    /// The keys own the field while it is open. `None` means the form is closed
    /// and the directory should route the key normally.
    pub(crate) fn handle_key(&mut self, key: KeyEvent, app: &mut App) -> Option<OverlayAction> {
        let action = *self.action.as_ref()?;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.close();
                Some(OverlayAction::None)
            }
            KeyCode::Char('y') if self.confirm && !ctrl => Some(self.submit(app)),
            KeyCode::Enter => {
                if matches!(action.input, Input::Required(_)) && self.text.trim().is_empty() {
                    self.notice = Some("this command needs an argument".to_string());
                    return Some(OverlayAction::None);
                }
                Some(self.submit(app))
            }
            KeyCode::Backspace => {
                self.text.pop();
                self.notice = None;
                Some(OverlayAction::None)
            }
            KeyCode::Char('u') if ctrl => {
                self.text.clear();
                Some(OverlayAction::None)
            }
            KeyCode::Char(ch) if !ctrl && !self.confirm => {
                self.text.push(ch);
                self.notice = None;
                Some(OverlayAction::None)
            }
            _ => Some(OverlayAction::None),
        }
    }

    /// Build the same slash line the old menu built, so there is still exactly
    /// one implementation of the operation.
    fn submit(&mut self, app: &mut App) -> OverlayAction {
        let Some(action) = self.action else {
            return OverlayAction::None;
        };
        let mut line = format!("/{}", action.command);
        let argument = self.text.trim();
        if !argument.is_empty() {
            line.push(' ');
            line.push_str(argument);
        }
        line.push_str(action.suffix);
        app.input = line;
        app.cursor = app.input.chars().count();
        app.pending_submit = true;
        self.close();
        OverlayAction::Close
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect) {
        let Some(action) = self.action else {
            return;
        };
        if area.width < 30 || area.height < 8 {
            return;
        }
        let t = tokens();
        let row = Rect::new(area.x, area.bottom().saturating_sub(2), area.width, 1);
        crate::tui::theme::clear_with(frame, row, crate::tui::theme::tokens().surface);
        let hint = if self.confirm {
            "y confirm · esc cancel"
        } else {
            "enter run · esc cancel"
        };
        let mut spans = vec![
            Span::styled(" ", Style::default().bg(t.surface)),
            Span::styled(
                format!("{} ", action.title),
                Style::default()
                    .fg(t.accent)
                    .bg(t.surface)
                    .add_modifier(Modifier::BOLD),
            ),
        ];
        if !self.confirm {
            spans.push(Span::styled(
                self.text.clone(),
                Style::default().fg(t.text).bg(t.surface),
            ));
            spans.push(Span::styled(
                "▏",
                Style::default().fg(t.accent).bg(t.surface),
            ));
        }
        spans.push(Span::styled(
            format!("   {hint}"),
            Style::default().fg(t.muted).bg(t.surface),
        ));
        if let Some(notice) = &self.notice {
            spans.push(Span::styled(
                format!("   {notice}"),
                Style::default().fg(t.warning).bg(t.surface),
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(Style::default().bg(t.surface)),
            row,
        );
    }
}

fn prefill(input: Input, tab: DirectoryTab, ctx: &MenuContext) -> String {
    let id = match input {
        Input::Optional(Prefill::Selected) | Input::Required(Prefill::Selected) => match tab {
            DirectoryTab::Projects => ctx.project.as_deref(),
            DirectoryTab::Teams => ctx.team.as_deref(),
            DirectoryTab::Organization => ctx.member.as_deref(),
        },
        Input::Optional(Prefill::Invite) | Input::Required(Prefill::Invite) => {
            ctx.invite.as_deref()
        }
        _ => None,
    };
    id.map(|id| format!("{id} ")).unwrap_or_default()
}

#[cfg(test)]
mod tests;
