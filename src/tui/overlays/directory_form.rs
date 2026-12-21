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
mod tests {
    use super::*;

    fn app() -> App {
        App::new("s", false)
    }

    fn context() -> MenuContext {
        MenuContext {
            project: Some("p-1".to_string()),
            team: Some("t-1".to_string()),
            member: Some("u-1".to_string()),
            invite: Some("i-1".to_string()),
        }
    }

    #[test]
    fn a_plain_verb_runs_without_a_field() {
        let mut app = app();
        let mut form = ActionForm::default();
        let action = table(DirectoryTab::Projects)
            .iter()
            .find(|action| matches!(action.input, Input::None) && action.risk == Risk::Normal)
            .expect("a plain verb");
        let result = form.begin(
            DirectoryTab::Projects,
            action.command,
            action.usage,
            &context(),
            &mut app,
        );
        assert_eq!(result, OverlayAction::Close);
        assert!(app.pending_submit);
        assert!(app.input.starts_with('/'));
    }

    #[test]
    fn an_argument_field_prefills_the_selected_project() {
        let mut app = app();
        let mut form = ActionForm::default();
        form.begin(
            DirectoryTab::Projects,
            "projects rename",
            "rename <id> <name>",
            &context(),
            &mut app,
        );
        assert!(form.is_open());
        assert!(form.text.starts_with("p-1 "));
        form.handle_key(KeyEvent::from(KeyCode::Char('N')), &mut app);
        assert_eq!(form.text, "p-1 N");
    }

    #[test]
    fn a_required_argument_is_not_sent_empty() {
        let mut app = app();
        let mut form = ActionForm::default();
        form.begin(
            DirectoryTab::Projects,
            "projects create",
            "create <name> [--visibility org|restricted]",
            &MenuContext::default(),
            &mut app,
        );
        let result = form.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);
        assert_eq!(result, Some(OverlayAction::None));
        assert!(form.is_open());
        assert!(!app.pending_submit);
        assert!(form.notice.is_some());
    }

    #[test]
    fn a_destructive_verb_asks_before_it_runs() {
        let mut app = app();
        let mut form = ActionForm::default();
        let destructive = table(DirectoryTab::Projects)
            .iter()
            .find(|action| action.risk == Risk::Destructive)
            .expect("a destructive verb");
        form.begin(
            DirectoryTab::Projects,
            destructive.command,
            destructive.usage,
            &context(),
            &mut app,
        );
        assert!(form.confirm);
        assert!(!app.pending_submit);
        form.handle_key(KeyEvent::from(KeyCode::Char('y')), &mut app);
        assert!(app.pending_submit);
        assert!(
            app.input
                .starts_with(&format!("/{} p-1", destructive.command))
        );
    }

    #[test]
    fn esc_cancels_without_touching_the_composer() {
        let mut app = app();
        app.input = "draft".into();
        let mut form = ActionForm::default();
        form.begin(
            DirectoryTab::Teams,
            "teams create",
            "create <name>",
            &context(),
            &mut app,
        );
        form.handle_key(KeyEvent::from(KeyCode::Esc), &mut app);
        assert!(!form.is_open());
        assert_eq!(app.input, "draft");
    }

    #[test]
    fn every_table_row_is_a_verb_of_its_tab() {
        for tab in DirectoryTab::ALL {
            let roots: &[&str] = match tab {
                DirectoryTab::Projects => &["projects"],
                DirectoryTab::Teams => &["teams", "team"],
                DirectoryTab::Organization => &["org"],
            };
            for action in table(tab) {
                assert!(
                    roots.iter().any(|root| {
                        action.command == *root || action.command.starts_with(&format!("{root} "))
                    }),
                    "{:?} row {:?} names another tab's verb",
                    tab,
                    action.command
                );
            }
        }
    }
}
