use super::*;
use crate::context::Config;

#[test]
fn exit_and_quit_share_the_saved_session_resume_hint() {
    for alias in ["/exit", "/quit"] {
        assert!(matches!(parse_line(alias), Parsed::Quit));
    }
    assert_eq!(resume_command("chat-3"), "memnoth --resume chat-3");
    assert_eq!(resume_command("-draft"), "memnoth '--resume=-draft'");
    #[cfg(windows)]
    assert_eq!(
        resume_command("Dev's-$work"),
        "memnoth '--resume=Dev''s-$work'"
    );
    #[cfg(not(windows))]
    assert_eq!(
        resume_command("Dev's-$work"),
        "memnoth '--resume=Dev'\\''s-$work'"
    );
}

/// The same decision drives launch and `/cd`: a graph that is absent,
/// behind, or describes another root must be rebuilt before its answers
/// are trusted. A fresh graph must not be reindexed on every retarget.
#[test]
fn a_retarget_decides_to_reindex_on_missing_stale_or_wrong_root_only() {
    let fresh = GraphStatus {
        indexed: true,
        stale: 0,
        built: true,
        files: 10,
        symbols: 20,
        truncated: false,
        wrong_root: false,
        attention: None,
    };
    assert!(!should_index_for(&fresh));
    assert!(should_index_for(&GraphStatus {
        stale: 2,
        attention: Some(Attention {
            label: "graph 2 stale".to_string(),
            fix: "/kg index".to_string(),
        }),
        ..fresh.clone()
    }));
    assert!(should_index_for(&GraphStatus {
        wrong_root: true,
        ..fresh.clone()
    }));
    assert!(should_index_for(&GraphStatus {
        indexed: false,
        ..fresh.clone()
    }));
    // Indexed-but-never-built (an empty database file is not a graph):
    // must index once. Built-while-empty must not loop forever.
    assert!(should_index_for(&GraphStatus {
        built: false,
        files: 0,
        symbols: 0,
        ..fresh.clone()
    }));
    assert!(!should_index_for(&GraphStatus {
        files: 0,
        symbols: 0,
        ..fresh
    }));
}

/// A frame drawn through the loop's draw entry point moves the process
/// draw counter by exactly one, and nothing else.
#[test]
fn a_drawn_frame_moves_the_draw_counter() {
    use ratatui::backend::TestBackend;

    perf::reset();
    let mut app = App::new("s", false);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    draw_session_frame(&mut terminal, &mut app).expect("draw must not fail");
    draw_session_frame(&mut terminal, &mut app).expect("second draw must not fail");
    assert_eq!(
        perf::snapshot(),
        perf::PerfSnapshot {
            draws: 2,
            ..perf::PerfSnapshot::default()
        }
    );

    // The skipping gate shares this test on purpose: the counters are
    // process-wide, so a second drawing test would race this one's
    // reset. Deltas from here, never absolutes.
    let mut last_drawn = None;
    assert!(
        draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
            .expect("first gated draw must not fail")
    );
    let drawn_buffer = terminal.backend().buffer().clone();
    let before_skip = perf::snapshot();
    assert!(
        !draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
            .expect("unchanged frame must not fail")
    );
    let after_skip = perf::snapshot();
    assert_eq!(after_skip.draws, before_skip.draws);
    assert_eq!(
        after_skip.coalesced_skips,
        before_skip.coalesced_skips + 1,
        "a skipped unchanged frame records one coalesced skip"
    );
    assert_eq!(
        terminal.backend().buffer(),
        &drawn_buffer,
        "a skipped frame leaves the screen exactly as drawn"
    );

    // A composer change is in the signature: it redraws, and the new
    // text reaches the buffer.
    app.draft("hello".to_string());
    assert!(
        draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
            .expect("changed frame must not fail")
    );
    assert_ne!(terminal.backend().buffer(), &drawn_buffer);

    // So is a scroll-only change, which touches no text at all.
    app.scroll += 1;
    assert!(
        draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
            .expect("scrolled frame must not fail")
    );

    // And a forced draw redraws even an unchanged frame.
    let before_force = perf::snapshot();
    assert!(
        draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, true)
            .expect("forced draw must not fail")
    );
    assert_eq!(perf::snapshot().draws, before_force.draws + 1);

    // A resize changes the size in the signature, so it redraws too.
    terminal.backend_mut().resize(40, 10);
    assert!(
        draw_session_frame_if_changed(&mut terminal, &mut app, &mut last_drawn, false)
            .expect("resized frame must not fail")
    );
}

/// The signature moves on the visible state a frame reads — size, mode,
/// composer, scroll, and the newest entry — and only on state, so two
/// polls over the same app agree exactly.
#[test]
fn frame_signature_covers_the_drawn_state_triggers() {
    let app = App::new("s", false);
    let base = FrameSignature::new(&app, (80, 24));
    assert_eq!(base, FrameSignature::new(&app, (80, 24)));
    assert_ne!(base, FrameSignature::new(&app, (81, 24)), "terminal size");

    let mut app = App::new("s", false);
    app.mode = crate::mode::Mode::Plan;
    assert_ne!(base, FrameSignature::new(&app, (80, 24)), "mode");

    let mut app = App::new("s", false);
    app.draft("half typed".to_string());
    assert_ne!(
        base,
        FrameSignature::new(&app, (80, 24)),
        "input and cursor"
    );

    let mut app = App::new("s", false);
    app.scroll = 3;
    assert_ne!(base, FrameSignature::new(&app, (80, 24)), "scroll");

    let mut app = App::new("s", false);
    app.push(EntryRole::Info, "a line lands".to_string());
    assert_ne!(base, FrameSignature::new(&app, (80, 24)), "newest entry");
}

/// A palette switch must not be skipped just because the legacy three-way
/// `app.theme` is still `Default` for both palettes.
#[test]
fn frame_signature_tracks_the_active_palette() {
    let _guard = crate::tui::theme::palette_test_guard();
    let app = App::new("s", false);
    crate::tui::theme::init_palette(crate::tui::theme::Palette::Dark);
    let dark = FrameSignature::new(&app, (80, 24));
    crate::tui::theme::init_palette(crate::tui::theme::Palette::Cream);
    let cream = FrameSignature::new(&app, (80, 24));
    assert_eq!(dark.theme, cream.theme, "same legacy theme bucket");
    assert_ne!(dark, cream, "different active palette must redraw");
}

/// Frames that read the clock are never skipped: their pixels change
/// between polls with no state change at all.
#[test]
fn clock_dependent_frames_are_never_skipped() {
    let mut app = App::new("s", false);
    assert!(!frame_clock_dependent(&app), "a plain idle screen may skip");
    app.notify("copied", Duration::from_secs(2));
    assert!(frame_clock_dependent(&app), "a toast counts down");

    let mut app = App::new("s", false);
    app.busy = true;
    assert!(frame_clock_dependent(&app), "a running turn spins");

    let mut app = App::new("s", false);
    app.login_busy = true;
    assert!(frame_clock_dependent(&app), "the sign-in wait counts up");
}

/// The injected contract must not demand a repository check for a folder
/// creation or a note: only source-changing work has a check to run. The
/// BUILD directive itself stays intact for real code changes.
#[test]
fn the_injected_build_directive_scopes_the_check_to_code_changes() {
    let build = scoped_directive(crate::mode::Mode::Build, crate::mode::Autonomy::Ask);
    assert!(build.contains("change to source, tests or build files"));
    assert!(build.contains("directory-only, note-only or docs-only change"));
    assert!(build.contains("no repository check or command report"));
    assert!(
        !build.contains(
            "Before claiming success, run the repository's own check through run_command"
        )
    );

    // Other modes never carried the check demand, and must not gain one.
    for mode in [
        crate::mode::Mode::Ask,
        crate::mode::Mode::Plan,
        crate::mode::Mode::Review,
    ] {
        let text = scoped_directive(mode, crate::mode::Autonomy::Ask);
        assert!(!text.contains("run the repository's own check"), "{text}");
    }
    // The scoping lives in the shared directive itself now: the boundary
    // adds nothing, so headless and child turns see the same words.
    assert_eq!(
        build,
        crate::mode::directive(crate::mode::Mode::Build, crate::mode::Autonomy::Ask)
    );
}

/// The inline door takes the whole rest of the line as the path, so a
/// directory with spaces or unicode is one argument, and bare `/cd` asks
/// for a choice instead of jumping home.
#[test]
fn directory_verb_keeps_paths_with_spaces_and_bare_cd_as_a_picker() {
    let (pwd, args) = directory_verb("/cd").unwrap();
    assert!(!pwd);
    assert!(args.path.is_none());
    let (pwd, args) = directory_verb("/cd ../my repos/ünicode").unwrap();
    assert!(!pwd);
    assert_eq!(args.path.as_deref(), Some("../my repos/ünicode"));
    let (pwd, _) = directory_verb("/pwd").unwrap();
    assert!(pwd);
    assert!(directory_verb("/cdfoo").is_none());
    assert!(directory_verb("cd elsewhere").is_none());
}

