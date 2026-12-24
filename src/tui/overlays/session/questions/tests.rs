use super::*;
use crate::provider::{Question, QuestionOption};

fn request() -> QuestionRequest {
    QuestionRequest {
        questions: vec![
            Question {
                header: "Scope".into(),
                question: "What topics?".into(),
                options: vec![
                    QuestionOption {
                        label: "Broad".into(),
                        description: "the whole market".into(),
                        recommended: true,
                    },
                    QuestionOption {
                        label: "One brand".into(),
                        description: "deepest".into(),
                        recommended: false,
                    },
                ],
                multi_select: false,
            },
            Question {
                header: "Format".into(),
                question: "Which outputs?".into(),
                options: vec![
                    QuestionOption {
                        label: "Report".into(),
                        description: String::new(),
                        recommended: false,
                    },
                    QuestionOption {
                        label: "Table".into(),
                        description: String::new(),
                        recommended: false,
                    },
                ],
                multi_select: true,
            },
        ],
    }
}

fn press(overlay: &mut QuestionOverlay, app: &mut App, key: KeyCode) -> OverlayAction {
    overlay.handle_key(KeyEvent::new(key, KeyModifiers::NONE), app)
}

#[test]
fn a_number_picks_the_answer_and_walks_to_the_next_question() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let mut app = App::new("s", false);
    overlay.show();

    press(&mut overlay, &mut app, KeyCode::Char('2'));
    assert_eq!(overlay.at, 1, "picking an answer advances");
    assert_eq!(overlay.answers[0], vec!["One brand".to_string()]);
    assert_eq!(rx.try_recv().ok(), None, "nothing is sent mid-card");
}

/// The cursor opens on the recommended option — never the free-text
/// row — and on the first option when none is recommended.
#[test]
fn cursor_opens_on_recommended_never_on_custom() {
    let mut req = request();
    req.questions[0].options[0].recommended = false;
    req.questions[0].options[1].recommended = true;
    let (tx, _rx) = std::sync::mpsc::channel();
    let overlay = QuestionOverlay::new(req, tx);
    assert_eq!(overlay.cursor, 1, "recommended option is highlighted");
    assert!(!overlay.on_custom());

    let (tx, _rx) = std::sync::mpsc::channel();
    let overlay = QuestionOverlay::new(request(), tx);
    assert_eq!(
        overlay.cursor, 0,
        "no recommendation on Q2 means first option"
    );
}

/// Arrows navigate out of a half-typed custom answer instead of being
/// swallowed by the text field, and the draft survives the detour.
#[test]
fn arrows_navigate_out_of_typing_and_keep_the_draft() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let mut app = App::new("s", false);
    overlay.show();

    press(&mut overlay, &mut app, KeyCode::Down);
    press(&mut overlay, &mut app, KeyCode::Down);
    assert!(
        overlay.on_custom(),
        "two downs from the first option reach custom"
    );
    press(&mut overlay, &mut app, KeyCode::Enter);
    assert_eq!(overlay.typing.as_deref(), Some(""));
    press(&mut overlay, &mut app, KeyCode::Char('a'));
    press(&mut overlay, &mut app, KeyCode::Char('b'));

    press(&mut overlay, &mut app, KeyCode::Up);
    assert_eq!(overlay.typing, None, "arrow leaves typing mode");
    assert_eq!(overlay.cursor, 1, "arrow still navigates the options");

    press(&mut overlay, &mut app, KeyCode::Down);
    assert!(overlay.on_custom());
    press(&mut overlay, &mut app, KeyCode::Enter);
    assert_eq!(
        overlay.typing.as_deref(),
        Some("ab"),
        "re-entering the free-text row restores the draft"
    );
}

