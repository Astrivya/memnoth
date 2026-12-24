use super::*;

/// Opened without `on_open`: a test must never read the credential store, and
/// `ctx` stays `None`, which is what a submit then reports.
fn key_form() -> KeyCreateOverlay {
    let mut overlay = KeyCreateOverlay::new();
    overlay.show();
    overlay
}

fn invite_form() -> InviteOverlay {
    let mut overlay = InviteOverlay::new();
    overlay.show();
    overlay
}

#[test]
fn what_the_command_line_said_is_already_in_the_fields() {
    let overlay = KeyCreateOverlay::seeded(
        Some("  laptop ".to_string()),
        Some("read".to_string()),
        None,
        Some(30),
        false,
    );
    assert_eq!(overlay.form.value(0), "laptop", "trimmed, not re-asked");
    assert_eq!(overlay.form.value(1), "read");
    assert_eq!(overlay.form.value(3), "30");
    assert_eq!(
        overlay.form.value(2),
        "",
        "a flag that was not given leaves its field empty"
    );
}

#[test]
fn tab_and_shift_tab_walk_the_fields_and_stop_on_the_edges() {
    let mut app = App::new("s", false);
    let mut overlay = key_form();

    for _ in 0..overlay.form.labels.len() {
        overlay.handle_key(KeyEvent::from(KeyCode::Tab), &mut app);
    }
    assert_eq!(overlay.form.focus, 0, "tab wraps back to the first field");

    overlay.handle_key(KeyEvent::from(KeyCode::BackTab), &mut app);
    assert_eq!(
        overlay.form.focus,
        overlay.form.labels.len() - 1,
        "shift-tab wraps the other way"
    );
}

#[test]
fn an_invite_without_an_at_sign_is_refused_before_any_request() {
    let mut app = App::new("s", false);
    let mut overlay = InviteOverlay::seeded(Some("bob".to_string()), None);
    overlay.show();

    overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);

    assert_eq!(overlay.stage, Stage::Form, "the form stays open");
    assert!(
        overlay.note.as_deref().unwrap_or("").contains('@'),
        "the refusal names what is missing: {:?}",
        overlay.note
    );
    assert!(
        overlay.pending.is_none(),
        "nothing was sent: no address reached the network"
    );
    assert!(!overlay.has_secret());
}

#[test]
fn an_expiry_that_is_not_a_whole_number_of_days_is_refused() {
    let mut app = App::new("s", false);
    let mut overlay = key_form();
    overlay.form.set(3, "soon");

    overlay.handle_key(KeyEvent::from(KeyCode::Enter), &mut app);

    assert_eq!(overlay.stage, Stage::Form);
    assert!(
        overlay
            .note
            .as_deref()
            .unwrap_or("")
            .contains("whole number"),
        "{:?}",
        overlay.note
    );
    assert!(overlay.pending.is_none(), "no request was made");
}

#[test]
fn only_what_was_typed_is_sent_so_the_server_keeps_its_defaults() {
    let overlay = KeyCreateOverlay::seeded(Some("laptop".to_string()), None, None, None, false);
    let request = overlay.request().expect("an empty optional set is valid");

    assert_eq!(request.name.as_deref(), Some("laptop"));
    assert_eq!(request.scope, None, "no scope was invented");
    assert_eq!(request.project_id, None);
    assert_eq!(request.expires_in_days, None, "no deadline was invented");
    assert!(!request.never_expires, "never must be chosen explicitly");
}

#[test]
fn typing_never_is_the_explicit_no_deadline_choice() {
    let mut overlay = KeyCreateOverlay::seeded(Some("laptop".to_string()), None, None, None, false);
    overlay.form.set(3, "never");
    let request = overlay.request().expect("never is explicit");
    assert_eq!(request.expires_in_days, None);
    assert!(request.never_expires);

    let seeded = KeyCreateOverlay::seeded(None, None, None, None, true);
    assert_eq!(seeded.form.value(3), "never");
    assert!(seeded.request().expect("seeded never").never_expires);
}

