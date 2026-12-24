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
    overlay.load();
    overlay
}

#[test]
fn pending_rows_come_first_and_counts_are_on_the_title() {
    let overlay = inbox();
    let dispositions: Vec<&str> = overlay
        .rows
        .iter()
        .map(|row| row.disposition.as_str())
        .collect();
    assert_eq!(dispositions, ["pending", "approved"]);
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
    overlay.load();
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
    terminal
        .draw(|frame| overlay.render_body(frame, frame.area()))
        .expect("render");
    let buffer = terminal.backend().buffer();
    let mut text = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            text.push_str(buffer[(x, y)].symbol());
        }
    }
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
