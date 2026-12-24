use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn row(seq: usize, name: &str, messages: usize) -> Checkpoint {
    Checkpoint {
        seq,
        name: name.to_string(),
        created_ms: 0,
        messages,
        snapshot: format!("{seq}.jsonl"),
        git_head: Some("abcdef1234567890".to_string()),
    }
}

#[test]
fn the_header_names_bare_numeric_columns() {
    let mut overlay = CheckpointsOverlay {
        visible: true,
        session: "s".into(),
        rows: vec![row(1, "before refactor", 12), row(2, "after", 3)],
        ..Default::default()
    };
    let backend = TestBackend::new(80, 14);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), &App::new("s", false)))
        .expect("draw checkpoints");
    let buffer = terminal.backend().buffer();
    let text = (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");

    assert!(text.contains("Msgs"), "{text}");
    assert!(text.contains("Head"), "{text}");
    assert!(
        !text.contains("msgs ·"),
        "the unit belongs in the header, not on every row: {text}"
    );
    assert!(text.contains("before refactor"), "{text}");
    assert!(text.contains("abcdef12"), "{text}");
}