/// The pending `/cd` decision keys: an explicit answer decides, ctrl-c
/// cancels (instead of being swallowed by the standing question), and a
/// stray character never moves the session.
#[test]
fn pending_cd_keys_decide_or_keep_the_question_standing() {
    let key = |code, modifiers| KeyEvent::new(code, modifiers);
    for code in [KeyCode::Char('y'), KeyCode::Char('Y')] {
        assert_eq!(
            pending_cd_action(&key(code, KeyModifiers::NONE)),
            PendingCdAction::Trust,
            "{code:?}"
        );
    }
    for code in [KeyCode::Char('r'), KeyCode::Char('R')] {
        assert_eq!(
            pending_cd_action(&key(code, KeyModifiers::NONE)),
            PendingCdAction::Restricted,
            "{code:?}"
        );
    }
    for code in [KeyCode::Esc, KeyCode::Char('n'), KeyCode::Char('N')] {
        assert_eq!(
            pending_cd_action(&key(code, KeyModifiers::NONE)),
            PendingCdAction::Cancel,
            "{code:?}"
        );
    }
    assert_eq!(
        pending_cd_action(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        PendingCdAction::Cancel
    );
    for code in [
        KeyCode::Char('x'),
        KeyCode::Char('q'),
        KeyCode::Tab,
        KeyCode::Down,
        KeyCode::Enter,
    ] {
        assert_eq!(
            pending_cd_action(&key(code, KeyModifiers::NONE)),
            PendingCdAction::Keep,
            "{code:?} must not decide a /cd trust question"
        );
    }
}

/// D4: Enter is not an answer to a write, shell or consent decision —
/// only an explicit `y` approves and `n`/Esc declines.
#[test]
fn enter_never_decides_an_approval_shell_or_consent_question() {
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    assert_eq!(decision_answer(&key(KeyCode::Char('y'))), Some(true));
    assert_eq!(decision_answer(&key(KeyCode::Char('Y'))), Some(true));
    assert_eq!(decision_answer(&key(KeyCode::Char('n'))), Some(false));
    assert_eq!(decision_answer(&key(KeyCode::Esc)), Some(false));
    assert_eq!(
        decision_answer(&key(KeyCode::Enter)),
        None,
        "enter leaves the question standing"
    );
    assert_eq!(decision_answer(&key(KeyCode::Char('x'))), None);
    // Ctrl-C declines a standing question; it is never a quit from
    // inside a decision.
    assert_eq!(
        decision_answer(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        Some(false)
    );
}

/// Ctrl-C peels one layer at a time: a draft is cleared before it can
/// quit, and an idle empty prompt takes two presses — the first arms,
/// the second quits. An instant quit on the first press from idle was
/// the reported "ctrl-c just closes it" defect.
#[test]
fn ctrl_c_peels_one_layer_before_it_can_quit() {
    let ctrl_c = || KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let root = std::path::Path::new(".");
    let mut app = App::new("s", false);
    app.draft("a half-typed thought".to_string());
    handle_key(&mut app, ctrl_c(), root);
    assert!(!app.quit, "first ctrl-c must not quit over a draft");
    assert!(app.input.is_empty(), "first ctrl-c clears the draft");

    handle_key(&mut app, ctrl_c(), root);
    assert!(!app.quit, "idle ctrl-c arms before it quits");
    assert!(app.ctrl_c_armed);
    handle_key(&mut app, ctrl_c(), root);
    assert!(app.quit, "the second idle ctrl-c quits");
}

/// Drive one key through the overlay-stack dispatch the run loop uses
/// and apply the returned action the way the loop does, without a
/// terminal. A key no overlay claimed (`None` from the stack) falls
/// through to `handle_key`, exactly as in the loop.
fn key_through_overlay_dispatch(app: &mut App, key: KeyEvent) {
    let mut stack = std::mem::take(&mut app.overlay_stack);
    let action = dispatch_key_to_overlay_stack(&mut stack, key, app);
    let draft = stack.take_prompt();
    app.overlay_stack = stack;
    if let Some(draft) = draft {
        app.draft(draft);
    }
    match action {
        None => handle_key(app, key, std::path::Path::new(".")),
        Some(crate::tui::overlays::OverlayAction::Close) => {
            let _ = app.overlay_stack.pop();
        }
        Some(crate::tui::overlays::OverlayAction::CloseAll) => {
            while app.overlay_stack.pop().is_some() {}
        }
        Some(crate::tui::overlays::OverlayAction::Push(kind)) => open_overlay(app, kind),
        Some(crate::tui::overlays::OverlayAction::Replace(kind)) => {
            let _ = app.overlay_stack.pop();
            open_overlay(app, kind);
        }
        Some(crate::tui::overlays::OverlayAction::None) => {}
    }
}

/// Ctrl-C peels layer by layer through the run loop's stack dispatch:
/// first the open modal, then the draft behind it, then the quit arm.
/// The overlay rung used to be unreachable — the stack consumed the
/// key and `handle_key` never ran while a modal was open, so Ctrl-C
/// did nothing at all in most of them.
#[test]
fn ctrl_c_peels_overlay_then_draft_then_quit_arm() {
    let ctrl_c = || KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let mut app = App::new("s", false);
    app.draft("a half-typed thought".to_string());
    open_overlay(&mut app, crate::tui::overlays::OverlayKind::Help);
    assert!(app.overlay_stack.has_overlay());
    app.ctrl_c_armed = true;

    key_through_overlay_dispatch(&mut app, ctrl_c());
    assert!(
        !app.overlay_stack.has_overlay(),
        "first ctrl-c closes the modal"
    );
    assert!(!app.quit, "closing a modal never quits");
    assert!(!app.ctrl_c_armed, "peeling a layer is not arming the quit");
    assert_eq!(
        app.input, "a half-typed thought",
        "the draft behind the modal survives"
    );

    key_through_overlay_dispatch(&mut app, ctrl_c());
    assert!(app.input.is_empty(), "second ctrl-c clears the draft");
    assert!(!app.quit);

    key_through_overlay_dispatch(&mut app, ctrl_c());
    assert!(!app.quit, "idle ctrl-c arms first");
    assert!(app.ctrl_c_armed);

    key_through_overlay_dispatch(&mut app, ctrl_c());
    assert!(app.quit, "the press after arming quits");
}

/// The question card is the one overlay Ctrl-C must not blind-pop: its
/// reply channel has to receive the answers. Ctrl-C therefore peels it
/// like Esc — first out of a half-typed custom answer, with the card
/// still standing, then dismissed with the unanswered question skipped
/// and sent on the reply channel rather than dropped with the card.
#[test]
fn ctrl_c_on_the_question_card_peels_typing_then_dismisses_as_skipped() {
    let (tx, rx) = std::sync::mpsc::channel();
    let request = crate::provider::QuestionRequest {
        questions: vec![crate::provider::Question {
            header: "Scope".to_string(),
            question: "What topics?".to_string(),
            options: vec![
                crate::provider::QuestionOption {
                    label: "Broad".to_string(),
                    description: "the whole market".to_string(),
                    recommended: true,
                },
                crate::provider::QuestionOption {
                    label: "One brand".to_string(),
                    description: "deepest".to_string(),
                    recommended: false,
                },
            ],
            multi_select: false,
        }],
    };
    let mut app = App::new("s", false);
    app.overlay_stack
        .push(Box::new(crate::tui::overlays::QuestionOverlay::new(
            request, tx,
        )));

    // A printable key starts a half-typed custom answer.
    key_through_overlay_dispatch(
        &mut app,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
    );

    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    key_through_overlay_dispatch(&mut app, ctrl_c);
    assert!(
        app.overlay_stack.has_overlay(),
        "first ctrl-c only leaves the half-typed answer"
    );
    assert!(!app.quit);
    assert_eq!(
        rx.try_recv().ok(),
        None,
        "nothing is sent while the card stands"
    );

    key_through_overlay_dispatch(&mut app, ctrl_c);
    assert!(
        !app.overlay_stack.has_overlay(),
        "second ctrl-c dismisses the card"
    );
    assert!(!app.quit);
    assert_eq!(
        rx.recv().unwrap(),
        vec![String::new()],
        "unanswered is skipped, sent on the reply channel"
    );
}

/// The quit arm survives only back-to-back Ctrl-C presses: a key
/// claimed by an early return above the ladder — the keymap table, the
/// mode cycle, the graph-fix chord — is still another key between the
/// two presses, so it disarms and the next Ctrl-C re-arms instead of
/// quitting.
#[test]
fn an_intervening_key_disarms_the_ctrl_c_quit_arm_before_the_ladder() {
    let ctrl_c = || KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let root = std::path::Path::new(".");
    for (name, intervening) in [
        (
            "keymap-claimed chord",
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
        ),
        (
            "mode cycle",
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::NONE),
        ),
        (
            "graph-fix chord",
            KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
        ),
    ] {
        let mut app = App::new("s", false);
        if name == "keymap-claimed chord" {
            app.surface_keymap.rebind(crate::tui::keymap::KeyBinding {
                key: "alt+d".into(),
                action: "surface: review".into(),
                description: "bound by /keymap".into(),
            });
        }
        handle_key(&mut app, ctrl_c(), root);
        assert!(app.ctrl_c_armed, "{name}: first ctrl-c arms");
        handle_key(&mut app, intervening, root);
        assert!(!app.ctrl_c_armed, "{name}: the intervening key disarms");
        handle_key(&mut app, ctrl_c(), root);
        assert!(
            !app.quit,
            "{name}: ctrl-c after another key re-arms, never quits"
        );
        assert!(app.ctrl_c_armed, "{name}: and the arm is set again");
    }
}

/// Ctrl-D must not end the session in one press while a turn is
/// running: the first press arms, the second quits. Idle it still
/// quits at once from an empty prompt, and a standing draft is never
/// thrown away by it.
#[test]
fn ctrl_d_while_busy_needs_a_second_press_to_quit() {
    let ctrl_d = || KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
    let root = std::path::Path::new(".");

    let mut busy = App::new("s", false);
    busy.busy = true;
    handle_key(&mut busy, ctrl_d(), root);
    assert!(
        !busy.quit,
        "first busy ctrl-d arms instead of quitting mid-turn"
    );
    assert!(busy.ctrl_c_armed);
    handle_key(&mut busy, ctrl_d(), root);
    assert!(busy.quit, "second busy ctrl-d quits");

    let mut idle = App::new("s", false);
    handle_key(&mut idle, ctrl_d(), root);
    assert!(idle.quit, "idle ctrl-d from an empty prompt quits at once");

    let mut drafting = App::new("s", false);
    drafting.busy = true;
    drafting.draft("keep this".to_string());
    handle_key(&mut drafting, ctrl_d(), root);
    assert!(!drafting.quit, "ctrl-d never throws away a draft");
    assert_eq!(drafting.input, "keep this");
}

/// The slash rung closes the list and keeps the line; the next press
/// clears the draft. A terminal reporting Ctrl+Shift+C as an uppercase
/// `C` follows the same ladder as lowercase.
#[test]
fn ctrl_c_closes_the_slash_list_before_the_draft_and_uppercase_matches() {
    let root = std::path::Path::new(".");
    let mut app = App::new("s", false);
    app.draft("/he".to_string());
    assert!(app.slash.is_open(), "the dropdown is open on the draft");

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        root,
    );
    assert!(!app.slash.is_open(), "ctrl-c closes the list");
    assert_eq!(app.input, "/he", "closing the list keeps the line");
    assert!(!app.quit);

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('C'), KeyModifiers::CONTROL),
        root,
    );
    assert!(
        app.input.is_empty(),
        "uppercase ctrl-c clears the draft next"
    );
    assert!(!app.quit);

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('C'), KeyModifiers::CONTROL),
        root,
    );
    assert!(
        app.ctrl_c_armed && !app.quit,
        "uppercase ctrl-c arms like lowercase"
    );
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        root,
    );
    assert!(app.quit, "the paired press quits in either case");
}

#[test]
fn identity_caption_only_names_chosen_sessions_and_hides_placeholder_org_names() {
    let default_org = crate::auth::Identity {
        email: "dev@example.com".to_string(),
        org_name: "Default".to_string(),
        role: "owner".to_string(),
    };
    let team = crate::auth::Identity {
        email: "dev@example.com".to_string(),
        org_name: "Astrivya".to_string(),
        role: "owner".to_string(),
    };
    let personal = crate::auth::Identity {
        email: "dev@example.com".to_string(),
        org_name: "personal".to_string(),
        role: "owner".to_string(),
    };

    // Auto-generated conversations and the default stay quiet.
    for name in [crate::session::DEFAULT_SESSION, "chat-35", "chat"] {
        assert_eq!(identity_line(Some(&default_org), name), "", "{name}");
        assert_eq!(identity_line(None, name), "", "{name}");
    }

    // Chosen names keep their identity, with clear account wording.
    assert_eq!(
        identity_line(Some(&default_org), "payments"),
        "session \"payments\" · signed in"
    );
    assert_eq!(
        identity_line(Some(&team), "payments"),
        "session \"payments\" · signed in · Astrivya"
    );
    assert_eq!(
        identity_line(Some(&personal), "payments"),
        "session \"payments\" · personal account"
    );
    assert_eq!(
        identity_line(None, "payments"),
        "session \"payments\" · local workspace"
    );
}

/// D3: a chord bound through the keymap table switches surfaces — the
/// persisted binding is consulted before any hardcoded arm.
#[test]
fn a_rebound_key_switches_the_surface_via_the_keymap_table() {
    let mut app = App::new("s", false);
    app.surface_keymap.rebind(crate::tui::keymap::KeyBinding {
        key: "alt+d".into(),
        action: "surface: review".into(),
        description: "bound by /keymap".into(),
    });
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
        std::path::Path::new("."),
    );
    assert_eq!(app.surface, crate::tui::surface::Surface::Review);
    assert_eq!(app.focus_owner, "review");
    assert!(app.input.is_empty(), "a bound chord is not a character");
}

/// D2: Ctrl+4 means the same thing busy or idle — Memory surface plus
/// the vault browser, never the old pane-focus meaning.
#[test]
fn ctrl_4_is_memory_plus_vault_busy_or_idle() {
    for busy in [false, true] {
        let mut app = App::new("s", false);
        app.busy = busy;
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('4'), KeyModifiers::CONTROL),
            std::path::Path::new("."),
        );
        assert_eq!(
            app.surface,
            crate::tui::surface::Surface::Memory,
            "busy={busy}"
        );
        assert!(
            app.overlay_stack
                .top_is(crate::tui::overlays::OverlayKind::Vault),
            "busy={busy}: the vault browser is the surface's content"
        );
        assert_eq!(app.active_pane, 0, "busy={busy}: no pane-focus meaning");
    }
}

/// A stashed preview belongs only to the raw path it was previewed from.
#[test]
fn a_stashed_preview_matches_only_its_own_raw_path() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let preview = crate::cd::preview(&ctx, ".").unwrap();
    assert!(preview_matches(&preview, "."));
    assert!(preview_matches(&preview, "  .  "));
    assert!(!preview_matches(&preview, ".."));
}

/// Bare `/cd` lists the current folder's subdirectories and selects the
/// first row. Choosing a row goes through the same trust check as a typed
/// path; opening the list itself changes nothing.
#[test]
fn bare_cd_opens_a_sorted_directory_picker() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(dir.path().join("README.md"), "not a directory").unwrap();
    let mut ctx = context(dir.path());
    let mut app = App::new("s", false);
    let store = SessionStore::new(dir.path().join("sessions"));
    let session = Session::new(crate::session::SESSION_MODEL);
    inline_cd(
        &mut app,
        &mut ctx,
        &store,
        &session,
        "/cd",
        &crate::cli::CdArgs::default(),
    );
    let picker = app.cd_picker.as_ref().expect("the picker state");
    let names: Vec<String> = picker
        .entries
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["docs", "src"], "sorted folders, no files");
    assert_eq!(picker.selected, 0);
    assert_eq!(picker.root, dir.path());
    assert!(app.pending_cd.is_none(), "opening a list moves nothing");
}

#[test]
fn bare_cd_without_subdirectories_says_so() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("README.md"), "not a directory").unwrap();
    let mut ctx = context(dir.path());
    let mut app = App::new("s", false);
    let store = SessionStore::new(dir.path().join("sessions"));
    let session = Session::new(crate::session::SESSION_MODEL);
    inline_cd(
        &mut app,
        &mut ctx,
        &store,
        &session,
        "/cd",
        &crate::cli::CdArgs::default(),
    );
    let text = &app.entries.last().expect("the empty-list entry").text;
    assert!(text.contains("No subdirectories in"), "{text}");
    assert!(text.contains("/cd <path>"), "{text}");
    assert!(app.cd_picker.is_none());
}

/// The way back must not depend on the folder having children: a leaf
/// folder still opens the card when there is a launch folder to reset to.
#[test]
fn bare_cd_in_a_leaf_folder_still_offers_the_reset_row() {
    let dir = tempfile::tempdir().unwrap();
    let launch = dir.path().join("project");
    let leaf = launch.join("leaf");
    std::fs::create_dir_all(&leaf).unwrap();
    std::fs::write(leaf.join("README.md"), "no folders here").unwrap();
    let mut ctx = context(&leaf);
    let mut app = App::new("s", false);
    app.launch_root = launch.clone();
    let store = SessionStore::new(dir.path().join("sessions"));
    let session = Session::new(crate::session::SESSION_MODEL);
    inline_cd(
        &mut app,
        &mut ctx,
        &store,
        &session,
        "/cd",
        &crate::cli::CdArgs::default(),
    );
    let picker = app
        .cd_picker
        .as_ref()
        .expect("the card must open for the reset row");
    assert!(picker.entries.is_empty());
    assert_eq!(picker.root, leaf);
}

