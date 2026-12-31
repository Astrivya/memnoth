/// How far one wheel notch moves the transcript.
///
/// Three lines is a third of a mouse notch and a comfortable touchpad flick:
/// one event never jumps a screen, and a long answer still scrolls quickly.
const WHEEL_LINES: usize = 3;
/// Whether a workspace needs a background index after a retarget or a launch.
///
/// Kept as one predicate so `/cd` and startup cannot disagree about when to
/// rebuild, and so the decision is testable without a terminal.
pub(crate) fn should_index_for(graph: &GraphStatus) -> bool {
    !graph.indexed || !graph.built || graph.stale > 0 || graph.wrong_root
}
/// Open the session screen and run it until the user leaves.
///
/// `name` is the session file's name (`session` by default, or what `--resume`
/// named). Everything the screen shows is resolved before the terminal changes
/// state, so a failure here is an ordinary error message rather than a broken
/// terminal.
///
/// Every launch lands on the brief whatever the file holds, `--resume NAME`
/// included: starting a tool should not mean being dropped into the middle of a
/// conversation from last Tuesday. The conversation is still loaded — the next
/// word typed continues it — and it is one `esc` away instead of being the first
/// thing on screen.
fn copy_selection(app: &mut App, text: &str) {
    match crate::auth::copy_to_clipboard(text) {
        Ok(()) => app.notify("✓ Copied to clipboard", Duration::from_secs(2)),
        Err(error) => app.notify(format!("Copy failed: {error:#}"), Duration::from_secs(4)),
    }
}
/// Hash one drawn string for a frame signature. Same construction the
/// settings and visual caches already use: the value only has to compare
/// equal against itself later in this process.
fn hash_text(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}
fn opt_hash_text(text: &Option<String>) -> u64 {
    text.as_deref().map_or(0, hash_text)
}
/// Everything the drawn frame reads, cheaply. Two consecutive polls with the
/// same signature draw the same pixels, so the second draw is the work the
/// idle poll used to repeat forever.
///
/// This is a belt, not the only guard: the run loop also forces a draw after
/// any handled event and after any drain that landed something, because
/// those paths mutate state this signature deliberately does not enumerate
/// (overlay internals, pane state, drawer-filled hit rows). The signature
/// is the net for the quiet polls in between — a paste settling, a job
/// finishing under `sync_jobs`, a scroll landing — where the trigger lists
/// above cannot see a change. Fields the drawer itself fills in while
/// drawing (hit rows, the wrapped-lines cache) are outputs of a draw, not
/// inputs, and stay out: including them would force one extra draw after
/// every frame that changed them and buy nothing.
///
/// Strings enter by hash: hashing the composer and the last transcript
/// entry per poll is still far cheaper than the draw it can skip.
/// Role, text hash, stamp, live/expanded flags, settled duration, stats hash,
/// detail length and follow-up bulk of the newest transcript entry: the entry
/// a stream or a settle rewrites in place, same length and all.
type LastEntrySignature = (
    u8,
    u64,
    i64,
    bool,
    bool,
    bool,
    Option<i64>,
    u64,
    usize,
    usize,
);
/// Re-read what the frame shows after work has happened: a `/kg index` or a
/// `/vault init` must be visible on the startup screen the next time it is
/// shown, not only in the header.
fn refresh(ctx: &AppContext, app: &mut App, session: &Session) {
    // A fresh graph read walks the workspace; doing it on every refresh put
    // that walk on the frame after every submit. Reuse the last landed
    // status for the brief now and keep one read in flight off-thread —
    // its landing refreshes the row (and starts an index when due).
    if app.graph_status_rx.is_none() {
        spawn_graph_status(ctx, app);
    }
    let graph = app.graph_status.clone().unwrap_or_default();
    refresh_with_graph(ctx, app, session, &graph);
}
/// Read the graph status for a freshly entered root on a worker thread.
///
/// The caller has already retargeted the brief with a neutral row; when the
/// answer lands, the loop drain refreshes with the real graph facts and
/// starts a background index when the new root's graph is missing or
/// behind — the same split launch uses after its first frame.
fn spawn_graph_status(ctx: &AppContext, app: &mut App) {
    let (tx, rx) = std::sync::mpsc::channel();
    app.graph_status_rx = Some(rx);
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(graph_state(&ctx));
    });
}
/// The same refresh with the graph status already resolved. `finish_launch`
/// uses the one graph read it took for the first real brief, so an interactive
/// launch never opens the graph database twice before it is interactive.
fn refresh_with_graph(ctx: &AppContext, app: &mut App, session: &Session, graph: &GraphStatus) {
    // Read from the app, not from parameters captured when the screen opened:
    // `/new` and the sessions picker change which conversation this is, and a
    // brief that kept naming the old one would be describing a file nobody is
    // recording any more.
    let name = app.name.clone();
    let update_available = app
        .home
        .as_ref()
        .and_then(|home| home.update_available.clone());
    let settings = cached_settings(app);
    app.graph_status = Some(graph.clone());
    app.home = Some(home(
        ctx,
        &name,
        graph,
        session,
        false,
        &app.remote_team,
        &settings,
    ));
    if let Some(latest) = update_available
        && let Some(home) = &mut app.home
    {
        home.update_available = Some(latest);
    }
    app.graph_attention = graph.attention.clone();
    // Rate-limited inside: a rebuild after every command must not become a
    // request after every command.
    fetch_team_updates(ctx, app);
    app.home_reset_cursor();
    app.context = context_pane_with_settings(ctx, session, Some(&settings));
    refresh_provider_status(app, session, Some(&settings));
}
/// A failed background index must not look like a fresh graph.
///
/// The row turns yellow, names the manual verb, and the step comes back so the
/// fix is one key away. The error text stays out of the fact: it is a path or
/// a lock, and the row has one line.
fn graph_index_failed(app: &mut App, _error: &str) {
    if let Some(home) = &mut app.home {
        if let Some(fact) = home.facts.iter_mut().find(|fact| fact.label == "graph") {
            fact.value = "index failed — /kg index".to_string();
            fact.state = crate::tui::app::HomeState::Missing;
        }
        if !home.steps.iter().any(|step| step.command == "/kg index") {
            home.steps.insert(
                0,
                crate::tui::app::Step {
                    command: "/kg index".to_string(),
                    description: "retry the graph index".to_string(),
                    runnable: true,
                },
            );
        }
    }
    app.notify("graph index failed — /kg index", Duration::from_secs(4));
}
#[cfg(windows)]
fn enable_utf8_console_output() -> Option<u32> {
    use windows_sys::Win32::System::Console::{GetConsoleOutputCP, SetConsoleOutputCP};
    // SAFETY: These Win32 calls only read and update the current console's
    // output encoding. The previous value is restored when the TUI exits.
    unsafe {
        let previous = GetConsoleOutputCP();
        if previous == 0 || previous == 65001 || SetConsoleOutputCP(65001) == 0 {
            None
        } else {
            Some(previous)
        }
    }
}
#[cfg(not(windows))]
fn enable_utf8_console_output() -> Option<u32> {
    None
}
#[cfg(windows)]
fn restore_console_output_code_page(previous: Option<u32>) {
    if let Some(previous) = previous {
        use windows_sys::Win32::System::Console::SetConsoleOutputCP;
        // SAFETY: `previous` came from GetConsoleOutputCP in this process.
        unsafe {
            SetConsoleOutputCP(previous);
        }
    }
}
#[cfg(not(windows))]
fn restore_console_output_code_page(_: Option<u32>) {}

