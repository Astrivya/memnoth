//! The slash-command dropdown: what the list under the prompt knows.
//!
//! It exists because a command nobody can see is a command nobody uses.
//! Remembering that `/vault contradictions` exists is a documentation problem;
//! typing `/` and reading three lines is not. This module holds the list and
//! which row is highlighted — nothing about drawing it — so the behaviour is
//! testable without a terminal, and the frame stays a pure function of state.

use crate::tui::overlays::command_rows::{insertable, needs_arguments, palette_items};
use memnoth_ui::palette::{PaletteItem, fuzzy_match};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
/// How many rows one page key moves. Small enough to stay oriented in a list
/// this long, large enough to skip a whole group.
const PAGE: usize = 5;
/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The command as the list writes it, without its usage tail.
    pub name: String,
    /// The line beside it. Never wrapped: one row is one command.
    pub description: String,
    /// Which characters of `name` the query matched, for the highlight.
    pub hits: Vec<usize>,
}
/// How many commands are remembered as recently run. Long enough that ordinary
/// work floats to the top, short enough that stale ones fall away.
const RECENT: usize = 12;
/// The fixed shortlist an empty prompt offers first, in this order.
///
/// Typing `/` with nothing after it is the one moment a person cannot know
/// what to ask for, so the head of the list never moves: these fifteen roots
/// lead, in this sequence, ahead of every other root. Any typed query leaves
/// this list behind and filters the full universe with the exact-first
/// ranking in [`SlashMenu::compute_ranked`].
///
/// Each head is a root row the projection actually offers. Where the natural
/// name has no root row, the closest root stands in its slot: `checkpoint`
/// for `checkpoints`.
const DEFAULT_SHORTLIST: &[&str] = &[
    "help",
    "evidence",
    "inbox",
    "mission",
    "audit",
    "memory",
    "models",
    "context",
    "sessions",
    "new",
    "checkpoint",
    "theme",
    "keys",
    "doctor",
    "vault",
];
/// What this machine has run, kept across sessions.
///
/// Two facts share one file because they are two views of the same history:
/// `recent` is the order the dropdown offers, `runs` is how often each command
/// was run, which the `/commands` browser shows beside the row. The count is
/// not capped by [`RECENT`] — a command that has fallen off the shortlist is
/// still one you have run forty times.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    /// Command names (as the list spells them), most recent first.
    #[serde(default)]
    pub recent: Vec<String>,
    /// Command name → times run.
    #[serde(default)]
    pub runs: BTreeMap<String, usize>,
}
/// A line that is past the command name and into its arguments.
#[derive(Debug, Clone)]
struct Argument {
    /// Everything before the value being typed, spaces included, so a pick can
    /// rebuild the line.
    head: String,
    /// The partial value being typed.
    word: String,
    /// The placeholder this position expects, as the usage string spells it.
    needs: Option<String>,
}
/// The open dropdown: what it is filtering, which row is highlighted, and —
/// after a command and a space — the values that command expects.
#[derive(Debug)]
pub struct SlashMenu {
    open: bool,
    /// The command filter without its slash; in argument mode, the partial
    /// value.
    query: String,
    selected: usize,
    items: Vec<PaletteItem>,
    /// Ranked indices shared by rendering and navigation until the prompt edits.
    ranked_cache: Vec<(usize, Vec<usize>)>,
    /// What the command still needs, from the shared projection.
    /// The per-line parse below stays as a fallback for a line the
    /// projection does not list.
    hint: Option<String>,
    /// The command being given arguments, when the line is past its name.
    /// `None` means the dropdown is choosing a command.
    argument: Option<Argument>,
    /// Parent command path whose immediate subcommands are being browsed.
    /// For example, `mcp profile` makes the menu show its children only.
    subcommand_prefix: Option<String>,
    /// Rows for the argument, built by `sync` because they read the directory
    /// listing and the frame must not.
    values: Vec<Row>,
    /// Commands run recently, most recent first: what `/` offers before a
    /// filter is typed. Restored from disk at startup, so the ranking survives
    /// a restart.
    recent: Vec<String>,
    /// How often each command has been run, for the `/commands` browser. Kept
    /// past the [`RECENT`] window so a count does not reset when a command
    /// falls off the shortlist.
    runs: BTreeMap<String, usize>,
    /// Session workspace root for path-argument completion. Path rows are
    /// relative to where the session *is*, not to the process cwd — after a
    /// `/cd` the two differ, and completing against the launch directory
    /// offered folders from a tree the person had already left.
    workspace_root: std::path::PathBuf,
}