#[test]
fn cd_picker_keys_open_or_cancel_the_list() {
    let key = |code, modifiers| KeyEvent::new(code, modifiers);
    assert_eq!(
        cd_picker_action(&key(KeyCode::Up, KeyModifiers::NONE)),
        CdPickerAction::Up
    );
    assert_eq!(
        cd_picker_action(&key(KeyCode::Down, KeyModifiers::NONE)),
        CdPickerAction::Down
    );
    assert_eq!(
        cd_picker_action(&key(KeyCode::Enter, KeyModifiers::NONE)),
        CdPickerAction::Open
    );
    assert_eq!(
        cd_picker_action(&key(KeyCode::Char('r'), KeyModifiers::NONE)),
        CdPickerAction::Reset,
        "r is the card's reset key"
    );
    assert_eq!(
        cd_picker_action(&key(KeyCode::Esc, KeyModifiers::NONE)),
        CdPickerAction::Cancel
    );
    assert_eq!(
        cd_picker_action(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        CdPickerAction::Cancel
    );
    for code in [KeyCode::Char('x'), KeyCode::Tab, KeyCode::Backspace] {
        assert_eq!(
            cd_picker_action(&key(code, KeyModifiers::NONE)),
            CdPickerAction::Keep,
            "{code:?} must leave the folder list standing"
        );
    }
}

/// The launch budget is the contract for "immediately": nothing that can
/// touch SQLite, the keyring, a host config or a network host is allowed
/// before the first frame. `finish_launch` flips every one of these on
/// only after the screen has been drawn.
#[test]
fn the_first_frame_defers_every_non_essential_read() {
    let first = LaunchPlan::first_frame();
    assert!(!first.first_frame_done);
    assert!(
        !first.vault
            && !first.graph
            && !first.session_usage
            && !first.team_updates
            && !first.home
            && !first.graph_index
            && !first.context
            && !first.provider
            && !first.account
            && !first.project
            && !first.report
            && !first.update_check,
        "a first frame must not wait on machine state: {first:?}"
    );

    let after = LaunchPlan::after_frame();
    assert!(after.first_frame_done);
    assert!(
        after.vault
            && after.graph
            && after.session_usage
            && after.team_updates
            && after.home
            && after.graph_index
            && after.context
            && after.provider
            && after.account
            && after.project
            && after.report
            && after.update_check,
        "everything deferred must actually run after the frame: {after:?}"
    );
}

/// A machine with no configured key must not make a provider request just
/// to draw the composer. The local catalogue metadata is still resolved.
#[test]
fn a_no_key_provider_does_not_start_model_discovery() {
    let mut app = App::new("s", false);
    let session = Session::new("model");
    app.config.provider = Some(crate::provider::ProviderConfig {
        kind: Some("kilo".to_string()),
        model: Some("anthropic/claude-sonnet-4.5".to_string()),
        ..Default::default()
    });
    // The snapshot is passed in rather than read from the ambient
    // keyring/env, so the assertion does not depend on this machine.
    let mut settings = provider::Settings::load(&app.config).expect("settings load");
    settings.api_key = None;
    settings.keyless = false;
    let settings = Ok(settings);
    refresh_provider_status(&mut app, &session, Some(&settings));
    assert!(
        app.context_discovery_key.is_none(),
        "no key means no model-list request on launch"
    );
    assert!(
        app.model.contains("no key"),
        "the composer still names the model and why it cannot run: {:?}",
        app.model
    );
}

fn receipt(input: u64, output: u64, cost_micros: Option<u64>) -> TurnReceipt {
    TurnReceipt {
        at_ms: 1,
        total_tokens: (input + output) as usize,
        prefix_hash: String::new(),
        layer_tokens: [0; 4],
        pieces: 0,
        input_tokens: input,
        context_window_used: Some(input),
        context_window_model: None,
        context_window_provider: None,
        provider_id: None,
        reasoning_effort: None,
        duration_ms: None,
        provider_requests: None,
        tool_calls: None,
        provider_reasoning_tokens: None,
        provider_cache_read_tokens: None,
        provider_cache_write_tokens: None,
        provider_usage_reported: None,
        provider_input_reported: None,
        provider_output_reported: None,
        output_tokens: output,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        prompt: String::new(),
        cost_micros,
        turn_id: None,
    }
}

#[test]
fn composer_model_label_follows_the_app_config_after_a_switch() {
    // /models saves the app's config copy, not the startup snapshot. The
    // label beside the prompt has to read that same live copy or it keeps
    // naming the previous model until restart.
    let mut app = App::new("s", false);
    let session = Session::new("old-model");
    app.config.provider = Some(crate::provider::ProviderConfig {
        kind: Some("kilo".to_string()),
        name: Some("kilo".to_string()),
        model: Some("anthropic/claude-sonnet-4.5".to_string()),
        base_url: Some("https://ai-gateway.kilo.ai/api/v1".to_string()),
        ..Default::default()
    });
    refresh_provider_status(&mut app, &session, None);
    assert!(
        app.model.contains("anthropic/claude-sonnet-4.5"),
        "composer label must name the switched model, got {:?}",
        app.model
    );
}

#[test]
fn shift_tab_walks_every_mode_and_ctrl_dot_walks_autonomy() {
    let mut app = App::new("s", false);
    let root = tempfile::tempdir().unwrap();
    app.input = "continue with the draft".into();
    app.cursor = app.input.chars().count();
    let tab = KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(app.mode, crate::mode::Mode::Build);
    assert_eq!(
        app.autonomy,
        crate::mode::Autonomy::Ask,
        "new sessions ask before writing"
    );
    handle_key(&mut app, tab, root.path());
    assert_eq!(app.mode, crate::mode::Mode::Debug, "build cycles to debug");
    assert_eq!(
        app.autonomy,
        crate::mode::Autonomy::Ask,
        "shift+tab walks modes, not trust"
    );
    assert_eq!(
        app.input, "continue with the draft",
        "reaching every mode must not eat the draft"
    );
    // It keeps walking: debug → review → ask, never into autonomy.
    handle_key(&mut app, tab, root.path());
    assert_eq!(
        app.mode,
        crate::mode::Mode::Review,
        "debug cycles to review"
    );
    handle_key(&mut app, tab, root.path());
    assert_eq!(app.mode, crate::mode::Mode::Ask, "review wraps to ask");
    assert_eq!(app.input, "continue with the draft", "the draft survives");

    // The trust axis keeps its quiet chord, so the famous key stays one thing.
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('.'), KeyModifiers::CONTROL),
        root.path(),
    );
    assert_eq!(
        app.autonomy,
        crate::mode::Autonomy::AcceptEdits,
        "ctrl+. walks the trust axis from Ask"
    );
    assert_eq!(app.mode, crate::mode::Mode::Ask, "ctrl+. is not mode");

    // Alt+A belongs to the Agent Deck and must stay there: a mode shortcut
    // that ate it made the roster unreachable and silently changed mode.
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT),
        root.path(),
    );
    assert_eq!(
        app.mode,
        crate::mode::Mode::Ask,
        "alt+a must not change the mode"
    );
    assert!(
        app.overlay_stack
            .top_is(crate::tui::overlays::OverlayKind::Deck),
        "alt+a opens the Agent Deck"
    );
}

#[test]
fn shift_tab_while_busy_changes_the_next_prompt_not_the_running_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new("s", false);
    app.config_path = dir.path().join("config.toml");
    app.mode = crate::mode::Mode::Plan;
    app.busy = true;
    let (_tx, rx) = mpsc::channel();
    let busy = Busy {
        rx,
        turn_id: 1,
        prompt: "the old prompt".into(),
        model: "m".into(),
        context_provider: "m".into(),
        provider_id: "m".into(),
        reasoning_effort: None,
        pricing: None,
        mode: app.mode,
        cancel: provider::CancelToken::new(),
    };
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
        dir.path(),
    );
    assert_eq!(app.mode, crate::mode::Mode::Build, "the next prompt builds");
    assert_eq!(
        busy.mode,
        crate::mode::Mode::Plan,
        "the turn in flight keeps its own contract"
    );
    assert!(
        app.entries.iter().any(|entry| {
            entry.role == EntryRole::Info
                && entry.text.contains("mode set to BUILD")
                && entry.text.contains("applies from the next prompt")
        }),
        "the deferral is visible, not a silent mode switch"
    );
}

#[test]
fn a_switched_mode_does_not_give_the_running_turn_new_follow_ups() {
    fn answer() -> provider::Answer {
        provider::Answer {
            text: "A substantive answer with enough content to earn a follow-up offer.".repeat(3),
            input_tokens: 10,
            context_window_used: Some(10),
            output_tokens: 10,
            input_usage_reported: true,
            output_usage_reported: true,
            provider_requests: 1,
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            rounds: 1,
            prompt: String::new(),
            prefix_hash: 0,
            context_tokens: 20,
            layer_tokens: [0; 4],
            pieces: 0,
            dropped: Vec::new(),
            compaction_losses: Vec::new(),
            truncated: false,
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let mut session = Session::new("s");
    let mut app = App::new("s", false);
    let (_tx, rx) = mpsc::channel();
    let busy = Busy {
        rx,
        turn_id: 1,
        prompt: "the old prompt".into(),
        model: "m".into(),
        context_provider: "m".into(),
        provider_id: "m".into(),
        reasoning_effort: None,
        pricing: None,
        mode: crate::mode::Mode::Plan,
        cancel: provider::CancelToken::new(),
    };
    // The person switched to Build while it was running, but the turn was
    // planned and read-only: it must not offer "run"/"commit" afterwards.
    app.set_mode(crate::mode::Mode::Build);
    settle(
        &mut app,
        &store,
        &mut session,
        &busy,
        0,
        Ok((
            answer(),
            vec![WriteReceipt {
                at_ms: 1,
                path: "src/a.rs".into(),
                before: "one".into(),
                after: "two".into(),
                turn_id: Some(1),
            }],
            Vec::new(),
        )),
    );
    assert!(
        !app.follow_ups_visible(),
        "follow-ups obey the turn's mode, not the live app.mode"
    );
}

#[test]
fn a_settled_turn_closes_with_its_evidence_line() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let mut session = Session::new("s");
    let mut app = App::new("s", false);
    let (_tx, rx) = mpsc::channel();
    let busy = Busy {
        rx,
        turn_id: 1,
        prompt: "the old prompt".into(),
        model: "m".into(),
        context_provider: "m".into(),
        provider_id: "m".into(),
        reasoning_effort: None,
        pricing: None,
        mode: crate::mode::Mode::Ask,
        cancel: provider::CancelToken::new(),
    };
    settle(
        &mut app,
        &store,
        &mut session,
        &busy,
        1,
        Ok((
            provider::Answer {
                text: "an answer".into(),
                input_tokens: 600,
                context_window_used: Some(600),
                output_tokens: 600,
                input_usage_reported: true,
                output_usage_reported: true,
                provider_requests: 1,
                reasoning_tokens: None,
                cache_read_tokens: None,
                cache_write_tokens: None,
                rounds: 1,
                prompt: String::new(),
                prefix_hash: 0,
                context_tokens: 1200,
                layer_tokens: [0; 4],
                pieces: 0,
                dropped: Vec::new(),
                compaction_losses: Vec::new(),
                truncated: false,
            },
            Vec::new(),
            Vec::new(),
        )),
    );
    let answer = app
        .entries
        .iter()
        .find(|entry| entry.role == EntryRole::Answer)
        .expect("the answer entry");
    let stats = answer
        .stats
        .clone()
        .expect("the answer carries the compact one-line turn footer");
    assert!(
        stats.contains("1 tool") && stats.contains("1.2k tok") && stats.ends_with("evidence ▸"),
        "compact stats line: {stats}"
    );
    assert!(
        !stats.contains('\n') && !stats.contains("tok/s"),
        "turn footer stays compact on one line: {stats}"
    );
    let detail = answer
        .turn_detail
        .as_deref()
        .expect("full metrics stay one click away in the Evidence overlay");
    assert!(
        detail.contains("tok/s") && detail.contains("1 tool") && detail.contains("1.2k tokens"),
        "overlay detail: {detail}"
    );
    assert!(
        !app.entries
            .iter()
            .any(|entry| { entry.role == EntryRole::Info && entry.text.starts_with("evidence") }),
        "the evidence line is folded into the answer stats, not a second bullet"
    );
    assert!(
        !app.overlay_stack.has_overlay(),
        "the per-answer line is not the five-page evidence header"
    );
}

#[test]
fn a_second_prompt_while_busy_steers_now_instead_of_queuing() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(dir.path());
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let mut session = Session::new("s");
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    app.busy = true;
    app.input = "/models".into();
    app.cursor = app.input.chars().count();
    app.pending_submit = true;
    app.approval = Some("a waiting approval".into());
    let (_tx, rx) = mpsc::channel();
    let (reply, _answer) = mpsc::channel();
    let discarded_token = provider::CancelToken::new();
    let mut busy = Some(Busy {
        rx,
        turn_id: 1,
        prompt: "the old prompt".into(),
        model: "m".into(),
        context_provider: "m".into(),
        provider_id: "m".into(),
        reasoning_effort: None,
        pricing: None,
        mode: crate::mode::Mode::Build,
        cancel: discarded_token.clone(),
    });
    let mut approval = Some(Pending {
        reply,
        title: "old approval".into(),
    });
    handle_submit(
        &mut app,
        &mut ctx,
        &store,
        &mut session,
        &mut busy,
        &mut approval,
    );
    assert!(approval.is_none(), "the old turn's approval goes with it");
    assert!(
        discarded_token.is_cancelled(),
        "discarding a turn cancels its token, not just its receiver"
    );
    assert!(
        app.entries.iter().any(|entry| {
            entry.role == EntryRole::Info
                && entry.text.contains("steering — previous turn discarded")
        }),
        "the steer is visible"
    );
    assert!(
        !app.entries
            .iter()
            .any(|entry| entry.text.contains("queued:")),
        "there is no command queue to sit in"
    );
    assert!(
        app.overlay_stack.has_overlay() || busy.is_some(),
        "the new line starts now, either as a surface or a turn"
    );
}

#[test]
fn build_mode_auto_approves_local_writes_and_still_prompts_for_external_systems() {
    let (tx, rx) = mpsc::channel();
    // Nothing reads the screen channel, so a prompt would read as a no.
    drop(rx);
    let mut approver = PolicyApprover {
        screen: AskOnScreen { tx },
        autonomy: crate::mode::Autonomy::Ask,
        mode: crate::mode::Mode::Build,
        mode_decided: false,
        mode_refusal: None,
    };
    use provider::Approver as _;
    for tool in [
        "run_command",
        "edit_file",
        "write_file",
        "create_dir",
        "vault_remember",
    ] {
        assert!(
            approver.approve(&provider::ApprovalRequest {
                tool,
                title: format!("{tool} in the workspace"),
                body: String::new(),
                classification: provider::ApprovalClassification::Allow,
            }),
            "{tool} runs on the folder trust in Build mode"
        );
        assert_eq!(approver.decision_rule(), Some("mode"));
    }
    assert!(
        !approver.approve(&provider::ApprovalRequest {
            tool: "mcp_call",
            title: "run MCP github.create_issue".into(),
            body: String::new(),
            classification: provider::ApprovalClassification::Allow,
        }),
        "an external system still needs the screen, whatever the mode"
    );
    assert_eq!(approver.decision_rule(), None);
}

#[test]
fn ask_classified_command_prompts_in_build_and_debug_whatever_the_autonomy() {
    use provider::Approver as _;
    // The rules engine said Ask: neither Build/Debug nor any autonomy
    // level may waive the prompt the way Allow-classified local writes
    // are waived above.
    for mode in [crate::mode::Mode::Build, crate::mode::Mode::Debug] {
        for autonomy in crate::mode::Autonomy::ALL {
            let (tx, rx) = mpsc::channel();
            let responder = std::thread::spawn(move || {
                if let Ok(TurnEvent::Ask { request, reply }) = rx.recv() {
                    assert_eq!(
                        request.classification,
                        provider::ApprovalClassification::Ask,
                        "the screen sees the Ask classification, not a bare prompt"
                    );
                    let _ = reply.send(true);
                }
            });
            let mut approver = PolicyApprover {
                screen: AskOnScreen { tx },
                autonomy,
                mode,
                mode_decided: false,
                mode_refusal: None,
            };
            assert!(
                approver.approve(&provider::ApprovalRequest {
                    tool: "run_command",
                    title: "run curl https://example.com/x".into(),
                    body: String::new(),
                    classification: provider::ApprovalClassification::Ask,
                }),
                "{mode}/{autonomy}: an Ask-classified command reaches the screen"
            );
            assert_eq!(
                approver.decision_rule(),
                None,
                "{mode}/{autonomy}: the screen decided this one, not the mode"
            );
            responder.join().unwrap();
        }
    }
    // With no screen to answer, an Ask is a refusal — never the silent
    // auto-approve Build used to give it.
    let (tx, rx) = mpsc::channel();
    drop(rx);
    let mut approver = PolicyApprover {
        screen: AskOnScreen { tx },
        autonomy: crate::mode::Autonomy::Auto,
        mode: crate::mode::Mode::Build,
        mode_decided: false,
        mode_refusal: None,
    };
    assert!(
        !approver.approve(&provider::ApprovalRequest {
            tool: "run_command",
            title: "run curl https://example.com/x".into(),
            body: String::new(),
            classification: provider::ApprovalClassification::Ask,
        }),
        "an unanswered Ask prompt refuses instead of running receipted"
    );
    assert_eq!(approver.decision_rule(), None);
}

