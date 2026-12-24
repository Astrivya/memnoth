use super::*;

#[test]
fn a_search_without_a_query_asks_for_one_instead_of_inventing_rows() {
    let mut overlay = SearchOverlay::new();
    overlay.show();
    let mut app = App::new("payments", false);
    overlay.run_search(&mut app);
    assert!(overlay.results.is_empty());
    assert!(!overlay.loading);
    assert!(overlay.note.is_none());
}

/// Every row a search returns must be actionable with a line the parser
/// knows, or say nothing; the removed `c`/`p` keys are the reason this test
/// exists.
#[test]
fn the_footer_names_only_keys_that_do_something() {
    let overlay = SearchOverlay::new();
    let help = overlay.help_text();
    let keys: Vec<&str> = help.iter().map(|(key, _)| *key).collect();
    assert!(!keys.contains(&"Ctrl+C"), "{keys:?}");
    assert!(!keys.contains(&"P"), "{keys:?}");
    assert!(keys.contains(&"R"), "{keys:?}");
}

/// D11: the selected result row is `›` + BOLD heading, never a fill, and
/// its snippet stays muted.
#[test]
fn the_selected_result_is_a_marker_and_bold_never_a_fill() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    let t = tokens();
    let mut overlay = SearchOverlay::new();
    overlay.show();
    overlay.results = vec![SearchResult {
        source: SearchSource::Vault,
        title: "belief one".to_string(),
        snippet: "a dated fact".to_string(),
        score: None,
        path: None,
        action: Some("/vault explain one".to_string()),
    }];
    overlay.selected = 0;
    overlay.mode = SearchMode::Results;
    let app = App::new("s", false);
    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &app))
        .expect("draw must not fail");
    let buffer = terminal.backend().buffer();
    let mut saw_marker = false;
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            let cell = &buffer[(x, y)];
            assert_ne!(cell.bg, t.selected_bg, "no fill at ({x},{y})");
            if cell.symbol() == "›" {
                saw_marker = true;
            }
        }
    }
    let text: String = (0..buffer.area.height)
        .flat_map(|y| (0..buffer.area.width).map(move |x| buffer[(x, y)].symbol().to_string()))
        .collect::<Vec<_>>()
        .join("");
    assert!(saw_marker, "the › marker names the selected row:\n{text}");
    assert!(
        text.contains("a dated fact"),
        "the snippet is drawn:\n{text}"
    );
}

#[test]
fn hiding_abandons_a_search_in_flight() {
    let mut overlay = SearchOverlay::new();
    overlay.show();
    let (tx, rx) = mpsc::channel();
    overlay.pending = Some(rx);
    overlay.loading = true;
    overlay.hide();
    assert!(overlay.pending.is_none());
    assert!(!overlay.loading);
    // The thread's send now fails, which is how it learns nobody is waiting.
    assert!(tx.send((Vec::new(), None)).is_err());
}