include!("slash/actions.rs");
include!("slash/core.rs");
include!("slash/overlay_impl.rs");
include!("slash/view.rs");

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(line: &str) -> SlashMenu {
        let mut menu = SlashMenu::new();
        menu.sync(line, line.chars().count());
        menu
    }

    #[test]
    fn the_slash_dropdown_offers_mcps_after_the_shortlist() {
        // The empty prompt leads with the fixed shortlist; the MCP surface
        // follows it rather than sitting inside the first screenful.
        let menu = opened("/");
        let names: Vec<_> = menu
            .rows()
            .iter()
            .map(|row| row.name.trim_start_matches('/').to_string())
            .collect();
        assert!(
            names.iter().any(|name| name == "mcps"),
            "the MCP surface must be offered by the slash dropdown: {names:?}"
        );
        let slot = names.iter().position(|name| name == "mcps").unwrap();
        assert!(
            slot >= DEFAULT_SHORTLIST.len(),
            "mcps follows the fixed shortlist, got slot {slot}: {names:?}"
        );
    }

    #[test]
    fn an_empty_prompt_offers_the_fixed_default_shortlist_first() {
        let menu = opened("/");
        assert!(menu.is_open());
        assert_eq!(menu.query(), "");
        let names: Vec<String> = menu
            .rows()
            .iter()
            .take(DEFAULT_SHORTLIST.len())
            .map(|row| row.name.trim_start_matches('/').to_string())
            .collect();
        assert_eq!(
            names,
            DEFAULT_SHORTLIST
                .iter()
                .map(|head| head.to_string())
                .collect::<Vec<_>>(),
            "every shortlist head must resolve to a dropdown root row"
        );
    }

    #[test]
    fn a_typed_query_filters_the_full_universe_past_the_shortlist() {
        let menu = opened("/ev");
        let names: Vec<String> = menu.rows().iter().map(|row| row.name.clone()).collect();
        assert!(
            names.iter().any(|name| name == "/evidence"),
            "/ev must still find /evidence among its filtered results: {names:?}"
        );
    }

    #[test]
    fn a_complete_root_command_is_not_rewritten_to_its_first_child() {
        // `/org` is a complete command opening the local, read-only overview;
        // the dropdown must not enter subcommand mode and rewrite it to
        // `/org show` on Enter (which needs auth). Families whose root has no
        // runnable action (e.g. `/vault`) still drill into their children.
        let menu = SlashMenu::new();
        assert_eq!(menu.subcommand_stage("org"), None);
        assert!(menu.subcommand_stage("vault").is_some());
    }

    #[test]
    fn a_slash_opens_only_main_command_roots() {
        let menu = opened("/");
        assert!(menu.is_open());
        assert_eq!(menu.query(), "");
        assert!(menu.total() < palette_items().len());
        assert!(menu.rows().iter().all(|row| !row.name[1..].contains(' ')));
    }

    #[test]
    fn a_command_that_was_run_keeps_its_shortlist_slot_on_an_empty_prompt() {
        // The empty prompt is the fixed shortlist: history is still recorded,
        // but running /vault does not move it out of its slot.
        let mut menu = SlashMenu::new();
        menu.record("/vault status");
        menu.sync("/", 1);
        let slot = DEFAULT_SHORTLIST
            .iter()
            .position(|head| *head == "vault")
            .expect("vault is on the default shortlist");
        assert_eq!(menu.rows()[slot].name, "/vault");
        assert_eq!(menu.rows()[0].name, "/help");

        // Running the same command again moves nothing either.
        menu.record("/vault status");
        assert_eq!(menu.rows()[slot].name, "/vault");
        assert!(
            menu.total() < palette_items().len(),
            "subcommands stay collapsed"
        );
    }

    #[test]
    fn the_history_is_written_and_read_back_across_sessions() {
        let dir = std::env::temp_dir().join(format!("memnoth-usage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("commands.json");

        // A missing file is no history, never a failure to start.
        assert!(load_usage(&path).recent.is_empty());

        let mut menu = SlashMenu::new();
        for line in ["/vault status", "/kg status", "/vault status"] {
            menu.record(line);
        }
        save_usage(&path, &menu.usage()).unwrap();

        // A new session starts with what the last one ran: the history is
        // restored in run order, even though the empty prompt itself leads
        // with the fixed shortlist. The counts are what the browser shows.
        let mut restored = SlashMenu::new();
        restored.adopt(load_usage(&path));
        restored.sync("/", 1);
        assert_eq!(
            restored.usage().recent,
            vec!["/vault status".to_string(), "/kg status".to_string()]
        );
        assert_eq!(restored.rows()[0].name, "/help");
        assert_eq!(restored.runs().get("/vault status"), Some(&2));
        assert_eq!(restored.runs().get("/kg status"), Some(&1));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_list_shows_the_command_without_its_usage_tail() {
        // The name is what you pick; the tail is what you still have to answer.
        assert_eq!(
            display_name("/vault link <source> <target> --kind <kind>"),
            "/vault link"
        );
        assert_eq!(display_name("/vault asof [--at WHEN]"), "/vault asof");
        assert_eq!(display_name("/vault status"), "/vault status");
        assert_eq!(display_name("!cmd"), "!cmd");
        assert_eq!(display_name("@file"), "@file");
    }

    #[test]
    fn the_description_drops_the_usage_it_repeats() {
        assert_eq!(
            tidy_description(
                "/vault recall",
                "Search vault (FTS + graph + temporal) - /vault recall <query>"
            ),
            "Search vault (FTS + graph + temporal)"
        );
        assert_eq!(
            tidy_description("/vault status", "Vault path, size, namespace, counts"),
            "Vault path, size, namespace, counts",
            "a description with no tail is left alone"
        );
        // The tail is only dropped when it is this command's own tail.
        assert_eq!(
            tidy_description("/kg diff-impact", "Changed files - blast radius"),
            "Changed files - blast radius"
        );
    }

    #[test]
    fn subcommands_appear_after_the_main_command_is_typed() {
        let mut menu = opened("/telemetry o");
        let rows = menu.rows();
        assert!(rows.iter().any(|row| row.name == "on"));
        assert!(rows.iter().all(|row| !row.name.contains(' ')));
        assert_eq!(menu.accept(), Some(("/telemetry on".into(), true)));
    }

    #[test]
    fn nested_command_families_expand_one_level_at_a_time() {
        let mut menu = SlashMenu::new();
        menu.items = vec![
            PaletteItem {
                command: "/alpha beta gamma".into(),
                description: "A nested command".into(),
            },
            PaletteItem {
                command: "/alpha beta delta".into(),
                description: "Another nested command".into(),
            },
        ];
        menu.sync("/alpha beta ", "/alpha beta ".chars().count());
        assert!(menu.rows().iter().any(|row| row.name == "gamma"));
        assert!(menu.rows().iter().all(|row| !row.name.contains(' ')));
    }

    #[test]
    fn selecting_a_root_inserts_it_and_opens_its_children() {
        let mut menu = opened("/");
        let telemetry = menu
            .rows()
            .iter()
            .position(|row| row.name == "/telemetry")
            .expect("telemetry is a top-level command");
        for _ in 0..telemetry {
            menu.select_next();
        }
        assert_eq!(menu.accept(), Some(("/telemetry ".into(), false)));
        let children = opened("/telemetry ");
        assert!(children.rows().iter().any(|row| row.name == "on"));
        assert!(children.rows().iter().any(|row| row.name == "off"));
    }

    #[test]
    fn a_prefix_filters_roots_without_exposing_unentered_subcommands() {
        let menu = opened("/re");
        let rows = menu.rows();
        assert!(rows[0].name.starts_with("/re"), "{}", rows[0].name);
        assert!(rows.iter().all(|row| !row.name[1..].contains(' ')));
    }

    #[test]
    fn an_exact_line_needs_no_list() {
        assert!(opened("/help").exact(), "the line is the command");
        assert!(!opened("/vau").exact(), "a prefix is not the command");
    }

    #[test]
    fn the_command_column_does_not_move_with_the_query() {
        for query in ["/", "/v", "/vault", "/mcp profile"] {
            let column = opened(query).name_column();
            assert!((10..=22).contains(&column), "{query}: {column}");
        }
    }

    #[test]
    fn a_partial_word_narrows_the_list() {
        let menu = opened("/vault");
        assert!(menu.is_open());
        assert_eq!(menu.query(), "");
        let rows = menu.matches();
        assert!(!rows.is_empty());
        assert!(
            rows.len() < palette_items().len(),
            "only this root's subcommands are shown"
        );
        assert!(
            rows.iter().all(|item| item.command.contains("vault")),
            "every row carries the query"
        );
        assert!(
            rows[0].command.starts_with("/vault"),
            "only the selected root is shown: {}",
            rows[0].command
        );
    }

    #[test]
    fn cd_stays_visible_in_the_dropdown_at_every_prefix() {
        // `/cd` carries a usage tail (`/cd [directory]`), so an exact string
        // comparison against the typed line never matched and the menu
        // closed the moment the name was completed. It must stay listed at
        // `/`, `/c` and `/cd` alike — a command nobody can see is a defect
        // the dropdown exists to prevent.
        for line in ["/", "/c", "/cd"] {
            let menu = opened(line);
            assert!(menu.is_open(), "{line} must keep the dropdown open");
            assert!(
                menu.rows().iter().any(|row| row.name == "/cd"),
                "{line} must list /cd, got: {:?}",
                menu.rows().iter().map(|row| &row.name).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn dotdot_argument_rows_never_scan_the_directory() {
        // `/cd ..` is typed character by character with a `sync` per
        // keystroke; the parent row is a constant, not a listing.
        let rows = path_rows("..", std::path::Path::new("."));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "..");
    }

    #[test]
    fn a_question_is_not_a_command() {
        for line in ["what changed?", "!ls", "@src/main.rs", ""] {
            let menu = opened(line);
            assert!(!menu.is_open(), "{line:?} must not open the dropdown");
        }
    }

    #[test]
    fn an_argument_switches_the_list_to_what_the_command_expects() {
        let menu = opened("/vault recall ");
        assert!(menu.is_open(), "the values are what is being chosen now");
        assert!(!menu.choosing_command());
        assert_eq!(menu.needs(), Some("<query>"));
    }

    #[test]
    fn the_arrows_wrap_at_both_ends() {
        let mut menu = opened("/vault");
        assert!(menu.total() > 2);
        menu.select_previous();
        assert_eq!(
            menu.selected_index(),
            menu.total() - 1,
            "up from the first row arrives at the last"
        );
        menu.select_next();
        assert_eq!(
            menu.selected_index(),
            0,
            "and down arrives back at the first"
        );

        // Repeated presses keep cycling; no press is silently swallowed.
        for _ in 0..(2 * menu.total() + 1) {
            menu.select_next();
        }
        assert_eq!(menu.selected_index(), 1);
        menu.select_previous();
        assert_eq!(menu.selected_index(), 0);
    }

    #[test]
    fn a_page_key_moves_five_rows_and_stops_at_the_end() {
        let mut menu = opened("/");
        menu.page_down();
        assert_eq!(menu.selected_index(), 5);
        menu.page_up();
        assert_eq!(menu.selected_index(), 0);
        menu.page_up();
        assert_eq!(menu.selected_index(), 0, "the top does not wrap");
        menu.page_down();
        menu.page_down();
        menu.page_down();
        menu.last();
        menu.page_down();
        assert_eq!(menu.selected_index(), menu.total() - 1);
    }

    #[test]
    fn the_window_follows_a_selection_far_down_the_list() {
        let mut menu = opened("/");
        menu.last();
        let height = 6;
        let start = menu.window_start(height);
        let selected = menu.selected_index();
        assert!(selected >= start, "the highlight is inside the window");
        assert!(selected < start + height, "the highlight is on screen");
        assert!(
            start + height <= menu.total(),
            "the window never runs past the list"
        );
    }

    #[test]
    fn a_complete_two_word_command_runs_with_one_enter() {
        for line in ["/kg index", "/vault status", "/mcp list", "/skills list"] {
            let mut menu = opened(line);
            assert!(menu.is_open(), "{line} keeps its exact command row open");
            let (picked, submit) = menu.accept().expect("the exact command is highlighted");
            assert_eq!(picked, line, "Enter must not rewrite {line} to its family");
            assert!(submit, "{line} is complete and must run on the first Enter");
            assert!(!menu.is_open(), "{line} closes the dropdown");
        }
    }

    #[test]
    fn every_offered_two_word_command_survives_enter() {
        for item in palette_items() {
            let line = display_name(&item.command);
            if !line.contains(' ') {
                continue;
            }
            let mut menu = opened(line);
            if !menu.is_open() {
                continue;
            }
            let (picked, _) = menu.accept().expect("the typed command is offered");
            assert_eq!(
                picked.trim_end(),
                line,
                "Enter lost a word from {line:?} (got {picked:?})"
            );
        }
    }

    #[test]
    fn accepting_a_plain_command_asks_for_it_to_be_run() {
        let mut menu = opened("/help");
        let (line, submit) = menu.accept().expect("a row is highlighted");
        assert_eq!(line, "/help");
        assert!(submit);
        assert!(!menu.is_open());
    }

    #[test]
    fn accepting_a_subcommand_with_arguments_leaves_room_to_type_them() {
        let mut menu = opened("/vault rec");
        let recall = menu
            .rows()
            .iter()
            .position(|row| row.name == "recall")
            .expect("recall is a vault subcommand");
        for _ in 0..recall {
            menu.select_next();
        }
        let (line, submit) = menu.accept().expect("a row is highlighted");
        assert_eq!(
            line, "/vault recall ",
            "the space that leaves room for the argument is part of the pick"
        );
        assert!(!submit, "the argument is still missing");
    }

    #[test]
    fn accepting_nothing_matches_returns_nothing() {
        let mut menu = opened("/zzz");
        assert_eq!(menu.total(), 0);
        assert!(menu.accept().is_none());
        assert!(menu.is_open(), "the list stays up for a correction");
    }

    /// Roots without children so `sync` stays in the flat command list: these
    /// assertions are about the highlight, not about drilling into a family.
    fn flat_menu() -> SlashMenu {
        let mut menu = SlashMenu::new();
        menu.items = vec![
            PaletteItem {
                command: "/alpha".into(),
                description: "first".into(),
            },
            PaletteItem {
                command: "/bravo".into(),
                description: "second".into(),
            },
            PaletteItem {
                command: "/charlie".into(),
                description: "third".into(),
            },
        ];
        menu.sync("/", 1);
        menu
    }

    #[test]
    fn a_narrowing_query_keeps_the_highlighted_command() {
        let mut menu = flat_menu();
        assert_eq!(menu.total(), 3);
        menu.select_next();
        assert_eq!(menu.rows()[menu.selected_index()].name, "/bravo");

        menu.sync("/br", 3);
        assert_eq!(menu.rows()[menu.selected_index()].name, "/bravo");
        menu.sync("/bra", 4);
        assert_eq!(menu.rows()[menu.selected_index()].name, "/bravo");

        // Once the highlighted command drops out, a valid row is still selected.
        menu.sync("/ch", 3);
        assert!(menu.selected_index() < menu.total());
        assert_eq!(menu.rows()[menu.selected_index()].name, "/charlie");
    }

    #[test]
    fn a_mode_change_starts_at_the_top() {
        // A child in the subcommand list is not the same row as a value in the
        // argument list, even if both happen to sit at the same index.
        let mut menu = opened("/vault rec");
        assert!(menu.subcommand_prefix.is_some());
        menu.select_next();
        menu.sync("/vault recall ", 14);
        assert!(
            !menu.choosing_command(),
            "the line is now asking for a value"
        );
        assert_eq!(menu.selected_index(), 0);
    }

    #[test]
    fn the_same_query_keeps_the_highlight() {
        let mut menu = opened("/va");
        menu.select_next();
        let selected = menu.selected_index();
        menu.sync("/va", 3);
        assert_eq!(menu.selected_index(), selected);
    }

    #[test]
    fn the_command_column_does_not_shift_with_the_filter() {
        let mut menu = flat_menu();
        let all = menu.name_column();
        menu.sync("/br", 3);
        assert_eq!(menu.name_column(), all);
        menu.sync("/cha", 4);
        assert_eq!(menu.name_column(), all);
    }

    #[test]
    fn the_filter_reports_its_length_for_a_caller_to_clear() {
        assert_eq!(opened("/").filter_len(), None, "an empty filter is not one");
        assert_eq!(opened("/vau").filter_len(), Some(3));
        assert_eq!(
            opened("/vault recor").filter_len(),
            Some(5),
            "the partial subcommand, not the whole line"
        );
        let mut closed = opened("/vau");
        closed.close();
        assert_eq!(
            closed.filter_len(),
            None,
            "a closed list has nothing to clear"
        );
    }

    #[test]
    fn accepting_uses_the_clamped_highlight() {
        let mut menu = opened("/help");
        // A stale index must not pick a different row or refuse the pick: every
        // other view of the highlight is clamped, and Enter must agree with it.
        // Which row fuzzy matching puts last is the projection's business, not
        // this test's: the promise is that Enter picks that clamped row.
        menu.selected = usize::MAX;
        let item = (**menu
            .matches()
            .last()
            .expect("the clamped row is still there"))
        .clone();
        let (line, submit) = menu.accept().expect("the clamped row is still there");
        let root = command_root(&item.command);
        assert!(
            line == insertable(&item.command)
                || line == format!("{} ", insertable(&item.command))
                || line == format!("/{root} "),
            "accept returned {line:?} for the clamped row {:?}",
            item.command
        );
        assert_eq!(
            submit,
            line == insertable(&item.command) && !needs_arguments(&item),
            "Enter disagrees with the clamped highlight for {:?}",
            item.command
        );
    }
}