#[test]
fn several_answers_can_be_toggled_and_are_sent_in_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let mut app = App::new("s", false);
    overlay.show();
    press(&mut overlay, &mut app, KeyCode::Char('1'));
    // Multi-select question: space toggles, enter advances.
    press(&mut overlay, &mut app, KeyCode::Char(' '));
    press(&mut overlay, &mut app, KeyCode::Down);
    press(&mut overlay, &mut app, KeyCode::Char(' '));
    let action = press(&mut overlay, &mut app, KeyCode::Enter);
    assert!(
        matches!(action, OverlayAction::Close),
        "the last one submits"
    );
    assert_eq!(
        rx.recv().unwrap(),
        vec!["Broad".to_string(), "Report, Table".to_string()]
    );
}

#[test]
fn typing_writes_an_answer_the_options_did_not_contain() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let mut app = App::new("s", false);
    overlay.show();
    // A printable key starts a custom answer; digits in it stay digits.
    for ch in "hybrid".chars() {
        press(&mut overlay, &mut app, KeyCode::Char(ch));
    }
    press(&mut overlay, &mut app, KeyCode::Enter);
    assert_eq!(overlay.at, 1, "the custom answer advances too");
    press(&mut overlay, &mut app, KeyCode::Char('2'));
    press(&mut overlay, &mut app, KeyCode::Enter);
    assert_eq!(
        rx.recv().unwrap(),
        vec!["hybrid".to_string(), "Table".to_string()]
    );
}

#[test]
fn escape_dismisses_the_whole_card_and_unanswered_counts_as_skipped() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let mut app = App::new("s", false);
    overlay.show();
    // Help must say what Escape does: dismiss the whole card, with every
    // unanswered question counting as skipped — not skip one question.
    assert!(
        overlay
            .help_text()
            .contains(&("esc", "Dismiss card (unanswered = skipped)")),
        "{:?}",
        overlay.help_text()
    );
    // One Escape ends the whole card; what was not chosen is `skipped`.
    assert!(matches!(
        press(&mut overlay, &mut app, KeyCode::Esc),
        OverlayAction::Close
    ));
    assert_eq!(rx.recv().unwrap(), vec![String::new(), String::new()]);
}

/// Renders the card the way the screen will, so the layout is checked at
/// the widths people actually use rather than assumed.
fn screen(overlay: &mut QuestionOverlay, app: &App, width: u16, height: u16) -> String {
    let backend = ratatui::backend::TestBackend::new(width, height);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            overlay.render(frame, area, app);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect::<String>()
                .trim_end()
                .to_string()
                + "\n"
        })
        .collect()
}

#[test]
fn the_card_names_the_question_the_choices_and_the_way_to_write_their_own() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let app = App::new("s", false);
    overlay.show();

    let wide = screen(&mut overlay, &app, 100, 24);
    assert!(wide.contains("SCOPE · QUESTION 1 OF 2"), "{wide}");
    assert!(wide.contains("What topics?"), "{wide}");
    assert!(
        wide.contains("Broad overview") || wide.contains("Broad"),
        "{wide}"
    );
    assert!(wide.contains("recommended"), "{wide}");
    assert!(wide.contains("Their own answer"), "{wide}");
    assert!(
        wide.contains("esc dismiss card (unanswered = skipped)"),
        "{wide}"
    );

    let narrow = screen(&mut overlay, &app, 60, 20);
    assert!(narrow.contains("QUESTION 1 OF 2"), "{narrow}");
    assert!(narrow.contains("Their own answer"), "{narrow}");
}

#[test]
fn every_answer_row_is_reachable_with_the_arrows() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let mut app = App::new("s", false);
    overlay.show();
    for _ in 0..6 {
        press(&mut overlay, &mut app, KeyCode::Down);
    }
    assert!(overlay.on_custom(), "the last row is the custom answer");
    press(&mut overlay, &mut app, KeyCode::Up);
    assert!(!overlay.on_custom());
}

