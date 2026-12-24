use super::*;
use crate::tui::theme::Palette;

#[test]
fn selection_stays_visible_without_colour() {
    let plain = selection(Tokens::for_palette(Palette::NoColor));
    assert_eq!(plain.fg, None);
    assert_eq!(plain.bg, None);
    assert!(
        plain.add_modifier.contains(Modifier::REVERSED),
        "reverse video is the only thing marking the row when colour is gone"
    );

    let t = Tokens::for_palette(Palette::Dark);
    let themed = selection(t);
    // Ink-only: accent foreground + bold, never a selected_bg band.
    assert_eq!(
        themed.fg,
        Some(t.accent),
        "selection is accent ink, not near-black selected_fg"
    );
    assert_eq!(themed.bg, None, "a selected row must have no fill");
    assert!(
        themed.add_modifier.contains(Modifier::BOLD),
        "bold carries the selection in ink"
    );
}

#[test]
fn state_colours_are_semantic_and_never_the_only_signal() {
    let plain = Tokens::for_palette(Palette::NoColor);
    for state in [
        "starting",
        "running",
        "waiting",
        "done",
        "completed",
        "failed",
        "stopped",
        "orphaned",
        "parked",
        "queued",
    ] {
        assert_eq!(
            state_color(state, plain),
            Color::Reset,
            "{state} must have no colour under NO_COLOR"
        );
    }

    let t = Tokens::for_palette(Palette::Dark);
    assert_eq!(state_color("failed", t), t.error);
    assert_eq!(state_color("orphaned", t), t.error);
    assert_eq!(state_color("done", t), t.success);
    assert_eq!(state_color("running", t), t.text);
}

#[test]
fn up_restores_the_composer_while_k_still_walks_the_list() {
    let mut overlay = ActivityOverlay::new();
    // Down on an empty composer opened Work; Up must hand control back.
    overlay.show();
    let up = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Up,
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        overlay.handle_key(up, &mut App::new("s", false)),
        OverlayAction::Close,
        "Up closes Work so the chatbox comes back"
    );
    // Vim navigation stays available for people who expect k to move.
    let k = crossterm::event::KeyEvent::new(
        crossterm::event::KeyCode::Char('k'),
        crossterm::event::KeyModifiers::NONE,
    );
    assert_eq!(
        overlay.handle_key(k, &mut App::new("s", false)),
        OverlayAction::None,
        "k must stay a list move, not an exit"
    );
}

#[test]
fn urgency_puts_needs_you_first_and_history_last() {
    assert!(urgency("waiting") < urgency("running"));
    assert!(urgency("running") < urgency("done"));
    assert!(urgency("failed") < urgency("done"));
    assert!(urgency("parked") < urgency("done"));
    assert!(urgency("done") < urgency("action"));
}

#[test]
fn filter_keys_and_cycling_are_stable() {
    assert_eq!(
        WorkFilter::from_key(KeyCode::Char('1')),
        Some(WorkFilter::All)
    );
    assert_eq!(
        WorkFilter::from_key(KeyCode::Char('2')),
        Some(WorkFilter::Runs)
    );
    assert_eq!(
        WorkFilter::from_key(KeyCode::Char('3')),
        Some(WorkFilter::Commands)
    );
    assert_eq!(WorkFilter::All.next(1), WorkFilter::Runs);

    // The panel's Commands list is fed by the turn's own tool events, not a
    // second command log: a `run_command` the agent starts and finishes must
    // be visible here while it is still the current turn.
    let mut app = App::new("s", false);
    app.start_tool_call("t:1", "run_command");
    app.finish_tool_call("t:1", "exit 0\nhello", None);
    let overlay = ActivityOverlay::new();
    let rows = overlay.rows(&app);
    assert!(
        rows.iter().any(|row| row.kind == WorkKind::Command),
        "a tool call must appear as a command row, got {:?}",
        rows.iter().map(|row| row.title.clone()).collect::<Vec<_>>()
    );
    assert!(
        rows.iter().any(|row| row.title.contains("run_command")),
        "the row must name the tool"
    );
    assert_eq!(WorkFilter::Commands.next(1), WorkFilter::All);
    assert_eq!(WorkFilter::All.next(-1), WorkFilter::Commands);
}

#[test]
fn status_labels_remain_literal_words() {
    assert_eq!(agent_status(AgentStatus::Failed), "failed");
    assert_eq!(agent_status(AgentStatus::Done), "done");
    assert_eq!(agent_status(AgentStatus::Orphaned), "orphaned");
    assert_eq!(JobStatus::Running.label(), "running");
    assert_eq!(JobStatus::Completed.label(), "done");
    assert_eq!(JobStatus::Failed.label(), "failed");
    assert_eq!(job_status(JobStatus::Cancelled), "stopped");
}

/// D7: the footer names the keys that exist (`shift-x` stops, typing
/// searches) and none that do not (`n` new, `x` stop, `?` help).
#[test]
fn the_footer_names_only_keys_that_do_something() {
    let overlay = ActivityOverlay::new();
    let footer = overlay.footer_text();
    assert!(footer.contains("shift-x stop"), "{footer}");
    assert!(footer.contains("enter open"), "{footer}");
    assert!(!footer.contains("n new"), "{footer}");
    assert!(!footer.contains("? help"), "{footer}");
    assert!(!footer.contains("· x stop"), "{footer}");
}

#[test]
fn filter_row_uses_native_vocabulary() {
    assert_eq!(WorkFilter::All.label(), "All");
    assert_eq!(WorkFilter::Runs.label(), "Runs");
    assert_eq!(WorkFilter::Commands.label(), "Commands");
}
#[test]
fn delegated_provider_children_appear_as_runs_with_their_model() {
    let mut app = App::new("s", false);
    app.model = "claude-sonnet-4.5".to_string();
    app.apply_subagent(
        crate::provider::SubagentEvent {
            run_id: "run-1".into(),
            name: "scout".into(),
            task: "map the session endpoints".into(),
            kind: crate::provider::SubagentKind::Started,
            detail: "delegated".into(),
            usage: None,
            at_ms: 1,
        },
        "session-1",
    );
    let overlay = ActivityOverlay::new();
    let rows = overlay.rows(&app);
    let run = rows
        .iter()
        .find(|row| row.kind == WorkKind::Run)
        .expect("a delegated child is a run even without a local parent link");
    assert_eq!(run.title, "scout");
    assert_eq!(run.detail, "map the session endpoints");
    assert_eq!(run.badge, "claude-sonnet-4.5");
    assert!(matches!(&run.action, RowAction::Run(id) if id == "run-1"));
}
