fn run_inner(ctx: &mut AppContext, name: &str, tour: bool, resume_requested: bool) -> Result<()> {
    let store = SessionStore::new(ctx.sessions_dir.clone());
    let (mut session, resumed) = store.load_or_create(name)?;

    // Only what the first frame actually draws is done here: the session file,
    // a fresh App, the persisted UI preferences and the theme. The vault, the
    // graph, provider discovery, session counts, the account, the report queue
    // and the update check all move to `finish_launch`, which runs immediately
    // after the first draw. Each of them can read a file, a keyring or a host;
    // none of them may decide how fast `mn` opens.
    let mut app = App::new(name, resumed);
    app.resume_requested = resume_requested;
    app.config = ctx.config.clone();
    app.config_path = ctx.config_path.clone();
    // Overlays that talk to the cloud (`/teams members`, `/keys create`,
    // `/org invite`) need the invocation's paths and credentials, and the
    // overlay trait only ever sees the app.
    app.ctx = Some(ctx.clone());
    // The keymap file is a UI preference like the ones below: a saved
    // `/keymap` table replaces the built-in one before the first keypress.
    reload_keymap(&mut app);
    // The Deck and the Trace read this tree; child logs live beside the
    // session files, under the same home.
    app.delegator = Some(memnoth_agent::Delegator::new(ctx.home.join("agents")));

    // The tour is shown once. Showing it is not leaving it: the flag and the
    // `[onboarding]` record are written by the overlay on the way out, so a
    // crash before that brings the tour back. `/onboarding` replays it without
    // writing. Presenting it is deferred with the rest of the non-essential
    // work: `on_open` reads the credential store, host configs and the graph.
    let onboarded = app
        .config
        .ui
        .as_ref()
        .and_then(|ui| ui.onboarded)
        .unwrap_or(false);
    let first_run = !onboarded;

    // A preference written by `mn set-theme` or `mn set-screen-reader` shapes
    // the next session; `/theme` still overrides it live.
    if let Some(ui) = &ctx.config.ui {
        if let Some(theme) = ui.theme.as_deref() {
            app.theme = crate::tui::app::Theme::parse(theme).unwrap_or_default();
        }
        if let Some(mode) = ui.screen_reader.as_deref() {
            app.screen_reader = crate::tui::app::ScreenReaderMode::parse(mode).unwrap_or_default();
        }
        if let Some(view) = ui.thinking.as_deref() {
            app.thinking_view = crate::tui::app::ThinkingView::parse(view).unwrap_or_default();
            app.touch_visual();
        }
        if let Some(cards) = ui.tool_cards {
            app.tool_cards = cards;
            app.touch_visual();
        }
        if let Some(detail) = ui.detail.as_deref() {
            app.detail_mode = crate::tui::app::DetailMode::parse(detail).unwrap_or_default();
            app.touch_visual();
        }
        if let Some(dossier) = ui.dossier {
            app.dossier = dossier;
        }
        if let Some(mode) = ui.mode.as_deref() {
            app.mode = crate::mode::Mode::parse(mode).unwrap_or_default();
        }
        if let Some(level) = ui.autonomy.as_deref() {
            app.autonomy = crate::mode::Autonomy::parse(level).unwrap_or_default();
        }
    }
    app.refresh_motion();
    // `NO_COLOR` and `TERM=dumb` are requests about *this* terminal, so they
    // outrank a stored preference: a theme written on a desktop machine must not
    // follow a person into a pipe or a screen reader.
    if let Some(theme) = crate::tui::theme::theme_from_env() {
        app.theme = theme;
    }
    // Resolve the semantic palette once, before any draw. The first call wins:
    // every surface then shares one audited set of tokens instead of choosing
    // colours independently. NO_COLOR / TERM=dumb are already folded into
    // app.theme above, so this cannot reintroduce colour they disabled.
    let stored_theme = ctx.config.ui.as_ref().and_then(|ui| ui.theme.as_deref());
    let palette = crate::tui::theme::startup_palette(stored_theme);
    crate::tui::theme::init_palette(palette);
    app.set_paths(display_path(&ctx.root), display_path(&ctx.vault_path));
    // Where this process opened, before any restore moves the session. The
    // bare `/cd` list keeps it as the one `r reset` row, so a person who moved
    // around can always get back to the folder the terminal opened in.
    let launch_root = ctx.root.clone();
    app.launch_root = launch_root.clone();
    // The launch folder stays part of the workspace boundary for the whole
    // session. Without it, the first `/cd` would leave it outside and the
    // `r reset` row (or `/cd ..` back to it) would ask for trust again.
    if !ctx.added_roots.contains(&launch_root) {
        ctx.added_roots.push(launch_root.clone());
    }
    app.seed(&session);
    // A resumed session remembers where it last worked. Restore that root only
    // when it is still a readable, trusted directory *within the project the
    // terminal opened in*; a folder that was moved or deleted falls back to the
    // launch root with a visible warning rather than starting in a path that no
    // longer exists, and a folder from another project is left alone so the
    // terminal's own directory is what opens.
    if resumed && let Some(saved) = store.load_cwd(name) {
        match crate::cd::saved_root(ctx, &saved) {
            // Already at the launch root (compared canonically, so a saved
            // canonical spelling of a symlinked `--root` counts): no warning,
            // and no `previous_root` invented for a move that never happened.
            crate::cd::SavedRoot::Current => {}
            // The saved folder is another project's. The terminal's directory
            // wins and nothing is said: this is the ordinary case of opening a
            // second project, not a problem to report.
            crate::cd::SavedRoot::Elsewhere(_) => {}
            crate::cd::SavedRoot::Restore(restored) => {
                ctx.retarget(restored);
                app.set_paths(display_path(&ctx.root), display_path(&ctx.vault_path));
            }
            crate::cd::SavedRoot::Unavailable(reason) => {
                app.push(
                    EntryRole::Info,
                    format!(
                        "Saved workspace {} is no longer available ({}); using {} — /cd <path> to pick another directory",
                        crate::cd::display(&saved),
                        reason,
                        display_path(&ctx.root)
                    ),
                );
            }
        }
    }
    // The brief is what a launch shows, over whatever the file held. Splitting
    // the two — history loaded, brief in front — is what makes `mn` open the
    // same way on a fresh machine and on the fortieth day of a session, while
    // still leaving `esc` with something to show.
    app.home_visible = true;
    app.home = Some(Home {
        identity: identity_line(None, name),
        // One fact, resolved from the context we already hold: the first
        // frame says where it opened. The rest arrive with `finish_launch`.
        facts: vec![Fact {
            label: "workspace",
            value: display_path(&ctx.root),
            state: HomeState::Ready,
        }],
        hidden_turns: session.turns().len(),
        ..Home::default()
    });

    // The answer to the release check arrives through a channel this loop
    // already polls. The thread that does the work is started after the first
    // frame, not here.
    let (update_tx, update_rx) = mpsc::channel::<Option<crate::update_cmd::UpdateNotice>>();
    let mut plan = LaunchPlan::first_frame();

    enable_raw_mode().context("cannot put the terminal in raw mode")?;
    let mut stdout = io::stdout();
    // Bracketed paste turns a paste into one event instead of a stream of
    // synthesized keys, which is the difference between an API key arriving
    // intact and one arriving with modifiers attached.
    // Mouse capture is what turns a wheel or a touchpad swipe into an event: a
    // scrollbar that no gesture moves is a picture of scrollability, not
    // scrollability. The trade is that the terminal stops doing its own
    // selection; most terminals still select with shift held.
    let output_code_page = enable_utf8_console_output();
    if let Err(error) = execute!(
        stdout,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture,
        EnableFocusChange
    ) {
        restore_console_output_code_page(output_code_page);
        let _ = disable_raw_mode();
        return Err(error).context("cannot enter the alternate screen");
    }
    // Ask the terminal to report the modifier on Enter instead of collapsing
    // Shift+Enter into Enter. Terminals that do not implement the kitty
    // protocol ignore this; Ctrl+J remains the portable fallback.
    let _ = execute!(
        stdout,
        PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
    );
    let guard = RestoreTerminal { output_code_page };

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend).context("cannot open the terminal")?;
    let _ = terminal.clear();

    let mut busy: Option<Busy> = None;
    let mut approval: Option<Pending> = None;
    // Focus reporting lets a finished turn call for attention only when the
    // person is looking somewhere else. A terminal that never reports focus
    // stays "focused", so the bell never fires on a guess.
    let mut focused = true;
    let mut attention = false;
    let mut last_title = String::new();
    // Windows has no bracketed paste, so a paste is recognised by its pace.
    // One detector per session: a run of keys faster than a person types is a
    // paste, and the newline such a run carries is an edit, never a send. It
    // stays inert where the terminal reports a paste as one `Event::Paste`.
    let mut paste = PasteBurst::default();
    // The first tool row of the turn in flight. Every running tool row from
    // here on belongs to it, so the answer can resolve them without guessing
    // from text.
    let mut tools_from: Option<usize> = None;
    // A due tour is part of the first screen, not a late arrival that eats the
    // first keys. Everything else still waits for the draw below.
    present_launch_onboarding(&mut app, first_run, tour);
    // Frame skipping state (HA-09 slice 3). The first frame always draws;
    // after it, a quiet poll whose signature still matches the last drawn
    // frame skips the draw. Anything that lands or is handled sets
    // `force_next_draw`, so the skip can only ever eat a poll in which
    // nothing happened at all.
    let mut last_drawn_signature: Option<FrameSignature> = None;
    let mut force_next_draw = true;
    while !app.quit {
        // the answer is applied here, on the UI thread, so the session file has
        // exactly one writer.
        if let Some(current) = busy.take() {
            let mut running = true;
            let mut finished = false;
            loop {
                let received = current.rx.try_recv();
                if received.is_ok() {
                    // Any turn event rewrites transcript state: the next
                    // frame is drawn whatever the signature says.
                    force_next_draw = true;
                }
                match received {
                    // A tool call is a row, not a sentence: the glyph is the
                    // outcome, and it changes on the same line when the result
                    // lands. That is the whole difference between a live record
                    // and a scroll of past tense.
                    Ok(TurnEvent::Api(event)) => {
                        // The wire contract, read by the screen: streamed text
                        // appends to the live answer, streamed reasoning to the
                        // thinking block. Everything else is lifecycle for other
                        // consumers and not transcript content.
                        match event {
                            memnoth_harness_api::ApiEvent::TextDelta { text, .. } => {
                                // Tuck the reasoning away when the answer
                                // *begins*, not on every token: collapsing here
                                // each time meant a person who opened the block
                                // during the answer had it slammed shut again by
                                // the next character.
                                if app.stream_answer.is_none() {
                                    app.collapse_thinking();
                                }
                                app.append_stream_delta(&text);
                            }
                            memnoth_harness_api::ApiEvent::ReasoningDelta { delta, .. } => {
                                app.append_reasoning_delta(&delta);
                            }
                            memnoth_harness_api::ApiEvent::ReasoningDone { .. } => {
                                app.finish_reasoning();
                            }
                            memnoth_harness_api::ApiEvent::ToolStart { call_id, name, .. } => {
                                tools_from.get_or_insert(app.entries.len());
                                let scoped_id = format!("{}:{call_id}", current.turn_id);
                                app.start_tool_call(&scoped_id, &name);
                            }
                            memnoth_harness_api::ApiEvent::ToolInputDelta {
                                call_id,
                                delta,
                                ..
                            } => {
                                let scoped_id = format!("{}:{call_id}", current.turn_id);
                                app.append_tool_input(&scoped_id, &delta);
                            }
                            memnoth_harness_api::ApiEvent::ToolDone {
                                call_id,
                                output,
                                error,
                                ..
                            } => {
                                let scoped_id = format!("{}:{call_id}", current.turn_id);
                                app.finish_tool_call(&scoped_id, &output, error.as_deref());
                            }
                            memnoth_harness_api::ApiEvent::Compacted => {
                                app.push(
                                    EntryRole::Info,
                                    "older conversation was compacted to fit the model context; the full transcript is kept in the session file".to_string(),
                                );
                            }
                            _ => {}
                        }
                    }
                    Ok(TurnEvent::Subagent(event)) => {
                        app.apply_subagent(event, &session.id);
                    }
                    Ok(TurnEvent::Ask { request, reply }) => {
                        app.approval = Some(format!(
                            "{}\n\n{}\n\ny approve · n or esc reject",
                            request.title, request.body
                        ));
                        approval = Some(Pending {
                            reply,
                            title: request.title,
                        });
                    }
                    Ok(TurnEvent::Question { request, reply }) => {
                        app.overlay_stack.push(Box::new(
                            crate::tui::overlays::QuestionOverlay::new(request, reply),
                        ));
                    }
                    Ok(TurnEvent::Done(result)) => {
                        running = false;
                        finished = true;
                        app.busy = false;
                        app.turn_mode = None;
                        app.approval = None;
                        approval = None;
                        app.settle_subagents();
                        let tools = tools_from
                            .map(|from| app.entries.len().saturating_sub(from))
                            .unwrap_or(0);
                        if let Some(from) = tools_from.take() {
                            app.resolve_tools(from);
                        }
                        settle(&mut app, &store, &mut session, &current, tools, *result);
                        if !focused {
                            attention = true;
                            ring_terminal_bell();
                        }
                        // Tokens, files and cost just moved, and the plane's row
                        // is cumulative: one report per finished turn is what
                        // makes the console's numbers match this machine's.
                        crate::report::updated(ctx, &app.name, &session);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        running = false;
                        finished = true;
                        app.finish_stream();
                        app.busy = false;
                        app.turn_mode = None;
                        app.approval = None;
                        approval = None;
                        if let Some(from) = tools_from.take() {
                            app.resolve_tools(from);
                        }
                        app.push(
                            EntryRole::Error,
                            "the model turn stopped without an answer".to_string(),
                        );
                        break;
                    }
                }
            }
            if running {
                busy = Some(current);
            }
            if finished {
                // Tokens and cost moved, so the pane is rebuilt from the
                // session that just wrote them.
                refresh(ctx, &mut app, &session);
            }
        }

        // Sign-in reports from its own thread. Drained before the draw, so a
        // code that arrives is on screen in the very next frame, and a failure
        // leaves the account as it was.
        while let Ok(event) = app.login_rx.try_recv() {
            force_next_draw = true;
            match event {
                login::LoginEvent::Code { user_code, url } => {
                    // Held for the frame as well as written to the transcript:
                    // the wait can outlive a cleared transcript or a scrolled
                    // one, and a code only in history is a code to hunt for.
                    app.login_prompt = Some(login::LoginPrompt {
                        user_code: user_code.clone(),
                        url: url.clone(),
                    });
                    // The link gets its own line: at the transcript's width a
                    // URL trailed after a sentence wraps at whatever column it
                    // runs out at, which reads as a second sentence rather than
                    // an address to open. Its own indented line keeps evident
                    // what it is, and lets the code sit under it.
                    app.push(
                        EntryRole::Info,
                        format!(
                            "sign in: open this link\n  {url}\n  enter code {user_code} — waiting for approval…"
                        ),
                    );
                }
                login::LoginEvent::Done { email, .. } => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.account = Some(email.clone());
                    // The credential is stored by the time this arrives, so the
                    // identity is stated here and nowhere else: no second line
                    // waits on the organisation to say who signed in.
                    app.push(EntryRole::Info, login::status_line(Some(&email)));
                    refresh(ctx, &mut app, &session);
                    // `/mcps` asked for a hosted token while signed out: the
                    // credential is stored by now, so the mint it waited for
                    // can start here, at the one login success site.
                    if app.mint_token_after_login {
                        app.mint_token_after_login = false;
                        app.start_mcp_token_mint();
                    }
                }
                login::LoginEvent::Enriched { org_name, .. } => {
                    app.push(EntryRole::Info, format!("organization {org_name}"));
                }
                login::LoginEvent::Cancelled => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.mint_token_after_login = false;
                    app.push(
                        EntryRole::Info,
                        "sign in cancelled — nothing was stored".to_string(),
                    );
                }
                login::LoginEvent::Failed(message) => {
                    app.login_busy = false;
                    app.login_started = None;
                    app.login_prompt = None;
                    app.mint_token_after_login = false;
                    app.push(EntryRole::Error, format!("sign in failed: {message}"));
                }
            }
        }

        // The org's activity arrives on its own thread. Applying it here keeps
        // a slow or unreachable plane from holding the first frame, and the
        // rebuild is what puts the rows beside the local board.
        while let Ok(rows) = app.team_remote_rx.try_recv() {
            force_next_draw = true;
            app.remote_team = rows;
            refresh(ctx, &mut app, &session);
        }

        // Finished children are reaped and mirrored into the rail every tick;
        // the poll is non-blocking, so this is also the only place a job's
        // output becomes visible without a keypress.
        app.sync_jobs();

        // Provider tests finish on their own thread. Applying them here keeps
        // the connect screen honest in the very next frame; nothing used to
        // drain this channel, so every test stayed "Testing…" forever.
        while let Some(result) = app.try_recv_provider_test_result() {
            force_next_draw = true;
            app.overlay_stack.deliver_provider_test(&result);
        }

        // Hosted token mints finish the same way. The answer is parked on the
        // app rather than handed to a screen by position: an open `/mcps`
        // collects it on its next tick, and a closed one finds it on open.
        while let Some(minted) = app.try_recv_mcp_token() {
            force_next_draw = true;
            app.mcp_token_inflight = false;
            app.pending_mcp_token = Some(minted);
        }

        // Model lists do the same, for the same reason: `/model` asks the
        // provider on a thread, and the answer lands here rather than inside a
        // draw that would freeze the screen until the request timed out.
        while let Some(result) = app.try_recv_models_loaded() {
            force_next_draw = true;
            app.record_models(&result);
            apply_context_metadata(&mut app, &result);
            app.overlay_stack.deliver_models(&result);
        }

        // An overlay collects its own background answer here: a team list, a
        // minted key. Rendering is not where state changes, and a keypress is
        // not guaranteed, so neither can drain a channel of its own.
        //
        // The stack is lifted out for the call: an overlay reports back by
        // writing to the app (a transcript line, the prompt it fills in), and
        // `&mut app.overlay_stack` beside `&mut app` is two borrows of one value.
        {
            let mut stack = std::mem::take(&mut app.overlay_stack);
            stack.tick(&mut app);
            app.overlay_stack = stack;
        }

        // Verbs run on their own thread so the screen stays live: `/stats`
        // makes two cloud calls with a 30-second timeout each, and run inline
        // that froze the frame in a way no one can tell from a hang.
        while let Some(done) = app.try_recv_verb() {
            force_next_draw = true;
            finish_verb(&mut app, &store, &mut session, done);
            refresh(ctx, &mut app, &session);
        }
        // Progress lines arrive off-thread; drain them into a bounded buffer so
        // the overlay can draw a stable stage list instead of raw stderr bytes.
        while let Ok(line) = app.progress_rx.try_recv() {
            force_next_draw = true;
            if app.progress_lines.len() >= 64 {
                app.progress_lines.pop_front();
            }
            app.progress_lines.push_back(line);
        }

        // The background graph index reports its stages here. The frame is
        // drawn every pass, so the row animates without a timer of its own.
        match app.graph_index.poll() {
            Some(crate::tui::graph_index::Finished::Indexed) => {
                force_next_draw = true;
                refresh(ctx, &mut app, &session)
            }
            Some(crate::tui::graph_index::Finished::Failed(error)) => {
                force_next_draw = true;
                graph_index_failed(&mut app, &error)
            }
            None => {}
        }
        // A post-`/cd` graph status computed off-thread lands here: refresh
        // the brief with the real facts and index the new root in the
        // background when its graph is missing or behind.
        if let Some(rx) = &app.graph_status_rx
            && let Ok(graph) = rx.try_recv()
        {
            force_next_draw = true;
            app.graph_status_rx = None;
            refresh_with_graph(ctx, &mut app, &session, &graph);
            if should_index_for(&graph) {
                app.graph_index.start(ctx);
            }
        }
        // Deferred-launch compute lands the same way: the brief, settings,
        // account and project facts computed off-thread are applied here,
        // and only here does the tour present — after the first frame the
        // person could already act on, never before it.
        let landed = match app.launch_rx.take() {
            None => None,
            Some(rx) => match rx.try_recv() {
                Ok(compute) => Some(compute),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    app.launch_rx = Some(rx);
                    None
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            },
        };
        if let Some(compute) = landed {
            force_next_draw = true;
            if let Some(error) = &compute.vault_error {
                app.notify(
                    format!("Vault could not be prepared: {error}"),
                    Duration::from_secs(5),
                );
            }
            if let Some(usage) = &compute.usage {
                app.slash.adopt(usage.clone());
            }
            if plan.team_updates {
                fetch_team_updates(ctx, &mut app);
            }
            if let Some(home) = compute.home {
                app.home = Some(home);
                app.graph_attention = None;
            }
            if let Some(context) = compute.context {
                app.context = context;
            }
            if plan.provider {
                refresh_provider_status(&mut app, &session, compute.settings.as_ref());
            }
            if plan.account {
                app.account = compute.account;
            }
            if plan.project {
                app.project = compute.project;
            }
            if plan.report {
                crate::report::started(ctx, &app.name, &session);
            }
            if plan.update_check {
                let tx = update_tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(crate::update_cmd::passive_notice(
                        memnoth_update::Channel::Stable,
                    ));
                });
            }
        }
        // The release check answers once, on the first frame after it lands.
        // One entry, filed as information: it is not an error, and it must not
        // look like the answer to anything the person asked.
        if let Ok(Some(notice)) = update_rx.try_recv() {
            force_next_draw = true;
            if let Some(home) = &mut app.home {
                home.update_available = Some(notice.latest.clone());
            }
            app.push(EntryRole::Info, notice.text());
        }

        let title = if app.busy {
            "memnoth · working".to_string()
        } else if attention {
            "memnoth · done".to_string()
        } else {
            let generated = crate::session::title_of(&session);
            if !generated.is_empty() {
                format!("memnoth · {generated}")
            } else if app.name == crate::session::DEFAULT_SESSION
                || crate::session::is_generated_chat_name(&app.name)
            {
                "memnoth".to_string()
            } else {
                format!("memnoth · {}", app.name)
            }
        };
        if title != last_title {
            set_terminal_title(&title);
            last_title = title;
        }
        draw_session_frame_if_changed(
            &mut terminal,
            &mut app,
            &mut last_drawn_signature,
            force_next_draw,
        )?;
        force_next_draw = false;

        // The screen is up. Only now may the machine be asked about its vault,
        // graph, keys, teams and releases. This is the one transition the
        // startup-ordering tests pin: none of that work is allowed before this
        // point, and all of it is visible to the very next frame.
        if !plan.first_frame_done {
            plan = LaunchPlan::after_frame();
            finish_launch(
                ctx,
                &mut app,
                &session,
                LaunchInputs {
                    store: &store,
                    first_run,
                    plan,
                },
            );
        }

        // Animation gets the frame cadence; an idle screen keeps the cheaper
        // poll. Sampling an 80 ms spinner every 150 ms skipped every other
        // frame, which reads as a stutter rather than as rotation.
        let poll_ms = if app.animating() { 80 } else { 150 };
        if event::poll(Duration::from_millis(poll_ms)).context("cannot poll the keyboard")? {
            // Any handled event may have mutated state the signature does
            // not enumerate — keys, mouse, paste, focus, and a resize (whose
            // new size the signature also carries). The next frame draws
            // whatever the signature says; only a poll timeout can skip.
            force_next_draw = true;
            match event::read().context("cannot read the keyboard")? {
                // Focus and resize carry no command; the panes pick up the new
                // size on the next draw. Paste is text: the open overlay
                // gets it first (an API key is always pasted into `/connect`),
                // and with no overlay it goes in the prompt, because losing a
                // pasted stack trace is the worst thing a terminal agent can do
                // with it.
                Event::FocusGained => {
                    focused = true;
                    attention = false;
                }
                Event::FocusLost => focused = false,
                Event::Paste(text) => {
                    if !app.overlay_stack.handle_paste(&text) && !app.overlay_stack.has_overlay() {
                        app.insert_paste(&text);
                        app.sync_slash();
                    }
                }
                Event::Resize(_, _) => {}
                Event::Mouse(mouse)
                    if !app.overlay_stack.has_overlay()
                        && matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                        && app.context_hit.is_some_and(|(row, start, end)| {
                            mouse.row == row && mouse.column >= start && mouse.column < end
                        }) =>
                {
                    open_overlay(&mut app, crate::tui::overlays::OverlayKind::Context);
                }
                Event::Mouse(mouse) if !app.overlay_stack.has_overlay() && app.home_showing() => {
                    if handle_composer_mouse(&mut app, mouse) {
                        // Composer selection owns pointer drags over the prompt.
                    } else {
                        match mouse.kind {
                            MouseEventKind::Down(MouseButton::Left) => {
                                if let Some(row) =
                                    app.rail_selection_line_at(mouse.column, mouse.row)
                                {
                                    app.rail_selection_anchor = Some(row);
                                    app.rail_selection = None;
                                    app.home_selection_anchor = None;
                                    app.home_selection = None;
                                } else if let Some(row) =
                                    app.home_selection_line_at(mouse.column, mouse.row)
                                {
                                    app.home_selection_anchor = Some(row);
                                    app.home_selection = None;
                                    app.rail_selection_anchor = None;
                                    app.rail_selection = None;
                                } else {
                                    app.home_selection_anchor = None;
                                    app.home_selection = None;
                                    app.rail_selection_anchor = None;
                                    app.rail_selection = None;
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left)
                                if app.rail_selection_anchor.is_some() =>
                            {
                                let row =
                                    mouse.row.saturating_sub(app.rail_selection_origin.1) as usize;
                                app.extend_rail_selection(row);
                            }
                            MouseEventKind::Drag(MouseButton::Left)
                                if app.home_selection_anchor.is_some() =>
                            {
                                let row =
                                    mouse.row.saturating_sub(app.home_selection_origin.1) as usize;
                                app.extend_home_selection(row);
                            }
                            MouseEventKind::Up(MouseButton::Left)
                                if app.rail_selection_anchor.is_some() =>
                            {
                                if app.rail_selection.is_some() {
                                    let row = mouse.row.saturating_sub(app.rail_selection_origin.1)
                                        as usize;
                                    app.extend_rail_selection(row);
                                    if let Some(text) = app.finish_rail_selection() {
                                        copy_selection(&mut app, &text);
                                    }
                                } else {
                                    app.rail_selection_anchor = None;
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left)
                                if app.home_selection_anchor.is_some() =>
                            {
                                if app.home_selection.is_some() {
                                    let row = mouse.row.saturating_sub(app.home_selection_origin.1)
                                        as usize;
                                    app.extend_home_selection(row);
                                    if let Some(text) = app.finish_home_selection() {
                                        copy_selection(&mut app, &text);
                                    }
                                } else {
                                    app.home_selection_anchor = None;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                // The wheel is the one mouse event that carries a command: a
                // touchpad swipe is a scroll, and a visible scrollbar no gesture
                // moves is a lie. Overlays and the brief own their own keys, so
                // the wheel belongs to the transcript.
                Event::Mouse(mouse) if !app.overlay_stack.has_overlay() && !app.home_showing() => {
                    if handle_composer_mouse(&mut app, mouse) {
                        // Composer selection owns pointer drags over the prompt.
                    } else {
                        match mouse.kind {
                            MouseEventKind::ScrollUp => app.wheel(WHEEL_LINES, true),
                            MouseEventKind::ScrollDown => app.wheel(WHEEL_LINES, false),
                            MouseEventKind::Down(MouseButton::Left) => {
                                app.mouse_row = Some(mouse.row);
                                // A click on a follow-up button fills the composer
                                // with that prompt as an editable draft and focuses
                                // it. Nothing is sent, and `scroll`/`follow` are not
                                // touched — the view stays exactly where it was.
                                if let Some(target) = app
                                    .detail_rows
                                    .iter()
                                    .find(|(row, _)| *row == mouse.row)
                                    .map(|(_, target)| *target)
                                {
                                    // A historical summary header opens its group;
                                    // a delegation row is the bridge to the fleet
                                    // and opens the Agent Deck on the run it names.
                                    match target {
                                        crate::tui::app::DetailTarget::Entry(index)
                                            if app.entries.get(index).is_some_and(|entry| {
                                                entry.role == EntryRole::Agent
                                            }) =>
                                        {
                                            app.focus_agent = app
                                                .entries
                                                .get(index)
                                                .and_then(|entry| entry.tool_call_id.clone());
                                            open_overlay(
                                                &mut app,
                                                crate::tui::overlays::OverlayKind::Deck,
                                            );
                                        }
                                        _ => {
                                            app.activate_detail_target(target);
                                        }
                                    }
                                } else if let Some(button) = app
                                    .follow_up_rows
                                    .iter()
                                    .find(|(row, _)| *row == mouse.row)
                                    .map(|(_, button)| *button)
                                {
                                    app.activate_follow_up(button);
                                } else {
                                    if let Some(row) =
                                        app.rail_selection_line_at(mouse.column, mouse.row)
                                    {
                                        app.rail_selection_anchor = Some(row);
                                        app.rail_selection = None;
                                        app.reset_selection();
                                    } else {
                                        app.rail_selection_anchor = None;
                                        app.rail_selection = None;
                                        app.reset_selection();
                                    }
                                    if app.rail_selection_anchor.is_none()
                                        && let Some(line) = app.visual_line_at_pointer(mouse.row)
                                    {
                                        app.begin_selection(line);
                                    }
                                }
                            }
                            MouseEventKind::Drag(MouseButton::Left) => {
                                app.mouse_row = Some(mouse.row);
                                if app.rail_selection_anchor.is_some() {
                                    let row = mouse.row.saturating_sub(app.rail_selection_origin.1)
                                        as usize;
                                    app.extend_rail_selection(row);
                                } else if let Some(line) = app.visual_line_at_pointer(mouse.row) {
                                    app.extend_selection(line);
                                }
                            }
                            MouseEventKind::Up(MouseButton::Left) => {
                                if app.rail_selection_anchor.is_some() {
                                    if app.rail_selection.is_some() {
                                        let row =
                                            mouse.row.saturating_sub(app.rail_selection_origin.1)
                                                as usize;
                                        app.extend_rail_selection(row);
                                        if let Some(text) = app.finish_rail_selection() {
                                            copy_selection(&mut app, &text);
                                        }
                                    } else {
                                        app.rail_selection_anchor = None;
                                    }
                                } else if app.selection.is_some() {
                                    if let Some(line) = app.visual_line_at_pointer(mouse.row) {
                                        app.extend_selection(line);
                                    }
                                    if let Some(text) = app.finish_selection() {
                                        copy_selection(&mut app, &text);
                                    }
                                } else {
                                    app.reset_selection();
                                }
                            }
                            // Pointer motion is tracked for one thing only: the
                            // thinking header's expand hint appears while the
                            // pointer rests on it, and nowhere else.
                            MouseEventKind::Moved => app.mouse_row = Some(mouse.row),
                            // Horizontal scroll and non-left clicks have no action.
                            _ => {}
                        }
                    }
                }
                // An open overlay owns the mouse: the wheel scrolls its list
                // and clicks land on its rows, because a gesture that moves
                // the transcript behind a modal is a gesture that lies.
                Event::Mouse(mouse) => {
                    let mut stack = std::mem::take(&mut app.overlay_stack);
                    let action = stack.handle_mouse(mouse, &mut app);
                    app.overlay_stack = stack;
                    match action {
                        Some(crate::tui::overlays::OverlayAction::Close) => {
                            app.overlay_stack.pop();
                        }
                        Some(crate::tui::overlays::OverlayAction::CloseAll) => {
                            while app.overlay_stack.pop().is_some() {}
                        }
                        _ => {}
                    }
                }
                // Windows reports press and release; acting on both would type
                // every character twice. Every other `Event::Key` arm below
                // this one is unreachable, so this must stay the only one.
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    attention = false;
                    // A terminal that drops Shift from Enter makes the two
                    // chords identical; the physical key tells them apart
                    // while the event is the newest thing that happened.
                    let key = restore_shift_enter(key);
                    if let Some(mut picker) = app.cd_picker.take() {
                        match cd_picker_action(&key) {
                            CdPickerAction::Up => {
                                let len = picker.entries.len().max(1);
                                picker.selected = (picker.selected + len - 1) % len;
                                app.cd_picker = Some(picker);
                            }
                            CdPickerAction::Down => {
                                let len = picker.entries.len().max(1);
                                picker.selected = (picker.selected + 1) % len;
                                app.cd_picker = Some(picker);
                            }
                            CdPickerAction::Open => {
                                if let Some(path) = picker.entries.get(picker.selected) {
                                    let raw = path.to_string_lossy().into_owned();
                                    begin_cd(&mut app, ctx, &store, &session, &raw);
                                }
                            }
                            // Reset is the card's button back to the folder
                            // the terminal opened in. It takes the ordinary
                            // `/cd` commit, so the trust checks and the saved
                            // working directory stay one behaviour, not two.
                            CdPickerAction::Reset => {
                                let launch = app.launch_root.clone();
                                if launch.as_os_str().is_empty() {
                                    app.push(
                                        EntryRole::Info,
                                        "no launch folder recorded — start memnoth from the folder you want to return to, or use /cd <path>",
                                    );
                                } else {
                                    let raw = launch.to_string_lossy().into_owned();
                                    begin_cd(&mut app, ctx, &store, &session, &raw);
                                }
                            }
                            CdPickerAction::Cancel => {
                                app.push(EntryRole::Info, "stay here · nothing was changed");
                            }
                            CdPickerAction::Keep => app.cd_picker = Some(picker),
                        }
                    } else if let Some(pending) = app.pending_cd.take() {
                        // An untrusted `/cd` waits for one explicit key. Any
                        // other key leaves the decision standing, so a stray
                        // character can never move the session.
                        match pending_cd_action(&key) {
                            PendingCdAction::Trust => finish_cd(
                                &mut app,
                                ctx,
                                &store,
                                &session,
                                &pending.raw,
                                crate::cd::MoveMode::Trusted,
                            ),
                            PendingCdAction::Restricted => finish_cd(
                                &mut app,
                                ctx,
                                &store,
                                &session,
                                &pending.raw,
                                crate::cd::MoveMode::Restricted,
                            ),
                            PendingCdAction::Cancel => {
                                clear_pending_preview();
                                app.push(EntryRole::Info, "stay here · nothing was changed");
                            }
                            PendingCdAction::Keep => app.pending_cd = Some(pending),
                        }
                    } else if let Some(pending) = app.pending_consent.take() {
                        // The parked verb is the verb that runs. A key that is
                        // not an answer (Enter included) leaves the question
                        // standing rather than quietly discarding it.
                        match decision_answer(&key) {
                            Some(true) => {
                                run_verb(&mut app, ctx, &pending.line, pending.verb);
                            }
                            Some(false) => {
                                app.push(EntryRole::Info, "cancelled · nothing was changed");
                            }
                            None => app.pending_consent = Some(pending),
                        }
                    } else if let Some(pending) = app.pending_shell.take() {
                        // Three outcomes, not two: a key that is not an answer
                        // must leave the question standing. Only y/n/esc
                        // decide (Enter never does), and the command that was
                        // parked is the command that runs — it is not looked
                        // up a second time.
                        match decision_answer(&key) {
                            Some(true) => {
                                // The box keeps its promise: `background` decides
                                // whether this lands in the transcript or on the
                                // rail, and the command is the parked one.
                                if pending.background {
                                    start_job(&mut app, ctx, &pending.command);
                                } else {
                                    execute_shell_command(&mut app, ctx, &pending.command);
                                }
                                app.push(
                                    EntryRole::Info,
                                    format!("approved · {}", pending.command),
                                );
                            }
                            Some(false) => {
                                app.push(
                                    EntryRole::Info,
                                    format!("declined · {} was not run", pending.command),
                                );
                            }
                            None => app.pending_shell = Some(pending),
                        }
                    } else if let Some(pending) = approval.take() {
                        // Every answer goes through `decision_answer`, where
                        // Enter is not one and Ctrl-C declines: a pending
                        // approval is a question, and Ctrl-C answers it
                        // before it is ever a quit (see the ladder).
                        let decision = decision_answer(&key);
                        match decision {
                            Some(answer) => {
                                let _ = pending.reply.send(answer);
                                app.push(
                                    EntryRole::Info,
                                    format!(
                                        "{} · {}",
                                        if answer { "approved" } else { "declined" },
                                        pending.title
                                    ),
                                );
                                app.approval = None;
                            }
                            None => approval = Some(pending),
                        }
                    } else {
                        // First let overlays handle the key. The stack is moved
                        // out for the call so the overlay can borrow the app it
                        // is acting on; modals are single-threaded by design.
                        // Ctrl-C is peeled here, before the stack sees it: an
                        // open overlay consumes every key it is offered, so
                        // the ladder in `handle_key` could never run under
                        // one. See `dispatch_key_to_overlay_stack`.
                        let mut stack = std::mem::take(&mut app.overlay_stack);
                        let action = dispatch_key_to_overlay_stack(&mut stack, key, &mut app);
                        // A surface that acts hands over the line instead of
                        // running it: it lands in the composer, editable, and
                        // the key that asked is done.
                        let draft = stack.take_prompt();
                        app.overlay_stack = stack;
                        if let Some(draft) = draft {
                            app.draft(draft);
                        }
                        // No overlay was open: the session gets the key. When
                        // one is open it owns every key, so nothing it ignores
                        // can leak into the prompt behind it.
                        match action {
                            // A paste arrives here as a stream of key events on
                            // Windows. It gets first refusal so its newline is
                            // inserted as text; everything else is a keystroke.
                            None => {
                                let pasted = paste_burst_edit(
                                    &mut app,
                                    &mut paste,
                                    key,
                                    Instant::now(),
                                    cfg!(windows),
                                );
                                if !pasted {
                                    handle_key(&mut app, key, &ctx.root);
                                }
                            }
                            Some(crate::tui::overlays::OverlayAction::Close) => {
                                app.overlay_stack.pop();
                            }
                            Some(crate::tui::overlays::OverlayAction::CloseAll) => {
                                while app.overlay_stack.pop().is_some() {}
                            }
                            Some(crate::tui::overlays::OverlayAction::Push(kind)) => {
                                open_overlay(&mut app, kind);
                            }
                            Some(crate::tui::overlays::OverlayAction::Replace(kind)) => {
                                app.overlay_stack.pop();
                                open_overlay(&mut app, kind);
                            }
                            Some(crate::tui::overlays::OverlayAction::None) => {}
                        }
                    }
                }
                // Key releases, repeats and any future key event kind: no
                // command. This arm must come after the `Press` arm, never
                // before it, or nothing above is ever reached.
                Event::Key(_) => {}
            }
        }
        // The paste's keys have stopped: the newline the clipboard ended with
        // is not part of the text the person meant to keep.
        paste.settle(&mut app, Instant::now());
        // A cancel requested from the keyboard is honoured here, where the
        // in-flight receiver lives. Dropping it discards the answer instead of
        // letting a turn the person abandoned land in the transcript later.
        if app.cancel_turn {
            force_next_draw = true;
            app.cancel_turn = false;
            if discard_turn(
                &mut app,
                &mut busy,
                &mut approval,
                "turn cancelled — its answer will be discarded",
            ) {
                refresh(ctx, &mut app, &session);
            }
        }

        if app.pending_submit {
            force_next_draw = true;
            handle_submit(
                &mut app,
                ctx,
                &store,
                &mut session,
                &mut busy,
                &mut approval,
            );
        }

        // A screen may ask for a different conversation — `/new`, or a row in
        // the sessions picker — but it may not open one: the file is recorded
        // here, by this loop, and a second writer is how a transcript forks.
        // Taken before the draw so the next frame is already the new session,
        // and never while a turn is in flight: the answer would land in a
        // conversation nobody is looking at.
        // `/rewind`'s `f`: the fork is written here, where the session is, and
        // opened by the switch just below in this same pass. Its note is shown
        // after the switch, which clears the screen.
        let mut fork_note = None;
        if let Some(picked) = app.pending_fork.take() {
            force_next_draw = true;
            if busy.is_some() {
                app.push(
                    EntryRole::Info,
                    "a turn is still running \u{2014} cancel it, then fork".to_string(),
                );
            } else {
                fork_note = fork_at(&mut app, &store, &session, &picked);
            }
        }
        if let Some(switch) = app.pending_session.take() {
            force_next_draw = true;
            if busy.is_some() {
                app.push(
                    EntryRole::Info,
                    "this turn is still recording into the session \u{2014} cancel it, then switch"
                        .to_string(),
                );
                // The prompt waited for a switch that did not happen; firing it
                // now would file it into the conversation the person left.
                app.pending_prompt = None;
            } else {
                match switch_session(ctx, &mut app, &store, &mut session, switch) {
                    Ok(()) => {
                        // A question typed on the brief waited for the fresh
                        // conversation this switch just created.
                        if let Some(prompt) = app.pending_prompt.take() {
                            app.input = prompt;
                            busy = submit(&mut app, ctx, &store, &mut session);
                        }
                    }
                    Err(error) => {
                        app.pending_prompt = None;
                        app.push(EntryRole::Error, format!("{error:#}"));
                    }
                }
            }
        }
        if let Some(note) = fork_note {
            app.push(EntryRole::Info, note);
        }
    }

    // The row's `ended_at` is what rolls the session into the usage charts, so
    // the close is reported before the screen is torn down. `settle` has already
    // written the session file; this only tells the plane about it.
    crate::report::finished(ctx, &app.name, &session);
    // The close is queued, and the process is about to end: the worker is a
    // detached thread, so without waiting here the one report that makes the
    // plane roll this session into usage is killed with the process and the row
    // stays `running`. Bounded, so an unreachable plane delays exit by at most
    // five seconds and never more.
    crate::report::flush(std::time::Duration::from_secs(5));

    drop(terminal);
    drop(guard);
    if let Ok(path) = store.path(&app.name)
        && path.is_file()
        && let Some(name) = path.file_stem().and_then(|stem| stem.to_str())
    {
        println!("Resume this session with:\n{}", resume_command(name));
    }
    Ok(())
}