#[test]
fn the_card_fits_its_content_and_keeps_every_choice() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let app = App::new("s", false);
    overlay.show();

    let screen = screen(&mut overlay, &app, 100, 24);
    let rows: Vec<&str> = screen.lines().collect();
    let top = rows
        .iter()
        .position(|row| row.contains('╭'))
        .expect("the card has a top border");
    let bottom = rows
        .iter()
        .position(|row| row.contains('╰'))
        .expect("the card has a bottom border");
    // prompt (1) + `pick one` (1) + one breathing row (1) + two options +
    // the pencil row (1) = six content rows, plus two borders.
    assert_eq!(
        bottom - top + 1,
        8,
        "a two-option question must not get a fifteen-row box: {screen}"
    );
    let blanks = rows[top + 1..bottom]
        .iter()
        .filter(|row| row.trim().is_empty())
        .count();
    assert!(
        blanks <= 1,
        "at most one breathing row inside the card: {screen}"
    );
    assert!(screen.contains(" 1 "), "first option numbered: {screen}");
    assert!(screen.contains(" 2 "), "second option numbered: {screen}");
    assert!(screen.contains("✎"), "the free-text row stays: {screen}");
    assert!(screen.contains("recommended"), "{screen}");
    assert!(
        screen.contains("↑↓ move · 1–6 pick · i type your own"),
        "the keys stay under the card: {screen}"
    );
    assert!(
        screen.contains("esc dismiss card (unanswered = skipped)"),
        "{screen}"
    );
}

#[test]
fn the_selected_row_carries_one_pointer_and_no_radio_circle() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let mut app = App::new("s", false);
    overlay.show();

    let rendered = screen(&mut overlay, &app, 100, 24);
    let broad = rendered
        .lines()
        .find(|row| row.contains("Broad"))
        .expect("first option row renders");
    let one_brand = rendered
        .lines()
        .find(|row| row.contains("One brand"))
        .expect("second option row renders");
    // Cursor starts on the first row: exactly one `❯`, no circle beside it.
    assert_eq!(broad.matches('❯').count(), 1, "{rendered}");
    assert!(!broad.contains('○') && !broad.contains('●'), "{broad}");
    // Unselected rows align their number with a blank — no pointer, no circle.
    assert!(!one_brand.contains('❯'), "{rendered}");
    assert!(
        !one_brand.contains('○') && !one_brand.contains('●'),
        "{one_brand}"
    );
    assert!(
        !rendered.contains('○') && !rendered.contains('●'),
        "{rendered}"
    );
    assert!(rendered.contains("✎"), "{rendered}");

    // Moving the cursor moves the single pointer with it.
    press(&mut overlay, &mut app, KeyCode::Down);
    let rendered = screen(&mut overlay, &app, 100, 24);
    let broad = rendered
        .lines()
        .find(|row| row.contains("Broad"))
        .expect("first option row renders");
    let one_brand = rendered
        .lines()
        .find(|row| row.contains("One brand"))
        .expect("second option row renders");
    assert!(!broad.contains('❯'), "{rendered}");
    assert_eq!(one_brand.matches('❯').count(), 1, "{rendered}");
    assert!(
        !rendered.contains('○') && !rendered.contains('●'),
        "{rendered}"
    );
}

#[test]
fn the_card_reads_the_same_with_no_colour() {
    use ratatui::style::Color;

    let (tx, _rx) = std::sync::mpsc::channel();
    let overlay = QuestionOverlay::new(request(), tx);
    let plain = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    let lines = overlay.card_lines(&overlay.request.questions[0], 60, plain);
    let mut text = String::new();
    for line in &lines {
        for span in &line.spans {
            assert!(
                matches!(span.style.fg, None | Some(Color::Reset)),
                "NO_COLOR spent a foreground: {span:?}"
            );
            assert!(
                matches!(span.style.bg, None | Some(Color::Reset)),
                "NO_COLOR spent a background: {span:?}"
            );
            text.push_str(span.content.as_ref());
        }
        text.push('\n');
    }
    // The glyphs and words, not the ink, name the state.
    assert!(text.contains('❯'), "{text}");
    assert!(text.contains("1"), "{text}");
    assert!(text.contains("2"), "{text}");
    assert!(text.contains("✎  Their own answer"), "{text}");
    assert!(text.contains("recommended"), "{text}");
    assert!(text.contains("pick one"), "{text}");
}

