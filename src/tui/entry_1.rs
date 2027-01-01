pub fn run(ctx: &AppContext, name: &str) -> Result<()> {
    // The TUI owns a mutable copy: `/cd` retargets it in place. The process cwd
    // and the caller's context stay untouched.
    let mut ctx = ctx.clone();
    run_inner(&mut ctx, name, false, false)
}

/// Launch into an explicitly named session (`memnoth --resume NAME`). The
/// first prompt continues that session instead of opening a fresh chat.
pub fn run_resume(ctx: &AppContext, name: &str) -> Result<()> {
    let mut ctx = ctx.clone();
    run_inner(&mut ctx, name, false, true)
}
/// `mn onboarding`: the same launch, with the tour open over the brief.
///
/// An explicit request is a replay — current state, no record written — except
/// on a machine that has never finished the tour, where the first-run tour is
/// already opening and a second copy would stack two of them.
pub fn run_tour(ctx: &AppContext, name: &str) -> Result<()> {
    let mut ctx = ctx.clone();
    run_inner(&mut ctx, name, true, false)
}
/// Which work may run at each point of a launch.
///
/// The plan is the single place that says what the first frame may wait for.
/// Everything marked `false` in `first_frame` is scheduled by [`finish_launch`]
/// once the screen has been drawn, so a slow vault, graph, keyring, provider
/// catalog, team plane or update host can never hold the frame open. The same
/// struct is what the startup-ordering tests assert on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LaunchPlan {
    pub first_frame_done: bool,
    pub vault: bool,
    pub graph: bool,
    pub session_usage: bool,
    pub team_updates: bool,
    pub home: bool,
    pub graph_index: bool,
    pub context: bool,
    pub provider: bool,
    pub account: bool,
    pub project: bool,
    pub report: bool,
    pub update_check: bool,
}
impl LaunchPlan {
    /// The budget for the first frame: only the session file and the theme.
    const fn first_frame() -> Self {
        Self {
            first_frame_done: false,
            vault: false,
            graph: false,
            session_usage: false,
            team_updates: false,
            home: false,
            graph_index: false,
            context: false,
            provider: false,
            account: false,
            project: false,
            report: false,
            update_check: false,
        }
    }

