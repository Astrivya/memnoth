use super::*;

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// What the field collects is the key, and what it shows is not.
#[test]
fn the_key_is_collected_and_shown_as_bullets() {
    let mut form = KeyForm::new("anthropic", "Anthropic (Claude)");
    assert!(form.is_empty());

    for ch in "sk-ant-123".chars() {
        assert_eq!(form.handle_key(key(KeyCode::Char(ch))), KeyInput::Edit);
    }
    assert_eq!(form.text(), "sk-ant-123");
    assert_eq!(form.len(), 10);
    assert_eq!(form.masked(), "•".repeat(10));
    assert!(!form.masked().contains("sk"), "the key never renders");

    assert_eq!(form.handle_key(key(KeyCode::Backspace)), KeyInput::Edit);
    assert_eq!(form.text(), "sk-ant-12");
}

/// A paste arrives whole, with the newline a clipboard adds stripped: a key
/// with a newline in it is a 401 that looks like a bad key.
#[test]
fn a_pasted_key_loses_only_its_whitespace() {
    let mut form = KeyForm::new("openai", "OpenAI");
    form.paste(" sk-proj-123\n");
    assert_eq!(form.text(), "sk-proj-123");
}

/// Esc is a decision, not an edit: the caller closes the field and keeps
/// nothing.
#[test]
fn escape_cancels_and_keeps_nothing() {
    let mut form = KeyForm::new("google", "Google");
    form.push('x');
    assert_eq!(form.handle_key(key(KeyCode::Esc)), KeyInput::Cancelled);
}

/// Enter on an empty field is refused before the credential store is
/// touched, so a stray return cannot wipe a working key.
#[test]
fn enter_on_an_empty_field_stores_nothing() {
    let mut form = KeyForm::new("xai", "xAI");
    form.paste("   ");
    assert_eq!(form.handle_key(key(KeyCode::Enter)), KeyInput::Empty);
}

#[test]
fn the_prompt_title_names_the_provider_it_was_built_for() {
    let form = KeyForm::new("openrouter", "OpenRouter");
    let backend = ratatui::backend::TestBackend::new(50, 5);
    let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| form.render(frame, frame.area()))
        .expect("key form renders");
    let buffer = terminal.backend().buffer();
    let mut title = String::new();
    for x in 0..buffer.area.width {
        title.push_str(buffer[(x, 0)].symbol());
    }
    assert!(title.contains("key for OpenRouter"), "{title}");
    assert!(!title.contains("Anthropic"), "{title}");
}

#[test]
fn the_caret_sits_after_the_masked_text_and_stays_on_the_row() {
    let mut form = KeyForm::new("anthropic", "Anthropic");
    form.paste("abc");
    let caret = form.caret(Rect::new(4, 7, 40, 1), 5);
    assert_eq!(caret, Position::new(4 + 5 + 3, 7));

    let mut long = KeyForm::new("anthropic", "Anthropic");
    long.paste(&"k".repeat(400));
    let caret = long.caret(Rect::new(0, 0, 40, 1), 0);
    assert_eq!(caret.x, 39, "clamped to the last column");
}
