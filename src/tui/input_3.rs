#[cfg(target_os = "macos")]
fn clipboard_image() -> Result<Vec<u8>> {
    let output = std::process::Command::new("pngpaste")
        .arg("-")
        .output()
        .map_err(|error| {
            anyhow::anyhow!("cannot read the clipboard (install pngpaste): {error}")
        })?;
    if output.status.success() && !output.stdout.is_empty() {
        return Ok(output.stdout);
    }
    anyhow::bail!("the clipboard holds no image — copy a screenshot and press ctrl-v again")
}
#[cfg(all(unix, not(target_os = "macos")))]
fn clipboard_image() -> Result<Vec<u8>> {
    use std::process::Command;
    let attempts: [(&str, &[&str]); 2] = [
        ("wl-paste", &["--type", "image/png"]),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "image/png", "-o"],
        ),
    ];
    for (program, args) in attempts {
        if let Ok(output) = Command::new(program).args(args).output()
            && output.status.success()
            && !output.stdout.is_empty()
        {
            return Ok(output.stdout);
        }
    }
    anyhow::bail!("the clipboard holds no image (tried wl-paste and xclip)")
}
#[cfg(not(any(windows, unix)))]
fn clipboard_image() -> Result<Vec<u8>> {
    anyhow::bail!("this platform has no clipboard image reader")
}
/// Whether a submitted prompt must open a fresh conversation first.
///
/// The brief is drawn over a resumed file — that is what keeps its history one
/// `esc` away — so a question typed at the brief belongs to a new conversation,
/// never to the file standing behind it. An empty conversation is already
/// fresh; switching there would create a second empty file for no reason.
fn prompt_wants_fresh_chat(app: &App) -> bool {
    app.home_showing() && !app.entries.is_empty() && !app.resume_requested
}
/// Cut the session back to just before the message `/rewind`'s `e` put in the
/// composer, so the edited line is sent in its place.
///
/// The whole conversation is first saved as a fork and the fork's name is
/// printed: an edit must never be the way a person loses history. Anything
/// that does not line up (a command instead of a question, a screen that was
/// cleared, a message that never reached the session file) cuts nothing and
/// says so, and the line is sent as an ordinary new turn.
fn edit_cut(
    app: &mut App,
    store: &SessionStore,
    session: &mut Session,
    edit: &crate::tui::app::PendingEdit,
    line: &str,
) {
    let skip = |app: &mut App, why: &str| {
        app.push(
            EntryRole::Info,
            format!("{why} — nothing was cut; this is sent as a new turn"),
        );
    };
    if line.trim_start().starts_with('/') || line.trim_start().starts_with('!') {
        skip(app, "the edited line is a command, not a message");
        return;
    }
    let turn = match saved_turn_of(app, session, edit) {
        Ok(turn) => turn,
        Err(why) => {
            skip(app, why);
            return;
        }
    };

    let backup = session.fork(&crate::session::now_ms().to_string());
    if let Err(error) = store.save(&backup) {
        // No copy, no cut: the original stays whole and the edit is a new turn.
        app.push(
            EntryRole::Error,
            format!("could not keep a copy of the conversation, so nothing was cut: {error:#}"),
        );
        return;
    }
    session.cut_before_turn(turn);
    if let Err(error) = store.save(session) {
        app.push(
            EntryRole::Error,
            format!("the cut was not saved to the session: {error:#}"),
        );
    }
    app.entries.truncate(edit.entry);
    // A drag selection holds entry rows, and some of those rows are gone.
    app.reset_selection();
    app.touch_visual();
    app.push(
        EntryRole::Info,
        format!(
            "edited message — the turns after it were cut; the full conversation is kept as {} (/sessions or memnoth --resume {})",
            backup.id, backup.id
        ),
    );
}
/// Put the dropdown's highlighted command into the prompt.
///
/// A command that takes an argument stops with a trailing space rather than
/// being submitted and rejected for the one it is missing. Returns whether the
/// line should be run now, or `None` when nothing matched.
fn accept_slash(app: &mut App) -> Option<bool> {
    let (line, submit) = app.slash.accept()?;
    // The pick is the whole line, space included: a command that needs an
    // argument already carries the room for it, and a directory keeps its own
    // slash instead.
    app.input = line;
    app.cursor = app.input.chars().count();
    Some(submit)
}
type VaultFactKey = (i64, u128, std::path::PathBuf);
/// What the rule set says about one command line.
///
/// `~/.memnoth/rules.txt` is parsed here, and a rule file that does not parse is
/// an error rather than an empty rule set: a typo must not quietly downgrade
/// the policy to the built-in defaults.
fn decide_shell(ctx: &AppContext, cmd: &str) -> anyhow::Result<RuleDecision> {
    let rules_path = ctx.home.join("rules.txt");
    let user_rules = match std::fs::read_to_string(&rules_path) {
        Ok(text) => memnoth_sandbox::rules::parse_rules(&text)
            .map_err(|error| anyhow::anyhow!("{}: {error:#}", rules_path.display()))?,
        Err(_) => Vec::new(),
    };
    let rule_set = RuleSet::with_user_rules(user_rules);
    Ok(decide(&rule_set, "Bash", cmd))
}