#[test]
fn ask_classified_command_is_refused_without_a_prompt_in_read_only_modes() {
    use provider::Approver as _;
    // Ask/Plan refuse the operation itself: the Ask classification does
    // not turn a read-only mode into a prompt-and-allow.
    for mode in [crate::mode::Mode::Ask, crate::mode::Mode::Plan] {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut approver = PolicyApprover {
            screen: AskOnScreen { tx },
            autonomy: crate::mode::Autonomy::Auto,
            mode,
            mode_decided: false,
            mode_refusal: None,
        };
        assert!(
            !approver.approve(&provider::ApprovalRequest {
                tool: "run_command",
                title: "run curl https://example.com/x".into(),
                body: String::new(),
                classification: provider::ApprovalClassification::Ask,
            }),
            "{mode} refuses the Ask-classified command without prompting"
        );
        let reason = approver.refusal_reason().expect("a rule-based refusal");
        assert!(reason.contains("read-only"), "{reason}");
        assert_eq!(approver.decision_rule(), Some("mode"));
    }
}

#[test]
fn read_only_modes_refuse_local_writes_with_a_reason_and_no_prompt() {
    use provider::Approver as _;
    for mode in [crate::mode::Mode::Ask, crate::mode::Mode::Plan] {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut approver = PolicyApprover {
            screen: AskOnScreen { tx },
            autonomy: crate::mode::Autonomy::Auto,
            mode,
            mode_decided: false,
            mode_refusal: None,
        };
        for tool in ["run_command", "start_run"] {
            assert!(
                !approver.approve(&provider::ApprovalRequest {
                    tool,
                    title: format!("run {tool}"),
                    body: String::new(),
                    classification: provider::ApprovalClassification::Allow,
                }),
                "{mode} must not ask the screen or run {tool}"
            );
            let reason = approver.refusal_reason().expect("a rule-based refusal");
            assert!(reason.contains(mode.as_str()), "{reason}");
            assert!(reason.contains("read-only"), "{reason}");
            assert_eq!(approver.decision_rule(), Some("mode"));
        }
    }
}

#[test]
fn plan_mode_still_allows_its_one_plan_document_write() {
    let (tx, rx) = mpsc::channel();
    drop(rx);
    let mut approver = PolicyApprover {
        screen: AskOnScreen { tx },
        autonomy: crate::mode::Autonomy::AcceptEdits,
        mode: crate::mode::Mode::Plan,
        mode_decided: false,
        mode_refusal: None,
    };
    use provider::Approver as _;
    for tool in ["edit_file", "write_file"] {
        assert!(approver.approve(&provider::ApprovalRequest {
            tool,
            title: "create plans/01-work.md".into(),
            body: String::new(),
            classification: provider::ApprovalClassification::Allow,
        }));
        assert_eq!(approver.decision_rule(), None, "autonomy decided this one");
    }
}

#[test]
fn plan_mode_ask_autonomy_screens_the_plan_document_write() {
    let (tx, rx) = mpsc::channel();
    let responder = std::thread::spawn(move || {
        if let Ok(TurnEvent::Ask { reply, .. }) = rx.recv() {
            let _ = reply.send(true);
        }
    });
    let mut approver = PolicyApprover {
        screen: AskOnScreen { tx },
        autonomy: crate::mode::Autonomy::Ask,
        mode: crate::mode::Mode::Plan,
        mode_decided: false,
        mode_refusal: None,
    };
    use provider::Approver as _;
    assert!(
        approver.approve(&provider::ApprovalRequest {
            tool: "edit_file",
            title: "create plans/01-work.md".into(),
            body: String::new(),
            classification: provider::ApprovalClassification::Allow,
        }),
        "Ask autonomy screens the plan write instead of silently refusing it"
    );
    assert_eq!(
        approver.decision_rule(),
        None,
        "the screen decided this one"
    );
    responder.join().unwrap();

    let (tx, rx) = mpsc::channel();
    let responder = std::thread::spawn(move || {
        if let Ok(TurnEvent::Ask { reply, .. }) = rx.recv() {
            let _ = reply.send(true);
        }
    });
    let mut approver = PolicyApprover {
        screen: AskOnScreen { tx },
        autonomy: crate::mode::Autonomy::Ask,
        mode: crate::mode::Mode::Plan,
        mode_decided: false,
        mode_refusal: None,
    };
    assert!(
        approver.approve(&provider::ApprovalRequest {
            tool: "write_file",
            title: "create plans/01-work.md".into(),
            body: String::new(),
            classification: provider::ApprovalClassification::Allow,
        }),
        "Ask autonomy screens a write_file plan write the same way"
    );
    assert_eq!(
        approver.decision_rule(),
        None,
        "the screen decided this one"
    );
    responder.join().unwrap();
}

#[test]
fn composer_editing_shortcuts_dispatch_from_keys() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut app = App::new("s", false);
    app.input = "alpha beta gamma".into();
    app.cursor = app.input.chars().count();

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL),
        root,
    );
    assert_eq!(app.input, "alpha beta ");
    assert_eq!(app.cursor, 11);

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        root,
    );
    assert_eq!(app.selected_input().as_deref(), Some("beta "));

    handle_key(
        &mut app,
        KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ),
        root,
    );
    assert_eq!(app.selected_input().as_deref(), Some("alpha beta "));

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        root,
    );
    assert!(app.composer_anchor.is_none());
    assert_eq!(app.input, "alpha beta ");

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
        root,
    );
    assert_eq!(app.input, "");
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL),
        root,
    );
    assert_eq!(app.input, "alpha beta ");
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL),
        root,
    );
    assert_eq!(app.input, "");

    app.input = "one\ntwo".into();
    app.cursor = app.input.chars().count();
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Home, KeyModifiers::NONE),
        root,
    );
    assert_eq!(app.cursor, 4);
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::End, KeyModifiers::NONE),
        root,
    );
    assert_eq!(app.cursor, 7);
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Home, KeyModifiers::SHIFT),
        root,
    );
    assert_eq!(app.selected_input().as_deref(), Some("two"));
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        root,
    );
    assert_eq!(app.input, "one\n");
}

#[test]
fn a_number_key_fills_the_composer_without_sending() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "a substantive answer with real content");
    let items = crate::tui::app::derive_followups(&crate::tui::app::TurnFacts {
        tools: vec![("cargo test".into(), true)],
        writes: vec!["/ws/src/main.rs".into()],
    });
    let expected = items[0].prompt.clone();
    app.set_follow_ups(Some(0), items);
    let root = tempfile::tempdir().unwrap();
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        root.path(),
    );
    assert_eq!(app.input, expected);
    assert!(!app.pending_submit, "selection alone never starts a task");
}

#[test]
fn a_number_key_answers_a_clarification_question_in_one_press() {
    let mut app = App::new("s", false);
    app.push(
        EntryRole::Answer,
        "What is the main purpose?\n\nA) Room bookings\nB) Billing",
    );
    app.set_follow_ups(
        Some(0),
        crate::tui::app::clarification_choices("A) Room bookings\nB) Billing"),
    );
    let root = tempfile::tempdir().unwrap();
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE),
        root.path(),
    );
    assert_eq!(app.input, "B) Billing");
    assert!(
        app.pending_submit,
        "choosing an option is the answer, not a draft"
    );
}

#[test]
fn a_number_key_in_a_draft_is_just_a_character() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "a substantive answer with real content");
    app.set_follow_ups(
        Some(0),
        crate::tui::app::derive_followups(&crate::tui::app::TurnFacts {
            writes: vec!["/ws/src/main.rs".into()],
            ..crate::tui::app::TurnFacts::default()
        }),
    );
    app.input = "draft".into();
    app.cursor = 5;
    let root = tempfile::tempdir().unwrap();
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::NONE),
        root.path(),
    );
    assert_eq!(app.input, "draft1", "normal typing is never stolen");
}

#[test]
fn enter_from_a_focused_followup_fills_the_draft() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "a substantive answer with real content");
    let items = crate::tui::app::derive_followups(&crate::tui::app::TurnFacts {
        writes: vec!["/ws/src/main.rs".into()],
        ..crate::tui::app::TurnFacts::default()
    });
    let expected = items[0].prompt.clone();
    app.set_follow_ups(Some(0), items);
    app.focus_follow_up_relative(1);
    assert_eq!(app.follow_up_focus, Some(0));
    let root = tempfile::tempdir().unwrap();
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        root.path(),
    );
    assert_eq!(app.input, expected);
    assert!(!app.pending_submit);
}

#[test]
fn next_commands_are_rewritten_for_the_session() {
    let data = serde_json::json!({
        "next_commands": ["memnoth vault status", "memnoth kg index"]
    });
    let text = answer_with_next("wrote 2 facts", &data);
    assert!(text.starts_with("wrote 2 facts"), "{text}");
    assert!(text.contains("\nnext\n  /vault status"), "{text}");
    assert!(text.contains("  /kg index"), "{text}");
}

#[test]
fn an_answer_with_no_follow_ups_is_left_alone() {
    let data = serde_json::json!({});
    assert_eq!(answer_with_next("done", &data), "done");
}

/// Two exchanges on screen and in the file, as a real session has them.
fn two_turns(app: &mut App, session: &mut Session) {
    for (question, answer) in [("first", "one"), ("second", "two")] {
        app.push(EntryRole::User, question);
        app.push(EntryRole::Answer, answer);
        session.user(question);
        session.assistant(answer);
    }
}

fn edit_of(entry: usize, text: &str) -> crate::tui::app::PendingEdit {
    crate::tui::app::PendingEdit {
        entry,
        text: text.to_string(),
        occurrence: 0,
    }
}

/// The point of editing: the model must not read the old answer beside the
/// new question, and the person must not lose the original conversation.
#[test]
fn an_edited_message_cuts_the_turns_after_it_and_keeps_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    two_turns(&mut app, &mut session);

    edit_cut(
        &mut app,
        &store,
        &mut session,
        &edit_of(2, "second"),
        "second, but better",
    );

    let texts: Vec<&str> = session
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(
        texts,
        vec!["first", "one"],
        "the edited turn and its answer are gone"
    );
    assert_eq!(app.entries.len(), 3, "two kept rows and the note");
    let note = &app.entries[2].text;
    assert!(note.contains("-fork-"), "the note names the copy: {note}");

    let copies: Vec<_> = store
        .list()
        .into_iter()
        .filter(|s| s.name.contains("-fork-"))
        .collect();
    assert_eq!(copies.len(), 1, "the whole conversation was kept");
    assert_eq!(copies[0].messages, 4);
    assert_eq!(
        Session::load(&store.path("s").unwrap())
            .unwrap()
            .messages
            .len(),
        2,
        "the cut is on disk, not only in memory"
    );
}

#[test]
fn an_edit_that_became_a_command_cuts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    two_turns(&mut app, &mut session);

    edit_cut(
        &mut app,
        &store,
        &mut session,
        &edit_of(2, "second"),
        "/help",
    );

    assert_eq!(session.messages.len(), 4);
    assert!(app.entries.last().unwrap().text.contains("nothing was cut"));
    assert!(
        store.list().iter().all(|s| !s.name.contains("-fork-")),
        "no copy for no cut"
    );
}

/// The screen and the file can drift apart (a `/clear`, a command line
/// that was never saved); a guess there would cut the wrong turn.
#[test]
fn an_edit_that_no_longer_lines_up_cuts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    two_turns(&mut app, &mut session);

    // The row at 2 is no longer the message the edit started from.
    edit_cut(
        &mut app,
        &store,
        &mut session,
        &edit_of(2, "something else"),
        "new",
    );
    assert_eq!(session.messages.len(), 4);

    // On screen, but never saved to the file.
    app.push(EntryRole::User, "/help");
    let entry = app.entries.len() - 1;
    edit_cut(
        &mut app,
        &store,
        &mut session,
        &edit_of(entry, "/help"),
        "new",
    );
    assert_eq!(session.messages.len(), 4);
    assert!(app.entries.last().unwrap().text.contains("never saved"));
}

/// A fork keeps the picked turn and its answer, drops what came after,
/// leaves the original file whole, and asks the loop to open the fork.
#[test]
fn a_fork_keeps_the_picked_turn_and_leaves_the_original_alone() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    two_turns(&mut app, &mut session);
    store.save(&session).unwrap();

    let note = fork_at(&mut app, &store, &session, &edit_of(0, "first"))
        .expect("a saved fork has a note to show once it is open");
    assert!(note.contains("s is unchanged"), "{note}");

    let Some(SessionSwitch::Open(name)) = app.pending_session.clone() else {
        panic!(
            "the fork is opened by the switch: {:?}",
            app.pending_session
        );
    };
    assert!(name.starts_with("s-fork-"), "{name}");
    let forked = Session::load(&store.path(&name).unwrap()).unwrap();
    let texts: Vec<&str> = forked.messages.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(texts, vec!["first", "one"]);
    assert_eq!(session.messages.len(), 4, "the live session is untouched");
    assert_eq!(
        Session::load(&store.path("s").unwrap())
            .unwrap()
            .messages
            .len(),
        4,
        "and so is its file"
    );
}

#[test]
fn a_fork_from_a_message_that_was_never_saved_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    two_turns(&mut app, &mut session);
    app.push(EntryRole::User, "/help");
    let entry = app.entries.len() - 1;

    assert_eq!(
        fork_at(&mut app, &store, &session, &edit_of(entry, "/help")),
        None
    );

    assert!(app.pending_session.is_none());
    assert!(store.list().iter().all(|s| !s.name.contains("-fork-")));
    assert!(
        app.entries
            .last()
            .unwrap()
            .text
            .contains("nothing was forked")
    );
}

