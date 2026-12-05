//! The verbs a directory tab puts on screen, one key each.
//!
//! There is no separate command list: a chip names a row in
//! `directory_actions::table`, so the printed keys, `?`, and the coverage test
//! all read the same registry. Chips that need a selected object disable
//! themselves with a reason instead of disappearing.

use crossterm::event::KeyCode;

use crate::tui::overlays::directory::DirectoryTab;
use crate::tui::overlays::directory_actions::{Input, Prefill, table};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChipAction {
    Command {
        command: &'static str,
        usage: &'static str,
    },
    Forward(KeyCode),
}

#[derive(Debug, Clone)]
pub(crate) struct Chip {
    pub key: char,
    pub label: &'static str,
    pub action: ChipAction,
    pub enabled: bool,
    pub disabled: &'static str,
}

impl Chip {
    #[cfg(test)]
    pub(crate) fn command(&self) -> Option<(&'static str, &'static str)> {
        match self.action {
            ChipAction::Command { command, usage } => Some((command, usage)),
            ChipAction::Forward(_) => None,
        }
    }
}

/// The chips for `tab`. `selected` says whether the active page has an object
/// under the cursor; verbs that act on an object disable without one.
pub(crate) fn chips(tab: DirectoryTab, selected: bool) -> Vec<Chip> {
    let mut chips = Vec::new();
    macro_rules! command {
        ($key:expr, $label:expr, $verb:expr) => {
            if let Some(chip) = command_chip(tab, $key, $label, $verb, selected) {
                chips.push(chip);
            }
        };
    }
    macro_rules! forward {
        ($key:expr, $label:expr, $code:expr, $needs:expr) => {
            chips.push(Chip {
                key: $key,
                label: $label,
                action: ChipAction::Forward($code),
                enabled: !$needs || selected,
                disabled: "select a row first",
            });
        };
    }
    match tab {
        DirectoryTab::Projects => {
            command!('n', "new project", "projects create");
            command!('u', "use for chat", "projects use");
            forward!('f', "file chat", KeyCode::Char('f'), true);
            command!('r', "rename", "projects rename");
            command!('x', "delete", "projects delete");
            command!('a', "unassigned", "projects unassigned");
            forward!('y', "copy id", KeyCode::Char('y'), true);
            forward!('o', "console", KeyCode::Char('o'), true);
            forward!('s', "sort", KeyCode::Char('s'), false);
        }
        DirectoryTab::Teams => {
            command!('n', "new team", "teams create");
            command!('j', "join code", "teams join");
            forward!('b', "board", KeyCode::Char('b'), false);
            forward!('p', "presence", KeyCode::Char('p'), false);
            forward!('y', "copy id", KeyCode::Char('y'), true);
            forward!('o', "console", KeyCode::Char('o'), true);
            forward!('s', "sort", KeyCode::Char('s'), false);
        }
        DirectoryTab::Organization => {
            command!('i', "invite", "org invite");
            command!('a', "add member", "org add-member");
            command!('s', "role", "org set-role");
            command!('x', "remove", "org remove-member");
            command!('w', "withdraw", "org withdraw");
            command!('r', "rename org", "org rename");
            command!('n', "namespace", "org namespace set");
            command!('u', "seats", "org seats");
            command!('y', "sso", "org sso");
            forward!('p', "projects", KeyCode::Char('p'), false);
        }
    }
    chips
}

fn command_chip(
    tab: DirectoryTab,
    key: char,
    label: &'static str,
    verb: &'static str,
    selected: bool,
) -> Option<Chip> {
    let action = table(tab).iter().find(|action| action.command == verb)?;
    let needs_selection = matches!(
        action.input,
        Input::Optional(Prefill::Selected)
            | Input::Required(Prefill::Selected)
            | Input::Optional(Prefill::Invite)
            | Input::Required(Prefill::Invite)
    );
    Some(Chip {
        key,
        label,
        action: ChipAction::Command {
            command: action.command,
            usage: action.usage,
        },
        enabled: !needs_selection || selected,
        disabled: "select a row first",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chip_resolves_to_a_table_row_and_a_unique_key() {
        for tab in DirectoryTab::ALL {
            let chips = chips(tab, true);
            assert!(!chips.is_empty(), "{tab:?} has no chips");
            let mut keys = std::collections::HashSet::new();
            for chip in chips {
                assert!(keys.insert(chip.key), "{tab:?} binds {:?} twice", chip.key);
                if let Some((command, usage)) = chip.command() {
                    assert!(
                        table(tab)
                            .iter()
                            .any(|action| action.command == command && action.usage == usage),
                        "{tab:?} chip {:?} names {:?} which is not in the table",
                        chip.label,
                        command
                    );
                }
            }
        }
    }

    #[test]
    fn object_chips_disable_without_a_selection() {
        let none = chips(DirectoryTab::Projects, false);
        let use_chip = none
            .iter()
            .find(|chip| chip.label == "use for chat")
            .expect("use chip");
        assert!(!use_chip.enabled);
        assert_eq!(use_chip.disabled, "select a row first");

        let some = chips(DirectoryTab::Projects, true);
        assert!(some.iter().all(|chip| chip.enabled));
    }
}