#[test]
fn an_unknown_scope_is_refused_rather_than_minted_as_written() {
    let overlay = KeyCreateOverlay::seeded(None, Some("superuser".to_string()), None, None, false);
    let error = overlay
        .request()
        .expect_err("the scope is not one the server has");
    assert!(error.contains("read, write or admin"), "{error}");
}

/// The one that matters: a finished result is held by the overlay, and closing
/// the overlay is what forgets it. Nothing here writes the secret anywhere the
/// session persists.
#[test]
fn a_shown_secret_lives_in_the_overlay_and_dies_with_it() {
    let mut overlay = key_form();
    overlay.stage = Stage::Done;
    overlay.done = Some(KeyDone {
        id: "key_01".to_string(),
        name: "laptop".to_string(),
        prefix: "mn_live_1a2b".to_string(),
        scope: "write".to_string(),
        project_id: None,
        expires_at: None,
        token: "mn_live_1a2b_the_secret".to_string(),
    });

    assert!(overlay.has_secret(), "the secret is on screen");
    let rendered: String = overlay
        .secret_lines()
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert!(rendered.contains("the_secret"), "{rendered}");
    assert!(
        !overlay.done_lines().iter().any(|line| line
            .spans
            .iter()
            .any(|span| span.content.contains("the_secret"))),
        "the secret belongs in its own box, not among the details"
    );

    overlay.hide();
    assert!(
        !overlay.has_secret(),
        "closing the screen forgets the secret"
    );
    assert!(overlay.secret_lines().is_empty());
}

#[test]
fn an_invite_result_says_when_the_mail_was_not_sent_and_still_shows_the_code() {
    let mut overlay = invite_form();
    overlay.done = Some(InviteDone {
        email: "bob@example.com".to_string(),
        role: "member".to_string(),
        expires_at: "2026-11-20T00:00:00Z".to_string(),
        link: None,
        code: "ABCD-1234".to_string(),
        email_sent: false,
        email_error: Some("no public URL is configured".to_string()),
    });

    let details: String = overlay
        .done_lines()
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(details.contains("NOT sent"), "{details}");
    assert!(details.contains("no public URL"), "{details}");

    let secret: String = overlay
        .secret_lines()
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(secret.contains("ABCD-1234"), "{secret}");
    assert!(
        secret.contains("no link"),
        "a missing link is stated, not left blank: {secret}"
    );
}

#[test]
fn state_roles_use_tokens_and_fall_back_to_reset() {
    use crate::tui::theme::{Palette, Tokens};
    use ratatui::style::Color;

    let colored = Tokens::for_palette(Palette::Dark);
    let plain = Tokens::for_palette(Palette::NoColor);

    assert_eq!(field_label_style(true, colored).fg, Some(colored.accent));
    assert_eq!(field_label_style(false, colored).fg, Some(colored.muted));
    assert_eq!(field_label_style(true, plain).fg, Some(Color::Reset));

    assert_eq!(note_style(colored).fg, Some(colored.error));
    assert_eq!(note_style(plain).fg, Some(Color::Reset));

    assert_eq!(delivery_style(true, colored).fg, Some(colored.success));
    assert_eq!(delivery_style(false, colored).fg, Some(colored.warning));
    assert_eq!(delivery_style(false, plain).fg, Some(Color::Reset));
}

#[test]
fn local_only_and_no_secret_claims_stay_literal_in_both_states() {
    assert_eq!(
        key_explanation(false),
        "Only what you type is sent; an empty field means the server's default."
    );
    assert_eq!(
        key_explanation(true),
        "The response that carries the secret is in this box, and nowhere else."
    );
    assert_eq!(
        invite_explanation(true),
        "The link and the code are in this box, and nowhere else."
    );

    for note in [key_form().outcome_note(), invite_form().outcome_note()] {
        assert!(note.contains("not written to the transcript"), "{note}");
        assert!(note.contains("Shown once"), "{note}");
        assert!(note.contains("esc"), "{note}");
    }
}