/// A pending edit names a row of this conversation; after a switch it must
/// not be matched against a row of the next one.
#[test]
fn switching_sessions_drops_a_pending_edit() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    app.pending_edit = Some(edit_of(0, "first"));

    switch_session(
        &ctx,
        &mut app,
        &store,
        &mut session,
        SessionSwitch::New("t".into()),
    )
    .unwrap();

    assert_eq!(app.pending_edit, None);
}

/// The same question asked twice: the edit cuts at the one that was picked.
#[test]
fn a_repeated_question_is_cut_at_the_copy_that_was_picked() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    for answer in ["a", "b"] {
        app.push(EntryRole::User, "again");
        app.push(EntryRole::Answer, answer);
        session.user("again");
        session.assistant(answer);
    }
    let mut edit = edit_of(2, "again");
    edit.occurrence = 1;

    edit_cut(&mut app, &store, &mut session, &edit, "again, differently");

    let texts: Vec<&str> = session
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(texts, vec!["again", "a"]);
}

/// A question typed on the brief is a new conversation, not a message in
/// the file the brief happens to be standing in front of.
#[test]
fn a_prompt_typed_on_the_brief_is_a_new_conversation_not_the_old_one() {
    let mut app = App::new("payments", true);
    app.home = Some(Home::default());
    // Order matters: an entry clears `home_visible`, which is the rule that
    // keeps the brief from covering an answer. The state under test is the
    // one `/home` and a launch produce: history, with the brief in front.
    app.push(EntryRole::User, "the earlier question");
    app.home_visible = true;
    assert!(
        prompt_wants_fresh_chat(&app),
        "the brief over a resumed file must not absorb the new question"
    );

    app.entries.clear();
    assert!(
        !prompt_wants_fresh_chat(&app),
        "an empty conversation is already fresh: switching would create a second empty file"
    );
}

/// A verb answers from its own thread, and the screen is usable until it does.
///
/// `/stats` used to run inline with two cloud calls at a 30-second timeout
/// each, so the frame stopped until the network did — which is reported as
/// "hangs", not as "slow".
#[test]
fn a_verb_answers_without_freezing_the_screen() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);

    run_verb(
        &mut app,
        &ctx,
        "/kg status",
        Verb::Kg(crate::cli::KgArgs {
            action: crate::cli::KgCommand::Status,
        }),
    );
    assert_eq!(app.running_verb.as_deref(), Some("/kg status"));

    // A second verb is refused by name rather than queued: two answers would
    // be filed against one prompt, or against none.
    run_verb(
        &mut app,
        &ctx,
        "/vault status",
        Verb::Vault(crate::cli::VaultArgs {
            action: crate::cli::VaultCommand::Status,
        }),
    );
    assert_eq!(app.running_verb.as_deref(), Some("/kg status"));
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.text.contains("still running")),
        "the refusal has to be on screen, not silent"
    );

    let done = wait_for_verb(&mut app);
    assert_eq!(done.prompt, "/kg status", "the answer knows its question");
    finish_verb(&mut app, &store, &mut session, done);
    assert_eq!(
        app.running_verb, None,
        "the slot frees when the answer lands"
    );
    assert!(
        app.entries.iter().any(|entry| {
            matches!(entry.role, EntryRole::Answer | EntryRole::Error)
                && !entry.text.trim().is_empty()
        }),
        "the answer is in the transcript"
    );
}

/// `/theme` and `/screen-reader` are answered inline: the verb never reaches
/// the worker thread, so they must persist the preference themselves. This is
/// the regression for the old gap where the TUI intercepted the verb before
/// the config save ran and the choice was lost on the next launch.
#[test]
fn theme_and_screen_reader_verbs_persist_to_config() {
    let _guard = crate::tui::theme::palette_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();

    run_verb(
        &mut app,
        &ctx,
        "/theme high-contrast",
        Verb::SetTheme(crate::tui::theme::Palette::HighContrast),
    );
    assert_eq!(app.theme, crate::tui::app::Theme::HighContrast);
    let saved = Config::load(&app.config_path).expect("theme must be saved to disk");
    assert_eq!(
        saved.ui.and_then(|ui| ui.theme),
        Some(crate::tui::theme::Palette::HighContrast.id().to_string()),
        "the next launch reads [ui] theme; it must hold what /theme set"
    );

    run_verb(
        &mut app,
        &ctx,
        "/screen-reader plain",
        Verb::SetScreenReader(crate::tui::app::ScreenReaderMode::Plain),
    );
    assert_eq!(app.screen_reader, crate::tui::app::ScreenReaderMode::Plain);
    let saved = Config::load(&app.config_path).expect("screen-reader mode must be saved");
    assert_eq!(
        saved.ui.and_then(|ui| ui.screen_reader),
        Some(
            crate::tui::app::ScreenReaderMode::Plain
                .as_str()
                .to_string()
        ),
        "the next launch reads [ui] screen_reader"
    );
}

/// `/thinking` writes `[ui] thinking` through one helper, so the slash
/// command, the palette row and `mn config set ui.thinking` cannot drift.
#[test]
fn the_thinking_display_persists_across_launches() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();

    assert!(
        app.set_thinking(crate::tui::app::ThinkingView::Always),
        "an ordinary config saves"
    );
    assert_eq!(app.thinking_view, crate::tui::app::ThinkingView::Always);
    let saved = Config::load(&app.config_path).expect("thinking display must be saved");
    assert_eq!(
        saved.ui.and_then(|ui| ui.thinking),
        Some("always".to_string()),
        "the next launch reads [ui] thinking"
    );
}

#[test]
fn the_mode_and_autonomy_persist_and_accept_their_spellings() {
    assert!(matches!(parse_line("/mode"), Parsed::Mode(None)));
    assert!(matches!(
        parse_line("/mode debug"),
        Parsed::Mode(Some(crate::mode::Mode::Debug))
    ));
    assert!(matches!(
        parse_line("/mode architect"),
        Parsed::Mode(Some(crate::mode::Mode::Plan))
    ));
    assert!(matches!(parse_line("/mode turbo"), Parsed::Unknown(_)));
    assert!(matches!(
        parse_line("/autonomy auto"),
        Parsed::Autonomy(Some(crate::mode::Autonomy::Auto))
    ));
    assert!(matches!(parse_line("/autonomy"), Parsed::Autonomy(None)));

    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    assert!(app.set_mode(crate::mode::Mode::Review));
    assert!(app.set_autonomy(crate::mode::Autonomy::AcceptEdits));
    let saved = Config::load(&app.config_path).expect("mode must be saved");
    assert_eq!(
        saved.ui.as_ref().and_then(|ui| ui.mode.clone()),
        Some("review".into())
    );
    assert_eq!(
        saved.ui.and_then(|ui| ui.autonomy),
        Some("accept-edits".into()),
        "the next launch keeps the autonomy the person chose"
    );
}

/// `/plan` is a mode switch, not only a viewer: submitting it lands
/// the app in Plan through the same `set_mode` path `/mode plan`
/// uses, persists `[ui] mode`, and says so in the transcript the
/// way `/mode` does. The composer border reads its word off
/// `app.mode.heading()`, so the PLAN banner and this assertion are
/// the same fact.
#[test]
fn plan_slash_command_enters_plan_mode_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, _) = store.load_or_create("s").unwrap();
    store.save(&session).unwrap();
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    assert_eq!(app.mode, crate::mode::Mode::Build);

    app.input = "/plan".into();
    app.cursor = app.input.chars().count();
    let _ = submit(&mut app, &ctx, &store, &mut session);

    assert_eq!(app.mode, crate::mode::Mode::Plan);
    assert_eq!(crate::mode::Mode::Plan.heading(), "PLAN");
    let saved = Config::load(&app.config_path).expect("plan mode must be saved");
    assert_eq!(
        saved.ui.and_then(|ui| ui.mode),
        Some("plan".to_string()),
        "the next launch reads [ui] mode; it must hold what /plan set"
    );
    assert!(
        app.entries.iter().any(|entry| {
            entry.role == EntryRole::Info
                && entry
                    .text
                    .contains("PLAN mode · refuses writes only plans/*.md · saved")
        }),
        "/plan must announce the switch like /mode does: {:?}",
        app.entries
            .iter()
            .map(|entry| &entry.text)
            .collect::<Vec<_>>()
    );
}

/// `--disable` is the overlay-only door: the stored plan opens and
/// the mode that gates the next turn does not move.
#[test]
fn plan_slash_command_with_disable_views_without_switching_mode() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    assert!(app.set_mode(crate::mode::Mode::Build));

    open_plan(&mut app, &ctx, Some("s"), None, false);

    assert_eq!(app.mode, crate::mode::Mode::Build);
    assert!(app.overlay_stack.has_overlay(), "the plan still opens");
    assert!(
        !app.entries
            .iter()
            .any(|entry| entry.text.contains("PLAN mode · refuses")),
        "no mode switch was announced: {:?}",
        app.entries
            .iter()
            .map(|entry| &entry.text)
            .collect::<Vec<_>>()
    );
}

/// A `/plan` that cannot attach to a session changes no mode:
/// claiming PLAN for a plan that never opened would be the false
/// promise the switch exists to remove.
#[test]
fn plan_slash_command_without_a_session_leaves_the_mode_alone() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    assert!(app.set_mode(crate::mode::Mode::Build));

    open_plan(&mut app, &ctx, None, None, true);

    assert_eq!(app.mode, crate::mode::Mode::Build);
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.role == EntryRole::Error)
    );
}

#[test]
fn thinking_accepts_its_spellings_and_cycles_when_bare() {
    assert!(matches!(parse_line("/thinking"), Parsed::Thinking(None)));
    assert!(matches!(
        parse_line("/thinking always"),
        Parsed::Thinking(Some(crate::tui::app::ThinkingView::Always))
    ));
    assert!(matches!(
        parse_line("/reasoning never"),
        Parsed::Thinking(Some(_))
    ));
    assert!(matches!(parse_line("/thinking loud"), Parsed::Unknown(_)));
    assert_eq!(
        crate::tui::app::ThinkingView::Auto.cycle(),
        crate::tui::app::ThinkingView::Always
    );
    assert_eq!(
        crate::tui::app::ThinkingView::Never.cycle(),
        crate::tui::app::ThinkingView::Auto
    );
}

/// A list verb names the directory tab it opens, so a failed fetch can still
/// put the person on that page instead of only printing an error.
#[test]
fn the_directory_verbs_name_the_tab_they_open() {
    use crate::tui::overlays::DirectoryTab;

    let projects = Verb::Projects(crate::cli::ProjectsArgs {
        action: crate::cli::ProjectsCommand::List(crate::cli::ProjectsListArgs { json: false }),
    });
    assert_eq!(directory_tab(&projects), Some(DirectoryTab::Projects));

    let teams = Verb::Teams(crate::cli::TeamsArgs {
        action: crate::cli::TeamsCommand::List(crate::cli::TeamsListArgs { json: false }),
    });
    assert_eq!(directory_tab(&teams), Some(DirectoryTab::Teams));

    let create = Verb::Projects(crate::cli::ProjectsArgs {
        action: crate::cli::ProjectsCommand::Create(crate::cli::ProjectsCreateArgs {
            name: "acme".into(),
            visibility: None,
            json: false,
        }),
    });
    assert_eq!(
        directory_tab(&create),
        None,
        "only a list is the directory; a write is not"
    );
}

/// `/projects` used to stop at a bare `network error` in the transcript,
/// while `/org` opened the tabbed directory and reported the failure inside
/// it. A failed list now opens its page, which carries the error and Ctrl+R.
#[test]
fn a_failed_project_list_still_opens_the_directory() {
    use crate::tui::overlays::DirectoryTab;

    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);

    finish_verb(
        &mut app,
        &store,
        &mut session,
        VerbDone {
            prompt: "/projects".to_string(),
            result: Err("memnoth: network error: error sending request for url \
                     (http://127.0.0.1:8787/api/v1/projects)"
                .to_string()),
            directory: Some(DirectoryTab::Projects),
            compacted: None,
        },
    );

    assert!(
        app.overlay_stack.has_overlay(),
        "the directory has to be on screen after a failed list"
    );
    let text = app
        .entries
        .last()
        .map(|entry| entry.text.clone())
        .unwrap_or_default();
    assert!(text.contains("Projects unavailable"), "{text}");
    assert!(text.contains("Ctrl+R"), "{text}");
}

fn wait_for_verb(app: &mut App) -> VerbDone {
    verb_answer(app).expect("the verb never answered on its thread")
}

/// The verb's answer, or `None` while it is still working after five seconds.
fn verb_answer(app: &mut App) -> Option<VerbDone> {
    for _ in 0..500 {
        if let Some(done) = app.try_recv_verb() {
            return Some(done);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    None
}

fn context(root: &std::path::Path) -> AppContext {
    AppContext {
        root: root.to_path_buf(),
        previous_root: None,
        added_roots: Vec::new(),
        trust_folder: false,
        home: root.join(".memnoth"),
        vault_path: root.join(".memnoth").join("vault.db"),
        namespace: "default".into(),
        graph_path: root.join(".memnoth").join("graph.db"),
        sessions_dir: root.join("sessions"),
        config_path: root.join("config.toml"),
        exe_path: std::path::PathBuf::from("memnoth"),
        config: Config::default(),
        json: false,
        quiet: true,
        progress_tx: None,
    }
}

#[test]
fn the_brief_reports_a_fresh_workspace_and_always_leaves_a_runnable_row() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let graph = graph_state(&ctx);
    let session = Session::new(crate::session::SESSION_MODEL);
    let settings = provider::Settings::load(&ctx.config).map_err(|e| e.to_string());
    let home = home(&ctx, "payments", &graph, &session, false, &[], &settings);

    // Not the `solo` prefix: whether this machine is signed in is the
    // machine's business, and a test that fails on the developer's account
    // tells nobody anything. What the brief must always say is which
    // session it opened.
    assert!(
        home.identity.contains("session \"payments\""),
        "{}",
        home.identity
    );

    let vault = home.facts.iter().find(|fact| fact.label == "vault");
    let vault = vault.expect("the vault row is always there");
    assert_eq!(vault.value, "not initialized");
    assert_eq!(vault.state, HomeState::Missing);

    // A briefing that only lists prerequisites tells a new person the
    // product does not work yet.
    assert!(
        home.steps.iter().any(|step| step.runnable),
        "{:?}",
        home.steps
    );
    assert!(
        home.steps.iter().any(|step| step.command == "/vault init"),
        "{:?}",
        home.steps
    );
}

#[test]
fn first_run_home_keeps_only_workspace_actions() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let graph = graph_state(&ctx);
    let session = Session::new(crate::session::SESSION_MODEL);
    let settings = provider::Settings::load(&ctx.config).map_err(|e| e.to_string());
    let fresh = home(&ctx, "first", &graph, &session, true, &[], &settings);
    assert!(fresh.steps.len() <= 4, "{:?}", fresh.steps);
    assert!(
        fresh
            .steps
            .iter()
            .all(|step| step.command != "/doctor" && step.command != "/login")
    );
    assert!(fresh.invitation.is_none());
}

