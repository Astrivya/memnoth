fn handle_key(app: &mut App, key: KeyEvent, workspace_root: &Path) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);

    // The second ctrl-c only quits when it follows the first without
    // another key between them, so the disarm is the first thing here —
    // above every early return below. A key claimed by the table, the
    // mode cycle, the brief, the rail or the graph-fix chord is still
    // another key between the two presses, and a stale arm must never
    // turn a later press into a quit. Ctrl-D shares the arm (it sets it
    // while busy, below), so it does not disarm on its way in either.
    let is_ctrl_d = ctrl && matches!(key.code, KeyCode::Char('d'));
    if !is_ctrl_c(&key) && !is_ctrl_d {
        app.ctrl_c_armed = false;
    }

    // The table first: a `/keymap` binding for a surface or an overlay must
    // win over the arms below, which no longer hardcode ctrl+1..8 or
    // alt+a/alt+t — the built-in rows in `keymap.rs` are those bindings now,
    // and unsetting one in the file really unbinds it.
    if handle_keymap_action(app, &key) {
        return;
    }

    // One key, one list. `Shift+Tab` walks every mode — ask, plan, build,
    // debug, review — on the chord Claude Code and Cursor already put in
    // everyone's fingers, so there is nothing new to learn to reach all five.
    // It works while a turn is running too: the change is for the next prompt,
    // never for the turn already in flight, and the transcript says so.
    if key.code == KeyCode::BackTab && !ctrl && !app.overlay_stack.has_overlay() {
        app.set_mode(app.mode.cycle());
        if app.busy {
            app.push(
                EntryRole::Info,
                format!(
                    "mode set to {} · applies from the next prompt",
                    app.mode.heading()
                ),
            );
        }
        return;
    }
    // Ctrl+4 needs no arm here: its built-in row (`surface: memory`) is
    // claimed by `handle_keymap_action` above, which switches to the Memory
    // surface and opens the vault browser — busy or idle, one meaning.
    // Autonomy is a trust setting, not a per-message decision, so it does not
    // get to share the famous key. It keeps a quiet chord, and is otherwise
    // learned where it matters: the approval dialog's "always allow".
    if ctrl && key.code == KeyCode::Char('.') && !app.busy && !app.overlay_stack.has_overlay() {
        app.set_autonomy(app.autonomy.cycle());
        return;
    }

    // Multiline editing has priority over surface shortcuts: without this,
    // the home and task panes can consume Enter before the composer sees it.
    if newline_chord(&key, app.busy) {
        app.insert_char('\n');
        app.sync_slash();
        return;
    }

    // Follow-up buttons under the newest answer own a few keys, but only in
    // the least invasive state: the composer is empty, no completion list or
    // picker is open, nothing is busy and no prompt/approval is waiting. In
    // every other state these keys mean what they always meant — typing 1 in
    // a draft is a character, and Tab still completes a path first.
    //
    // Number keys 1–9 choose a button by position. A clarification option is a
    // complete answer, so choosing it sends the line; a derived suggestion only
    // fills an editable draft and waits for the person's Enter. Up/Down walk
    // the buttons when the transcript is focused, and Enter activates the
    // focused one. Tab is deliberately NOT used here — path completion and
    // pane navigation keep it.
    if app.follow_ups_visible()
        && app.active_pane == 0
        && !key.modifiers.contains(KeyModifiers::ALT)
    {
        match key.code {
            KeyCode::Char(ch) if ('1'..='9').contains(&ch) && !ctrl => {
                let index = ch.to_digit(10).unwrap_or(1) as usize - 1;
                if app.activate_follow_up(index) {
                    return;
                }
            }
            KeyCode::Down => {
                app.focus_follow_up_relative(1);
                return;
            }
            KeyCode::Up => {
                app.focus_follow_up_relative(-1);
                return;
            }
            KeyCode::Enter => {
                if let Some(index) = app.follow_up_focus
                    && app.activate_follow_up(index)
                {
                    return;
                }
            }
            _ => {}
        }
    }

    // Down on an empty composer is the global live-work switcher, including
    // the first-run brief (where `home_showing()` remains true until the first
    // turn). The home brief keeps its numbered quick picks below.
    if key.code == KeyCode::Down
        && app.input.is_empty()
        && !app.slash.is_open()
        && app.active_pane == 0
    {
        open_overlay(app, crate::tui::overlays::OverlayKind::Activity);
        return;
    }

    // The brief owns four keys while the prompt is empty: its `next` rows are
    // selectable by Up and the numbered quick picks. Down opens the activity
    // switcher above; the brief's footer names both ways to act.
    if app.home_showing() && app.input.is_empty() && !app.slash.is_open() {
        match key.code {
            KeyCode::Up => {
                app.home_move(-1);
                return;
            }
            // Nine, not three: the brief can list a setup step per missing
            // surface plus `/search`, and a row numbered above the accepted
            // range is an action the screen advertises and cannot run.
            KeyCode::Char(ch @ '1'..='9') if !ctrl => {
                app.home_jump(ch.to_digit(10).unwrap_or(0) as usize);
                return;
            }
            // `enter` runs the selected row: the command goes into the prompt and
            // is submitted by the same path a typed line takes, so the transcript
            // shows exactly what was run.
            KeyCode::Enter if !key.modifiers.contains(KeyModifiers::SHIFT) => {
                if let Some(command) = app.home_command() {
                    app.input = command;
                    app.cursor = app.input.chars().count();
                    app.pending_submit = true;
                }
                return;
            }
            // `tab` puts the row in the prompt and stops there, leaving a space for
            // the argument. It never runs: no key means two things in one surface.
            KeyCode::Tab => {
                if let Some(draft) = app.home_draft() {
                    app.input = draft;
                    app.cursor = app.input.chars().count();
                }
                return;
            }
            _ => {}
        }
    }

    // A focused task rail owns four keys while the prompt is empty: the
    // arrows walk jobs, Enter opens the selected job's output, and ctrl-x
    // stops it. With text in the prompt the keys belong to the line, so a
    // command can still be typed without leaving the rail.
    if app.active_pane == 2 && app.input.is_empty() {
        match key.code {
            KeyCode::Up => {
                app.tasks_pane.select_relative(-1);
                return;
            }
            KeyCode::Down => {
                app.tasks_pane.select_relative(1);
                return;
            }
            KeyCode::Enter => {
                if let Some(id) = app.tasks_pane.selected_task_id() {
                    push_job_logs(app, &id);
                }
                return;
            }
            KeyCode::Char('x') if ctrl => {
                if let Some(id) = app.tasks_pane.selected_task_id() {
                    cancel_job(app, &id);
                }
                return;
            }
            _ => {}
        }
    }
    // ctrl-g runs the fix the header is asking for. The command goes into the
    // prompt and is submitted by the same path a typed line takes, so the
    // transcript records exactly what ran. Empty line only: a half-written
    // message is never thrown away to satisfy a status chip.
    if ctrl && matches!(key.code, KeyCode::Char('g')) {
        if app.input.is_empty()
            && !app.slash.is_open()
            && let Some(attention) = &app.graph_attention
        {
            app.input = attention.fix.clone();
            app.cursor = app.input.chars().count();
            app.pending_submit = true;
        }
        // Consumed even when there is nothing to fix, so the key cannot mean
        // "insert a g" on one screen and "run the header's fix" on the next.
        return;
    }
    // Ctrl+1..8 (surfaces) and Alt+A/Alt+T (Deck/Trace) have no arms here any
    // more: their built-in rows are claimed by `handle_keymap_action` at the
    // top of this function, next to any chord the person bound themselves.
    // They stay global keys — consumed even when there is nothing running,
    // busy or not — because a key that sometimes opens a screen and sometimes
    // inserts a letter is two meanings for one press.

    // While the `/` dropdown is open it owns the navigation keys: ↑/↓ walk the
    // commands on screen, not the history behind it. Esc closes the list and
    // leaves the line alone, so a wrong guess costs one key.
    if app.slash.is_open() {
        match key.code {
            KeyCode::Up => {
                app.slash.select_previous();
                return;
            }
            KeyCode::Down => {
                app.slash.select_next();
                return;
            }
            KeyCode::PageUp => {
                app.slash.page_up();
                return;
            }
            KeyCode::PageDown => {
                app.slash.page_down();
                return;
            }
            KeyCode::Home => {
                app.slash.first();
                return;
            }
            KeyCode::End => {
                app.slash.last();
                return;
            }
            // Tab completes the line and stops there: the command is in the
            // prompt to be read or extended, never run by a completion key.
            KeyCode::Tab => {
                if accept_slash(app).is_some() {
                    app.pending_submit = false;
                }
                return;
            }
            // Enter completes a command, because a command is what the list is
            // for. With arguments on offer Enter runs the line instead: the
            // value is still being typed and tab is the key that fills it in,
            // so no key means two things in one surface.
            KeyCode::Enter => {
                if app.slash.choosing_command()
                    && let Some(submit) = accept_slash(app)
                {
                    app.pending_submit = submit;
                    return;
                }
                // Nothing matched: the line typed is the command, and the
                // ordinary Enter below runs it.
            }
            KeyCode::Esc => {
                // One esc clears the filter and keeps the list; the next closes.
                if let Some(length) = app.slash.filter_len() {
                    for _ in 0..length {
                        app.backspace();
                    }
                    app.sync_slash();
                } else {
                    app.slash.close();
                }
                return;
            }
            _ => {}
        }
    }

    // While a verb is running, Esc hides a visible progress overlay first.
    // For a cancellable worker (`/compact`, `/recap`), the next Esc cancels
    // the in-flight provider turn; other verbs keep the old behavior.
    if key.code == KeyCode::Esc
        && let Some(running) = app.running_verb.clone()
    {
        if !app.progress_lines.is_empty() && !app.progress_hidden {
            app.progress_hidden = true;
            return;
        }
        if let Some(cancel) = app.verb_cancel.clone() {
            cancel.cancel();
            app.push(
                crate::tui::app::EntryRole::Info,
                format!("cancelling {running} - the original session is unchanged"),
            );
            return;
        }
    }

    // Card preview owns one key on an empty prompt, where it is otherwise a
    // no-op: `o` opens or folds the newest tool card (`ctrl-o` attaches a
    // file by path, so it cannot be the toggle). With text in the prompt the
    // key keeps its typing meaning, and with no card standing it falls
    // through unchanged - an `o` with nothing to open is a letter.
    if app.input.is_empty()
        && !ctrl
        && !alt
        && app.active_pane == 0
        && !app.overlay_stack.has_overlay()
        && !app.home_showing()
        && !app.slash.is_open()
        && key.code == KeyCode::Char('o')
        && app.toggle_latest_tool_card()
    {
        return;
    }
    match key.code {
        KeyCode::Char('c' | 'C') if ctrl => {
            // A selected composer range copies instead of discarding the
            // draft; Ctrl+Shift+C is copy-only and never clears/cancels.
            if let Some(text) = app.selected_input() {
                copy_selection(app, &text);
                return;
            }
            if shift {
                app.notify(
                    "Nothing selected to copy",
                    std::time::Duration::from_secs(2),
                );
                return;
            }
            // The Ctrl-C ladder, one rung per press — never an instant quit
            // while anything is still standing between the person and an
            // empty, idle prompt:
            //   busy turn      -> cancel it (second press quits)
            //   slash dropdown -> close it
            //   overlay        -> pop the top one
            //   draft text     -> clear it
            //   idle + empty   -> arm; a second press quits
            // (Pending approval/consent/shell/`/cd` decisions are answered
            // decline/cancel by their own handlers before this arm runs, and
            // an open overlay is peeled by the stack dispatch in the run
            // loop before the key can reach this function at all; the
            // overlay rung here covers direct calls.)
            if app.busy {
                if app.ctrl_c_armed {
                    app.quit = true;
                } else {
                    app.ctrl_c_armed = true;
                    app.cancel_turn = true;
                    app.push(
                        EntryRole::Info,
                        "cancelling the turn — ctrl-c again to quit".to_string(),
                    );
                }
            } else if app.slash.is_open() {
                app.slash.close();
            } else if app.overlay_stack.has_overlay() {
                app.overlay_stack.pop();
            } else if !app.input.is_empty() {
                app.input.clear();
                app.cursor = 0;
                app.sync_slash();
                app.push(
                    EntryRole::Info,
                    "draft cleared — ctrl-c again to quit".to_string(),
                );
            } else if app.ctrl_c_armed {
                app.quit = true;
            } else {
                app.ctrl_c_armed = true;
                app.push(EntryRole::Info, "ctrl-c again to quit".to_string());
            }
        }
        // Ctrl-D quits only from an empty prompt; with a draft standing it
        // is not an answer to anything and must not throw the line away.
        // While a turn is running the first press only arms the shared quit
        // arm (set at the top of this function, cleared by any other key):
        // one reflexive press must never end the session mid-turn. It does
        // not cancel the turn — that is Ctrl-C's job, one rung up.
        KeyCode::Char('d' | 'D') if ctrl => {
            if app.input.is_empty() {
                if app.busy && !app.ctrl_c_armed {
                    app.ctrl_c_armed = true;
                    app.push(EntryRole::Info, "ctrl-d again to quit".to_string());
                } else {
                    app.quit = true;
                }
            } else {
                app.delete();
                app.sync_slash();
            }
        }
        KeyCode::Char('u' | 'U') if ctrl => {
            app.delete_to_line_start();
            app.sync_slash();
        }
        KeyCode::Char('z' | 'Z') if ctrl => {
            let changed = if shift {
                app.redo_input()
            } else {
                app.undo_input()
            };
            if changed {
                app.sync_slash();
            }
        }
        KeyCode::Char('y' | 'Y') if ctrl => {
            if app.redo_input() {
                app.sync_slash();
            }
        }
        KeyCode::Char('w' | 'W') if ctrl => {
            app.delete_word_back();
            app.sync_slash();
        }
        KeyCode::Char('k' | 'K') if ctrl && shift => {
            app.delete_to_line_end();
            app.sync_slash();
        }
        // The link a pending sign-in printed, opened without leaving the
        // session: the same helper the command line uses, and only when there
        // is a link to open. Nothing opens on its own — a browser that appears
        // unbidden mid-edit is the surprise this key exists to avoid.
        KeyCode::Char('o') if ctrl => {
            if let Some(signin) = app.login_prompt.clone() {
                match crate::auth::open_browser(&signin.url) {
                    Ok(()) => app.push(EntryRole::Info, format!("opened {}", signin.url)),
                    Err(error) => app.push(
                        EntryRole::Error,
                        format!("could not open a browser ({error}); select the link above"),
                    ),
                }
            } else if !app.overlay_stack.has_overlay() {
                crate::tui::overlays::present(
                    app,
                    Box::new(crate::tui::overlays::TranscriptOverlay::new()),
                );
            }
        }
        KeyCode::Char('l' | 'L') if ctrl => app.clear(),
        KeyCode::Char('a' | 'A') if ctrl => {
            if shift {
                app.select_all_input();
            } else {
                app.move_home();
            }
            app.sync_slash();
        }
        KeyCode::Char('e' | 'E') if ctrl => {
            if shift {
                app.move_end_extend();
            } else {
                app.move_end();
            }
            app.sync_slash();
        }
        // The newest thinking block, opened or tucked away.
        KeyCode::Char('r') if ctrl => app.toggle_thinking(),
        KeyCode::Char('b') if ctrl => {
            if app.screen_width >= 110 {
                app.toggle_dossier();
            } else {
                open_overlay(app, crate::tui::overlays::OverlayKind::Dossier);
            }
        }
        // Every detail in the transcript. This is the keyboard path to
        // historical reasoning and tool output that `ctrl-r` cannot reach.
        KeyCode::Char('e') if alt => app.toggle_all_details(),
        KeyCode::F(1) => {
            app.overlay_stack.push(crate::tui::overlays::create_overlay(
                crate::tui::overlays::OverlayKind::Help,
            ));
        }
        // Ctrl+M is Enter on terminals that fold the control bit into CR; where
        // it is reported separately, it opens the same model browser as
        // `/models`.
        KeyCode::Char('m') if ctrl || alt => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Models);
        }
        KeyCode::Char('t') if ctrl => app.toggle_tasks(),
        // Ctrl+1..4 focus_pane used to live here; it was unreachable behind
        // the surface switch and is gone. Pane focus is Tab's grammar now.
        // Ctrl+K is the command chord: the same action as typing `/` — a
        // bare slash at the cursor with the dropdown open over it. The
        // dropdown is the one command surface, so the chord opens it rather
        // than a second palette.
        KeyCode::Char('k') if ctrl => {
            app.insert_char('/');
            app.sync_slash();
        }

        // '/' starts a command, and the dropdown under the prompt lists them:
        // a command is discovered instead of remembered. `/palette` lands on
        // the same dropdown.
        KeyCode::Char('/') => {
            app.insert_char('/');
            app.sync_slash();
        }
        // '?' is help only when there is no line to ask about; otherwise it is
        // a character in the question.
        KeyCode::Char('?') if app.input.is_empty() => {
            app.overlay_stack.push(crate::tui::overlays::create_overlay(
                crate::tui::overlays::OverlayKind::Help,
            ));
        }
        KeyCode::Tab => {
            // `/cd <fragment>` completes directories against the session
            // root (sole candidate in full, else longest common prefix) —
            // the path version of the @file completion below.
            let cd_completed = if !app.busy
                && let Some(fragment) = app.input.trim_start().strip_prefix("/cd ")
                && let Some(ctx) = app.ctx.clone()
                && let Some(completed) = crate::cd::complete_directory_fragment(&ctx, fragment)
            {
                app.input = format!("/cd {completed}");
                app.cursor = app.input.chars().count();
                app.sync_slash();
                true
            } else {
                false
            };
            if cd_completed {
                // Directory completion handled it.
            } else if app.input.contains('@') && !app.busy {
                // @file fuzzy completion wins while it is active; otherwise
                // Tab is pane navigation, never a silent no-op.
                app.complete_path(workspace_root);
            } else {
                app.cycle_pane(true);
            }
        }
        KeyCode::BackTab => app.cycle_pane(false),
        // ctrl-o attaches the path the line starts with. The composer holds
        // prose, so the line doubles as the selection: `/tmp/shot.png what is
        // wrong here?` attaches the file and leaves the question on the line.
        KeyCode::Char('o') if ctrl => attach_from_input(app),
        // ctrl-v attaches the image on the clipboard. A screenshot is copied,
        // not typed, so requiring its path first made the common case a detour
        // through a file manager.
        KeyCode::Char('v' | 'V') if ctrl => {
            if shift || key.modifiers.contains(KeyModifiers::SUPER) {
                paste_clipboard_text(app);
            } else {
                paste_clipboard(app);
            }
        }
        KeyCode::Insert if shift => paste_clipboard_text(app),
        KeyCode::Insert if ctrl => {
            if let Some(text) = app.selected_input() {
                copy_selection(app, &text);
            }
        }
        // ctrl-x cuts selected text, else un-attaches the most recent image.
        KeyCode::Char('x' | 'X') if ctrl => {
            if let Some(text) = app.cut_input_selection() {
                copy_selection(app, &text);
                app.sync_slash();
            } else if app.attachments.pop().is_some() {
                app.notify(
                    "Removed the last attachment",
                    std::time::Duration::from_secs(2),
                );
            } else {
                app.notify("No attachment to remove", std::time::Duration::from_secs(2));
            }
        }
        KeyCode::Char(ch) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
            app.insert_char(ch);
            app.sync_slash();
        }
        // Ctrl+J is the portable multiline fallback for terminals that map
        // Shift+Enter to plain Enter and cannot report the modifier.
        KeyCode::Char('j' | 'J') if ctrl => {
            app.insert_char('\n');
            app.sync_slash();
        }
        KeyCode::Enter => {
            if !app.input.trim().is_empty() {
                app.pending_submit = true;
                // There is no queue: a line typed while busy steers whether
                // it arrives by Enter or Alt+Enter. The modifier is accepted
                // for muscle memory and terminal parity, not because it does
                // something different - `handle_submit` discards the running
                // turn on either path.
                if app.busy && alt {
                    app.steer_next = true;
                }
            }
        }
        KeyCode::Esc => {
            // Escape drops an active composer selection first, keeping the
            // draft; the next Escape performs its usual clear/cancel action.
            if app.composer_anchor.is_some() {
                app.composer_anchor = None;
                return;
            }
            // A wait for approval is the thing in front of you, so esc ends it —
            // but only where the prompt has nothing else for the key. The
            // states below all claim esc first, and each of them keeps `/login`
            // as the way out.
            if app.esc_cancels_signin() {
                stop_signin(app);
                return;
            }
            // The @ mention picker owns esc first: dismiss it and keep the
            // typed line, just like the slash dropdown. A second esc clears
            // the prompt.
            if app.mentions.active {
                app.mentions.active = false;
                return;
            }
            app.cancel_completion();
            if app.busy {
                // One Esc gets out of a running turn; the input that asked for
                // it is left alone, because the person may want to edit it.
                app.cancel_turn = true;
                app.push(
                    EntryRole::Info,
                    "cancelling the turn — esc again is harmless".to_string(),
                );
            } else if app.input.is_empty() && app.home_showing() {
                // esc cancels what is in front of you; on the brief that is the
                // brief itself. It stays put when there is no transcript to
                // return to.
                app.close_home();
            } else {
                app.input.clear();
                app.cursor = 0;
                app.sync_slash();
            }
        }
        KeyCode::Backspace if ctrl || alt => {
            app.cancel_completion();
            app.delete_word_back();
            app.sync_slash();
        }
        KeyCode::Char('h' | 'H') if ctrl => {
            app.cancel_completion();
            app.backspace();
            app.sync_slash();
        }
        KeyCode::Backspace => {
            app.cancel_completion();
            app.backspace();
            app.sync_slash();
        }
        KeyCode::Delete if ctrl || alt => {
            app.cancel_completion();
            app.delete_word_forward();
            app.sync_slash();
        }
        KeyCode::Delete if shift => {
            if let Some(text) = app.cut_input_selection() {
                copy_selection(app, &text);
                app.sync_slash();
            }
        }
        KeyCode::Delete => {
            app.cancel_completion();
            app.delete();
            app.sync_slash();
        }
        KeyCode::Left if (ctrl || alt) && shift => {
            app.cancel_completion();
            app.move_word_left_extend();
            app.sync_slash();
        }
        KeyCode::Left if ctrl || alt => {
            app.cancel_completion();
            app.move_word_left();
            app.sync_slash();
        }
        KeyCode::Left if shift => {
            app.cancel_completion();
            app.move_left_extend();
            app.sync_slash();
        }
        KeyCode::Left => {
            app.cancel_completion();
            app.move_left();
            app.sync_slash();
        }
        KeyCode::Right if (ctrl || alt) && shift => {
            app.cancel_completion();
            app.move_word_right_extend();
            app.sync_slash();
        }
        KeyCode::Right if ctrl || alt => {
            app.cancel_completion();
            app.move_word_right();
            app.sync_slash();
        }
        KeyCode::Right if shift => {
            app.cancel_completion();
            app.move_right_extend();
            app.sync_slash();
        }
        KeyCode::Right => {
            app.cancel_completion();
            app.move_right();
            app.sync_slash();
        }
        // When a draft exists Home/End move within it (Shift selects); with
        // an empty prompt they keep their transcript-jump meaning.
        KeyCode::Home if shift && !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_home_extend();
            app.sync_slash();
        }
        KeyCode::Home if !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_home();
            app.sync_slash();
        }
        KeyCode::Home => app.to_top(),
        KeyCode::End if shift && !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_end_extend();
            app.sync_slash();
        }
        KeyCode::End if !app.input.is_empty() => {
            app.cancel_completion();
            app.move_line_end();
            app.sync_slash();
        }
        KeyCode::End => app.to_bottom(),
        KeyCode::Up if shift => {
            app.cancel_completion();
            app.move_line_up_extend();
            app.sync_slash();
        }
        KeyCode::Up => {
            app.cancel_completion();
            app.clear_composer_selection();
            // While the mention picker is open Up walks its rows. Otherwise a
            // cursor with a line above it climbs the draft, and only the first
            // line hands Up to prompt history.
            if app.mentions.is_open() || !app.move_line_up() {
                app.history_prev();
            }
        }
        KeyCode::Down if shift => {
            app.cancel_completion();
            app.move_line_down_extend();
            app.sync_slash();
        }
        KeyCode::Down => {
            app.cancel_completion();
            app.clear_composer_selection();
            // Mirror of Up: move down inside the draft while a line follows,
            // else walk history forward or return to the stashed draft.
            if app.mentions.is_open() || !app.move_line_down() {
                app.history_next();
            }
        }
        KeyCode::PageUp => app.page_up(),
        KeyCode::PageDown => app.page_down(),
        _ => {}
    }
}
/// `ctrl-o`: read the leading token of the line as an image or PDF.
///
/// The read happens here, while the person is looking at the composer, so a
/// missing file or a mislabelled extension is answered immediately instead of
/// failing the turn after the question is already in the transcript.
fn attach_from_input(app: &mut App) {
    let line = app.input.trim().to_string();
    if line.is_empty() {
        app.push(
            EntryRole::Info,
            "ctrl-o takes a path: type the image or PDF path on the line first".to_string(),
        );
        return;
    }
    let candidate = line
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    match crate::provider::Attachment::read(&candidate) {
        Ok(file) => {
            let name = file.path.clone();
            app.attachments.push(file);
            let rest = line[candidate.len()..].trim_start().to_string();
            app.input = rest;
            app.cursor = app.input.chars().count();
            app.push(EntryRole::Info, format!("attached {name}"));
            app.sync_slash();
        }
        Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
    }
}
/// `ctrl-v`: attach the image on the system clipboard.
///
/// The bytes are read here and decoded by the platform's own tool — no
/// clipboard crate is pulled in for one key. A clipboard with text, or none at
/// all, is answered with a sentence rather than a failed turn later.
fn paste_clipboard(app: &mut App) {
    let name = format!("clipboard-{}.png", crate::session::now_ms());
    match clipboard_image() {
        Ok(bytes) => match crate::provider::Attachment::from_bytes(name.clone(), bytes) {
            Ok(file) => {
                app.attachments.push(file);
            }
            Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
        },
        Err(_) => match clipboard_text() {
            Ok(Some(text)) => {
                app.insert_paste(&text);
                app.sync_slash();
            }
            _ => app.push(EntryRole::Info, "clipboard has no text or supported image"),
        },
    }
}
#[cfg(windows)]
fn clipboard_text() -> Result<Option<String>> {
    use std::process::Command;
    let out = Command::new("powershell").args(["-NoProfile", "-STA", "-Command", "Add-Type -AssemblyName System.Windows.Forms; [Console]::Write([Windows.Forms.Clipboard]::GetText())"]).output()?;
    if !out.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok((!text.is_empty()).then_some(text))
}
#[cfg(target_os = "macos")]
fn clipboard_text() -> Result<Option<String>> {
    let output = std::process::Command::new("pbpaste").output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok((!text.is_empty()).then_some(text))
}
#[cfg(all(unix, not(target_os = "macos")))]
fn clipboard_text() -> Result<Option<String>> {
    use std::process::Command;
    let attempts: [(&str, &[&str]); 2] = [
        ("wl-paste", &["--no-newline"]),
        ("xclip", &["-selection", "clipboard", "-o"]),
    ];
    for (program, args) in attempts {
        if let Ok(output) = Command::new(program).args(args).output()
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
    }
    Ok(None)
}
#[cfg(not(any(windows, unix)))]
fn clipboard_text() -> Result<Option<String>> {
    Ok(None)
}
/// The clipboard's image as PNG bytes.
///
/// Windows uses the .NET clipboard through PowerShell (STA, because the
/// clipboard is apartment-threaded). macOS uses `pngpaste`, which prints the
/// PNG to stdout. Linux tries Wayland first, then X11. Each failure names the
/// remedy: a key that silently does nothing is worse than no key.
#[cfg(windows)]
fn clipboard_image() -> Result<Vec<u8>> {
    use std::process::Command;
    let path = std::env::temp_dir().join(format!("memnoth-clipboard-{}.png", std::process::id()));
    let escaped = path.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; Add-Type -AssemblyName System.Drawing; \
         $image = [System.Windows.Forms.Clipboard]::GetImage(); \
         if ($null -eq $image) {{ exit 3 }}; \
         $image.Save('{escaped}', [System.Drawing.Imaging.ImageFormat]::Png)"
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", &script])
        .status()
        .map_err(|error| anyhow::anyhow!("cannot run PowerShell to read the clipboard: {error}"))?;
    let bytes = if status.success() {
        std::fs::read(&path).ok()
    } else {
        None
    };
    let _ = std::fs::remove_file(&path);
    match bytes {
        Some(bytes) if !bytes.is_empty() => Ok(bytes),
        _ => anyhow::bail!(
            "the clipboard holds no image — copy a screenshot and press ctrl-v again, or ctrl-o to attach a file by path"
        ),
    }
}