/// Whether this key means "add a line" rather than "send the line".
///
/// Windows terminals have no Shift flag to attach to `Enter`, so the chord
/// reaches the process in one of three shapes, all of which mean the same
/// edit:
///
/// * `Enter` with SHIFT, when the terminal (or the physical-key sample in
///   [`restore_shift_enter`]) supplies the modifier.
/// * `Enter` with CONTROL, which is how ConPTY hands back the literal `\n` a
///   Windows Terminal profile sends when the chord is rebound with `sendInput`.
///   Without this arm that shape fell into the sending branch.
/// * A literal newline character, on platforms whose input parser delivers
///   text instead of a key code.
///
/// `Alt+Enter` is the steer chord only while a turn is running; idle, a
/// terminal may encode the newline that way too, so it adds a line there and
/// keeps its steering meaning while busy.
fn newline_chord(key: &KeyEvent, busy: bool) -> bool {
    match key.code {
        KeyCode::Char('\n' | '\r') => true,
        KeyCode::Enter => {
            key.modifiers
                .intersects(KeyModifiers::SHIFT | KeyModifiers::CONTROL)
                || (key.modifiers.contains(KeyModifiers::ALT) && !busy)
        }
        _ => false,
    }
}
/// Begin the device flow on a worker thread.
///
/// The poll blocks for up to a minute while someone finishes in the browser, so
/// it cannot run on the frame: a frozen screen reads as a hang. The code and
/// the URL arrive over the channel and land in the transcript.
/// End a pending sign-in. The waiting thread answers within a tick.
///
/// Two keys reach this: esc where the prompt has nothing else for it, and
/// `/login` a second time, which cancels in every state — a half-typed line and
/// a running turn both own esc and would otherwise leave no way out.
fn stop_signin(app: &mut App) {
    app.login_cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    app.push(EntryRole::Info, "cancelling sign in…".to_string());
}
/// A plain question: a model turn when one is configured, the two stores when
/// one is not.
fn ask(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &mut Session,
    prompt: &str,
    words: &[String],
) -> Option<Busy> {
    // `app.config`, not `ctx.config`: the screens write the app's copy and save
    // it, so a model picked in `/models` is the model the next turn uses. Reading
    // the startup snapshot here is what used to make a switch need a restart.
    match provider::Settings::load(&app.config) {
        Ok(settings) if settings.ready() => start_turn(app, ctx, session, prompt, settings),
        Ok(settings) => {
            app.push(
                EntryRole::Info,
                // The session screen has the fix on a key: `/models` lists the
                // providers, and entering a model on one with no key asks for
                // it right there. A shell command is for the shell.
                format!(
                    "no model key ({}): answering from the vault and the code graph.\n  \
                     /models connects one — enter on a model and paste its key; alt+p lists providers.",
                    settings.key_hint()
                ),
            );
            local_search(app, ctx, store, session, prompt, words);
            None
        }
        Err(error) => {
            // A broken provider config must be visible, and must not cost the
            // person the answer the local stores can give right now.
            app.push(
                EntryRole::Error,
                format!("model config: {error:#}\n  answering from the stores instead"),
            );
            local_search(app, ctx, store, session, prompt, words);
            None
        }
    }
}
/// Apply a finished turn: the answer, the accounting, and the session file.
fn settle(
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    busy: &Busy,
    tools: usize,
    result: TurnOutcome,
) {
    // The session file is the resume path for the Deck too.
    app.turn_mode = None;
    app.sync_subagents(session);
    match result {
        Ok((answer, writes, approvals)) => {
            // Collect the turn's real facts BEFORE the receipts are moved into
            // the session. Nothing here calls a model, writes a file, or leaves
            // the app: it is a deterministic read of what the turn actually did.
            let mut facts = crate::tui::app::TurnFacts::default();
            for entry in app
                .entries
                .iter()
                .filter(|entry| entry.at_ms >= app.turn_started_ms && entry.tool_call_id.is_some())
            {
                let failed = matches!(
                    entry.role,
                    EntryRole::ToolFailed | EntryRole::ToolInterrupted
                );
                let name = entry
                    .text
                    .split(" · ")
                    .next()
                    .unwrap_or(&entry.text)
                    .trim()
                    .to_string();
                facts.tools.push((name, failed));
            }
            for write in &writes {
                facts.writes.push(write.path.clone());
            }
            let (input, output) = answer.usage();
            let elapsed = crate::session::now_ms() - app.turn_started_ms;
            let total = input.saturating_add(output);
            let beliefs = app
                .entries
                .iter()
                .filter(|entry| {
                    entry.at_ms >= app.turn_started_ms
                        && entry.tool_name.as_deref().is_some_and(|name| {
                            let name = name.to_ascii_lowercase();
                            name.starts_with("vault_")
                                && (name.contains("remember")
                                    || name.contains("add_fact")
                                    || name.contains("supersede")
                                    || name.contains("forget")
                                    || name.contains("correct"))
                        })
                })
                .count();
            let stats = crate::tui::app::turn_stats(elapsed, tools, total, answer.truncated);
            let detail = stats
                .as_ref()
                .map(|_| crate::tui::app::turn_detail(elapsed, output, tools, total, beliefs));
            // What was read is what was streamed: the finished turn replaces
            // the LAST answer segment with the authoritative answer. Tool and
            // thinking rows stay above it, so the transcript reads in the order
            // it happened. Anchoring on the FIRST segment used to promote the
            // answer above every tool call once the turn had used tools.
            let keeper = app
                .stream_answer
                .filter(|index| *index < app.entries.len())
                .or(app.stream_answer_first);
            let answer_index: Option<usize>;
            if let Some(keeper) = keeper
                && let Some(entry) = app.entries.get_mut(keeper)
            {
                entry.text = answer.text.clone();
                entry.stats = stats;
                entry.turn_detail = detail;
                let turn_start = app.turn_started_ms;
                // Remove the EARLIER answer segments from this turn, leaving the
                // final one (below the tool rows) as the single answer block.
                let extra: Vec<usize> = app
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(index, entry)| {
                        *index < keeper
                            && entry.role == crate::tui::app::EntryRole::Answer
                            && entry.at_ms >= turn_start
                    })
                    .map(|(index, _)| index)
                    .collect();
                let removed = extra.len();
                for index in extra.into_iter().rev() {
                    app.entries.remove(index);
                }
                // Every removed row was above the keeper, so its slot moves up.
                answer_index = keeper.checked_sub(removed);
            } else {
                app.push(EntryRole::Answer, answer.text.clone());
                if let Some(entry) = app.entries.last_mut() {
                    entry.stats = stats;
                    entry.turn_detail = detail;
                }
                answer_index = Some(app.entries.len() - 1);
            }
            app.touch_visual();
            app.finish_stream();
            // A clarification question's own options come first: they are the
            // answer to the question on screen, so they are offered whatever
            // the mode and however short the question is. Only when the answer
            // offers no menu do the turn's mode and facts decide the
            // suggestions: Ask, Plan and Review are read-only turns, so no
            // "run"/"commit" offer belongs on them, and a failed or empty
            // answer gets none either.
            let choices = crate::tui::app::clarification_choices(&answer.text);
            if !choices.is_empty() {
                app.set_follow_ups(answer_index, choices);
            } else if busy.mode.allows_writes()
                && !answer.text.trim().is_empty()
                && answer.text.trim().chars().count() >= 80
            {
                let offers = crate::tui::app::derive_followups(&facts);
                app.set_follow_ups(answer_index, offers);
            } else {
                app.clear_follow_ups();
            }
            // The file records the model that actually answered, so a resumed
            // session does not claim a model that never ran.
            session.model = busy.model.clone();
            session.account(input, output);

            // Add checkpoint for this turn
            let turn_id = session
                .messages
                .iter()
                .filter(|m| m.role == Role::User)
                .count();
            session.add_checkpoint(turn_id, format!("turn {}", turn_id));

            // Record write receipts from the turn
            let had_writes = !writes.is_empty();
            for write in writes {
                session.record_write(write);
            }

            // And the decisions that authorised them. A write in the file with
            // no matching approval row is now a visible anomaly rather than the
            // normal state of every session.
            for approval in approvals {
                session.record_approval(approval);
            }

            // One receipt per turn is also what makes the pane's cost honest:
            // `Session::spend` sums priced receipts and counts the unpriced ones
            // separately, rather than treating an unknown price as free.
            session.record_receipt(TurnReceipt {
                at_ms: now_ms(),
                total_tokens: answer.context_tokens,
                // The prefix + tail uniquely identifies the prompt bytes the
                // model saw, so replay can reproduce them identically.
                prefix_hash: format!("{:016x}", answer.prefix_hash),
                layer_tokens: answer.layer_tokens,
                pieces: answer.pieces,
                input_tokens: input,
                context_window_used: answer.context_window_used,
                context_window_model: Some(busy.model.clone()),
                context_window_provider: Some(busy.context_provider.clone()),
                provider_id: Some(busy.provider_id.clone()),
                reasoning_effort: Some(
                    busy.reasoning_effort
                        .clone()
                        .unwrap_or_else(|| "provider default".to_string()),
                ),
                duration_ms: Some(elapsed.max(0) as u64),
                provider_requests: Some(answer.provider_requests),
                tool_calls: Some(tools.min(u32::MAX as usize) as u32),
                provider_reasoning_tokens: answer.reasoning_tokens,
                provider_cache_read_tokens: answer.cache_read_tokens,
                provider_cache_write_tokens: answer.cache_write_tokens,
                provider_usage_reported: Some(
                    answer.input_usage_reported || answer.output_usage_reported,
                ),
                provider_input_reported: Some(answer.input_usage_reported),
                provider_output_reported: Some(answer.output_usage_reported),
                output_tokens: output,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_micros: busy
                    .pricing
                    .map(|pricing| pricing.cost_micros(input, output)),
                prompt: answer.prompt.clone(),
                turn_id: Some(turn_id),
            });
            // What this turn's compaction threw away is recorded beside the
            // receipt, stamped onto the session's existing loss chain so it
            // continues across saves instead of restarting each process.
            if let Err(error) = crate::compaction_loss::append_records_to_session(
                session,
                &answer.compaction_losses,
            ) {
                app.push(
                    EntryRole::Error,
                    format!(
                        "the compaction loss record for this turn was not saved to the session: {error:#}"
                    ),
                );
            }
            app.context_window_used = answer.context_window_used;
            app.context_compaction_used = None;
            persist(app, store, session, &busy.prompt, &answer.text);
            if let Some(ctx) = app.ctx.clone() {
                let scope = crate::goals::project_scope(&ctx.root);
                let store = crate::goals::GoalStore::new(&ctx.home);
                if let Ok(Some(evaluation)) =
                    store.evaluate_scoped(&ctx, &app.name, &scope)
                    && evaluation.met
                {
                    app.push(
                        EntryRole::Info,
                        format!("goal evaluated and met: {}", evaluation.detail),
                    );
                }
                if had_writes
                    && let Ok(outcome) =
                        crate::tui::commands::plan::verify(&ctx, Some(&app.name))
                    && outcome.data["issues"]
                        .as_array()
                        .is_some_and(|issues| !issues.is_empty())
                {
                    app.push(
                        EntryRole::Info,
                        format!("post-turn plan verification:\n{}", outcome.text),
                    );
                }
            }
        }
        Err(error) => {
            app.finish_stream();
            app.push(EntryRole::Error, format!("{error:#}"));
            app.clear_follow_ups();
            // The question is kept and the answer is empty: a failed turn has to
            // be visible on resume, not silently dropped.
            persist(app, store, session, &busy.prompt, "");
        }
    }
}
/// `/search`: the local answer, even when a model is configured.
fn local_search(
    app: &mut App,
    ctx: &AppContext,
    store: &SessionStore,
    session: &mut Session,
    prompt: &str,
    words: &[String],
) {
    app.push(EntryRole::User, prompt);
    app.clear_follow_ups();

    let vault = crate::commands::execute(
        ctx,
        &Verb::Vault(VaultArgs {
            action: VaultCommand::Recall {
                query: words.to_vec(),
                limit: 8,
                at: None,
            },
        }),
    )
    .map(|outcome| outcome.data)
    .map_err(|error| format!("{error:#}"));

    let graph = crate::commands::execute(
        ctx,
        &Verb::Kg(KgArgs {
            action: KgCommand::Search {
                query: words.to_vec(),
                limit: 8,
            },
        }),
    )
    .map(|outcome| outcome.data)
    .map_err(|error| format!("{error:#}"));

    let empty = |result: &Result<serde_json::Value, String>| {
        result
            .as_ref()
            .is_ok_and(|data| data["count"].as_u64().unwrap_or(0) == 0)
    };
    let (vault, graph) = if empty(&vault) && empty(&graph) {
        relaxed_local_search(ctx, words, vault, graph)
    } else {
        (vault, graph)
    };

    let answer = combined_search_answer(&vault, &graph, ctx.graph_path.is_file());
    app.push(EntryRole::Answer, answer.clone());
    persist(app, store, session, prompt, &answer);
}

