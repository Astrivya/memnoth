/// Run a verb without stopping the screen.
///
/// Every verb that reaches here talks to a store, a graph or a cloud, and any of
/// those can take long enough that a frozen frame is indistinguishable from a
/// hang. The work therefore runs on a thread and reports over a channel the run
/// loop drains: `/stats` used to block for up to a minute on two cloud calls.
fn run_verb(app: &mut App, ctx: &AppContext, prompt: &str, verb: Verb) {
    // Theme and screen reader are app state, not work: there is nothing to wait
    // for, and a thread would only make them land a frame late.
    match &verb {
        Verb::SetTheme(palette) => {
            app.theme = palette.theme();
            // Make the switch visible now, not on the next launch: every
            // renderer reads the process-wide palette via tokens().
            crate::tui::theme::init_palette(*palette);
            // The preference outlives the session: a theme chosen in the TUI is
            // the same `[ui] theme` a plain `mn` start reads. A read-only config
            // leaves the choice in force for this session and says so.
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
            return;
        }
        Verb::SetScreenReader(mode) => {
            app.screen_reader = *mode;
            app.refresh_motion();
            app.config.ui.get_or_insert_default().screen_reader = Some(mode.as_str().to_string());
            let saved = app.config.save(&app.config_path).is_ok();
            app.push(
                EntryRole::Info,
                format!(
                    "Screen reader mode set to {:?}{}",
                    mode,
                    if saved {
                        " · saved"
                    } else {
                        " · this session only"
                    }
                ),
            );
            return;
        }
        _ => {}
    }

    app.push(EntryRole::User, prompt);
    // One at a time: two verbs in flight would interleave their answers in a
    // transcript where each entry is filed against the line that asked.
    if let Some(running) = app.running_verb.clone() {
        app.push(
            EntryRole::Info,
            format!("still running: {running} — wait for it, or quit and start again"),
        );
        return;
    }
    app.running_verb = Some(prompt.to_string());
    app.note_verb(prompt);
    app.progress_lines.clear();
    app.progress_hidden = false;

    let ctx = ctx.clone();
    let prompt = prompt.to_string();
    let tx = app.verb_tx.clone();
    let progress_tx = app.progress_tx.clone();
    // Read before the verb is moved into the worker: a failed list has to know
    // which page it was trying to open.
    let directory = directory_tab(&verb);
    std::thread::spawn(move || {
        let mut ctx = ctx;
        // `ctx.config` is from when the session opened. A command that saves it
        // would undo a theme or model chosen since.
        if let Some(saved) = saved_settings(&ctx.config_path) {
            ctx.config = saved;
        }
        ctx.progress_tx = Some(progress_tx);
        let result = crate::commands::execute(&ctx, &verb).map_err(|error| format!("{error:#}"));
        let _ = tx.send(crate::tui::app::VerbDone {
            prompt,
            result,
            directory,
            compacted: None,
        });
    });
}
/// The directory tab a list verb opens.
///
/// `/projects` and `/teams` open the same tabbed directory `/org` does, and
/// naming the tab in one place keeps the success and failure paths from drifting:
/// a list that answered opened it from the answer, a list that could not reach
/// the cloud opens it anyway.
fn directory_tab(verb: &Verb) -> Option<crate::tui::overlays::DirectoryTab> {
    use crate::tui::overlays::DirectoryTab;
    match verb {
        Verb::Projects(args) if matches!(args.action, crate::cli::ProjectsCommand::List(_)) => {
            Some(DirectoryTab::Projects)
        }
        Verb::Teams(args) if matches!(args.action, crate::cli::TeamsCommand::List(_)) => {
            Some(DirectoryTab::Teams)
        }
        _ => None,
    }
}
/// Show a verb's answer, and file it against the line that asked for it.
fn finish_verb(app: &mut App, store: &SessionStore, session: &mut Session, done: VerbDone) {
    app.running_verb = None;
    app.verb_cancel = None;
    app.verb_row = None;
    // A verb answer is not an agent turn; any offers on screen belong to an
    // older answer and must not survive this one.
    app.clear_follow_ups();
    // Progress belongs to the operation, not to history: collapse it and let
    // the single final answer carry the outcome.
    app.progress_lines.clear();
    app.progress_hidden = false;
    if let Some(compacted) = done.compacted {
        finish_compaction(app, store, session, *compacted);
        return;
    }
    match done.result {
        Ok(outcome) => {
            let text = answer_with_next(&outcome.text, &outcome.data);
            if done
                .prompt
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("/config set provider.")
            {
                app.provider_persisted = true;
            }
            refresh_filing(app, &outcome);
            refresh_settings(app);

            // A successful update makes the notice on the home screen stale in
            // this very session. The cache is written by the update itself;
            // this clears the copy already painted in the masthead.
            if outcome.command == "update"
                && outcome.data["installed_version"].is_string()
                && let Some(home) = &mut app.home
            {
                home.update_available = None;
            }
            // A `/keymap` change lands in the file on its thread; reload it
            // here so the very next press uses it, in this session.
            if outcome.command == "keymap" {
                reload_keymap(app);
            }

            // A list-shaped answer opens a window rather than flattening a table
            // into prose. It renders the same `data` the pipe gets, so the two
            // doors cannot disagree about what the verb found; the full text is
            // still what the session file keeps, so a resume reads as before.
            let directory = match outcome.command {
                "projects.list" => {
                    crate::tui::overlays::project_browser::ProjectBrowserOverlay::from_answer(
                        &outcome.data,
                    )
                    .map(crate::tui::overlays::DirectoryOverlay::with_projects)
                }
                "teams.list" => crate::tui::overlays::TeamsOverlay::from_answer(&outcome.data)
                    .map(crate::tui::overlays::DirectoryOverlay::with_teams),
                _ => None,
            };
            match directory {
                Some(overlay) => {
                    crate::tui::overlays::present(app, Box::new(overlay));
                    app.push(
                        EntryRole::Answer,
                        if outcome.command == "teams.list" {
                            "teams · browse and inspect; Enter opens a team\n  full-screen directory opened · esc returns to chat".to_string()
                        } else {
                            "projects · browse and inspect; Ctrl+Enter uses a project for this chat\n  full-screen directory opened · esc returns to chat".to_string()
                        },
                    );
                    persist(app, store, session, &done.prompt, &text);
                }
                None => match crate::tui::overlays::popover::PopoverOverlay::for_answer(
                    outcome.command,
                    &outcome.data,
                ) {
                    Some(spec) => {
                        let summary = spec.transcript_line();
                        crate::tui::overlays::present(
                            app,
                            Box::new(crate::tui::overlays::PopoverOverlay::new(spec)),
                        );
                        app.push(
                        EntryRole::Answer,
                        format!(
                            "{summary}\n  opened in a window — up/down to browse, enter to act, esc to close"
                        ),
                    );
                        persist(app, store, session, &done.prompt, &text);
                    }
                    None => {
                        app.push(EntryRole::Answer, text.clone());
                        persist(app, store, session, &done.prompt, &text);
                    }
                },
            }
        }
        Err(text) => {
            // A list verb that could not reach the cloud still opens the page it
            // was asked for. The tab fetches for itself and reports the failure
            // there, with Ctrl+R to retry, which is what `/org` has always done;
            // leaving only the error in the transcript gave the person no
            // directory and no way back to one.
            match done.directory {
                Some(tab) => {
                    crate::tui::overlays::present(
                        app,
                        Box::new(crate::tui::overlays::DirectoryOverlay::opening(tab)),
                    );
                    app.push(
                        EntryRole::Error,
                        format!(
                            "{} unavailable · full-screen directory opened\n  {text}\n  Ctrl+R retries · esc returns to chat",
                            tab.label()
                        ),
                    );
                }
                None => {
                    // A failed `/compact` removes its live card; the error row
                    // below is the whole story, not a spinner that never stops.
                    if let Some(index) = app
                        .entries
                        .iter()
                        .rposition(|entry| entry.role == EntryRole::Compaction && entry.live)
                    {
                        app.entries.remove(index);
                    }
                    app.push(EntryRole::Error, text.clone());
                }
            }
            persist(app, store, session, &done.prompt, &format!("error: {text}"));
        }
    }
}
/// The settings file as it is now, or `None` when there is no readable one.
fn saved_settings(path: &std::path::Path) -> Option<crate::context::Config> {
    path.exists()
        .then(|| crate::context::Config::load(path).ok())
        .flatten()
}
/// Pick up the settings a command just saved.
///
/// The session keeps its own copy and writes the whole file when the theme or
/// mode changes, so without this `/privacy off` was undone by the next
/// `/theme`. A `/models` pick stays session-only unless `/config set
/// provider.*` explicitly saved the provider to disk.
fn refresh_settings(app: &mut App) {
    if let Some(saved) = saved_settings(&app.config_path) {
        let provider = if app.provider_persisted {
            saved.provider.clone()
        } else {
            app.config.provider.take()
        };
        app.config = crate::context::Config { provider, ..saved };
    }
}
/// Point the rail at what a projects verb just stored.
///
/// The rail is where a person sees which project their sessions are filed under,
/// so `/projects use acme` has to change it in the same breath rather than at the
/// next launch. The answer already carries the project it wrote, which is what
/// keeps this off the network: [`crate::projects::filed_under`] resolves a name
/// from the org, and a round trip here would put the cloud in front of the next
/// frame.
fn refresh_filing(app: &mut App, outcome: &crate::output::Outcome) {
    let name = outcome
        .data
        .get("project")
        .and_then(|project| project.get("name"))
        .and_then(|name| name.as_str());
    app.project = match outcome.command {
        "projects.use" => outcome
            .data
            .get("project_id")
            .and_then(|id| id.as_str())
            .map(|id| match name {
                Some(name) => format!("{name} ({id})"),
                None => id.to_string(),
            }),
        // A delete that cleared this machine's choice leaves nothing to name; a
        // delete of any other project left the choice alone.
        "projects.delete"
            if outcome.data.get("unset").and_then(|unset| unset.as_bool()) == Some(true) =>
        {
            None
        }
        _ => return,
    };
}
/// The answer plus the commands it suggests, rewritten to run in this session.
///
/// Commands emit `memnoth vault …`; here the same line is `/vault …`, so the
/// suggestion can be typed without the reader translating it first.
fn answer_with_next(text: &str, data: &serde_json::Value) -> String {
    let next: Vec<String> = crate::output::next_commands(data)
        .into_iter()
        .map(|command| match command.strip_prefix("memnoth ") {
            Some(rest) => format!("/{rest}"),
            None => command.to_string(),
        })
        .collect();
    if next.is_empty() {
        return text.to_string();
    }
    let mut out = text.trim_end().to_string();
    out.push_str("\n\nnext\n");
    for command in next {
        out.push_str("  ");
        out.push_str(&command);
        out.push('\n');
    }
    out
}
/// The identity written into a turn's receipt.
///
/// `Kind` is the wire shape, so using it alone would merge every
/// OpenAI-compatible gateway into one row. The preset name is stable across
/// endpoints and is what the credential is stored under.
fn receipt_provider_id(settings: &provider::Settings) -> String {
    settings
        .provider_name
        .clone()
        .unwrap_or_else(|| settings.kind.name().to_string())
}
/// Start a model turn on a worker thread.
///
/// The worker owns a clone of the context (paths only), the settings and the
/// transcript excerpt; it never touches `Session`, the session file or the
/// terminal. That is what keeps the UI responsive and the session file
/// single-writer.
fn start_turn(
    app: &mut App,
    ctx: &AppContext,
    session: &Session,
    prompt: &str,
    settings: provider::Settings,
) -> Option<Busy> {
    app.push(EntryRole::User, prompt);
    // A new turn invalidates the offers under the previous answer: a late
    // result must never land on a question the person asked afterwards.
    app.clear_follow_ups();
    // Taken before the worker starts: the turn owns these bytes, and a second
    // turn must not silently resend what the first already carried.
    let attachments = std::mem::take(&mut app.attachments);
    app.turn_started_ms = crate::session::now_ms();
    // A failed turn may have left its stream indices pointing at entries
    // that are never going to finish; a new turn starts its own segments.
    app.stream_answer = None;
    app.stream_answer_first = None;
    app.stream_think = None;
    app.stream_reasoning_boundary = None;
    app.busy = true;

    // Send the whole conversation history; the provider's budget compaction
    // decides what to keep and emits a visible notice when older narrative is
    // dropped, so a short chat is never quietly cut down to four exchanges.
    // The compacted summary is the one System row that must reach the
    // provider; it rides as the first user context turn so compaction survives
    // the following turns.
    let mut history: Vec<provider::Exchange> = Vec::new();
    if let Some(summary) = session.messages.iter().find(|message| {
        message.role == Role::System && message.content.starts_with("Compacted summary of ")
    }) {
        history.push(provider::Exchange {
            role: Role::User,
            text: summary.content.clone(),
        });
    }
    for message in session
        .messages
        .iter()
        .filter(|message| matches!(message.role, Role::User | Role::Assistant))
    {
        history.push(provider::Exchange {
            role: message.role,
            text: message.content.clone(),
        });
    }

    let model = settings.model.clone();
    // The preset name is the telemetry identity: `opencode-console` and
    // `opencode-go` both speak the `openai` wire, but collapsing them here
    // would merge two different lanes into one usage row.
    let provider_id = receipt_provider_id(&settings);
    let reasoning_effort = settings.reasoning_effort.clone();
    let context_provider = settings
        .provider_name
        .clone()
        .unwrap_or_else(|| settings.kind.name().to_string());
    let pricing = settings.pricing;
    let asked = prompt.to_string();
    let mode = app.mode;
    let autonomy = app.autonomy;
    app.turn_mode = Some(mode);
    // The mode reaches the model as a contract, not as a hint: the same words
    // the confirmation row uses, so what the person sees on screen and what the
    // model was told cannot drift. The check requirement is scoped here, at the
    // injection point, so a directory-only action does not send the model to
    // read build manifests before it creates a folder.
    let asked_on_worker = format!(
        "{}\n\nUser request: {asked}",
        scoped_directive(mode, autonomy)
    );
    let root = ctx.root.clone();
    let worker_ctx = ctx.clone();
    let shared_jobs = app.jobs.clone();
    let (tx, rx) = mpsc::channel();
    let asker = tx.clone();
    // One token per turn: a clone rides the worker (toolbox + request loop),
    // the original stays on `Busy` for `discard_turn` to cancel.
    let cancel = provider::CancelToken::new();
    let worker_cancel = cancel.clone();

    // Counted before the worker starts: the transcript is read on this thread.
    // The id travels with the events so a socket consumer can file them under
    // the same session the screen is writing.
    let session_id = session.id.clone();
    let turn_id = session
        .messages
        .iter()
        .filter(|m| m.role == Role::User)
        .count();

    std::thread::spawn(move || {
        // Every write this turn attempts comes back through `asker` and stops
        // here until the screen answers.
        let approver: Box<dyn provider::Approver> = Box::new(PolicyApprover {
            screen: AskOnScreen { tx: asker },
            autonomy,
            mode,
            mode_decided: false,
            mode_refusal: None,
        });
        let sub_tx = tx.clone();
        let mut tools = provider::Toolbox::new(&worker_ctx)
            .with_jobs(shared_jobs)
            .with_approver(approver)
            .with_questioner(Box::new(ScreenQuestions { tx: tx.clone() }))
            .with_mode(mode, autonomy)
            .with_cancel_token(worker_cancel.clone())
            .with_turn_id(turn_id)
            .with_subagent_observer(Box::new(move |event| {
                let _ = sub_tx.send(TurnEvent::Subagent(event));
            }));
        let events = tx.clone();
        let mut emit = move |event: memnoth_harness_api::ApiEvent| {
            let _ = events.send(TurnEvent::Api(event));
        };
        // The transcript is driven by correlated ApiEvents. The old note
        // channel has no call identity and could reorder against results.
        let mut on_note = |_line: &str| {};
        let result = provider::run_turn_attached_with_cancel(
            &settings,
            &root,
            &history,
            &asked_on_worker,
            &attachments,
            None,
            &mut tools,
            &mut on_note,
            &session_id,
            &mut emit,
            worker_cancel,
        );
        // The screen needs the answer and what was written, not the toolbox:
        // the toolbox borrows this worker's context and cannot outlive it.
        let writes = tools.take_writes();
        let approvals = tools.take_approvals();
        let _ = tx.send(TurnEvent::Done(Box::new(
            result.map(|answer| (answer, writes, approvals)),
        )));
    });

    Some(Busy {
        rx,
        turn_id,
        prompt: asked,
        model,
        context_provider,
        provider_id,
        reasoning_effort,
        pricing,
        mode,
        cancel,
    })
}
/// The rate that applies to this conversation: the configured one when it
/// describes the same model, otherwise the built-in list price for the model.
///
/// A configured pair is what this deployment actually pays, so it outranks a
/// published list price — but only for the model it was written for. An older
/// conversation on another model is priced by that model's own family.
fn session_rate(ctx: &AppContext, session: &Session) -> Option<provider::Pricing> {
    if let Ok(settings) = provider::Settings::load(&ctx.config)
        && settings.model == session.model
        && let Some(pricing) = settings.pricing
    {
        return Some(pricing);
    }
    provider::builtin_price(&session.model)
}
/// The model row, and whether a turn can actually run: the same settings
/// `doctor` prints, reduced to what fits on one line.
///
/// The value is the whole sentence — model, then `ready` or the key that is
/// missing — because a fact row may not carry its own fix (§2.1).
/// The model row from an already-resolved settings snapshot, so a refresh does
/// not read the credential store once for the brief and again for the composer.
fn model_state_from(settings: &Result<provider::Settings, String>) -> (String, bool) {
    match settings {
        Ok(settings) if settings.ready() => (format!("{} · ready", settings.label()), true),
        Ok(settings) => (
            format!(
                "{} · no key — export {}",
                settings.model,
                settings.key_hint()
            ),
            false,
        ),
        Err(_) => ("not configured · /model".to_string(), false),
    }
}
/// The plan a shell command runs under, or why there is none.
///
/// One function for `!cmd` and `/tasks run`, so the two cannot disagree about
/// which profile is in force. A profile that cannot be resolved is a refusal:
/// an unenforced shell is worse than none.
fn shell_plan(ctx: &AppContext) -> anyhow::Result<memnoth_sandbox::backend::BackendPlan> {
    // An unparseable `sandbox.toml` is a refusal, not an empty policy: the
    // deny lists it carries are protection, and a typo must not drop them.
    let config = load_sandbox_config(&ctx.root)?;
    memnoth_sandbox::backend::BackendPlan::build(
        memnoth_sandbox::backend::OsBackend::host(),
        &ProfileName::Workspace,
        &ctx.root,
        &config,
    )
}