fn plain(line: &Line<'static>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref().to_string())
        .collect()
}

/// Character column at which `needle` starts in a rendered line.
fn col_of(line: &Line<'static>, needle: &str) -> usize {
    let text = plain(line);
    let at = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} in {text:?}"));
    text[..at].chars().count()
}

/// Short, long-and-recommended, and long-description options: the three
/// shapes that used to push each other's descriptions out of column.
fn aligned_request() -> QuestionRequest {
    QuestionRequest {
        questions: vec![Question {
            header: "Plan topic".into(),
            question: "Which topics should the plan cover in depth?".into(),
            options: vec![
                QuestionOption {
                    label: "Short".into(),
                    description: "alpha desc".into(),
                    recommended: false,
                },
                QuestionOption {
                    label: "A much longer label".into(),
                    description: "beta desc".into(),
                    recommended: true,
                },
                QuestionOption {
                    label: "Mid".into(),
                    description: "gamma desc words that keep going and going so \
                                      the description wraps onto a second line here"
                        .into(),
                    recommended: false,
                },
            ],
            multi_select: false,
        }],
    }
}

#[test]
fn description_columns_numbers_and_free_text_align_across_rows() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(aligned_request(), tx);
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
    // Room 72 with a 32-wide label column leaves a 32-wide description
    // column, so the third description genuinely wraps.
    let lines = overlay.card_lines(&overlay.request.questions[0], 72, t);
    let row_for = |needle: &str| {
        lines
            .iter()
            .find(|line| plain(line).contains(needle))
            .expect(needle)
    };

    // Labels share one column, numbers are right-aligned to one column.
    let label_col = col_of(row_for("Short"), "Short");
    assert_eq!(
        col_of(row_for("A much longer label"), "A much longer label"),
        label_col
    );
    assert_eq!(col_of(row_for("Mid"), "Mid"), label_col);
    let number_col = col_of(row_for("Short"), "1");
    assert_eq!(col_of(row_for("A much longer label"), "2"), number_col);
    assert_eq!(col_of(row_for("Mid"), "3"), number_col);

    // Every description starts at the same x — the recommended tag is
    // inside the label column, so it cannot push its row's description.
    let desc_col = col_of(row_for("Short"), "alpha desc");
    assert!(desc_col > label_col, "description sits right of labels");
    assert_eq!(
        col_of(row_for("A much longer label"), "beta desc"),
        desc_col
    );
    assert_eq!(col_of(row_for("Mid"), "gamma desc"), desc_col);

    // A wrapped description hangs under the description column.
    let continuation = lines
        .iter()
        .find(|line| plain(line).contains("and going so"))
        .expect("the long description wraps onto a continuation row");
    assert_eq!(
        col_of(continuation, "and going so"),
        desc_col,
        "continuation: {:?}",
        plain(continuation)
    );

    // The pencil row starts in the label column.
    assert_eq!(col_of(row_for("✎"), "✎"), label_col);

    // Exactly one pointer, no radio circles, whatever is highlighted —
    // and NO_COLOR geometry is byte-identical, only ink differs.
    let joined = |rows: &[Line<'static>]| rows.iter().map(plain).collect::<Vec<_>>().join("\n");
    let all = joined(&lines);
    assert_eq!(all.matches('❯').count(), 1, "{all}");
    assert!(!all.contains('○') && !all.contains('●'), "{all}");
    overlay.cursor = overlay.request.questions[0].options.len();
    let on_custom = overlay.card_lines(&overlay.request.questions[0], 72, t);
    let all_custom = joined(&on_custom);
    assert_eq!(all_custom.matches('❯').count(), 1, "{all_custom}");
    assert!(
        all_custom
            .lines()
            .find(|row| row.contains('✎'))
            .expect("free-text row renders")
            .contains('❯'),
        "{all_custom}"
    );
    let plain_tokens = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::NoColor);
    let no_colour = overlay.card_lines(&overlay.request.questions[0], 72, plain_tokens);
    assert_eq!(joined(&no_colour), all_custom, "geometry ignores palette");
}