/// When a full question matches nothing, search its meaningful words one at a
/// time and merge the hits. Keeps the original results on any query error.
fn relaxed_local_search(
    ctx: &AppContext,
    words: &[String],
    vault: Result<serde_json::Value, String>,
    graph: Result<serde_json::Value, String>,
) -> (
    Result<serde_json::Value, String>,
    Result<serde_json::Value, String>,
) {
    const STOPWORDS: &[&str] = &[
        "a", "an", "and", "are", "as", "at", "be", "by", "call", "called", "calls", "can", "did",
        "define", "defined", "do", "does", "for", "from", "how", "i", "in", "is", "it", "me", "my",
        "of", "on", "or", "our", "that", "the", "this", "to", "use", "used", "uses", "using", "was",
        "we", "were", "what", "when", "where", "which", "who", "why", "with", "you", "your",
    ];
    let mut terms: Vec<String> = Vec::new();
    for word in words {
        let cleaned = word
            .trim_matches(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '-')
            .to_lowercase();
        if cleaned.len() >= 2
            && !STOPWORDS.contains(&cleaned.as_str())
            && !terms.contains(&cleaned)
        {
            terms.push(cleaned);
        }
    }
    if terms.is_empty() {
        return (vault, graph);
    }

    let mut vault_hits: Vec<serde_json::Value> = Vec::new();
    let mut graph_hits: Vec<serde_json::Value> = Vec::new();
    for term in &terms {
        if let Ok(outcome) = crate::commands::execute(
            ctx,
            &Verb::Vault(VaultArgs {
                action: VaultCommand::Recall {
                    query: vec![term.clone()],
                    limit: 8,
                    at: None,
                },
            }),
        ) && let Some(hits) = outcome.data["hits"].as_array()
        {
            for hit in hits {
                if !vault_hits
                    .iter()
                    .any(|seen| seen["name"] == hit["name"] && seen["summary"] == hit["summary"])
                {
                    vault_hits.push(hit.clone());
                }
            }
        }
        if let Ok(outcome) = crate::commands::execute(
            ctx,
            &Verb::Kg(KgArgs {
                action: KgCommand::Search {
                    query: vec![term.clone()],
                    limit: 8,
                },
            }),
        ) && let Some(hits) = outcome.data["hits"].as_array()
        {
            for hit in hits {
                if !graph_hits.iter().any(|seen| {
                    seen["name"] == hit["name"]
                        && seen["path"] == hit["path"]
                        && seen["line"] == hit["line"]
                }) {
                    graph_hits.push(hit.clone());
                }
            }
        }
    }
    let vault = if vault_hits.is_empty() {
        vault
    } else {
        let count = vault_hits.len();
        Ok(serde_json::json!({
            "query": words.join(" "),
            "hits": vault_hits,
            "count": count,
        }))
    };
    let graph = if graph_hits.is_empty() {
        graph
    } else {
        let count = graph_hits.len();
        Ok(serde_json::json!({
            "query": words.join(" "),
            "hits": graph_hits,
            "count": count,
        }))
    };
    (vault, graph)
}
/// Write the exchange, and report a failed write without losing the answer that
/// was already on screen.
fn persist(app: &mut App, store: &SessionStore, session: &mut Session, prompt: &str, answer: &str) {
    if let Err(error) = store.record(session, prompt, answer) {
        app.push(
            EntryRole::Error,
            format!("the answer above was not saved to the session: {error:#}"),
        );
    }
}
/// The startup screen. It names paths, not labels: the first support question
/// is always "which vault did it open" — and it puts what this workspace is
/// still missing at the top of `next`, so the screen is a next step rather than
/// a splash.
///
/// The first row that needs no setup is always in the list, even on a machine
/// where everything is missing: a briefing that only lists prerequisites tells
/// a new person the product does not work yet.
///
/// `session` is the conversation this process is recording. Its size is shown
/// rather than assumed absent: a launch always starts here, so the screen has
/// to say that `esc` opens something — and how much of it there is.
fn home(
    ctx: &AppContext,
    name: &str,
    graph: &GraphStatus,
    session: &Session,
    first_run: bool,
    remote: &[TeamUpdate],
    settings: &Result<provider::Settings, String>,
) -> Home {
    let turns = session.turns().len();
    let (model, model_ready) = model_state_from(settings);
    let identity = crate::auth::signed_in_identity();

    let mut facts = vec![Fact {
        label: "workspace",
        value: display_path(&ctx.root),
        state: HomeState::Ready,
    }];
    let vault = vault_fact(ctx);
    let vault_unreadable = vault.state == HomeState::Missing && ctx.vault_path.exists();
    facts.push(vault);
    // An indexed-but-never-built graph is no graph: it answered "up to
    // date" for a tree it holds nothing about, which read as all-good
    // while every graph question answered empty. A graph that was built
    // while the tree was empty is honestly empty (0 files, Ready) and
    // must not re-index on every landing. Counts always show once built;
    // staleness rides along instead of replacing them.
    let graph_empty = graph.indexed && !graph.built;
    facts.push(Fact {
        label: "graph",
        value: if !graph.indexed || graph_empty {
            "not indexed".to_string()
        } else if graph.wrong_root {
            "built from another root".to_string()
        } else {
            let mut value = format!(
                "{} files · {} symbols",
                thousands(graph.files),
                thousands(graph.symbols)
            );
            if graph.stale > 0 {
                let age = file_age(&ctx.graph_path)
                    .map(|age| format!(" · {age}"))
                    .unwrap_or_default();
                let bound = if graph.truncated { "+" } else { "" };
                value.push_str(&format!(" · {bound}{} stale{age}", graph.stale));
            }
            value
        },
        state: if !graph.indexed || graph_empty || graph.wrong_root {
            HomeState::Missing
        } else if graph.stale > 0 {
            HomeState::Stale
        } else {
            HomeState::Ready
        },
    });
    facts.push(Fact {
        label: "model",
        value: model.clone(),
        state: if model_ready {
            HomeState::Ready
        } else {
            HomeState::Missing
        },
    });

    let conversations = session_file_count(ctx);
    let mut sandbox_refused = false;
    match memnoth_sandbox::profiles::load_sandbox_config(&ctx.root).and_then(|config| {
        memnoth_sandbox::backend::BackendPlan::build(
            memnoth_sandbox::backend::OsBackend::host(),
            &memnoth_sandbox::profiles::ProfileName::Workspace,
            &ctx.root,
            &config,
        )
    }) {
        // No sandbox fact row makes the brief: on most machines the honest
        // value is some variant of "not enforced here", which read as noise
        // nobody could act on (reported as such). The full sandbox state
        // stays in `doctor`; a refused policy still earns its `/doctor`
        // step below.
        Ok(_) => {}
        Err(_) => {
            sandbox_refused = true;
        }
    }

    let mut steps: Vec<Step> = Vec::new();
    let mut setup = |command: &str, description: &str| {
        steps.push(Step {
            command: command.to_string(),
            description: description.to_string(),
            runnable: true,
        });
    };
    if !model_ready {
        setup("/model", "no model ready — configure a model for chat");
    }
    if should_index_for(graph) || graph_empty {
        setup(
            "/kg index",
            if graph.wrong_root {
                "graph built from another root — index this workspace from its own root"
            } else if graph.indexed && graph.stale > 0 {
                "graph stale — refresh stale files"
            } else {
                "graph not indexed — index this workspace"
            },
        );
    }
    if !ctx.vault_path.exists() {
        setup(
            "/vault init",
            "vault not initialized — start a local memory vault",
        );
    }
    if vault_unreadable {
        setup("/doctor", "vault unreadable — doctor names the cause");
    }
    if sandbox_refused {
        setup("/doctor", "sandbox policy refused — doctor names the cause");
    }
    steps.push(Step {
        command: "/search".to_string(),
        description: "answer from both stores, no model needed".to_string(),
        runnable: true,
    });
    // Only worth a row once there is something to come back to: a picker that
    // opens on one empty conversation is a door into an empty room.
    if conversations > 1 && steps.len() <= 2 {
        steps.push(Step {
            command: "/sessions".to_string(),
            description: "pick up a conversation you left".to_string(),
            runnable: true,
        });
    }

    Home {
        identity: identity_line(identity.as_ref(), name),
        facts,
        steps,
        // The board reports itself on every rebuild: a local read, no network,
        // and a sentence rather than an empty table when there is no account
        // or no activity.
        team: team_updates(ctx, identity.as_ref(), first_run, remote),
        // Turns, not messages: a briefing that says "6 earlier turns" for three
        // questions and three answers is off by the half people count.
        hidden_turns: turns,
        invitation: None,
        update_available: None,
    }
}