#[test]
fn the_team_section_reports_the_account_before_the_board() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());

    // No account: one actionable row, not a sentence that ends the
    // thought.
    let signed_out = team_updates(&ctx, None, false, &[]);
    assert_eq!(signed_out.len(), 1);
    assert_eq!(signed_out[0].command.as_deref(), Some("/login"));
    assert!(signed_out[0].text.contains("sign in"), "{signed_out:?}");

    // The first launch has no team section at all.
    assert!(team_updates(&ctx, None, true, &[]).is_empty());

    let member = crate::auth::Identity {
        email: "a@example.com".into(),
        org_name: "astrivya".into(),
        role: "member".into(),
    };
    let personal = crate::auth::Identity {
        org_name: String::new(),
        ..member.clone()
    };
    let solo = team_updates(&ctx, Some(&personal), false, &[]);
    assert_eq!(solo[0].command.as_deref(), Some("/teams"));
    assert!(solo[0].text.contains("create a team"), "{solo:?}");

    // A member with no board yet gets the two rows that open one; there is
    // nothing to date, so this is the empty state, not an empty table.
    let empty = team_updates(&ctx, Some(&member), false, &[]);
    assert_eq!(empty.len(), 2);
    assert!(empty.iter().all(|row| row.age.is_empty()));
    assert_eq!(empty[0].command.as_deref(), Some("/teams tasks"));
    assert_eq!(empty[1].command.as_deref(), Some("/teams inbox"));

    // A cloud row needs no local board file, and it is not replaced by the
    // two empty-state actions.
    let remote_row = TeamUpdate {
        age: "just now".into(),
        actor: "sam".into(),
        text: "Finished a session on gpt".into(),
        unread: false,
        command: Some("/teams".into()),
        at: 1,
    };
    let remote_only = team_updates(
        &ctx,
        Some(&member),
        false,
        std::slice::from_ref(&remote_row),
    );
    assert_eq!(remote_only.len(), 1, "{remote_only:?}");
    assert_eq!(remote_only[0].command.as_deref(), Some("/teams"));

    // A message and a task become dated updates, newest first and bounded.
    std::fs::create_dir_all(&ctx.home).unwrap();
    let coord = memnoth_coord::Coord::open(&ctx.coord_path()).unwrap();
    let session = coord.join("sam", 1, "/w").unwrap();
    coord
        .send_message(&session, None, "review src/api.rs")
        .unwrap();
    coord.task_create("fix the parser", "", None).unwrap();

    let rows = team_updates(&ctx, Some(&member), false, &[]);
    assert!(!rows.is_empty() && rows.len() <= 3, "{rows:?}");
    assert!(rows.iter().all(|row| !row.age.is_empty()), "{rows:?}");
    assert!(
        rows.iter().any(|row| row.text.contains("review src/api.rs")
            && row.unread
            && row.actor == "sam"
            && row.command.as_deref() == Some("/teams inbox")),
        "the unread message names its sender and opens the inbox: {rows:?}"
    );
    assert!(
        rows.iter().any(|row| row.text.contains("fix the parser")
            && row.actor == "board"
            && row.command.as_deref() == Some("/teams tasks")),
        "an unclaimed task names the board and opens it: {rows:?}"
    );

    // Remote and local rows share one time-ordered feed, newest first.
    let mut newest = remote_row;
    newest.at = now_ms();
    let merged = team_updates(&ctx, Some(&member), false, &[newest]);
    assert!(merged.len() <= 3, "{merged:?}");
    assert_eq!(merged[0].command.as_deref(), Some("/teams"), "{merged:?}");
}

#[test]
fn a_cloud_row_names_the_actor_and_opens_the_team_directory() {
    let at = chrono::DateTime::parse_from_rfc3339("2026-12-01T09:00:00Z")
        .unwrap()
        .timestamp_millis();
    let row = team_update_from_remote(
        memnoth_cloud_client::UpdateItem {
            kind: "session".into(),
            what: "Finished a session on gpt".into(),
            who: "sam@example.com".into(),
            at: "2026-12-01T09:00:00Z".into(),
        },
        at + 120_000,
    );
    assert_eq!(row.actor, "sam");
    assert_eq!(row.at, at);
    assert_eq!(row.command.as_deref(), Some("/teams"));
    assert!(row.text.contains("Finished a session"), "{row:?}");
    assert!(!row.age.is_empty(), "{row:?}");
}

#[test]
fn the_context_pane_reports_tokens_and_the_estimated_cost() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut session = Session::new("claude-sonnet-4-5");
    assert!(
        context_pane(&ctx, &session).contains("no model turns yet"),
        "a fresh session says so instead of showing zeroes"
    );

    // 1.2M in at $3/Mtok plus 0.4M out at $15/Mtok is $9.60.
    session.account(1_200_000, 400_000);
    session.record_receipt(receipt(1_200_000, 400_000, Some(9_600_000)));

    let pane = context_pane(&ctx, &session);
    assert!(pane.contains("1 turn(s)"), "{pane}");
    assert!(pane.contains("~$9.60"), "{pane}");
    assert!(pane.contains("estimate"), "{pane}");
}

#[test]
fn an_unpriced_turn_is_reported_as_unknown_rather_than_free() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut session = Session::new("some-local-model");
    session.account(10, 5);
    session.record_receipt(receipt(10, 5, None));

    let pane = context_pane(&ctx, &session);
    assert!(pane.contains("cost unknown"), "{pane}");
    assert!(!pane.contains("$0.00"), "{pane}");
}

#[test]
fn an_older_turn_is_priced_from_the_rate_in_force() {
    // Receipts written before a model had a price carry no `cost_micros`.
    // The rate is still known, so the bill is shown rather than leaving the
    // conversation permanently "cost unknown".
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut session = Session::new("claude-sonnet-4-5");
    session.account(1_000_000, 0);
    session.record_receipt(receipt(1_000_000, 0, None));

    let pane = context_pane(&ctx, &session);
    assert!(pane.contains("~$3.00 (estimate)"), "{pane}");
    assert!(
        spend_line(&ctx, &session).contains("~$3.00"),
        "{}",
        spend_line(&ctx, &session)
    );
}

#[test]
fn a_configured_rate_prices_an_older_turn_on_that_model() {
    // `[provider]` is what this deployment actually pays, so it outranks the
    // published list price for the model it was written for.
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(dir.path());
    ctx.config.provider = Some(crate::provider::ProviderConfig {
        model: Some("claude-sonnet-4-5".to_string()),
        input_per_mtok: Some(1.0),
        output_per_mtok: Some(2.0),
        ..Default::default()
    });
    let mut session = Session::new("claude-sonnet-4-5");
    session.account(1_000_000, 0);
    session.record_receipt(receipt(1_000_000, 0, None));

    let pane = context_pane(&ctx, &session);
    assert!(pane.contains("~$1.00 (estimate)"), "{pane}");
    assert!(
        spend_line(&ctx, &session).contains("~$1.00"),
        "{}",
        spend_line(&ctx, &session)
    );
}

#[test]
fn a_free_model_says_free_rather_than_asking_for_rates() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut session = Session::new("kilo-auto/free");
    session.account(6_000, 228);
    session.record_receipt(receipt(6_000, 228, None));

    let pane = context_pane(&ctx, &session);
    assert!(pane.contains("free"), "{pane}");
    assert!(!pane.contains("cost unknown"), "{pane}");
    assert!(
        spend_line(&ctx, &session).ends_with("free"),
        "{}",
        spend_line(&ctx, &session)
    );
}

#[test]
fn a_background_job_asks_the_same_question_as_a_foreground_one() {
    // The rail used to start whatever it was given. A job is a process with
    // the person's permissions, so it asks first — and the box has to know
    // the answer puts it on the rail, not in the transcript.
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut app = App::new("s", false);
    run_tasks(
        &mut app,
        &ctx,
        TasksCommand::Run("rm -rf build".to_string()),
    );
    let pending = app.pending_shell.expect("a destructive job asks first");
    assert!(pending.background, "yes starts a job, not a foreground run");
    assert!(
        pending.prompt().contains("background job"),
        "{}",
        pending.prompt()
    );
    assert!(
        app.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get("job-1")
            .is_none(),
        "nothing started unapproved"
    );
}

#[test]
fn a_denied_command_never_becomes_a_job() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let mut app = App::new("s", false);
    run_tasks(
        &mut app,
        &ctx,
        TasksCommand::Run("sudo rm -rf /tmp/x".to_string()),
    );
    let last = app.entries.last().expect("a line saying why");
    assert!(format!("{last:?}").contains("denied"), "{last:?}");
    assert!(app.pending_shell.is_none(), "a deny is not a question");
    assert!(
        app.jobs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get("job-1")
            .is_none()
    );
}

#[test]
fn the_activity_strip_names_this_session_and_the_conversations_beside_it() {
    // A home screen with no activity on it is a header: the strip is the
    // only row that says the tool has been used.
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let store = SessionStore::new(&ctx.sessions_dir);
    let mut other = store.create("payments").unwrap();
    store
        .record(
            &mut other,
            "index the payments service",
            "indexed 412 files",
        )
        .unwrap();

    let mut session = Session::new("claude-sonnet-4-5");
    session.id = "session".to_string();
    session.messages.push(memnoth_session::Message::new(
        Role::User,
        "why does the retry cap reset after a restart",
    ));

    let rows = recent_activity(&ctx, "session", &session);
    assert!(rows.len() <= 3, "{rows:?}");
    assert!(rows.iter().any(|row| row.contains("payments")), "{rows:?}");
    assert!(
        rows.iter().any(|row| row.contains("this session")),
        "{rows:?}"
    );
}

/// One keystroke through the real key handler, which is where the dropdown
/// and the prompt agree or disagree.
fn press(app: &mut App, code: KeyCode) {
    handle_key(
        app,
        KeyEvent::new(code, KeyModifiers::NONE),
        std::path::Path::new("."),
    );
}

/// One keystroke with Alt held: the agent key layer.
fn press_alt(app: &mut App, code: KeyCode) {
    handle_key(
        app,
        KeyEvent::new(code, KeyModifiers::ALT),
        std::path::Path::new("."),
    );
}

#[test]
fn alt_a_opens_the_deck_and_alt_t_the_trace_without_typing() {
    let mut app = App::new("s", false);
    let empty = format!("{:?}", app.overlay_stack);

    press_alt(&mut app, KeyCode::Char('a'));
    let after_deck = format!("{:?}", app.overlay_stack);
    assert_ne!(empty, after_deck, "alt-a opens the agent deck");

    press_alt(&mut app, KeyCode::Char('t'));
    let after_trace = format!("{:?}", app.overlay_stack);
    assert_ne!(after_deck, after_trace, "alt-t stacks the trace");

    // Neither key is a letter: the prompt is unchanged, so a chord cannot
    // half-open a screen and half-type a message.
    assert!(app.input.is_empty(), "{:?}", app.input);
}

#[test]
fn ctrl_digits_switch_surfaces_and_name_the_focus_owner() {
    let mut app = App::new("s", false);
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('3'), KeyModifiers::CONTROL),
        std::path::Path::new("."),
    );
    assert_eq!(app.surface, crate::tui::surface::Surface::Agents);
    // The status line names the owner the surface calls itself: "agent",
    // not the surface's plural title.
    assert_eq!(app.focus_owner, "agent");
    assert!(app.input.is_empty(), "a surface key is not a character");
}

#[test]
fn a_slash_opens_the_dropdown_and_the_arrows_walk_it() {
    let mut app = App::new("s", false);
    press(&mut app, KeyCode::Char('/'));
    assert!(app.slash.is_open(), "a slash lists the commands");

    let first = app.slash.selected_index();
    press(&mut app, KeyCode::Down);
    assert_ne!(
        app.slash.selected_index(),
        first,
        "down moves the highlight, not the history"
    );
    press(&mut app, KeyCode::Up);
    assert_eq!(app.slash.selected_index(), first, "up comes back");

    // Navigating the list must never run the line it describes.
    assert_eq!(app.input, "/");
    assert!(!app.pending_submit);
}

#[test]
fn tab_fills_the_prompt_and_enter_runs_it() {
    let mut app = App::new("s", false);
    for ch in "/help".chars() {
        press(&mut app, KeyCode::Char(ch));
    }

    press(&mut app, KeyCode::Tab);
    assert_eq!(app.input, "/help", "the pick lands in the prompt");
    assert!(!app.pending_submit, "a completion key never runs the line");
    assert!(!app.slash.is_open(), "the pick closes the list");

    press(&mut app, KeyCode::Enter);
    assert!(app.pending_submit, "enter on a finished line runs it");
}

/// `/onboarding` is the way back to the first-run tour. It has to be in the
/// dropdown — a command only the parser knows is unreachable in practice —
/// and it opens the tour instead of landing an error line in the transcript.
#[test]
fn onboarding_is_offered_and_opens_the_tour() {
    assert!(
        matches!(parse_line("/onboarding"), Parsed::Onboarding),
        "/onboarding must parse with no arguments"
    );
    assert!(
        crate::tui::overlays::command_rows::palette_items()
            .iter()
            .any(|item| item.command == "/onboarding"),
        "the `/` dropdown must offer /onboarding"
    );

    let mut app = App::new("s", false);
    for ch in "/onboarding".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    assert_eq!(app.input, "/onboarding", "the line is in the prompt");

    // `create_overlay` plus `push`, not `open_overlay`: `show()` is the
    // tour's own no-I/O entry point, while `on_open` reads the provider
    // ladder out of the machine's credential store. The mapping from the
    // kind to the overlay is the same one `open_overlay` uses.
    app.overlay_stack.push(crate::tui::overlays::create_overlay(
        crate::tui::overlays::OverlayKind::Onboarding,
    ));
    assert!(
        app.overlay_stack
            .top_is(crate::tui::overlays::OverlayKind::Onboarding),
        "the tour is the screen in front of the person"
    );
}

/// ctrl-g, which the shared `press` helper cannot express (it sends no
/// modifiers).
fn press_ctrl(app: &mut App, ch: char) {
    handle_key(
        app,
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
        std::path::Path::new("."),
    );
}

