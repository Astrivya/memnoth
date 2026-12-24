use super::*;
use crate::tui::theme::Palette;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

fn home() -> Home {
    Home {
        identity: "session \"payments\" · signed in · Acme".into(),
        facts: vec![
            Fact {
                label: "workspace",
                value: "E:/memnoth-prod".into(),
                state: HomeState::Ready,
            },
            Fact {
                label: "vault",
                value: "empty — no beliefs yet".into(),
                state: HomeState::Missing,
            },
            Fact {
                label: "graph",
                value: "765 files · 12,624 symbols · 0 stale".into(),
                state: HomeState::Ready,
            },
            Fact {
                label: "model",
                value: "kilo · reflection/beam-free".into(),
                state: HomeState::Ready,
            },
        ],
        steps: vec![
            Step {
                command: "/vault init".into(),
                description: "create the vault — beliefs with dates".into(),
                runnable: true,
            },
            Step {
                command: "/search".into(),
                description: "answer from both stores, no model needed".into(),
                runnable: true,
            },
        ],
        invitation: Some("a turn with the vault and the graph as tools".into()),
        hidden_turns: 0,
        update_available: None,
        team: Vec::new(),
    }
}

fn text(lines: &[Line]) -> String {
    lines
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_layout_answers_the_window_it_gets() {
    assert_eq!(HomeLayout::for_size(120, 32), HomeLayout::Compact);
    assert_eq!(HomeLayout::for_size(140, 16), HomeLayout::Strip);
    assert_eq!(HomeLayout::for_size(80, 24), HomeLayout::Compact);
    assert_eq!(HomeLayout::for_size(60, 40), HomeLayout::Compact);
    assert_eq!(HomeLayout::for_size(44, 40), HomeLayout::Portrait);
}

/// The defect this module was written for: at 80 columns the value ended in
/// `…` because it was cut at the frame edge instead of wrapped.
#[test]
fn a_long_value_wraps_instead_of_ending_in_an_ellipsis() {
    let fact = Fact {
        label: "graph",
        value: "765 files · 12,624 symbols · 0 stale · built 2m ago · local only".into(),
        state: HomeState::Ready,
    };
    let rows = inline_fact(&fact, 60);
    let rendered = text(&rows);
    assert!(!rendered.contains('…'), "{rendered}");
    for row in &rows {
        assert!(row.width() <= 60, "{row:?} is wider than the pane");
    }
    assert!(rows.len() > 1, "the value has to continue somewhere");
}

/// The block is a numbered list, not prose: one row per action. A hint
/// that cannot fit whole on its row is dropped, never wrapped under it.
#[test]
fn every_action_keeps_to_one_row_and_a_long_hint_is_dropped() {
    let groups = step_groups(&home().steps, 60, 0, None);
    assert!(groups.iter().all(|group| group.len() == 1), "{groups:#?}");
    let rendered = text(&groups.concat());
    assert!(rendered.contains("[1] /vault init"), "{rendered}");
    assert!(rendered.contains("[2] /search"), "{rendered}");
    assert!(!rendered.contains("answer from both stores"), "{rendered}");
}

/// The footer says `1–3 choose`; the rows have to name those keys.
#[test]
fn every_action_names_the_number_that_runs_it() {
    let rendered = text(&step_groups(&home().steps, 100, 0, None).concat());
    assert!(rendered.contains("[1]"), "{rendered}");
    assert!(rendered.contains("[2]"), "{rendered}");
    assert!(
        rendered.contains("[1] /vault init"),
        "the chip sits before the command: {rendered}"
    );
}

#[test]
fn the_state_glyph_sits_beside_the_value_it_describes() {
    let groups = inline_groups(&home().facts, 80);
    let graph = groups
        .iter()
        .find(|group| group.iter().any(|line| line.to_string().contains("graph")))
        .expect("the graph fact is on the brief");
    let row = graph[0].to_string();
    assert!(row.contains("● 765 files"), "{row:?}");
    assert!(
        !row.trim_end().ends_with('●'),
        "the glyph belongs to the value, not the frame edge: {row:?}"
    );
}

#[test]
fn only_the_stateful_facts_get_a_glyph() {
    let facts = &home().facts;
    assert!(
        badge(&facts[0]).is_none(),
        "workspace is not a health check"
    );
    assert!(badge(&facts[1]).is_some(), "vault state is");
    assert!(badge(&facts[2]).is_some(), "graph state is");
}

#[test]
fn an_empty_vault_is_neutral_not_a_success() {
    let t = tokens();
    let empty = Fact {
        label: "vault",
        value: "empty · local".into(),
        state: HomeState::Empty,
    };
    assert_eq!(value_style(&empty).fg, Some(t.text));
    let (mark, style) = badge(&empty).expect("the vault always has a state");
    assert_eq!(mark, '–');
    assert_eq!(style.fg, Some(t.muted));
}

#[test]
fn the_masthead_says_how_many_need_attention() {
    // The fixture's vault is missing; the rest is ready.
    let line = masthead(&home(), 100).to_string();
    assert!(line.contains("1 needs attention"), "{line}");

    let mut clear = home();
    for fact in &mut clear.facts {
        fact.state = HomeState::Ready;
    }
    let line = masthead(&clear, 100).to_string();
    assert!(!line.contains("attention"), "{line}");
    assert!(
        !line.contains("ready"),
        "a healthy screen says nothing at all: {line}"
    );
}

#[test]
fn the_strip_row_names_the_workspace_the_graph_and_the_vault() {
    let row = status_row(&home(), 140).to_string();
    assert!(row.contains("E:/memnoth-prod"), "{row}");
    assert!(row.contains("765 files"), "{row}");
    assert!(row.contains("empty"), "{row}");
}

/// D22: the strip row drops whole facts at a narrow width instead of
/// ellipsizing every value to a quarter-share of the row.
#[test]
fn the_strip_row_drops_whole_facts_before_ellipsizing() {
    let row = status_row(&home(), 56).to_string();
    assert!(row.contains("E:/memnoth-prod"), "kept whole: {row}");
    assert!(!row.contains('…'), "no value is halved: {row}");
}

/// D12: plain mode suppresses the decorative section rule; the label
/// itself stays.
#[test]
fn plain_mode_suppresses_the_section_rule() {
    let ruled = section_heading("status", 60, false).to_string();
    assert!(ruled.contains('─'), "{ruled}");
    let plain = section_heading("status", 60, true).to_string();
    assert!(plain.contains("status"), "{plain}");
    assert!(!plain.contains('─'), "no rule in plain mode: {plain}");
}

/// A short window drops a fact whole. Half a value is a sentence that stops
/// mid-word, which is what the old renderer did with `…`.
#[test]
fn fitting_drops_whole_facts_and_never_all_of_them() {
    let groups = inline_groups(&home().facts, 80);
    let first = groups[0].len();
    let kept = fit_groups(groups, first);
    assert_eq!(kept.len(), first, "{kept:?}");
    assert!(!kept.is_empty());
}

#[test]
fn no_layout_draws_a_value_that_ends_in_an_ellipsis() {
    for width in [60usize, 80, 110, 140] {
        let groups = inline_groups(&home().facts, width);
        let rendered = text(&groups.concat());
        assert!(!rendered.contains('…'), "at {width}: {rendered}");
    }
}

#[test]
fn the_masthead_offers_the_new_release_and_the_command_that_installs_it() {
    let mut home = home();
    home.update_available = Some("0.1.8".to_string());
    let line = masthead(&home, 100).to_string();
    assert!(line.contains("v0.1.8"), "{line}");
    assert!(line.contains("/update"), "{line}");
}

#[test]
fn masthead_keeps_the_version_as_a_muted_span() {
    let t = tokens();
    let line = masthead(&home(), 80);
    assert_eq!(line.spans[0].content.as_ref(), "memnoth");
    assert_eq!(line.spans[0].style.fg, Some(t.text));
    assert_eq!(
        line.spans[1].content.as_ref(),
        format!(" v{}", env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(line.spans[1].style.fg, Some(t.muted));
    assert_eq!(line.spans[2].content.as_ref(), " beta");
}

#[test]
fn fact_roles_use_the_semantic_tokens() {
    let t = tokens();
    let facts = &home().facts;
    // A healthy value is primary text; a gap is a warning, not an error.
    assert_eq!(value_style(&facts[0]).fg, Some(t.text));
    assert_eq!(value_style(&facts[1]).fg, Some(t.warning));
    // `workspace` is a fact, not a health check; `graph` and `vault` are.
    assert!(badge(&facts[0]).is_none());
    assert_eq!(badge(&facts[2]).unwrap().1.fg, Some(t.success));
    assert_eq!(badge(&facts[1]).unwrap().1.fg, Some(t.warning));
    // The glyph is the meaning: it survives every colour being stripped.
    assert_eq!(badge(&facts[2]).unwrap().0, '●');
    assert_eq!(badge(&facts[1]).unwrap().0, '○');
    // An empty vault is a neutral state, not a success and not a fault.
    let empty = Fact {
        label: "vault",
        value: "empty · local".into(),
        state: HomeState::Empty,
    };
    assert_eq!(badge(&empty).unwrap().0, '–');
    assert_eq!(badge(&empty).unwrap().1.fg, Some(t.muted));
}

#[test]
fn the_selected_step_changes_ink_not_fill() {
    let t = tokens();
    let groups = step_groups(&home().steps, 80, 0, None);
    let selected = groups[0]
        .iter()
        .find(|line| line.to_string().contains("/vault init"))
        .expect("the first action is on a row");
    assert_eq!(selected.spans[0].content.as_ref(), "▸ ");
    // The number key is named by the row, so the footer's promise is
    // discoverable without a manual.
    assert_eq!(selected.spans[1].content.as_ref(), "[1] ");
    // No span on the selected row paints a band behind the text.
    for span in &selected.spans {
        assert_eq!(span.style.bg, None, "no selected-bg fill: {span:?}");
    }
    // The number and the command — the row's names — use a contrasting
    // ink token, never the selection fill, and are bold so the cue survives
    // NO_COLOR.
    assert_eq!(selected.spans[1].style.fg, Some(t.accent));
    assert!(
        selected.spans[1]
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
    assert_eq!(selected.spans[2].style.fg, Some(t.accent));
    assert!(
        selected.spans[2]
            .style
            .add_modifier
            .contains(Modifier::BOLD)
    );
    // The detail stays muted: readable, but quieter than the command.
    assert_eq!(selected.spans[3].style.fg, Some(t.muted));
    assert_eq!(selected.spans[3].style.bg, None);

    // The next row is the other action, unselected.
    let second = &groups[1][0];
    assert_eq!(second.spans[0].content.as_ref(), "  ");
    assert_eq!(second.spans[0].style.fg, Some(t.muted));
    assert_eq!(second.spans[1].style.fg, Some(t.muted));
    assert_eq!(second.spans[2].style.fg, Some(t.text));
}

#[test]
fn the_team_section_sits_between_status_and_suggested() {
    let mut brief = home();
    brief.invitation = None;
    brief.team = vec![
        TeamUpdate {
            age: "2m ago".into(),
            actor: "sam".into(),
            text: "review src/api.rs".into(),
            unread: true,
            command: Some("/teams inbox".into()),
            at: 1,
        },
        TeamUpdate {
            age: "1h ago".into(),
            actor: "board".into(),
            text: "fix the parser · in progress".into(),
            unread: false,
            command: Some("/teams tasks".into()),
            at: 2,
        },
    ];

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    // The cursor sits on the first step, so the update rows keep their own
    // markers: `●` on the unread message, none on the read task.
    terminal
        .draw(|frame| draw(frame, Rect::new(0, 0, 100, 30), &brief, 2, false))
        .expect("draw must not fail");
    let rows: Vec<String> = (0..30)
        .map(|y| {
            (0..100)
                .map(|x| {
                    terminal
                        .backend()
                        .buffer()
                        .cell((x, y))
                        .map(|cell| cell.symbol())
                        .unwrap_or("")
                })
                .collect::<String>()
        })
        .collect();
    let at = |needle: &str| {
        rows.iter()
            .position(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} missing from\n{}", rows.join("\n")))
    };
    let status = at("status ");
    let team = at("team ");
    let suggested = at("suggested ");
    assert!(
        status < team && team < suggested,
        "team belongs under status, above suggested:\n{}",
        rows.join("\n")
    );
    // The rows are updates, not verbs: age, actor and what happened, with
    // the unread marker on the message nobody has acknowledged.
    assert!(
        rows.iter().any(|row| row.contains("● 2m ago")
            && row.contains("sam")
            && row.contains("review src/api.rs")),
        "{}",
        rows.join("\n")
    );
    assert!(
        rows.iter().any(|row| row.contains("1h ago")
            && row.contains("board")
            && row.contains("fix the parser")),
        "{}",
        rows.join("\n")
    );
    // Suggested still numbers from [1]: an update row is not an action.
    assert!(
        rows.iter().any(|row| row.contains("[1] /vault init")),
        "{}",
        rows.join("\n")
    );
    assert!(
        rows.iter().any(|row| row.contains("[2] /search")),
        "{}",
        rows.join("\n")
    );

    // With the cursor on a team row that row carries the step marker: the
    // marker is the promise that Enter opens something here.
    terminal
        .draw(|frame| draw(frame, Rect::new(0, 0, 100, 30), &brief, 0, false))
        .expect("draw must not fail");
    let first_team_row: String = (0..100)
        .map(|x| {
            terminal
                .backend()
                .buffer()
                .cell((x, (team + 1) as u16))
                .map(|cell| cell.symbol())
                .unwrap_or("")
        })
        .collect();
    assert!(
        first_team_row.contains("▸") && first_team_row.contains("review src/api.rs"),
        "the selected update carries the marker: {first_team_row:?}"
    );
}

#[test]
fn no_color_selection_is_carried_by_the_marker_and_bold() {
    let no_color = Tokens::for_palette(Palette::NoColor);
    assert_eq!(no_color.accent, Color::Reset);
    assert_eq!(no_color.text, Color::Reset);
    let chosen = step_styles(no_color);
    // Under NoColor every token is Reset: no raw colour may carry the cue.
    assert_eq!(chosen.marker.fg, Some(Color::Reset));
    assert_eq!(chosen.number.fg, Some(Color::Reset));
    assert_eq!(chosen.command.fg, Some(Color::Reset));
    assert_eq!(chosen.marker.bg, None);
    assert_eq!(chosen.number.bg, None);
    assert_eq!(chosen.command.bg, None);
    assert_eq!(chosen.detail.bg, None);
    // BOLD survives strip_colors, so it is the ink-side cue; the literal
    // marker is the other half, and neither depends on the palette.
    assert!(chosen.marker.add_modifier.contains(Modifier::BOLD));
    assert!(chosen.number.add_modifier.contains(Modifier::BOLD));
    assert!(chosen.command.add_modifier.contains(Modifier::BOLD));
    let selected = step_groups(&home().steps, 80, 0, None)[0][0].clone();
    assert_eq!(selected.spans[0].content.as_ref(), "▸ ");
}

#[test]
fn no_cell_on_the_brief_is_filled_with_the_selection_background() {
    let t = tokens();
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let brief = home();
    terminal
        .draw(|frame| draw(frame, Rect::new(0, 0, 100, 30), &brief, 0, false))
        .expect("draw must not fail");
    for cell in terminal.backend().buffer().content() {
        assert_ne!(
            cell.bg, t.selected_bg,
            "selection must change ink, not paint a band: {cell:?}"
        );
    }
}

#[test]
fn every_colour_on_the_brief_comes_from_the_tokens() {
    let t = tokens();
    let allowed = [
        t.canvas,
        t.surface,
        t.text,
        t.muted,
        t.border,
        t.accent,
        t.success,
        t.warning,
        t.error,
        t.selected_bg,
        t.selected_fg,
        Color::Reset,
    ];
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let brief = home();
    terminal
        .draw(|frame| draw(frame, Rect::new(0, 0, 100, 30), &brief, 0, false))
        .expect("draw must not fail");
    for cell in terminal.backend().buffer().content() {
        assert!(
            allowed.contains(&cell.fg) && allowed.contains(&cell.bg),
            "a colour outside the token set reached the brief: {cell:?}"
        );
    }
}

/// On a tall window the actions end flush with the prompt below them: the
/// gap is between the facts and `suggested`, not under the last action.
#[test]
fn next_sits_at_the_bottom_of_a_tall_brief() {
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    // Production passes no invitation; with one, it is deliberately the
    // last row of the `suggested` block. This test is about the action rows.
    let mut brief = home();
    brief.invitation = None;
    terminal
        .draw(|frame| draw(frame, Rect::new(0, 0, 100, 30), &brief, 0, false))
        .expect("draw must not fail");
    let rows: Vec<String> = (0..30)
        .map(|y| {
            (0..100)
                .map(|x| {
                    terminal
                        .backend()
                        .buffer()
                        .cell((x, y))
                        .map(|cell| cell.symbol())
                        .unwrap_or("")
                })
                .collect::<String>()
        })
        .collect();
    let last = rows.last().map(|row| row.trim()).unwrap_or_default();
    assert!(
        last.contains("/search"),
        "the last action should end the brief: {last:?}\n{}",
        rows.join("\n")
    );
    assert!(
        rows.iter().any(|row| row.contains("/vault init")),
        "{}",
        rows.join("\n")
    );
}