#[test]
fn selected_description_is_white_while_its_label_is_blue() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(aligned_request(), tx);
    overlay.cursor = 2; // the long, wrapping description
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
    assert_ne!(t.accent, t.muted);
    assert_ne!(t.accent, t.text);
    let lines = overlay.card_lines(&overlay.request.questions[0], 72, t);

    // Selected row: pointer, number and label accent/bold (blue); every
    // piece of its (wrapped) description white on the card's black
    // ground — the whole choice reads at full strength.
    let selected = lines
        .iter()
        .find(|line| plain(line).contains("Mid"))
        .expect("selected row renders");
    let label = selected
        .spans
        .iter()
        .find(|span| span.content.as_ref() == "Mid")
        .expect("label span");
    assert_eq!(label.style.fg, Some(t.accent));
    assert!(label.style.add_modifier.contains(Modifier::BOLD));
    let pointer = selected
        .spans
        .iter()
        .find(|span| span.content.as_ref().to_string().contains('❯'))
        .expect("pointer span");
    assert_eq!(pointer.style.fg, Some(t.accent));
    let desc = selected
        .spans
        .iter()
        .find(|span| span.content.as_ref().to_string().contains("gamma"))
        .expect("description span");
    assert_eq!(desc.style.fg, Some(t.text));

    let mut saw_wrapped = false;
    for line in &lines {
        for span in &line.spans {
            let text = span.content.as_ref().to_string();
            if ["gamma", "going", "wraps", "second"]
                .iter()
                .any(|word| text.contains(word))
            {
                assert_eq!(
                    span.style.fg,
                    Some(t.text),
                    "description span {text:?} must be white when selected"
                );
                saw_wrapped |= text.contains("going") || text.contains("wraps");
            }
        }
    }
    assert!(saw_wrapped, "this room must wrap the selected description");

    // Unselected rows: muted number, normal (text, not bold) label.
    let other = lines
        .iter()
        .find(|line| plain(line).contains("Short"))
        .expect("unselected row renders");
    let other_label = other
        .spans
        .iter()
        .find(|span| span.content.as_ref() == "Short")
        .expect("label span");
    assert_eq!(other_label.style.fg, Some(t.text));
    assert!(!other_label.style.add_modifier.contains(Modifier::BOLD));
    let other_number = other
        .spans
        .iter()
        .find(|span| span.content.as_ref().to_string().contains('1'))
        .expect("number span");
    assert_eq!(other_number.style.fg, Some(t.muted));
}

#[test]
fn multi_select_hint_says_pick_one_or_more() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
    overlay.at = 1;
    let multi = overlay.card_lines(&overlay.request.questions[1], 60, t);
    let hint = multi
        .iter()
        .map(plain)
        .find(|line| line.contains("pick"))
        .expect("multi-select hint renders");
    assert_eq!(hint.trim(), "pick one or more · space toggles");

    overlay.at = 0;
    let single = overlay.card_lines(&overlay.request.questions[0], 60, t);
    let hint = single
        .iter()
        .map(plain)
        .find(|line| line.contains("pick"))
        .expect("single-select hint renders");
    assert_eq!(hint.trim(), "pick one");
}