#[test]
fn shift_enter_adds_a_line_instead_of_sending() {
    let mut app = App::new("s", false);
    app.input = "first line".to_string();
    app.cursor = app.input.chars().count();
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        std::path::Path::new("."),
    );
    assert_eq!(app.input, "first line\n");
    assert!(!app.pending_submit, "shift-enter is an edit, not a send");
}

#[test]
fn up_and_down_move_between_prompt_lines_and_keep_the_column() {
    let mut app = App::new("s", false);
    app.remember_history("old prompt");
    app.input = "alpha\nbeta gamma\nzeta".to_string();
    // Column 3 of the second line ("beta gamma").
    app.cursor = 6 + 3;

    press(&mut app, KeyCode::Up);
    assert_eq!(
        app.input, "alpha\nbeta gamma\nzeta",
        "the text is untouched"
    );
    assert_eq!(app.cursor, 3, "same column on the first line");
    assert_eq!(app.history_pos, None, "climbing lines is not history");
    assert!(!app.pending_submit, "moving the caret never sends");

    press(&mut app, KeyCode::Down);
    assert_eq!(app.cursor, 6 + 3, "down comes back to the same column");
    assert_eq!(app.history_pos, None);
    assert!(!app.pending_submit);

    // A column past the end of a shorter line clamps to that line's end.
    app.input = "short\na much longer line".to_string();
    app.cursor = app.input.chars().count();
    press(&mut app, KeyCode::Up);
    assert_eq!(app.cursor, 5, "the end of the shorter first line");
    assert_eq!(app.input, "short\na much longer line");
}

#[test]
fn up_on_the_first_line_recalls_history_and_down_returns_to_the_draft() {
    let mut app = App::new("s", false);
    app.remember_history("first prompt");
    app.remember_history("second prompt");
    app.input = "draft line one\ndraft line two".to_string();
    app.cursor = 5;

    press(&mut app, KeyCode::Up);
    assert_eq!(app.input, "second prompt", "up on line one recalls history");
    assert_eq!(app.cursor, "second prompt".chars().count());
    assert!(!app.pending_submit, "recall never sends");

    press(&mut app, KeyCode::Up);
    assert_eq!(app.input, "first prompt");
    press(&mut app, KeyCode::Up);
    assert_eq!(app.input, "first prompt", "the oldest prompt is the stop");

    press(&mut app, KeyCode::Down);
    assert_eq!(app.input, "second prompt");
    press(&mut app, KeyCode::Down);
    assert_eq!(
        app.input, "draft line one\ndraft line two",
        "the draft returns"
    );
    assert_eq!(app.history_pos, None);
    assert!(!app.pending_submit, "walking history never sends");
}

#[test]
fn down_from_the_first_line_moves_into_the_next_line_not_history() {
    let mut app = App::new("s", false);
    app.remember_history("old prompt");
    app.input = "one\ntwo".to_string();
    app.cursor = 1;

    press(&mut app, KeyCode::Down);
    assert_eq!(app.input, "one\ntwo", "down inside the draft edits nothing");
    assert_eq!(app.cursor, 5, "column 1 of the second line");
    assert_eq!(
        app.history_pos, None,
        "down inside the draft is not history"
    );
    assert!(!app.pending_submit);

    press(&mut app, KeyCode::Up);
    assert_eq!(app.cursor, 1, "up returns to column 1 of the first line");
    assert_eq!(app.input, "one\ntwo");
    assert_eq!(app.history_pos, None);
}

#[test]
fn a_recalled_multiline_prompt_can_be_edited_with_the_arrows() {
    let mut app = App::new("s", false);
    app.remember_history("old\nlines");
    app.input.clear();
    app.cursor = 0;

    press(&mut app, KeyCode::Up);
    assert_eq!(app.input, "old\nlines");
    assert_eq!(app.cursor, 9, "recall puts the caret at the end");

    press(&mut app, KeyCode::Up);
    assert_eq!(app.cursor, 3, "up climbs to the end of the shorter line");
    assert_eq!(app.input, "old\nlines", "the recalled prompt stays put");

    press(&mut app, KeyCode::Down);
    assert_eq!(app.cursor, 7, "down keeps column 3 on the second line");
    press(&mut app, KeyCode::Down);
    assert_eq!(
        app.input, "",
        "down past the newest prompt restores the draft"
    );
    assert_eq!(app.history_pos, None);
    assert!(!app.pending_submit, "arrow keys never submit");
}

#[test]
fn empty_prompt_o_toggles_the_newest_card() {
    let mut app = App::new("s", false);
    app.start_tool_call("c1", "edit_file");
    app.append_tool_input("c1", r#"{"path":"a.rs","old":"x","new":"y"}"#);
    app.finish_tool_call("c1", "edited a.rs", None);
    assert!(
        app.expanded_tools.contains(&0),
        "an edit card starts expanded"
    );
    let root = std::path::Path::new(".");

    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        root,
    );
    assert!(!app.expanded_tools.contains(&0), "o folds the newest card");
    assert!(app.input.is_empty(), "o did not type");
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        root,
    );
    assert!(app.expanded_tools.contains(&0), "o opens it again");

    // With a draft standing, o means what it always meant.
    app.input = "draft".to_string();
    app.cursor = 5;
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE),
        root,
    );
    assert_eq!(app.input, "drafto", "o types into a draft");
    assert!(
        app.expanded_tools.contains(&0),
        "and does not fold the card"
    );
}

#[test]
fn an_enter_stripped_of_shift_inserts_a_line_instead_of_sending() {
    let mut app = App::new("s", false);
    app.input = "first line".to_string();
    app.cursor = app.input.chars().count();
    // What Windows Terminal delivers for Shift+Enter: the same bare Enter
    // as the sending chord, with the modifier lost on the way to ConPTY.
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let restored = enter_with_physical_shift(enter, true);
    assert!(
        restored.modifiers.contains(KeyModifiers::SHIFT),
        "the held Shift is put back on the event"
    );
    handle_key(&mut app, restored, std::path::Path::new("."));
    assert_eq!(app.input, "first line\n", "the new line is under the old");
    assert!(!app.pending_submit, "shift-enter never sends");

    // A chord the terminal did report is never second-guessed, and Shift
    // that is not held leaves Enter the send it always was.
    let alt = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
    assert_eq!(enter_with_physical_shift(alt, true), alt);
    assert_eq!(enter_with_physical_shift(enter, false), enter);
}

#[test]
fn every_shape_a_newline_enter_takes_is_an_edit() {
    // A Windows terminal has no Shift flag to put on Enter, so the chord
    // arrives as one of these: the modifier in the record, the literal LF
    // a rebinding sends (ConPTY hands it back as Ctrl+Enter), or text.
    let chords = [
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('\n'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Char('\r'), KeyModifiers::NONE),
    ];
    for key in chords {
        let mut app = App::new("s", false);
        app.input = "first".to_string();
        app.cursor = 5;
        handle_key(&mut app, key, std::path::Path::new("."));
        assert_eq!(app.input, "first\n", "{key:?} adds a line");
        assert!(!app.pending_submit, "{key:?} never sends");
    }

    // Enter alone still sends.
    let mut app = App::new("s", false);
    app.input = "first".to_string();
    app.cursor = 5;
    handle_key(
        &mut app,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        std::path::Path::new("."),
    );
    assert!(app.pending_submit);

    // Alt+Enter is the newline when idle and keeps steering a running turn.
    let mut idle = App::new("s", false);
    idle.input = "first".to_string();
    idle.cursor = 5;
    handle_key(
        &mut idle,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        std::path::Path::new("."),
    );
    assert_eq!(idle.input, "first\n");
    assert!(!idle.pending_submit);

    let mut busy = App::new("s", false);
    busy.busy = true;
    busy.input = "first".to_string();
    busy.cursor = 5;
    handle_key(
        &mut busy,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT),
        std::path::Path::new("."),
    );
    assert_eq!(
        busy.input, "first",
        "alt-enter steers, not edits, while busy"
    );
    assert!(busy.steer_next);
}

#[test]
fn ctrl_g_runs_the_fix_the_header_names() {
    let mut app = App::new("s", false);
    app.graph_attention = Some(Attention {
        label: "graph not indexed".to_string(),
        fix: "/kg index".to_string(),
    });
    press_ctrl(&mut app, 'g');
    assert_eq!(app.input, "/kg index", "the fix lands in the prompt");
    assert!(app.pending_submit, "and runs the way a typed line does");
}

#[test]
fn ctrl_g_leaves_a_half_written_line_alone() {
    let mut app = App::new("s", false);
    app.graph_attention = Some(Attention {
        label: "graph not indexed".to_string(),
        fix: "/kg index".to_string(),
    });
    app.input = "/vau".to_string();
    press_ctrl(&mut app, 'g');
    assert_eq!(app.input, "/vau", "typing is never overwritten");
    assert!(!app.pending_submit, "and nothing runs unasked");
}

#[test]
fn esc_ends_a_pending_sign_in_only_when_the_prompt_has_nothing_for_it() {
    // Nothing typed, no turn, no brief: the wait is the thing in front of
    // you, and esc is the key that cancels what is in front of you.
    let mut app = App::new("s", false);
    app.login_busy = true;
    press(&mut app, KeyCode::Esc);
    assert!(
        app.login_cancel.load(std::sync::atomic::Ordering::Relaxed),
        "the wait was asked to stop"
    );

    // A half-typed line owns esc: it clears the line and leaves the sign-in
    // alone, which `/login` still cancels.
    let mut app = App::new("s", false);
    app.login_busy = true;
    app.input = "fix the parser".to_string();
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.input, "", "esc still clears the line");
    assert!(
        !app.login_cancel.load(std::sync::atomic::Ordering::Relaxed),
        "a line in the prompt means the wait keeps going"
    );
}

#[test]
fn receipts_name_the_preset_not_the_wire_shape() {
    let mut settings = provider::Settings {
        kind: provider::Kind::OpenAi,
        model: "test".to_string(),
        base_url: "https://example.test".to_string(),
        max_tokens: 32,
        api_key: None,
        auth_style: provider::AuthStyle::Bearer,
        keyless: false,
        headers: std::collections::BTreeMap::new(),
        models_endpoint: None,
        allow_local_network: false,
        pricing: None,
        provider_name: Some("opencode-console".to_string()),
        temperature: None,
        top_p: None,
        reasoning_effort: None,
        reasoning_efforts: Vec::new(),
        context_window_override: None,
        key_source: None,
    };
    assert_eq!(receipt_provider_id(&settings), "opencode-console");
    settings.provider_name = Some("opencode-go".to_string());
    assert_eq!(receipt_provider_id(&settings), "opencode-go");
    assert_ne!(
        receipt_provider_id(&settings),
        settings.kind.name(),
        "the wire shape cannot identify a gateway lane"
    );
    settings.provider_name = None;
    assert_eq!(receipt_provider_id(&settings), "openai");
}

#[test]
fn esc_clears_the_filter_before_closing_the_dropdown() {
    let mut app = App::new("s", false);
    for ch in "/vau".chars() {
        press(&mut app, KeyCode::Char(ch));
    }
    assert!(app.slash.is_open());

    // First esc removes the typed filter but keeps the list open.
    press(&mut app, KeyCode::Esc);
    assert!(app.slash.is_open(), "the first esc must clear, not close");
    assert_eq!(app.input, "/", "the filter should be gone, the slash kept");

    // Second esc closes the list and leaves the line alone.
    press(&mut app, KeyCode::Esc);
    assert!(!app.slash.is_open());
    assert_eq!(app.input, "/", "closing the list must not clear the line");
}

/// One key through the paste detector at an explicit moment, falling
/// through to the real key handler exactly as the event loop does. Returns
/// true when the paste detector claimed the key.
fn paste_at(app: &mut App, burst: &mut PasteBurst, code: KeyCode, at_ms: u64) -> bool {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    if paste_burst_edit(
        app,
        burst,
        key,
        Instant::now() + Duration::from_millis(at_ms),
        true,
    ) {
        return true;
    }
    handle_key(app, key, std::path::Path::new("."));
    false
}

#[test]
fn a_pasted_line_lands_in_the_composer_and_never_sends() {
    let mut app = App::new("s", false);
    let mut burst = PasteBurst::default();
    // What Windows delivers for a copied line: one key per character, then
    // the clipboard's CRLF as a literal `\r` and a real `Enter`.
    for (step, ch) in "pasted text".chars().enumerate() {
        assert!(
            !paste_at(&mut app, &mut burst, KeyCode::Char(ch), step as u64 * 4),
            "{ch:?} is text, not a paste event"
        );
    }
    assert!(paste_at(&mut app, &mut burst, KeyCode::Char('\r'), 60));
    assert!(paste_at(&mut app, &mut burst, KeyCode::Enter, 64));
    assert_eq!(
        app.input, "pasted text\n\n",
        "both halves of CRLF stay text"
    );
    assert!(
        !app.pending_submit,
        "a pasted newline is an edit, never a send"
    );

    // Once the keys stop, the clipboard's trailing newline goes too.
    burst.settle(&mut app, Instant::now() + Duration::from_millis(300));
    assert_eq!(app.input, "pasted text", "the copied line, not its Enter");
    assert!(!app.pending_submit);

    // A human Enter after the paste is the deliberate send it always was.
    assert!(!paste_at(&mut app, &mut burst, KeyCode::Enter, 900));
    assert!(app.pending_submit, "enter on a finished paste runs it");
    assert_eq!(app.input, "pasted text", "nothing was sent before that");
}

#[test]
fn typing_at_a_human_pace_keeps_enter_a_send() {
    let mut app = App::new("s", false);
    let mut burst = PasteBurst::default();
    for (step, ch) in "fix it".chars().enumerate() {
        assert!(!paste_at(
            &mut app,
            &mut burst,
            KeyCode::Char(ch),
            step as u64 * 200
        ));
    }
    // 200 ms between keys is a person, so Enter after a word is a send.
    assert!(!paste_at(&mut app, &mut burst, KeyCode::Enter, 1_400));
    assert!(app.pending_submit);
}

