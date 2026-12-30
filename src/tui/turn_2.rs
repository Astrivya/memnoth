/// Run one submitted line, returning a turn that is now in flight.
fn submit(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &mut Session,
) -> Option<Busy> {
    let line = app.take_input();
    if line.is_empty() {
        return None;
    }
    app.remember_history(&line);
    if let Some(edit) = app.pending_edit.take() {
        edit_cut(app, store, session, &edit, &line);
    }

    // `/ext:<extension>:<command>` expands to the prompt the extension ships
    // and then takes the ordinary Ask path. An extension command is a prompt,
    // not a second execution model inside the TUI.
    let line = if line.trim_start().starts_with("/ext:") {
        match crate::extension_commands::expand(&ctx.home, &line) {
            Ok(Some(body)) => body,
            Ok(None) => line,
            Err(error) => {
                app.push(EntryRole::Error, format!("{error}"));
                return None;
            }
        }
    } else {
        line
    };

    match parse_line(&line) {
        Parsed::Empty => None,
        Parsed::Quit => {
            app.quit = true;
            None
        }
        Parsed::Clear => {
            app.clear();
            None
        }
        Parsed::Home => {
            app.open_home();
            None
        }
        Parsed::NewChat(name) => {
            // Parked rather than performed: the `Session` and its writer belong
            // to the run loop, and this function only has the screen.
            app.pending_session = Some(SessionSwitch::New(name.unwrap_or_default()));
            None
        }
        Parsed::Sessions => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Sessions);
            None
        }
        // `/vault` is a place, and `/vault <subject>` is that place already
        // pointed at the claim: the chain for it is open when it paints.
        Parsed::VaultOpen { subject } => {
            match subject {
                Some(subject) => crate::tui::overlays::present(
                    app,
                    Box::new(crate::tui::overlays::VaultOverlay::with_subject(subject)),
                ),
                None => open_overlay(app, crate::tui::overlays::OverlayKind::Vault),
            }
            None
        }
        // `/evidence <subject>` is a chain too, so it opens now rather than
        // after a worker round trip. The overlay reads the same composer the
        // verb answers with, so the two doors cannot disagree about the proof.
        Parsed::Run(Verb::Evidence(args)) => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::EvidenceOverlay::with_subject(
                    args.subject,
                )),
            );
            None
        }
        // `/delegate` runs the real provider-backed delegate verb on a worker
        // thread (same path as `mn delegate`), so the UI stays live and no
        // synthetic worktree or vault proposal is ever fabricated here.
        Parsed::Run(Verb::Delegate(args)) => {
            run_verb(app, ctx, &line, Verb::Delegate(args));
            None
        }
        Parsed::Run(Verb::Rename(args)) => {
            rename_session(app, ctx, session, &args.name);
            None
        }
        Parsed::CheckpointsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Checkpoints);
            None
        }
        Parsed::ContextVerifyOverlay { path, turn } => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::ContextVerifyOverlay::with_request(
                    path, turn,
                )),
            );
            None
        }
        Parsed::ExitRampOverlay { path } => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::ExitRampOverlay::with_request(path)),
            );
            None
        }
        // The JSON surfaces open on the line they were typed with: the
        // tranche cores are stateless, so the overlay renders the receipt
        // for exactly that JSON and says nothing is stored behind it.
        Parsed::ReviewOverlay(tab, input) => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::ReviewOverlay::with_input(tab, input)),
            );
            None
        }
        Parsed::MissionOverlay(input) => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::MissionOverlay::with_input(input)),
            );
            None
        }
        Parsed::AuditOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Audit);
            None
        }
        Parsed::Run(Verb::Onboarding) => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Onboarding);
            None
        }
        Parsed::Run(Verb::Merge(args)) => {
            merge_child(app, &args.branch);
            None
        }
        // `/goal` and `/plan` write the session's goal file and then open the
        // overlay on the row they just wrote, so the screen and the store
        // cannot describe two different states.
        Parsed::Run(Verb::Goal(args)) => {
            open_goal(app, ctx, args.condition.as_deref());
            None
        }
        Parsed::Run(Verb::Plan(args)) => {
            match args.action.as_deref() {
                Some("generate") => match crate::tui::commands::plan::generate(
                    ctx,
                    args.name.as_deref().or(Some(app.name.as_str())),
                    args.brief.as_deref(),
                ) {
                    Ok(outcome) => app.push(EntryRole::Info, outcome.text),
                    Err(error) => app.push(EntryRole::Error, error.message),
                },
                Some("verify") => match crate::tui::commands::plan::verify(
                    ctx,
                    args.name.as_deref().or(Some(app.name.as_str())),
                ) {
                    Ok(outcome) => app.push(EntryRole::Info, outcome.text),
                    Err(error) => app.push(EntryRole::Error, error.message),
                },
                _ => {
                    // `--disable` keeps the overlay-only behaviour: the stored
                    // plan opens and the mode gating the next turn does not move.
                    open_plan(
                        app,
                        ctx,
                        args.name.as_deref(),
                        args.step.as_deref(),
                        !args.disable,
                    );
                }
            }
            None
        }
        // Destructive verbs are answered on the TUI's own surface. The CLI's
        // prompt would print inside the composer (that is exactly how
        // `/uninstall` broke), so the verb is parked and the modal asks.
        Parsed::Run(Verb::Install(args)) if !args.force => {
            let dir = crate::update_cmd::default_install_dir()
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| "the default install directory".to_string());
            app.pending_consent = Some(PendingConsent {
                line: line.clone(),
                body: format!(
                    "Install this build outside the workspace?\n\n  destination  {dir}\n  files        memnoth, mn, memnoth-mcp\n\nVault, sessions and audit logs are not touched.\n\n  y install   ·   n / esc cancel"
                ),
                verb: Verb::Install(args),
            });
            None
        }
        Parsed::Run(Verb::Uninstall(args)) if !args.yes && !args.dry_run => {
            let dir = std::env::current_exe()
                .ok()
                .and_then(|exe| exe.parent().map(|dir| dir.display().to_string()))
                .unwrap_or_else(|| "the install directory".to_string());
            app.pending_consent = Some(PendingConsent {
                line: line.clone(),
                body: format!(
                    "Uninstall memnoth from this directory?\n\n  directory  {dir}\n  removes    memnoth, mn, memnoth-mcp, shell completions\n  keeps      your vault, sessions, and audit logs\n\nIf this session is running from there, removal finishes after it exits.\n\n  y uninstall   ·   n / esc cancel"
                ),
                // The modal *is* the confirmation. Passing the verb through
                // with `yes = false` would make `execute_uninstall` ask a
                // second time, on stdin, over the alternate screen — the
                // exact bug this box replaces.
                verb: Verb::Uninstall(crate::cli::UninstallArgs { yes: true, ..args }),
            });
            None
        }
        Parsed::Run(Verb::Session(mut args)) => {
            if let crate::cli::SessionCommand::Status(status) = &mut args.action {
                if status.name.is_none() {
                    status.name = Some(session.id.clone());
                }
                let saved = store
                    .path(&session.id)
                    .ok()
                    .is_some_and(|path| path.exists());
                if !saved {
                    let user = session
                        .messages
                        .iter()
                        .filter(|message| message.role == memnoth_session::Role::User)
                        .count();
                    let assistant = session
                        .messages
                        .iter()
                        .filter(|message| message.role == memnoth_session::Role::Assistant)
                        .count();
                    let tool = session.messages.len().saturating_sub(user + assistant);
                    app.push(
                        EntryRole::Info,
                        format!(
                            "Session: {}\nModel: {}\nMessages: {} ({user} user, {assistant} assistant, {tool} tool)",
                            session.id,
                            session.model,
                            session.messages.len()
                        ),
                    );
                    return None;
                }
            }
            run_verb(app, ctx, &line, Verb::Session(args));
            None
        }
        Parsed::Run(Verb::Compact(args)) => {
            start_compact(app, ctx, store, session, &line, args.focus.as_deref());
            None
        }
        Parsed::Run(Verb::Recap) => {
            start_recap(app, ctx, session, &line);
            None
        }
        Parsed::Run(verb) => {
            run_verb(app, ctx, &line, verb);
            None
        }
        Parsed::TeamsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Teams);
            None
        }
        Parsed::OrganizationOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Organization);
            None
        }
        Parsed::KeyCreate {
            name,
            scope,
            project,
            expires_in_days,
            never_expires,
        } => {
            // The flags that were typed are the form's starting values: a typed
            // flag is never silently dropped on the way to another screen.
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::KeyCreateOverlay::seeded(
                    name,
                    scope,
                    project,
                    expires_in_days,
                    never_expires,
                )),
            );
            None
        }
        Parsed::Invite { email, role } => {
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::InviteOverlay::seeded(email, role)),
            );
            None
        }
        Parsed::Ask(words) => {
            // A prompt typed on the brief opens a fresh conversation, always.
            // The brief is drawn over the resumed file — that is what keeps its
            // history one `esc` away — so answering here filed the new question
            // into a conversation the person had only glanced at. The loop owns
            // the session file, so the line is parked with the switch and
            // replayed once the fresh session exists.
            if prompt_wants_fresh_chat(app) {
                app.pending_session = Some(SessionSwitch::New(String::new()));
                app.pending_prompt = Some(line);
                return None;
            }
            ask(app, ctx, store, session, &line, &words)
        }
        Parsed::Search(words) => {
            local_search(app, ctx, store, session, &line, &words);
            None
        }
        Parsed::Shell(cmd) => {
            run_shell(app, ctx, &cmd);
            None
        }
        Parsed::Init => {
            run_init(app, ctx);
            None
        }
        Parsed::Memory => {
            run_memory(app, ctx);
            None
        }
        Parsed::MemoryOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Memory);
            None
        }
        Parsed::Help => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Help);
            None
        }
        Parsed::StatsOverlay => {
            let snapshot = crate::stats::collect(ctx);
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::stats::StatsOverlay::new(snapshot)),
            );
            None
        }
        Parsed::UsageReport { json } => {
            let text = crate::tui::commands::usage::render(
                session,
                app.context_window_size,
                &app.context_model,
                &app.context_provider,
                app.context_window_source.as_deref(),
                app.reasoning_effort.as_deref(),
                json,
            );
            app.push(EntryRole::Answer, text);
            None
        }
        Parsed::ModelsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Models);
            None
        }
        Parsed::McpsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Mcps);
            None
        }
        Parsed::LiveOverlay => {
            // `/live` is the Mcps screen preset to its traffic tab, not a
            // second overlay kind: one surface, two doors.
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::overlays::McpsOverlay::with_live()),
            );
            None
        }
        Parsed::ThemePicker => {
            open_overlay(app, crate::tui::overlays::OverlayKind::ThemePicker);
            None
        }
        Parsed::Mode(mode) => {
            let mode = mode.unwrap_or_else(|| app.mode.cycle());
            let saved = app.set_mode(mode);
            app.push(
                EntryRole::Info,
                format!(
                    "{} mode · refuses {}{}",
                    mode.heading(),
                    mode.refusal(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Autonomy(level) => {
            let level = level.unwrap_or_else(|| app.autonomy.cycle());
            let saved = app.set_autonomy(level);
            app.push(
                EntryRole::Info,
                format!(
                    "Autonomy {} · {}{}",
                    level.as_str(),
                    level.label(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Thinking(view) => {
            // A bare `/thinking` cycles; the row names what it landed on, so the
            // cycle explains itself without a second command.
            let view = view.unwrap_or_else(|| app.thinking_view.cycle());
            let saved = app.set_thinking(view);
            app.push(
                EntryRole::Info,
                format!(
                    "Thinking display: {}{}",
                    view.label(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Detail(mode) => {
            let mode = mode.unwrap_or_else(|| app.detail_mode.cycle());
            let saved = app.set_detail_mode(mode);
            app.push(
                EntryRole::Info,
                format!(
                    "Transcript detail: {}{}",
                    mode.label(),
                    if saved {
                        " — saved"
                    } else {
                        " — this session only"
                    }
                ),
            );
            None
        }
        Parsed::Dossier(open) => {
            let next = open.unwrap_or(!app.dossier);
            if next && app.screen_width < 110 {
                open_overlay(app, crate::tui::overlays::OverlayKind::Dossier);
                return None;
            }
            let saved = if next {
                app.active_pane = 0;
                app.pane_layout = 0;
                app.set_dossier(true)
            } else {
                app.set_dossier(false)
            };
            app.push(
                EntryRole::Info,
                format!(
                    "Case File rail: {}{}",
                    if next { "on" } else { "off" },
                    if saved {
                        " — saved"
                    } else {
                        " — this session only"
                    }
                ),
            );
            None
        }
        Parsed::ThemePalette(palette) => {
            crate::tui::theme::init_palette(palette);
            app.theme = palette.theme();
            app.config.ui.get_or_insert_default().theme = Some(palette.id().to_string());
            let saved = app.config.save(&app.config_path).is_ok();
            app.push(
                EntryRole::Info,
                format!(
                    "Theme set to {}{}",
                    palette.label(),
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            None
        }
        Parsed::Tasks(command) => {
            run_tasks(app, ctx, command);
            None
        }
        Parsed::SearchOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Search);
            None
        }
        Parsed::ContextOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Context);
            None
        }
        Parsed::DiffOverlay => {
            let overlay = crate::tui::overlays::DiffOverlay::from_workspace(&ctx.root);
            crate::tui::overlays::present(app, Box::new(overlay));
            None
        }
        Parsed::RewindOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Rewind);
            None
        }
        Parsed::PermissionsOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Permissions);
            None
        }
        Parsed::FeedbackOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Feedback);
            None
        }
        Parsed::IssueOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Issue);
            None
        }
        Parsed::ConnectOverlay => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Connect);
            None
        }
        Parsed::Login => {
            start_login(app, ctx);
            None
        }
        Parsed::Logout => {
            sign_out(app, ctx);
            None
        }
        Parsed::PaletteOverlay => {
            // The inline dropdown is the one command surface: /palette puts
            // a bare "/" in the prompt and sync_slash opens the dropdown
            // over it — the same state typing "/" produces.
            app.input = "/".to_string();
            app.cursor = 1;
            app.sync_slash();
            None
        }
        Parsed::Onboarding => {
            open_overlay(app, crate::tui::overlays::OverlayKind::Onboarding);
            None
        }
        Parsed::CommandsOverlay => {
            // /commands folds into Help: its Commands tab lists the same
            // projection rows, so there is no second browser to keep.
            open_overlay(app, crate::tui::overlays::OverlayKind::Help);
            None
        }
        Parsed::Info(message) => {
            app.push(EntryRole::Info, message);
            None
        }
        Parsed::TerminalVerb(verb) => {
            app.push(
                EntryRole::Info,
                crate::tui::app::terminal_verb_message(&verb),
            );
            None
        }
        Parsed::Usage(message) => {
            // A known command with the wrong arguments: the usage line is the
            // answer, and the session stays open so it can be retyped.
            app.push(EntryRole::Info, message);
            None
        }
        Parsed::Unknown(message) => {
            app.push(EntryRole::Error, message);
            None
        }
    }
}
/// `/tasks` and the keys the focused rail uses.
///
/// Every branch leaves a transcript line behind: a job that started silently
/// is one the person has to go looking for, and a cancel that did nothing must
/// say which of those two things happened.
fn run_tasks(app: &mut App, ctx: &AppContext, command: TasksCommand) {
    match command {
        TasksCommand::Show => app.toggle_tasks(),
        // A background job is the same command as `!cmd` with a different
        // destination, so it goes through the same rule set. The rail showed the
        // argv before; it did not ask anyone about it, and "in the background"
        // is not a permission.
        TasksCommand::Run(command) => match decide_shell(ctx, &command) {
            Ok(RuleDecision::Allow { .. }) => start_job(app, ctx, &command),
            Ok(RuleDecision::Deny { reason, rule }) => app.push(
                EntryRole::Error,
                format!(
                    "denied: {} (rule: {})\n  the job was not started",
                    reason, rule
                ),
            ),
            Ok(RuleDecision::Ask {
                reason,
                rule,
                destructive,
                kind,
            }) => {
                app.pending_shell = Some(PendingShell {
                    command,
                    decision: RuleDecision::Ask {
                        reason,
                        rule,
                        destructive,
                        kind,
                    },
                    background: true,
                });
            }
            Err(error) => app.push(
                EntryRole::Error,
                format!("sandbox: {error:#}\n  the job was not started"),
            ),
        },
        TasksCommand::Status => {
            app.sync_jobs();
            let status_text = app
                .jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .status_text();
            app.push(EntryRole::Info, status_text);
        }
        TasksCommand::Logs(id) => {
            app.sync_jobs();
            match id.or_else(|| app.tasks_pane.selected_task_id()) {
                Some(id) => push_job_logs(app, &id),
                None => app.push(
                    EntryRole::Info,
                    "no background jobs — /tasks run <command> starts one".to_string(),
                ),
            }
        }
        TasksCommand::Cancel(id) => cancel_job(app, &id),
    }
}
/// Start a command as a background job, under the same policy and boundary as
/// `!cmd`.
fn start_job(app: &mut App, ctx: &AppContext, command: &str) {
    let launch = launch_shell(ctx, command);
    say_if_unconfined(app, &launch.confinement);
    let started = app
        .jobs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .start_with(&launch.program, &launch.args, command, &ctx.root);
    match started {
        Ok(id) => {
            app.sync_jobs();
            app.focus_pane(2);
            app.push(
                EntryRole::Info,
                format!("started {id}: {command}\n  /tasks logs {id} · /tasks cancel {id}"),
            );
        }
        Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
    }
}
/// Print the tail of one job into the transcript.
fn push_job_logs(app: &mut App, id: &str) {
    let snapshot = {
        let jobs = app.jobs.lock().unwrap_or_else(|e| e.into_inner());
        jobs.get(id)
            .map(|job| (job.status.label().to_string(), job.tail(40)))
    };
    let Some((status, tail)) = snapshot else {
        app.push(EntryRole::Error, format!("no job {id}"));
        return;
    };
    let text = if tail.is_empty() {
        format!("{} · {} · no output yet", id, status)
    } else {
        format!("{} · {}\n{}", id, status, tail.join("\n"))
    };
    app.push(EntryRole::Answer, text);
}
/// Stop one job, reporting which of "stopped" and "already finished" happened.
fn cancel_job(app: &mut App, id: &str) {
    let cancelled = app
        .jobs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cancel(id);
    match cancelled {
        Ok(true) => {
            app.sync_jobs();
            app.push(EntryRole::Info, format!("cancelled {id}"));
        }
        Ok(false) => app.push(EntryRole::Info, format!("{id} has already finished")),
        Err(error) => app.push(EntryRole::Error, format!("{error:#}")),
    }
}
fn start_login(app: &mut App, ctx: &AppContext) {
    if app.login_busy {
        stop_signin(app);
        return;
    }
    if let Some(account) = &app.account {
        app.push(
            EntryRole::Info,
            format!(
                "{} · /logout first to use another account",
                login::status_line(Some(account))
            ),
        );
        return;
    }
    app.login_busy = true;
    app.login_started = Some(std::time::Instant::now());
    // A fresh flag per attempt: the previous one may still be set.
    app.login_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.push(
        EntryRole::Info,
        "sign in: asking memnoth cloud for a one-time code…".to_string(),
    );
    login::start(
        ctx.clone(),
        "memnoth-cli".to_string(),
        app.login_tx.clone(),
        app.login_cancel.clone(),
    );
}
/// Forget this machine's credentials, revoking the token best-effort.
///
/// The verb is the same one `mn auth logout` runs, so the two doors cannot
/// disagree about what signing out clears.
fn sign_out(app: &mut App, ctx: &AppContext) {
    let verb = Verb::Auth(crate::cli::AuthArgs {
        action: crate::cli::AuthCommand::Logout(crate::cli::AuthLogoutArgs {}),
    });
    match crate::commands::execute(ctx, &verb) {
        Ok(outcome) => {
            app.account = None;
            let note = if outcome.data["was_logged_in"] == false {
                "not signed in — nothing to sign out"
            } else {
                "signed out"
            };
            app.push(EntryRole::Info, note.to_string());
        }
        Err(error) => app.push(EntryRole::Error, format!("sign out: {error:#}")),
    }
}
/// `/recap` in a live session: snapshot the in-memory transcript, run the
/// summary on a worker thread with a cancellation token, and post the answer
/// back through the verb channel. Esc cancels the provider turn; nothing is
/// written back either way.
fn start_recap(app: &mut App, ctx: &AppContext, session: &Session, prompt: &str) {
    app.push(crate::tui::app::EntryRole::User, prompt);
    if let Some(running) = app.running_verb.clone() {
        app.push(
            crate::tui::app::EntryRole::Info,
            format!("still running: {running} - wait for it, or quit and start again"),
        );
        return;
    }
    if session.messages.is_empty() {
        app.push(
            crate::tui::app::EntryRole::Info,
            "nothing to recap yet - ask something first",
        );
        return;
    }
    app.running_verb = Some(prompt.to_string());
    app.note_verb(prompt);
    app.progress_lines.clear();
    app.progress_hidden = false;
    let cancel = crate::provider::CancelToken::new();
    app.verb_cancel = Some(cancel.clone());
    let snapshot = session.clone();
    let ctx = ctx.clone();
    let prompt_owned = prompt.to_string();
    let tx = app.verb_tx.clone();
    std::thread::spawn(move || {
        let result = crate::tui::commands::recap::recap_live(&ctx, &snapshot, Some(cancel))
            .map_err(|error| format!("{error:#}"));
        let _ = tx.send(crate::tui::app::VerbDone {
            prompt: prompt_owned,
            result,
            directory: None,
            compacted: None,
        });
    });
}