#[test]
fn wrapped_label_and_description_chunks_zip_by_row_index() {
    // Room 64 caps the label column at 44 and leaves exactly a
    // 12-wide description column, so both texts wrap: label chunk 1
    // must share its line with description chunk 1, not precede it.
    let request = QuestionRequest {
        questions: vec![Question {
            header: "Wrap".into(),
            question: "Both wrap?".into(),
            options: vec![
                QuestionOption {
                    label: "alpha label words fill the narrow column up completely today".into(),
                    description: "red desc starts going onward forever more".into(),
                    recommended: false,
                },
                QuestionOption {
                    label: "Short".into(),
                    description: "tiny".into(),
                    recommended: false,
                },
            ],
            multi_select: false,
        }],
    };
    let (tx, _rx) = std::sync::mpsc::channel();
    let overlay = QuestionOverlay::new(request, tx);
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
    let lines = overlay.card_lines(&overlay.request.questions[0], 64, t);

    let first = lines
        .iter()
        .find(|line| plain(line).contains("alpha label"))
        .expect("first label chunk renders");
    assert!(
        plain(first).contains("red desc"),
        "chunk 0 with chunk 0: {:?}",
        plain(first)
    );
    let second = lines
        .iter()
        .find(|line| plain(line).contains("completely today"))
        .expect("second label chunk renders");
    assert!(
        plain(second).contains("starts going"),
        "label chunk 1 must zip with description chunk 1: {:?}",
        plain(second)
    );
    // Description chunks past the end of the label still hang under
    // the description column, with the label area blank.
    let tail = lines
        .iter()
        .find(|line| plain(line).contains("forever more"))
        .expect("last description chunk renders");
    assert_eq!(
        col_of(tail, "forever more"),
        col_of(first, "red desc"),
        "tail: {:?}",
        plain(tail)
    );
}

#[test]
fn tiny_room_stacks_descriptions_under_the_label_column() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let overlay = QuestionOverlay::new(aligned_request(), tx);
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
    // Room 19 leaves a 1-wide column beside the label: below the
    // minimum, so the description stacks under the label column.
    let lines = overlay.card_lines(&overlay.request.questions[0], 19, t);
    let first_label = lines
        .iter()
        .find(|line| plain(line).contains("Short"))
        .expect("label renders");
    assert!(
        !plain(first_label).contains("alpha"),
        "nothing squeezes beside the label: {:?}",
        plain(first_label)
    );
    let stacked = lines
        .iter()
        .find(|line| plain(line).contains("alpha desc"))
        .expect("stacked description renders");
    assert_eq!(
        col_of(stacked, "alpha desc"),
        col_of(first_label, "Short"),
        "stacked under the label column: {:?}",
        plain(stacked)
    );
}

#[test]
fn multi_select_picked_mark_lives_inside_the_label_column() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    overlay.at = 1;
    overlay.answers[1] = vec!["Report".to_string()];
    overlay.cursor = 1; // cursor moved on; the pick must stay visible
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
    let lines = overlay.card_lines(&overlay.request.questions[1], 60, t);
    let report = lines
        .iter()
        .find(|line| plain(line).contains("Report"))
        .expect("picked row renders");
    let table = lines
        .iter()
        .find(|line| plain(line).contains("Table"))
        .expect("unpicked row renders");
    assert!(plain(report).contains('✓'), "{:?}", plain(report));
    assert!(!plain(table).contains('✓'), "{:?}", plain(table));
    // Fixed-width slot: same padded field width, same label column.
    assert_eq!(
        plain(report).chars().count(),
        plain(table).chars().count(),
        "toggling a pick must not move any column"
    );
    assert_eq!(
        col_of(report, "Report"),
        col_of(table, "Table"),
        "labels stay aligned"
    );
    let slot_after_table: String = plain(table)
        .chars()
        .skip(col_of(table, "Table") + "Table".len())
        .take(2)
        .collect();
    assert_eq!(slot_after_table, "  ", "unpicked slot is two blanks");
    let mark = report
        .spans
        .iter()
        .find(|span| span.content.as_ref().to_string().contains('✓'))
        .expect("picked mark span");
    assert_eq!(mark.style.fg, Some(t.success));
}