#[test]
fn a_pasted_block_keeps_its_inner_lines_and_drops_the_absent_tail() {
    let mut app = App::new("s", false);
    let mut burst = PasteBurst::default();
    // "one\ntwo\r\n": the newline between the lines is content; the one
    // after the last line is the clipboard's, and it is not.
    for (step, ch) in "one".chars().enumerate() {
        paste_at(&mut app, &mut burst, KeyCode::Char(ch), step as u64 * 3);
    }
    assert!(paste_at(&mut app, &mut burst, KeyCode::Char('\n'), 12));
    for (step, ch) in "two".chars().enumerate() {
        paste_at(
            &mut app,
            &mut burst,
            KeyCode::Char(ch),
            18 + step as u64 * 3,
        );
    }
    assert!(paste_at(&mut app, &mut burst, KeyCode::Char('\r'), 30));
    assert!(paste_at(&mut app, &mut burst, KeyCode::Enter, 33));
    burst.settle(&mut app, Instant::now() + Duration::from_millis(400));
    assert_eq!(app.input, "one\ntwo", "inner newlines stay");
    assert!(!app.pending_submit, "pasting never sends");
}

#[test]
fn a_terminal_that_reports_paste_never_has_its_keys_guessed() {
    let mut app = App::new("s", false);
    let mut burst = PasteBurst::default();
    let at = Instant::now();
    // What a PTY or a bracketed-paste terminal delivers for a scripted
    // slash command: every key, then Enter, with no human pace at all.
    for (step, ch) in "/usage".chars().enumerate() {
        let key = KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
        assert!(!paste_burst_edit(
            &mut app,
            &mut burst,
            key,
            at + Duration::from_millis(step as u64),
            false
        ));
    }
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        !paste_burst_edit(
            &mut app,
            &mut burst,
            enter,
            at + Duration::from_millis(7),
            false
        ),
        "Enter after fast keys is a send where the terminal reports paste"
    );
}

#[test]
fn a_lone_fast_character_before_enter_does_not_eat_the_send() {
    let mut app = App::new("s", false);
    let mut burst = PasteBurst::default();
    assert!(!paste_at(&mut app, &mut burst, KeyCode::Char('x'), 0));
    // One fast key is a keystroke, not a paste: Enter still sends.
    assert!(!paste_at(&mut app, &mut burst, KeyCode::Enter, 10));
    assert_eq!(app.input, "x");
    assert!(app.pending_submit, "a short run never swallows the Enter");
}
#[test]
fn a_live_compaction_replaces_history_saves_its_loss_chain_and_settles_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path().join("sessions"));
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    two_turns(&mut app, &mut session);
    store.save(&session).unwrap();

    let summary = "## Summary\n\n- kept `src/a.rs` exact".to_string();
    let compacted = crate::tui::commands::compact::build_compacted(
        &session,
        &summary,
        crate::tui::commands::compact::KEEP_TAIL,
    );
    let loss = crate::compaction_loss::record_from_manual(
        &session.id,
        "tui",
        &session.messages,
        &summary,
        crate::tui::commands::compact::KEEP_TAIL,
        None,
        u64::try_from(crate::session::now_ms()).unwrap_or(0),
        false,
    );
    let before = session.messages.len();
    let kept = compacted.messages.len().saturating_sub(1);
    let now = crate::session::now_ms();
    app.push(EntryRole::User, "/compact");
    app.push(EntryRole::Compaction, String::new());
    if let Some(entry) = app.entries.last_mut() {
        entry.live = true;
        entry.at_ms = now;
        entry.tool_detail = Some(format!("summarizing {before} messages"));
    }
    app.running_verb = Some("/compact".to_string());
    let task = crate::tui::commands::compact::TuiCompaction {
        summary: summary.clone(),
        messages: compacted.messages,
        input_tokens: 790_300,
        output_tokens: 3_100,
        input_estimated: false,
        output_estimated: false,
        context_after: 640,
        before_messages: before,
        kept_messages: kept,
        loss,
        checkpoint_seq: 1,
        checkpoint_name: "before compact".to_string(),
        checkpoint_snapshot: "snapshot".to_string(),
        elapsed_ms: 1_200,
    };
    finish_compaction(&mut app, &store, &mut session, task);
    assert!(app.running_verb.is_none());
    assert_eq!(session.messages.len(), 3, "summary plus the last two kept");
    assert_eq!(session.messages[0].role, Role::System);
    assert!(session.messages[0].content.contains("src/a.rs"));
    assert_eq!(session.compaction_losses().len(), 1);
    let records = crate::compaction_loss::records_from_session(&session).unwrap();
    assert_eq!(records[0].surface, "tui");
    assert_eq!(
        crate::compaction_loss::records_from_session(&store.load_or_create("s").unwrap().0)
            .unwrap()
            .len(),
        1,
        "the loss chain is saved beside the compacted messages"
    );
    let saved = store.load_or_create("s").unwrap().0;
    assert_eq!(saved.messages.len(), 3);
    let card = app
        .entries
        .iter()
        .find(|entry| entry.role == EntryRole::Compaction)
        .expect("card");
    assert!(!card.live);
    assert_eq!(card.text, summary);
    assert_eq!(card.stats.as_deref(), Some("790.3k in · 3.1k out"));
    assert_eq!(card.duration_ms, Some(1_200));
    assert_eq!(app.context_window_used, Some(640));
    assert_eq!(app.context_compaction_used, Some(("s".to_string(), 640)));
}

#[test]
fn compact_is_offered_in_the_command_palette() {
    assert!(
        crate::tui::overlays::command_rows::palette_items()
            .iter()
            .any(|item| item.command == "/compact"),
        "the `/` dropdown must offer /compact"
    );
    assert!(matches!(
        parse_line("/compact"),
        Parsed::Run(crate::cli::Verb::Compact(_))
    ));
}

#[test]
fn session_smoke_palette_help_and_preferences() {
    use crate::tui::overlays::OverlayKind;
    use ratatui::backend::TestBackend;

    let _guard = crate::tui::theme::palette_test_guard();
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, _) = store.load_or_create("smoke").unwrap();
    let mut app = App::new("smoke", false);
    app.config_path = ctx.config_path.clone();
    app.config = ctx.config.clone();
    let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();

    let mut enter = |app: &mut App, text: &str| {
        for ch in text.chars() {
            press(app, KeyCode::Char(ch));
        }
        press(app, KeyCode::Enter);
        assert!(std::mem::take(&mut app.pending_submit), "submit {text}");
        assert!(submit(app, &ctx, &store, &mut session).is_none());
    };

    enter(&mut app, "/palette");
    assert_eq!(app.input, "/");
    assert!(app.slash.is_open());
    let first = app.slash.selected_index();
    press(&mut app, KeyCode::Down);
    assert_ne!(app.slash.selected_index(), first);
    press(&mut app, KeyCode::Up);
    assert_eq!(app.slash.selected_index(), first);

    // The palette leaves the opening slash in the composer.
    enter(&mut app, "help");
    assert!(app.overlay_stack.top_is(OverlayKind::Help));
    terminal.draw(|frame| ui::draw(frame, &mut app)).unwrap();
    let help_is_visible = terminal.backend().buffer().content.chunks(100).any(|row| {
        row.iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
            .contains("previous/next input")
    });
    assert!(help_is_visible, "the help overlay must draw its bindings");
    key_through_overlay_dispatch(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert!(!app.overlay_stack.has_overlay());

    enter(&mut app, "/theme high-contrast");
    enter(&mut app, "/screen-reader plain");
    assert_eq!(app.theme, crate::tui::app::Theme::HighContrast);
    assert_eq!(app.screen_reader, crate::tui::app::ScreenReaderMode::Plain);
    let saved = Config::load(&ctx.config_path).unwrap().ui.unwrap();
    assert_eq!(saved.theme.as_deref(), Some("high-contrast"));
    assert_eq!(saved.screen_reader.as_deref(), Some("plain"));
}

/// Offered commands that only read, but not in a way a test may repeat.
const READS_NOT_RUN: &[(&str, &str)] = &[
    ("/login", "opens a browser"),
    ("/kg viz", "opens a browser"),
    ("/open", "opens a browser"),
    ("/mcp doctor", "starts MCP servers"),
    ("/mcp test", "starts MCP servers"),
    ("/doctor", "starts MCP servers"),
    ("/ask", "calls a model"),
    ("/btw", "calls a model"),
    ("/delegate", "calls a model"),
    ("/compact", "calls a model"),
    ("/recap", "calls a model"),
    ("/import supermemory", "calls another service"),
    ("/connect", "looks up saved provider keys"),
    ("/model", "looks up saved provider keys"),
    ("/models", "looks up saved provider keys"),
    ("/onboarding", "looks up saved provider keys"),
    ("/sandbox test", "runs a program"),
    ("/quit", "ends the session"),
    ("/schema", "quotes every command's description"),
    ("/docs", "quotes every command's description"),
    ("@file", "a prompt, not a command"),
];

/// Offered commands that write only inside the test's own folder.
const WRITES_RUN: &[&str] = &[
    "/vault init",
    "/vault remember",
    "/kg index",
    "/mcp apply",
    "/mcp watch",
    "/mcp restart",
    "/config set",
    "/audit export",
    "/receipt write",
    "/worktree create",
    "/skills add",
    "/skills run",
    "/cd",
    "/rewind",
    "/mcps",
    "/memory",
    "/init",
    "/theme",
];

/// Offered commands that write somewhere a test must not.
const WRITES_NOT_RUN: &[(&str, &str)] = &[
    ("/mcp remove", "edits the MCP hosts' own config"),
    ("/mcp refresh", "edits the MCP hosts' own config"),
    ("/connect", "looks up saved provider keys"),
    ("/completion install", "edits the shell setup"),
    ("/update", "replaces the installed program"),
    ("/install", "replaces the installed program"),
    ("/setup", "edits the MCP hosts' own config"),
    ("/batch", "calls a model"),
    ("/parallel", "runs a program"),
    ("/sync pause", "changes the cloud sync state"),
    ("/telemetry", "changes a saved consent"),
    ("/privacy", "changes a saved consent"),
    ("/set-theme", "changes the process-wide theme"),
    ("/set-screen-reader", "changes the process-wide display"),
    ("/screen-reader", "changes the process-wide display"),
    ("/worktree finish", "merges a branch"),
    ("/skills edit", "opens an editor"),
    ("/automation", "installs git hooks and workflows"),
    ("/commit-msg", "rewrites a commit message file"),
    ("/demo", "builds a demo vault"),
    ("/projects use", "changes the active project"),
    ("/glossary", "writes the team glossary"),
];

/// Whether `command` is `head`, or `head` followed by more words.
fn starts_with_words(command: &str, head: &str) -> bool {
    command
        .strip_prefix(head)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
}

/// Submit `line` in a fresh session and return everything it answered, or
/// `None` when it is still working.
fn answer_to(line: &str) -> (App, Option<String>) {
    let dir = tempfile::tempdir().unwrap();
    let ctx = context(dir.path());
    std::fs::create_dir_all(&ctx.home).unwrap();
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, _) = store.load_or_create("s").unwrap();
    let mut app = App::new("s", false);
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    app.input = line.into();
    app.cursor = app.input.chars().count();
    let _ = submit(&mut app, &ctx, &store, &mut session);
    let mut answer: String = app
        .entries
        .iter()
        .map(|entry| format!("{}\n", entry.text))
        .collect();
    if app.running_verb.is_some() {
        let Some(done) = verb_answer(&mut app) else {
            return (app, None);
        };
        answer.push_str(&match done.result {
            Ok(outcome) => outcome.text,
            Err(error) => error,
        });
    }
    (app, Some(answer))
}

/// The words a command uses when nothing stands behind it.
fn admits_no_handler(answer: &str) -> bool {
    let answer = answer.to_lowercase();
    [
        "not implemented",
        "not yet implemented",
        "status: not wired",
    ]
    .iter()
    .any(|phrase| answer.contains(phrase))
}

/// The palette is a promise about the answer, not only about the parse: a row
/// can parse, dispatch, and still answer "not implemented". So each offered
/// command is submitted the way a person would, and its answer read.
///
/// Commands that need the network or an account, or that delete, are not run.
/// Neither are the ones listed above with a reason. For those the description
/// is all there is to check.
#[test]
fn no_offered_command_answers_that_it_is_not_implemented() {
    let rows = crate::tui::overlays::command_rows::rows();
    let mut broken = Vec::new();
    let mut unclassified = Vec::new();
    let mut slow = Vec::new();
    let mut ran = 0;
    for row in &rows {
        if admits_no_handler(&row.description) {
            broken.push(format!("{}: {}", row.command, row.description));
            continue;
        }
        let listed = |list: &[(&str, &str)]| {
            list.iter()
                .any(|(head, _)| starts_with_words(&row.command, head))
        };
        let run = match row.risk {
            _ if row.availability == "needs auth" => false,
            "read-only" => !listed(READS_NOT_RUN),
            "writes" => {
                let safe = WRITES_RUN.contains(
                    &crate::tui::overlays::command_rows::insertable(&row.command).as_str(),
                );
                if safe == listed(WRITES_NOT_RUN) {
                    unclassified.push(row.command.as_str());
                }
                safe
            }
            _ => false,
        };
        if !run {
            continue;
        }
        // `<name>` gets a value and `[--flag X]` is left out, as a person
        // filling in the usage would do.
        let line = row
            .command
            .split('[')
            .next()
            .unwrap_or_default()
            .split_whitespace()
            .map(|word| {
                if word.starts_with('<') {
                    "sample"
                } else {
                    word
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        // A refusal is immediate, so a command still working on a slow machine
        // is not one. It does not count as run either.
        let (_, Some(answer)) = answer_to(&line) else {
            slow.push(line);
            continue;
        };
        ran += 1;
        if admits_no_handler(&answer) {
            broken.push(format!("{line}: {answer}"));
        }
    }
    assert!(
        broken.is_empty(),
        "the palette offers commands with no handler; implement them or add \
         them to `NOT_IMPLEMENTED` in command_rows.rs: {broken:#?}"
    );
    assert!(
        unclassified.is_empty(),
        "add each to exactly one of WRITES_RUN and WRITES_NOT_RUN: {unclassified:?}"
    );
    assert!(
        ran > 90,
        "only {ran} of {} rows answered; still working: {slow:?}",
        rows.len()
    );
}

/// `/memory` once answered "not yet implemented" while the palette listed it.
#[test]
fn memory_is_offered_and_answers_from_the_vault() {
    assert!(
        crate::tui::overlays::command_rows::rows()
            .iter()
            .any(|row| row.command == "/memory"),
        "/memory must stay in the palette"
    );
    let (app, _) = answer_to("/memory");
    assert!(app.overlay_stack.has_overlay(), "/memory opens its screen");
    let (_, answer) = answer_to("/memory status");
    let answer = answer.expect("/memory status must answer");
    assert!(answer.contains("vault.db"), "{answer}");
}