/// `/compact [focus]` in a live session: checkpoint on the worker thread,
/// summarise through the configured model with no tools, then show one calm
/// card in chat and replace the live session's history with the summary plus
/// the exact tail. The card is created immediately so the screen animates
/// while the model works; `finish_verb` applies the result on the UI thread.
fn start_compact(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &Session,
    prompt: &str,
    focus: Option<&str>,
) {
    app.push(crate::tui::app::EntryRole::User, prompt);
    app.clear_follow_ups();
    if let Some(running) = app.running_verb.clone() {
        app.push(
            crate::tui::app::EntryRole::Info,
            format!("still running: {running} — wait for it, or quit and start again"),
        );
        return;
    }
    if session.messages.is_empty() {
        app.push(
            crate::tui::app::EntryRole::Info,
            "nothing to compact yet — ask something first",
        );
        return;
    }
    if !session.incognito
        && let Err(error) = store.save(session)
    {
        app.push(
            crate::tui::app::EntryRole::Error,
            format!("compact needs the session on disk before checkpointing: {error:#}"),
        );
        return;
    }
    app.running_verb = Some(prompt.to_string());
    app.note_verb(prompt);
    app.progress_lines.clear();
    app.progress_hidden = false;
    let cancel = crate::provider::CancelToken::new();
    app.verb_cancel = Some(cancel.clone());

    let before = session.messages.len();
    let live = crate::tui::app::Entry {
        role: crate::tui::app::EntryRole::Compaction,
        text: String::new(),
        at_ms: crate::session::now_ms(),
        live: true,
        expanded: false,
        group_expanded: false,
        group_touched: false,
        agent_failed: false,
        agent_run_id: None,
        duration_ms: None,
        stats: None,
        turn_detail: None,
        tool_call_id: None,
        tool_detail: Some(format!(
            "summarizing {before} messages · keeping the last {} exact",
            crate::tui::commands::compact::KEEP_TAIL
        )),
        tool_name: None,
        card: None,
        follow_ups: Vec::new(),
    };
    app.entries.push(live);
    app.home_visible = false;
    app.follow = true;
    app.touch_visual();

    let snapshot = session.clone();
    let focus = focus.map(str::to_string);
    let ctx = ctx.clone();
    let prompt_owned = prompt.to_string();
    let tx = app.verb_tx.clone();
    let worker_cancel = cancel;
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let result = crate::tui::commands::compact::compact_live(
            &ctx,
            &snapshot,
            focus.as_deref(),
            Some(worker_cancel),
        )
        .map(|mut compacted| {
                compacted.elapsed_ms = started.elapsed().as_millis().min(i64::MAX as u128) as i64;
                compacted
            });
        let (outcome, compacted) = match result {
            Ok(compacted) => (
                Ok(crate::output::Outcome::new(
                    "compact",
                    compacted.summary.clone(),
                    serde_json::json!({
                        "verb": "compact",
                        "available": true,
                        "session": snapshot.id,
                        "before_messages": compacted.before_messages,
                        "kept_messages": compacted.kept_messages,
                        "checkpoint": compacted.checkpoint_snapshot,
                        "checkpoint_seq": compacted.checkpoint_seq,
                        "checkpoint_name": compacted.checkpoint_name,
                        "context_after": compacted.context_after,
                    }),
                )),
                Some(Box::new(compacted)),
            ),
            Err(error) => (Err(format!("{error:#}")), None),
        };
        let _ = tx.send(crate::tui::app::VerbDone {
            prompt: prompt_owned,
            result: outcome,
            directory: None,
            compacted,
        });
    });
}
/// Apply a finished live compaction: replace history, append the loss record,
/// save the session and settle the card in place with its token totals.
fn finish_compaction(
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    compacted: crate::tui::commands::compact::TuiCompaction,
) {
    app.running_verb = None;
    app.verb_cancel = None;
    app.verb_row = None;
    session.messages = compacted.messages.clone();
    if let Some(loss) = compacted.loss.clone()
        && let Err(error) = crate::compaction_loss::append_records_to_session(session, &[loss])
    {
        app.push(
            crate::tui::app::EntryRole::Error,
            format!("the compaction loss record was not saved to the session: {error:#}"),
        );
    }
    if let Err(error) = store.save(session) {
        app.push(
            crate::tui::app::EntryRole::Error,
            format!("compacted context was applied in memory but not saved: {error:#}"),
        );
    }
    app.context_window_used = Some(compacted.context_after);
    app.context_compaction_used = Some((session.id.clone(), compacted.context_after));
    let elapsed = compacted.elapsed_ms.max(0);
    let now = crate::session::now_ms();
    let stats = crate::tui::app::compaction_stats(
        compacted.input_tokens,
        compacted.output_tokens,
        compacted.input_estimated,
        compacted.output_estimated,
    );
    if let Some(index) = app
        .entries
        .iter()
        .rposition(|entry| entry.role == crate::tui::app::EntryRole::Compaction && entry.live)
    {
        let entry = &mut app.entries[index];
        entry.live = false;
        entry.at_ms = now.saturating_sub(elapsed);
        entry.duration_ms = Some(elapsed);
        entry.stats = Some(stats);
        entry.text = compacted.summary.clone();
        entry.tool_detail = None;
        entry.expanded = false;
    } else {
        app.push(
            crate::tui::app::EntryRole::Compaction,
            compacted.summary.clone(),
        );
        if let Some(entry) = app.entries.last_mut() {
            entry.at_ms = now.saturating_sub(elapsed);
            entry.duration_ms = Some(elapsed);
            entry.stats = Some(stats);
        }
    }
    app.touch_visual();
}
