use super::staged_diff::{Span, StagedLine};
use super::*;

fn two_hunk_patch() -> StagedDiff {
    let mut staged = StagedDiff::new();
    let fi = staged.stage_file("src/lib.rs", "a\nb\n");
    staged.files[fi].hunks = vec![
        staged_diff::StagedHunk::new(
            "@@ -1,1 +1,1 @@".to_string(),
            Span::new(1, 1),
            Span::new(1, 1),
            vec![
                StagedLine::Removed("a".into()),
                StagedLine::Added("A".into()),
            ],
        ),
        staged_diff::StagedHunk::new(
            "@@ -2,1 +2,1 @@".to_string(),
            Span::new(2, 1),
            Span::new(2, 1),
            vec![
                StagedLine::Removed("b".into()),
                StagedLine::Added("B".into()),
            ],
        ),
    ];
    staged
}

#[test]
fn staged_overlay_accepts_and_rejects_per_hunk_without_applying() {
    let mut overlay = StagedDiffOverlay::new();
    overlay.load(two_hunk_patch());
    overlay.show();
    let mut app = App::new("s", false);

    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    assert_eq!(
        overlay.handle_key(key(KeyCode::Char('a')), &mut app),
        OverlayAction::None
    );
    assert_eq!(
        overlay.staged().files[0].hunks[0].decision,
        HunkDecision::Accept
    );
    overlay.handle_key(key(KeyCode::Down), &mut app);
    overlay.handle_key(key(KeyCode::Char('r')), &mut app);
    assert_eq!(
        overlay.staged().files[0].hunks[1].decision,
        HunkDecision::Reject
    );

    // Only the accepted hunk becomes an edit request.
    let edits = overlay.staged().to_edits();
    assert_eq!(edits.len(), 1);
    assert_eq!(edits[0].hunks.len(), 1);
    assert_eq!(edits[0].hunks[0].replacement, vec!["A"]);
}

#[test]
fn staged_overlay_navigates_toggles_help_and_closes() {
    let mut overlay = StagedDiffOverlay::new();
    overlay.load(two_hunk_patch());
    overlay.show();
    let mut app = App::new("s", false);

    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    overlay.handle_key(key(KeyCode::Char('?')), &mut app);
    overlay.handle_key(key(KeyCode::Char('?')), &mut app);
    overlay.handle_key(key(KeyCode::End), &mut app);
    overlay.handle_key(key(KeyCode::Home), &mut app);
    overlay.handle_key(key(KeyCode::Char('n')), &mut app);
    overlay.handle_key(key(KeyCode::Char('N')), &mut app);
    overlay.handle_key(key(KeyCode::Char('A')), &mut app);
    assert_eq!(overlay.staged().count_decided(HunkDecision::Accept), 2);
    overlay.handle_key(key(KeyCode::Char('R')), &mut app);
    // Already decided hunks are not flipped by "all pending".
    assert_eq!(overlay.staged().count_decided(HunkDecision::Reject), 0);

    assert_eq!(
        overlay.handle_key(key(KeyCode::Esc), &mut app),
        OverlayAction::Close
    );
}

#[test]
fn staged_overlay_empty_and_hidden_are_safe() {
    let mut overlay = StagedDiffOverlay::new();
    let mut app = App::new("s", false);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    // Hidden overlay consumes keys but does nothing.
    assert_eq!(
        overlay.handle_key(key(KeyCode::Char('a')), &mut app),
        OverlayAction::None
    );
    overlay.show();
    for code in [
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::Char('a'),
        KeyCode::Char('r'),
        KeyCode::Char('A'),
        KeyCode::Char('R'),
        KeyCode::Char('n'),
    ] {
        let _ = overlay.handle_key(key(code), &mut app);
    }
    assert!(overlay.staged().to_edits().is_empty());
}

#[test]
fn state_signs_and_marks_survive_a_no_color_palette() {
    use crate::tui::theme::{Palette, Tokens};
    use ratatui::style::Color;

    let colored = Tokens::for_palette(Palette::Dark);
    let plain = Tokens::for_palette(Palette::NoColor);

    // The header counts keep + and - in the text, with success/error only
    // reinforcing what the sign already says.
    let counts = hunk_count_spans(3, 1, colored);
    let text: String = counts.iter().map(|span| span.content.as_ref()).collect();
    assert_eq!(text, "+3 -1");
    assert_eq!(counts[0].style.fg, Some(colored.success));
    assert_eq!(counts[1].style.fg, Some(colored.error));
    let plain_counts = hunk_count_spans(3, 1, plain);
    let plain_text: String = plain_counts
        .iter()
        .map(|span| span.content.as_ref())
        .collect();
    assert_eq!(plain_text, "+3 -1");
    assert!(
        plain_counts
            .iter()
            .all(|span| span.style.fg == Some(Color::Reset))
    );

    for (decision, mark, role) in [
        (HunkDecision::Accept, "[ACCEPT]", colored.success),
        (HunkDecision::Reject, "[REJECT]", colored.error),
        (HunkDecision::Pending, "[PENDING]", colored.warning),
    ] {
        let (shown, style) = staged_mark(decision, colored);
        assert_eq!(shown, mark);
        assert_eq!(style.fg, Some(role));
        let (shown, style) = staged_mark(decision, plain);
        assert_eq!(shown, mark, "the state word is not themed away");
        assert_eq!(style.fg, Some(Color::Reset));
    }

    for (line, prefix, role) in [
        (StagedLine::Added("A".into()), "+ ", colored.success),
        (StagedLine::Removed("a".into()), "- ", colored.error),
        (StagedLine::Context("c".into()), "  ", colored.muted),
    ] {
        let (shown, style) = staged_line_style(&line, colored);
        assert_eq!(shown, prefix);
        assert_eq!(style.fg, Some(role));
        let (shown, style) = staged_line_style(&line, plain);
        assert_eq!(shown, prefix, "the diff sign is not themed away");
        assert_eq!(style.fg, Some(Color::Reset));
    }
}