#[test]
fn a_recommended_word_inside_a_label_is_not_a_tag() {
    let mut req = aligned_request();
    req.questions[0].options[0].label = "Recommended route".into();
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(req, tx);
    // The cursor opens on the recommended row (the long label); pin it
    // here so this row is the selected one under test.
    overlay.cursor = 0;
    let t = crate::tui::theme::Tokens::for_palette(crate::tui::theme::Palette::GithubDarkDimmed);
    let lines = overlay.card_lines(&overlay.request.questions[0], 72, t);

    let row = lines
        .iter()
        .find(|line| plain(line).contains("Recommended route"))
        .expect("row with recommended in its label renders");
    let label = row
        .spans
        .iter()
        .find(|span| span.content.as_ref() == "Recommended route")
        .expect("one structural label span");
    assert_eq!(label.style.fg, Some(t.accent), "selected label, not a tag");
    assert!(
        !row.spans
            .iter()
            .any(|span| span.style.fg == Some(t.success)),
        "no success-coloured span from a substring match: {:?}",
        row.spans
    );

    // The genuine tag is its own structural span in the success token.
    let tagged = lines
        .iter()
        .find(|line| plain(line).contains("A much longer label"))
        .expect("tagged row renders");
    assert!(
        tagged.spans.iter().any(|span| {
            span.content.as_ref() == "  recommended" && span.style.fg == Some(t.success)
        }),
        "{:?}",
        tagged.spans
    );
}

#[test]
fn box_chrome_insets_content_on_the_terminal_ground_with_the_border_token() {
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(request(), tx);
    let app = App::new("s", false);
    overlay.show();
    let backend = ratatui::backend::TestBackend::new(100, 24);
    let mut terminal = ratatui::Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            overlay.render(frame, area, &app);
        })
        .unwrap();
    let buffer = terminal.backend().buffer();
    let t = crate::tui::theme::tokens();

    let top = (0..24u16)
        .find(|&y| (0..100u16).any(|x| buffer[(x, y)].symbol() == "╭"))
        .expect("card has a top border");
    assert_eq!(buffer[(0, top)].fg, t.border, "border token on the rule");
    assert_eq!(
        buffer[(0, top)].bg,
        t.canvas,
        "the card ground is the palette canvas, not a raised surface"
    );
    assert_eq!(buffer[(1, top)].symbol(), " ", "title keeps its lead space");
    let title_x = (0..100u16)
        .find(|&x| buffer[(x, top)].symbol() == "S")
        .expect("title renders on the border row");
    assert_eq!(buffer[(title_x, top)].fg, t.accent, "title stays accent");

    // One breathing column inside the border (approval-card inset):
    // column 1 is blank ground, content starts at column 2.
    let content_y = top + 1;
    assert_eq!(buffer[(1, content_y)].symbol(), " ");
    assert_eq!(buffer[(1, content_y)].bg, t.canvas);
    assert_eq!(
        buffer[(2, content_y)].symbol(),
        "W",
        "question starts inset"
    );
}

#[test]
fn footer_is_left_aligned_and_ellipsized_and_long_titles_ellipsize() {
    let mut req = aligned_request();
    req.questions[0].header = "A very long plan topic header for this card".into();
    let (tx, _rx) = std::sync::mpsc::channel();
    let mut overlay = QuestionOverlay::new(req, tx);
    let app = App::new("s", false);
    overlay.show();

    let narrow = screen(&mut overlay, &app, 60, 20);
    let top = narrow
        .lines()
        .find(|row| row.contains('╭'))
        .expect("card top renders");
    assert!(top.contains('…'), "long title ellipsizes: {top}");
    assert!(top.trim_end().ends_with('╮'), "{top}");
    assert!(top.chars().count() <= 60, "{top}");

    let footer = narrow.lines().last().expect("footer row renders");
    assert_eq!(
        footer.chars().nth(2),
        Some('↑'),
        "footer starts at the content inset, not centered: {footer:?}"
    );
    assert!(footer.contains('…'), "footer tail ellipsizes: {footer}");
    assert!(footer.chars().count() <= 60, "{footer}");
}