    /// Everything non-essential, enabled only after the first draw.
    const fn after_frame() -> Self {
        Self {
            first_frame_done: true,
            vault: true,
            graph: true,
            session_usage: true,
            team_updates: true,
            home: true,
            graph_index: true,
            context: true,
            provider: true,
            account: true,
            project: true,
            report: true,
            update_check: true,
        }
    }
}
/// Inputs the deferred launch needs that are not the app or the machine.
/// The tour presentation and the update check ride the landing drain in
/// `run_inner` (which owns `tour`/`update_tx`), so they are not here.
struct LaunchInputs<'a> {
    store: &'a SessionStore,
    first_run: bool,
    plan: LaunchPlan,
}
/// Present the first-run tour before the first frame when one is due.
///
/// Everything else in `finish_launch` can land a frame later, but an overlay
/// that appears *after* the person has already started typing steals those
/// keystrokes: a `/org` typed into a fresh session becomes "next page" on the
/// tour. The tour itself is I/O-free (`OnboardingOverlay::first_run`), so it
/// belongs before the draw, and it is presented only there.
///
/// A second presentation after the first draw would reopen a tour the person
/// has already dismissed: the `top_is` guard below only recognises a tour that
/// is still on screen, and a loaded runner can finish the launch drain seconds
/// after a quick Esc.
fn present_launch_onboarding(app: &mut App, first_run: bool, tour: bool) {
    use crate::tui::overlays::OverlayKind;
    if app.overlay_stack.top_is(OverlayKind::Onboarding) {
        return;
    }
    if first_run {
        crate::tui::overlays::present(
            app,
            Box::new(crate::tui::overlays::OnboardingOverlay::first_run()),
        );
    } else if tour {
        crate::tui::overlays::present(
            app,
            Box::new(crate::tui::overlays::OnboardingOverlay::replay()),
        );
    }
}
/// Run everything the first frame did not need. Called once, immediately after
/// the first draw; every item can fail or be slow without corrupting a frame.
/// What the deferred-launch compute produced off-thread. Every field is
/// optional by plan flag; the loop drain applies them in `run_inner`.
pub(crate) struct LaunchCompute {
    vault_error: Option<String>,
    settings: Option<Result<provider::Settings, String>>,
    home: Option<crate::tui::app::Home>,
    context: Option<String>,
    account: Option<String>,
    project: Option<String>,
    usage: Option<crate::tui::slash::Usage>,
}
fn finish_launch(ctx: &AppContext, app: &mut App, session: &Session, inputs: LaunchInputs<'_>) {
    let LaunchInputs {
        store,
        first_run,
        plan,
    } = inputs;
    // The graph read is off-thread like the post-`/cd` one: `kg status`
    // walks the workspace comparing mtimes, which on a large root takes
    // seconds. The brief starts from a neutral row and the drain in the
    // loop refreshes it when the real status lands; indexing starts from
    // the real status in that same drain.
    if plan.graph {
        spawn_graph_status(ctx, app);
    }

    // Everything else deferred launch used to do inline — vault prepare,
    // settings/keyring resolution, the brief's vault facts, account and
    // project reads — also runs off-thread now. Inline, the whole set
    // blocked the loop before its first key poll: the first frame drew,
    // then the screen froze with input (Ctrl-C included) queued unread
    // for as long as every read took together. The compute lands through
    // `launch_rx` and the loop drain applies it; the app stays fully
    // interactive meanwhile.
    let (tx, rx) = std::sync::mpsc::channel();
    app.launch_rx = Some(rx);
    let ctx = ctx.clone();
    let session = session.clone();
    let name = app.name.clone();
    let config = app.config.clone();
    let usage_path = store.usage_path();
    std::thread::spawn(move || {
        let vault_error = if plan.vault {
            // The vault is derived local state: opening it creates the file
            // when missing and applies the engine's migrations when it is
            // old. A failure must not stop a screen that is already on the
            // user's terminal, so it travels back as a notification.
            crate::vault::ensure(&ctx)
                .err()
                .map(|error| format!("{error:#}"))
        } else {
            None
        };
        // One settings resolution for both the brief's model row and the
        // composer label. Each used to call `Settings::load` (and walk the
        // credential store) on its own.
        let settings = (plan.home || plan.provider)
            .then(|| provider::Settings::load(&config).map_err(|error| error.to_string()));
        let home = if plan.home {
            Some(home(
                &ctx,
                &name,
                &GraphStatus::default(),
                &session,
                first_run,
                &[],
                settings.as_ref().expect("settings resolved with the brief"),
            ))
        } else {
            None
        };
        let compute = LaunchCompute {
            vault_error,
            settings,
            home,
            context: plan.context.then(|| context_pane(&ctx, &session)),
            account: plan.account.then(crate::auth::signed_in_account).flatten(),
            project: plan
                .project
                .then(|| crate::projects::filed_under(&ctx))
                .flatten(),
            usage: plan
                .session_usage
                .then(|| crate::tui::slash::load_usage(&usage_path)),
        };
        let _ = tx.send(compute);
    });
}
/// Draw one session frame through the terminal and count it once the draw
/// succeeds.
///
/// This is the loop's single frame-draw entry point: everything the frame
/// shows (the session screen, the rail, the colour strip) is composed here,
/// and the perf counter moves exactly when a frame was actually drawn.
fn draw_session_frame<B>(terminal: &mut Terminal<B>, app: &mut App) -> Result<()>
where
    B: ratatui::backend::Backend,
{
    terminal
        .draw(|frame| {
            let area = frame.area();
            ui::draw(frame, app);
            crate::tui::rail::Rail::default().render(frame, area);
            if crate::tui::theme::strip_armed(app.theme, crate::tui::theme::palette()) {
                crate::tui::theme::strip_colors(frame.buffer_mut());
            }
        })
        .context("cannot draw the session")?;
    perf::record_draw();
    Ok(())
}
