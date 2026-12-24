/// What a finished turn produced: the answer, the writes, and the approvals
/// that authorised them. One alias so the event and `settle` state the same
/// shape rather than repeating a three-part tuple at both ends.
type TurnOutcome = anyhow::Result<(
    provider::Answer,
    Vec<WriteReceipt>,
    Vec<memnoth_session::ApprovalRecord>,
)>;
/// What a running turn reports back to the screen.
enum TurnEvent {
    /// A write wants permission. The worker blocks until `reply` answers.
    Ask {
        /// What the change would do, and to what.
        request: provider::ApprovalRequest,
        /// `true` to do it, `false` to refuse.
        reply: mpsc::Sender<bool>,
    },
    /// The agent needs the person's answer before it can continue. The worker
    /// blocks until `reply` answers.
    Question {
        request: provider::QuestionRequest,
        reply: mpsc::Sender<provider::Answers>,
    },
    /// The turn finished, successfully or not, with what it wrote.
    Done(Box<TurnOutcome>),
    /// One lifecycle event from the turn, already in the harness API's shape.
    /// The screen does not need it today; the socket harness and the benchmark
    /// runner are the consumers, and they must see the same stream.
    Api(memnoth_harness_api::ApiEvent),
    /// A child the main agent delegated to was born, moved, or returned. This
    /// is the bridge that keeps the chat transcript and the Agent Deck on the
    /// same run instead of two private delegators.
    Subagent(provider::SubagentEvent),
}
/// A model turn that is currently in flight.
struct Busy {
    rx: Receiver<TurnEvent>,
    /// Monotonic within the persisted session; provider IDs may be reused by
    /// later turns, so UI correlation always includes this epoch.
    turn_id: usize,
    /// The line that asked, recorded when the answer lands.
    prompt: String,
    /// The model that answered; the session file records it.
    model: String,
    /// Provider preset that answered, for matching saved context usage.
    context_provider: String,
    /// Provider kind on the wire, distinct from a local named preset.
    provider_id: String,
    /// The configured effort used by this completed turn.
    reasoning_effort: Option<String>,
    /// The rates that turn is billed at, for the session's cost estimate.
    pricing: Option<provider::Pricing>,
    /// The mode this turn started with. It is the contract the worker is
    /// running under; switching modes while it runs only affects the next
    /// prompt, so the follow-ups at settle must read this, not `app.mode`.
    mode: crate::mode::Mode,
    /// Shared cancellation flag for this turn: the worker's toolbox and
    /// request loop hold clones, and `discard_turn` cancels through this
    /// handle so a discarded turn stops at its next boundary instead of
    /// merely being unheard from.
    cancel: provider::CancelToken,
}
/// A confirmation the person has not answered yet.
struct Pending {
    reply: mpsc::Sender<bool>,
    title: String,
}
/// Drop the running turn so the next line can start in this pass.
///
/// Dropping the receiver detaches the worker and discards its answer. Tool
/// calls are interrupted, the live stream is closed, and an approval that was
/// waiting for a key goes with the turn — none of it may land on the new one.
/// Cancellation and steering share this one path so they cannot drift.
fn discard_turn(
    app: &mut App,
    busy: &mut Option<Busy>,
    approval: &mut Option<Pending>,
    note: &str,
) -> bool {
    let Some(discarded) = busy.take() else {
        return false;
    };
    // Tell the worker, not just the channel: dropping `rx` detaches it, but
    // the token is what stops the next tool call / streamed chunk.
    discarded.cancel.cancel();
    app.interrupt_tool_calls();
    // No answer will follow, but the thinking row must stop being live: a
    // finished stream keeps the work auditable without a ticking spinner.
    app.finish_stream();
    app.busy = false;
    app.turn_mode = None;
    app.approval = None;
    *approval = None;
    app.push(EntryRole::Info, note.to_string());
    true
}
/// Run the line the composer just submitted.
///
/// There is no command queue: a line typed while a turn is in flight steers —
/// the old turn is discarded and the new one starts in this pass, exactly like
/// an explicit alt+enter steer. One path for both, so nothing sits waiting for
/// a turn that may never settle.
fn handle_submit(
    app: &mut App,
    ctx: &mut AppContext,
    store: &SessionStore,
    session: &mut Session,
    busy: &mut Option<Busy>,
    approval: &mut Option<Pending>,
) {
    app.pending_submit = false;
    // `/cd` and `/pwd` are inline user verbs, never routed to a worker and
    // never exposed as tools. Decide before the steering branch below: a `/cd`
    // submitted during a turn must be refused, not quietly discard that turn.
    // Read the line directly so a pending parser change cannot turn `/cd` into
    // a prompt sent to the model.
    let submitted = app.input.clone();
    let inline = directory_verb(&submitted).is_some();
    // Remembered before the line is taken: `/` next time offers what was
    // actually run, at the top, without a filter. The history is written now
    // rather than on exit, so a session that is killed still keeps what it ran;
    // a failed write costs a ranking, not a turn.
    app.slash.record(&app.input);
    let _ = crate::tui::slash::save_usage(&store.usage_path(), &app.slash.usage());
    if !inline && busy.is_some() {
        app.steer_next = false;
        discard_turn(app, busy, approval, "steering — previous turn discarded");
    }
    let line = app.take_input();
    if !line.is_empty() {
        app.input = line.clone();
        if let Some((is_pwd, args)) = directory_verb(&line) {
            if is_pwd {
                app.push(EntryRole::User, line);
                app.push(EntryRole::Info, crate::cd::pwd(ctx).text);
            } else {
                inline_cd(app, ctx, store, session, &line, &args);
            }
            // The line was consumed above and restored only so the worker
            // path could echo it. A directory verb is fully answered inline
            // (or left standing as a pending decision card, which carries
            // the path itself), so the composer must go back to empty:
            // leaving `/cd ..` sitting there made a submitted move look
            // stuck, and a second Enter would have moved again.
            app.input.clear();
            app.cursor = 0;
            app.sync_slash();
            return;
        }
        *busy = submit(app, ctx, store, session);
        refresh(ctx, app, session);
    }
    // The line is gone, so the dropdown that described it goes too.
    app.sync_slash();
}
fn clear_pending_preview() {
    let mut slot = pending_preview_slot()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *slot = None;
}
/// Whether a model turn is still in flight. Kept as a helper so the `/cd`
/// idle rule reads next to the error it produces.
fn busy_running(app: &App) -> bool {
    app.running_verb.is_some() || app.busy
}
/// Provider settings resolved once per distinct config. Resolution walks
/// the credential store (keyring first), and the brief rebuild after every
/// command used to pay that walk per rebuild.
fn cached_settings(app: &mut App) -> Result<provider::Settings, String> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{:?}", app.config).hash(&mut hasher);
    let key = hasher.finish();
    if let Some((cached_key, settings)) = &app.settings_cache
        && *cached_key == key
    {
        return settings.clone();
    }
    let settings = provider::Settings::load(&app.config).map_err(|error| error.to_string());
    app.settings_cache = Some((key, settings.clone()));
    settings
}
/// Load the model the next turn will use and initialize its context meter.
/// Called at startup and after state-changing actions, before the next draw.
fn refresh_provider_status(
    app: &mut App,
    session: &Session,
    settings: Option<&Result<provider::Settings, String>>,
) {
    app.context_window_used = None;
    // The label beside the prompt: the model the next turn will actually use,
    // including the case where it cannot run because no key is configured.
    // `app.config`, not `ctx.config`: the /models and /connect screens write the
    // app's copy and save it. Reading the startup snapshot here made the header
    // keep naming the old model after a successful switch.
    // A snapshot from the caller is used as-is so the brief and the composer
    // never walk the credential store twice on one refresh.
    let owned = settings
        .is_none()
        .then(|| provider::Settings::load(&app.config).map_err(|error| error.to_string()));
    let settings = settings.or(owned.as_ref()).expect("provider settings");
    app.model = match settings {
        Ok(settings) if settings.ready() => {
            schedule_context_discovery(app, settings, true);
            app.reasoning_effort = settings.reasoning_effort.clone();
            restore_context_usage(app, session, settings);
            settings.model.clone()
        }
        Ok(settings) => {
            // Local catalogue metadata is still useful, but a machine with no
            // key must not make a provider request just to draw the composer.
            schedule_context_discovery(app, settings, false);
            restore_context_usage(app, session, settings);
            app.reasoning_effort = settings.reasoning_effort.clone();
            format!("{} · no key", settings.model)
        }
        Err(_) => {
            app.reasoning_effort = None;
            app.context_window_size = None;
            app.context_window_source = None;
            app.context_model.clear();
            app.context_provider.clear();
            app.context_window_override_active = false;
            (!session.model.trim().is_empty())
                .then(|| session.model.clone())
                .or_else(|| std::env::var("MEMNOTH_MODEL").ok())
                .or_else(|| {
                    app.config
                        .provider
                        .as_ref()
                        .and_then(|provider| provider.model.clone())
                })
                .unwrap_or_else(|| {
                    let kind = app
                        .config
                        .provider
                        .as_ref()
                        .and_then(|provider| provider.kind.as_deref())
                        .and_then(|kind| provider::Kind::parse(kind).ok())
                        .unwrap_or(provider::Kind::Anthropic);
                    kind.default_model().to_string()
                })
        }
    };
}
fn restore_context_usage(app: &mut App, session: &Session, settings: &provider::Settings) {
    if settings.model != session.model {
        return;
    }
    let active_provider = settings
        .provider_name
        .as_deref()
        .unwrap_or_else(|| settings.kind.name());
    app.context_window_used = session.receipts.last().and_then(|receipt| {
        (receipt.context_window_model.as_deref() == Some(settings.model.as_str())
            && receipt
                .context_window_provider
                .as_deref()
                .is_some_and(|provider| provider.eq_ignore_ascii_case(active_provider)))
        .then_some(receipt.context_window_used)
        .flatten()
    });
    if let Some((id, used)) = &app.context_compaction_used
        && id == &session.id
    {
        app.context_window_used = Some(*used);
    }
}
/// Discover live model metadata without delaying the first TUI frame. A
/// provider list may publish an exact context limit that the compiled model
/// catalogue does not know.
fn schedule_context_discovery(app: &mut App, settings: &provider::Settings, allow_network: bool) {
    app.context_model = settings.model.clone();
    app.context_provider = settings
        .provider_name
        .clone()
        .unwrap_or_else(|| settings.kind.name().to_string());
    app.context_window_override_active = settings.context_window_override.is_some();
    app.context_window_size = settings.known_context_window().map(|size| size as u64);
    app.context_window_source = if app.context_window_override_active {
        Some("user configured override".to_string())
    } else if app
        .context_window_cache
        .contains_key(&context_cache_key(&app.context_provider, &settings.model))
    {
        Some("provider model catalog".to_string())
    } else if memnoth_provider_registry::context_window_for(&settings.model).is_some() {
        Some("built-in model catalog".to_string())
    } else {
        None
    };

    let cache_key = context_cache_key(&app.context_provider, &settings.model);
    if !app.context_window_override_active
        && let Some(window) = app.context_window_cache.get(&cache_key)
    {
        app.context_window_size = Some(*window);
    }
    if !allow_network {
        return;
    }
    let discovery_key = format!(
        "{}|{}",
        app.context_provider.to_ascii_lowercase(),
        settings.base_url
    );
    if app.context_discovery_key.as_deref() == Some(&discovery_key) {
        return;
    }
    app.context_discovery_key = Some(discovery_key);

    let provider_name = app.context_provider.clone();
    app.request_models(
        provider_name,
        settings.kind,
        settings.base_url.clone(),
        settings.api_key.clone(),
    );
}
/// A live provider value outranks the built-in catalogue, while an explicit
/// per-model user override always wins.
fn apply_context_metadata(app: &mut App, result: &crate::tui::app::ModelsLoaded) {
    if result.error.is_some() {
        return;
    }
    for model in &result.models {
        if let Some(window) = model.context_window {
            let key = context_cache_key(&result.provider, &model.id);
            app.context_window_cache
                .insert(key.clone(), u64::from(window));
            if app.context_discovery_key.is_some()
                && app.context_model.eq_ignore_ascii_case(&model.id)
                && app.context_provider.eq_ignore_ascii_case(&result.provider)
            {
                app.context_window_source = Some("provider model catalog".to_string());
            }
        }
    }
    if app.context_window_override_active
        || !app.context_provider.eq_ignore_ascii_case(&result.provider)
    {
        return;
    }
    if let Some(window) = app.context_window_cache.get(&context_cache_key(
        &app.context_provider,
        &app.context_model,
    )) {
        app.context_window_size = Some(*window);
    }
}
/// `/merge <run>`: name the child and say what a merge actually needs.
///
/// A merge needs a diff, and a diff needs a child that ran. The tree is
/// consulted first so the answer is about the run the person named, not a
/// generic refusal.
fn merge_child(app: &mut App, branch: &str) {
    let Some(delegator) = app.delegator.as_ref() else {
        app.push(
            EntryRole::Info,
            "no delegation tree in this session — /delegate <agent> <task> spawns a run first"
                .to_string(),
        );
        return;
    };
    let nodes = delegator.nodes();
    let target = nodes
        .iter()
        .find(|node| node.agent_id == branch || node.agent == branch);
    match target {
        None => app.push(
            EntryRole::Error,
            format!(
                "/merge {branch}: no child run with that id or agent — {} run(s) in the tree",
                nodes.len()
            ),
        ),
        Some(node) => {
            let status = delegator
                .registry()
                .get(&node.agent_id)
                .map(|entry| entry.status.as_str())
                .unwrap_or("unknown");
            let where_it_lives = node
                .worktree
                .as_ref()
                .map(|path| format!("worktree: {path}"))
                .unwrap_or_else(|| "no worktree — the child ran read-only".to_string());
            app.push(
                EntryRole::Info,
                format!(
                    "/merge {} — run is {status}\n  {where_it_lives}\n  git -C <worktree> diff HEAD --stat, then git merge, then /vault conflicts",
                    node.agent_id
                ),
            );
        }
    }
}
/// Files changed in a child worktree, relative to the worktree root. This is
/// evidence gathered from git, not a claim copied from the child result.
fn worktree_changed_files(path: &Path) -> Vec<String> {
    let mut files = Vec::new();
    for args in [
        vec!["diff", "--name-only", "HEAD"],
        vec!["ls-files", "--others", "--exclude-standard"],
    ] {
        let Ok(output) = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args(&args)
            .output()
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        for file in String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|file| !file.is_empty())
        {
            if !files.iter().any(|existing| existing == file) {
                files.push(file.to_string());
            }
        }
    }
    files
}
/// Contradictions in the vault that name a belief proposed by this child.
fn belief_conflicts_for_proposals(
    engine: &memnoth_engine::MemoryEngine,
    proposals: &[memnoth_engine::ProposedBelief],
) -> Vec<String> {
    let Ok(audit) = memnoth_engine::vault_contradictions_all(engine) else {
        return Vec::new();
    };
    let Some(rows) = audit
        .get("contradictions")
        .and_then(|value| value.as_array())
    else {
        return Vec::new();
    };
    let mut conflicts = Vec::new();
    for row in rows {
        let source = row.get("source").and_then(|value| value.as_str());
        let target = row.get("target").and_then(|value| value.as_str());
        let mut names = source.into_iter().chain(target);
        if !names.any(|name| proposals.iter().any(|proposal| proposal.entity == name)) {
            continue;
        }
        let kind = row
            .get("kind")
            .and_then(|value| value.as_str())
            .unwrap_or("relation");
        let reason = row
            .get("reason")
            .and_then(|value| value.as_str())
            .unwrap_or("contradicted");
        conflicts.push(format!(
            "{} {} {}: {}",
            source.unwrap_or("?"),
            kind,
            target.unwrap_or("?"),
            reason
        ));
    }
    conflicts
}
/// Create a child run under this session's root and put it on the Deck.
///
/// The run is real: it is in the registry, it has its own JSONL, and it is a
/// child of this session's root at depth 1. The card it pushes is the same node
/// the Deck draws, so the timeline and the deck cannot describe two fleets.
///
/// Spawning also drives the child: it gets its own worktree (W8-06), the
/// executor runs its read-only plan against a scoped vault slice, and the
/// parent accepts that slice into vault proposals with one episode per run
/// (W8-09). The delegator is taken out and put back because the executor
/// borrows it mutably for the whole run.
fn spawn_delegate(app: &mut App, ctx: &AppContext, session: &Session, name: &str, task: &str) {
    if name.trim().is_empty() || task.trim().is_empty() {
        app.push(
            EntryRole::Error,
            "usage: /delegate <agent> <task>".to_string(),
        );
        return;
    }
    if app.delegator.is_none() {
        app.delegator = Some(memnoth_agent::Delegator::new(ctx.home.join("agents")));
    }

    let root = match app.delegation_root.clone() {
        Some(id) => id,
        None => {
            let created = app
                .delegator
                .as_mut()
                .expect("delegator was just ensured")
                .root(Some(&session.id), "memnoth", "session");
            match created {
                Ok(root) => {
                    app.delegation_root = Some(root.agent_id.clone());
                    root.agent_id
                }
                Err(error) => {
                    app.push(EntryRole::Error, format!("{error}"));
                    return;
                }
            }
        }
    };

    let mut delegator = app.delegator.take().expect("delegator was just ensured");
    let spawned = delegator.spawn(Some(&root), Some(&session.id), name, task);
    let child = match spawned {
        Ok(child) => child,
        Err(error) => {
            app.delegator = Some(delegator);
            app.push(EntryRole::Error, format!("{error}"));
            return;
        }
    };

    // A child that may touch files gets its own checkout, so a bad edit cannot
    // land in the workspace it shares with the parent (W8-06). Best effort:
    // a workspace that is not a git repo runs read-only in place, and the run
    // says so on its card instead of refusing to spawn.
    let worktree = memnoth_worktree::create_worktree(&ctx.root, &child.agent_id, None, None).ok();
    if let Some(info) = &worktree {
        let _ = delegator.set_worktree(&child.agent_id, info.path.to_string_lossy().to_string());
    }

    // Read-only by default (D10): the child's plan reads, never writes. The
    // slice stages one scoped belief per step — the instruction it inspected —
    // and the closure does nothing else, because there is no model behind this
    // build yet and a plan that pretended otherwise would lie on the card.
    let steps = vec![
        memnoth_agent::Step::with_detail("read_file", task),
        memnoth_agent::Step::with_detail("grep", task),
    ];
    let agent_name = name.to_string();
    let task_owned = task.to_string();
    let started_at = memnoth_engine::now_ms();
    let mut executor = memnoth_agent::Executor::without_hooks(&mut delegator);
    let run_result = executor.run(&child.agent_id, &steps, |step, slice| {
        slice.propose(
            &agent_name,
            &format!("delegated task: {task_owned}"),
            "fact",
            0.5,
            &step.detail,
            1,
        );
        Ok(())
    });
    let proposals: Vec<memnoth_engine::ProposedBelief> = executor
        .slice(&child.agent_id)
        .map(|slice| slice.proposals().to_vec())
        .unwrap_or_default();
    drop(executor);
    app.delegator = Some(delegator);

    // The parent accepts the scoped slice through the ordinary vault path:
    // these become proposal rows (`vault proposals`), not beliefs, so nothing
    // the child staged is a fact until a person approves it (W8-09). One
    // episode covers the whole run, opened and closed here.
    let mut accepted = 0;
    let mut belief_conflicts = Vec::new();
    if let Ok(engine) = ctx.open_vault() {
        belief_conflicts = belief_conflicts_for_proposals(&engine, &proposals);
        let now = memnoth_engine::now_ms();
        for proposal in &proposals {
            let provenance = proposal.provenance.to_json();
            if engine
                .propose_belief(
                    &proposal.entity,
                    memnoth_engine::EntityKind::Concept,
                    &proposal.content,
                    &proposal.kind,
                    proposal.confidence,
                    &provenance,
                    now,
                )
                .is_ok()
            {
                accepted += 1;
            }
        }
        let summary = run_result
            .as_ref()
            .map(|result| result.summary.clone())
            .unwrap_or_else(|error| format!("failed: {error}"));
        if let Ok(episode) =
            engine.append_episode("delegate", Some(&agent_name), Some(&summary), started_at)
        {
            let _ = engine.close_episode(episode, memnoth_engine::now_ms());
        }
    }

    // The card is the timeline row: the same node the Deck draws, put
    // where the work was asked for (W13-18). It is projected from the child
    // result and the worktree/vault evidence gathered above, so the parent
    // sees what was done, where it lives, and what tests/conflicts it left.
    let worktree_files = worktree
        .as_ref()
        .map(|info| worktree_changed_files(&info.path))
        .unwrap_or_default();
    let info = crate::tui::agents::roster(app)
        .into_iter()
        .find(|candidate| candidate.agent_id == child.agent_id);
    if let Some(mut info) = info {
        let card = match &run_result {
            Ok(result) => {
                let card = crate::tui::agents::cards::AgentCard::from_result(
                    info.clone(),
                    result,
                    &worktree_files,
                    belief_conflicts,
                );
                app.push(
                    EntryRole::Info,
                    format!(
                        "delegated to {} — run {} (depth {}) — {} accepted proposal(s) into the vault",
                        child.agent, child.agent_id, child.depth, accepted
                    ),
                );
                card
            }
            Err(error) => {
                info.status = crate::tui::agents::AgentStatus::Failed;
                let mut card = crate::tui::agents::cards::AgentCard::new(info);
                card.activity = format!("failed: {error}");
                app.push(
                    EntryRole::Error,
                    format!("child {} failed: {error}", child.agent_id),
                );
                card
            }
        };
        app.push_card(&card);
    }
    app.push(EntryRole::Info, format!("log: {}", child.log.display()));
    if let Some(info) = &worktree {
        app.push(
            EntryRole::Info,
            format!(
                "worktree: {} on branch {}",
                info.path.display(),
                info.branch
            ),
        );
    } else {
        app.push(
            EntryRole::Info,
            "no worktree (not a git repo) — the child ran read-only in place".to_string(),
        );
    }
}
/// Set (or clear) the goal and open the overlay on the stored row.
fn open_goal(app: &mut App, ctx: &AppContext, condition: Option<&str>) {
    match crate::tui::commands::goal::run(ctx, condition) {
        Ok(outcome) => {
            let current = outcome.data["condition"].as_str().map(str::to_string);
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::agents::goal::GoalOverlay::new().with_condition(current)),
            );
            app.push(EntryRole::Info, outcome.text);
        }
        Err(error) => app.push(EntryRole::Error, error.message),
    }
}
/// Enter plan mode and open the overlay on the stored plan.
///
/// `/plan` is a mode switch first, through the same `set_mode` path
/// `/mode plan` uses: the composer border then reads PLAN and `[ui] mode`
/// persists it, so the next turn is actually gated. The overlay alone
/// never conferred that — it only described the stored plan while the
/// app stayed in whatever mode it already had. Only a successful run
/// switches: a `/plan` that found no session to attach to changes no
/// mode. `enter_mode == false` (`/plan --disable`) is the overlay-only
/// door for viewing a stored plan without moving the gate.
fn open_plan(
    app: &mut App,
    ctx: &AppContext,
    name: Option<&str>,
    step: Option<&str>,
    enter_mode: bool,
) {
    match crate::tui::commands::plan::run(ctx, name, step) {
        Ok(outcome) => {
            let task = outcome.data["task"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let steps: Vec<String> = outcome.data["steps"]
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(|row| row.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            crate::tui::overlays::present(
                app,
                Box::new(crate::tui::agents::plan::PlanOverlay::new().with_task(task, steps)),
            );
            app.push(EntryRole::Info, outcome.text);
            if enter_mode {
                let saved = app.set_mode(crate::mode::Mode::Plan);
                app.push(
                    EntryRole::Info,
                    format!(
                        "{} mode · refuses {}{}",
                        crate::mode::Mode::Plan.heading(),
                        crate::mode::Mode::Plan.refusal(),
                        if saved {
                            " · saved"
                        } else {
                            " · this session only"
                        }
                    ),
                );
            }
        }
        Err(error) => app.push(EntryRole::Error, error.message),
    }
}
/// Rename the conversation and keep writing to the new file.
fn rename_session(app: &mut App, ctx: &AppContext, session: &mut Session, name: &str) {
    match crate::tui::commands::rename::run(ctx, name) {
        Ok(outcome) => {
            let renamed = outcome.data["to"].as_str().unwrap_or_default().to_string();
            session.id = renamed.clone();
            app.name = renamed;
            app.push(EntryRole::Info, outcome.text);
        }
        Err(error) => app.push(EntryRole::Error, error.message),
    }
}
/// The session turn (0-based) a message picked in `/rewind` was saved as.
///
/// The screen and the file are separate lists, so the row must still hold the
/// picked text, and the turn is the `occurrence`-th saved prompt with exactly
/// that text. Anything else is an error in words, never a guess.
fn saved_turn_of(
    app: &App,
    session: &Session,
    picked: &crate::tui::app::PendingEdit,
) -> Result<usize, &'static str> {
    let on_screen = app
        .entries
        .get(picked.entry)
        .is_some_and(|entry| entry.role == EntryRole::User && entry.text == picked.text);
    if !on_screen {
        return Err("the message you picked is no longer on screen");
    }
    session
        .messages
        .iter()
        .filter(|message| message.role == Role::User)
        .enumerate()
        .filter(|(_, message)| message.content == picked.text)
        .nth(picked.occurrence)
        .map(|(turn, _)| turn)
        .ok_or("the message you picked was never saved to this session")
}
/// Start a new conversation from a message picked in `/rewind`, and switch to it.
///
/// The fork keeps everything up to and including that message's turn and
/// nothing after; the original file is not touched. Opening it reuses the
/// `/sessions` switch, so a turn in flight refuses the move the same way.
///
/// Returns the line to show once the fork is open: the switch clears the
/// screen, so a note pushed here would be wiped before it was ever drawn.
fn fork_at(
    app: &mut App,
    store: &SessionStore,
    session: &Session,
    picked: &crate::tui::app::PendingEdit,
) -> Option<String> {
    let turn = match saved_turn_of(app, session, picked) {
        Ok(turn) => turn,
        Err(why) => {
            app.push(EntryRole::Info, format!("{why} — nothing was forked"));
            return None;
        }
    };
    let mut forked = session.fork(&crate::session::now_ms().to_string());
    // Past the last turn there is nothing to cut, which is not an error.
    forked.cut_before_turn(turn + 1);
    if let Err(error) = store.save(&forked) {
        app.push(
            EntryRole::Error,
            format!("the fork was not saved: {error:#}"),
        );
        return None;
    }
    let note = format!(
        "forked as {} — {} is unchanged (/sessions to go back)",
        forked.id, session.id
    );
    app.pending_session = Some(SessionSwitch::Open(forked.id));
    Some(note)
}
