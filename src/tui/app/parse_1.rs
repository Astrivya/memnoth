/// The text after a verb, when the row carries one.
fn after_verb<'a>(text: &'a str, verb: &str) -> Option<&'a str> {
    let rest = text.strip_prefix(verb)?;
    let rest = rest.strip_prefix(' ').unwrap_or(rest).trim();
    (!rest.is_empty()).then_some(rest)
}
/// The compact notice: what happened on one line, what to do on the next.
/// Both are wrapped to the pane, so neither is cut at the frame edge.
fn error_display_lines(text: &str, width: usize) -> Vec<ratatui::text::Line<'static>> {
    let plain = error_display_text(text);
    let parts: Vec<&str> = if let Some(at) = plain.find(". ") {
        vec![&plain[..at + 1], &plain[at + 2..]]
    } else {
        vec![&plain]
    };
    parts
        .into_iter()
        .flat_map(|part| wrap_text(part, width))
        .map(ratatui::text::Line::from)
        .collect()
}
/// Whether a head names a real CLI verb with no inline session implementation.
///
/// The registry is the single source of truth, so a newly added hidden verb is
/// reachable from the session without editing a second list. `/session` is the
/// deliberate exception: `/sessions` is the one surface for conversations.
fn is_registered_verb_head(head: &str) -> bool {
    static HEADS: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    HEADS
        .get_or_init(|| {
            memnoth_command::build_p0_registry()
                .build()
                .all()
                .filter_map(|spec| spec.cli_path.first().cloned())
                .filter(|name| name != "session")
                .collect()
        })
        .contains(head)
}
/// The transcript pointer for a registered verb the session line could not
/// build. Names the required arguments from the registry when it can, so the
/// answer says what is missing instead of only pointing at a terminal.
pub(crate) fn terminal_verb_message(verb: &str) -> String {
    let missing = required_arguments_for_head(verb);
    if missing.is_empty() {
        return format!(
            "`mn {verb}` could not be run from that line — run it in a terminal:\n  memnoth {verb} …"
        );
    }
    let args = missing.join(" ");
    format!("`mn {verb}` needs {args} — run it in a terminal:\n  memnoth {verb} {args}")
}
/// Build a registered verb the session has no inline arm for, through the
/// same clap tree `mn <verb> ...` parses on the command line.
///
/// Two argv shapes are tried, in order: the typed words, which is what
/// flag-style verbs (`/team-pack build --name …`) need; and the whole
/// remainder as one argument, which is what a JSON verb typed with spaces
/// (`/ambient-consent {"action": "list"}`) needs — word-splitting would
/// hand clap two positionals and refuse it. One matching quote layer is
/// stripped from the single-argument shape, so the shell habit of quoting
/// the JSON survives typing it here.
///
/// The parse runs on a 32 MiB-stack thread, like the startup parses in
/// `crate`: building the whole clap tree can overflow a small test or UI
/// stack, and a failure to spawn or a panic there reads as "does not
/// parse", never as a crash of the session. `try_parse_from` never prints
/// or exits, so a `--help` typed in the session is just a failed parse.
fn cli_fallback_verb(head: &str, args: &[String], remainder: &str) -> Option<Verb> {
    let mut candidates: Vec<Vec<String>> = Vec::new();
    let mut word_split = vec!["mn".to_string(), head.to_string()];
    word_split.extend(args.iter().cloned());
    candidates.push(word_split);
    if !remainder.is_empty() {
        let joined = vec![
            "mn".to_string(),
            head.to_string(),
            strip_one_quote_layer(remainder).to_string(),
        ];
        if candidates.first() != Some(&joined) {
            candidates.push(joined);
        }
    }
    std::thread::Builder::new()
        .name("tui-cli-fallback".to_string())
        .stack_size(32 * 1024 * 1024)
        .spawn(move || {
            use clap::Parser;
            candidates.into_iter().find_map(|argv| {
                let verb = crate::cli::Cli::try_parse_from(argv).ok()?.verb?;
                // Verbs that own the screen or never return already have
                // inline arms answering them as `Info` (serve, watch, acp,
                // the session picker). The fallback must never park one on
                // the verb worker, where it would hold the one verb slot
                // until the session is quit.
                let terminal_bound = matches!(
                    verb,
                    Verb::Serve(_) | Verb::Watch(_) | Verb::Acp(_) | Verb::Session(_)
                );
                (!terminal_bound).then_some(verb)
            })
        })
        .ok()?
        .join()
        .ok()?
}
/// Parse one submitted line.
pub fn parse_line(raw: &str) -> Parsed {
    parse_line_inner(raw, true)
}
/// The parser without the "did you mean" suggestion.
///
/// The suggestion reads the command projection, and building that projection
/// asks this parser whether each row runs. Going through the full parser from
/// the builder re-enters the projection while it is still initialising and
/// deadlocks — the hang that used to freeze every `App::new` in a test.
pub(crate) fn parse_line_quietly(raw: &str) -> Parsed {
    parse_line_inner(raw, false)
}
/// Split the arguments of a slash command on whitespace, keeping quoted
/// names (`"Big Cafe"` or `'Big Cafe'`) as one word with the quotes removed.
fn split_command_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_word = false;
    for ch in input.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                in_word = true;
            }
            Some(_) => current.push(ch),
            None if !in_word && (ch == '"' || ch == '\'') => {
                quote = Some(ch);
                in_word = true;
            }
            None if ch.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut current));
                    in_word = false;
                }
            }
            None => {
                current.push(ch);
                in_word = true;
            }
        }
    }
    if in_word {
        words.push(current);
    }
    words
}

/// The parser itself. `suggest` is false only while the projection is built.
fn parse_line_inner(raw: &str, suggest: bool) -> Parsed {
    let line = raw.trim();
    if line.is_empty() {
        return Parsed::Empty;
    }
    if line == ":q" || line == ":quit" {
        return Parsed::Quit;
    }
    // !cmd: shell passthrough
    if let Some(cmd) = line.strip_prefix('!') {
        return Parsed::Shell(cmd.trim().to_string());
    }
    if !line.starts_with('/') {
        return Parsed::Ask(line.split_whitespace().map(str::to_string).collect());
    }

    let mut words = split_command_words(&line[1..]).into_iter();
    let Some(head) = words.next() else {
        return Parsed::Unknown("empty command — type /help".to_string());
    };
    let args: Vec<String> = words.collect();
    match head.as_str() {
        "help" | "?" => Parsed::Help,
        "quit" | "exit" | "q" => Parsed::Quit,
        "clear" => Parsed::Clear,
        "home" => Parsed::Home,
        // `/new chat-3` names the conversation; `/new` takes the next free name.
        // One word for the thing every agent CLI has: start over without
        // leaving, and without losing what you just said.
        "new" => Parsed::NewChat(args.first().cloned()),
        // `/resume` is the name the other tools use for this list. An alias
        // costs one line and keeps muscle memory working.
        "sessions" | "resume" => Parsed::Sessions,
        // `/model` was a second, mock copy of the same browser. One name is an
        // alias now, so both spellings open the surface that actually works.
        "model" | "models" => Parsed::ModelsOverlay,
        "mcps" => Parsed::McpsOverlay,
        "live" => Parsed::LiveOverlay,
        // `/cd` and `/pwd` are user-only session verbs, never model tools.
        // Joining the arguments keeps paths with spaces intact.
        "cd" => Parsed::Run(Verb::Cd(CdArgs {
            path: (!args.is_empty()).then(|| args.join(" ")),
        })),
        "pwd" => Parsed::Run(Verb::Pwd(PwdArgs {})),
        "tasks" => parse_tasks(&args),
        "connect" => Parsed::ConnectOverlay,
        "login" => Parsed::Login,
        "logout" => Parsed::Logout,
        // The command line's `whoami`, through the same verb: one answer about
        // this machine's account, so the two doors cannot describe it two ways.
        "whoami" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Whoami(WhoamiArgs {}),
        })),
        "search" => {
            if args.is_empty() {
                Parsed::SearchOverlay
            } else {
                Parsed::Search(args)
            }
        }
        "usage" if args.is_empty() => Parsed::UsageReport { json: false },
        "usage" if args.len() == 1 && args[0] == "--json" => Parsed::UsageReport { json: true },
        "usage" => Parsed::Usage("usage: /usage [--json]".to_string()),
        "diff" => Parsed::DiffOverlay,
        "rewind" => Parsed::RewindOverlay,
        // Bare `/context` keeps the existing context-window surface; a
        // subcommand (`search`, `remember`, `explain`, `pack`, `stale`) routes
        // through the same unified context verb the CLI runs.
        "context" if args.is_empty() => Parsed::ContextOverlay,
        "context" => parse_context(&args),
        "checkpoints" => Parsed::CheckpointsOverlay,
        // The screen-backed receipt verbs: bare opens the picker (sessions for
        // context-verify, workspace files for exit-ramp); a typed path runs the
        // same verifier/import the terminal verb runs and shows its report.
        "context-verify" => {
            let (flags, positionals) = split_flags(&args);
            let turn = match flags.get("turn") {
                Some(value) => match value.parse::<usize>() {
                    Ok(turn) => Some(turn),
                    Err(_) => {
                        return Parsed::Usage(
                            "usage: /context-verify [<session>] [--turn N]".to_string(),
                        );
                    }
                },
                None => None,
            };
            let path = (!positionals.is_empty())
                .then(|| PathBuf::from(strip_one_quote_layer(&positionals.join(" "))));
            Parsed::ContextVerifyOverlay { path, turn }
        }
        "exit-ramp" => {
            let (_, positionals) = split_flags(&args);
            let path = (!positionals.is_empty())
                .then(|| PathBuf::from(strip_one_quote_layer(&positionals.join(" "))));
            Parsed::ExitRampOverlay { path }
        }
        // The JSON surfaces join every remaining word: the argument is one
        // JSON value typed with spaces, and the overlay strips one
        // surrounding quote layer before parsing it.
        "dreaming" => Parsed::ReviewOverlay(
            crate::tui::overlays::ReviewTab::Dreams,
            (!args.is_empty()).then(|| args.join(" ")),
        ),
        "inbox" => {
            use crate::tui::overlays::ReviewTab;
            // `/inbox [<tab>] [<json>]`: an exact tab word is consumed,
            // anything else is the Memories tab's JSON as typed.
            let (tab, rest): (ReviewTab, &[String]) = match args.first().map(String::as_str) {
                Some("memories") => (ReviewTab::Memories, &args[1..]),
                Some("dreams" | "drafts") => (ReviewTab::Dreams, &args[1..]),
                Some("consents") => (ReviewTab::Consents, &args[1..]),
                _ => (ReviewTab::Memories, &args[..]),
            };
            Parsed::ReviewOverlay(tab, (!rest.is_empty()).then(|| rest.join(" ")))
        }
        "mission" | "mission-board" => {
            Parsed::MissionOverlay((!args.is_empty()).then(|| args.join(" ")))
        }
        "permissions" => Parsed::PermissionsOverlay,
        "feedback" => Parsed::FeedbackOverlay,
        "issue" | "bug" => Parsed::IssueOverlay,
        "doctor" => Parsed::Run(Verb::Doctor(DoctorArgs {
            bundle: None,
            fix: false,
            yes: false,
            dry_run: false,
        })),
        "drift" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Drift(DriftArgs {
                since: flags.get("since").cloned(),
            }))
        }
        "simulate" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /simulate <change>".to_string());
            }
            Parsed::Run(Verb::Simulate(SimulateArgs {
                change: positional.join(" "),
            }))
        }
        "lineage" => {
            let (flags, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /lineage <entity> [--depth N]".to_string());
            }
            Parsed::Run(Verb::Lineage(LineageArgs {
                entity: positional[0].clone(),
                depth: flags
                    .get("depth")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(3),
            }))
        }
        "why" => {
            let (flags, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /why <symbol> [--at WHEN]".to_string());
            }
            Parsed::Run(Verb::Why(WhyArgs {
                symbol: positional.join(" "),
                at: flags.get("at").cloned(),
            }))
        }
        "impact" => {
            let (flags, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /impact <symbol> [--depth N]".to_string());
            }
            Parsed::Run(Verb::Impact(ImpactArgs {
                symbol: positional.join(" "),
                depth: flags
                    .get("depth")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(2),
                diff: flags.contains_key("diff"),
            }))
        }
        // One hidden verb, projected from the one registry row. It runs through
        // the ordinary `Parsed::Run` door, so no second command list and no new
        // Parsed variant (which would need a second dispatcher) is introduced.
        "evidence" => {
            let (_, positional) = split_flags(&args);
            // Bare `/evidence` opens the surface empty: the overlay names
            // the missing subject on screen rather than refusing the line,
            // because the five pages still state what composes them.
            Parsed::Run(Verb::Evidence(crate::cli::EvidenceArgs {
                subject: positional.join(" "),
            }))
        }
        "plan" => {
            let (flags, positional) = split_flags(&args);
            // `/plan step <text>` appends a step; anything else names the
            // session and shows the artifact.
            let (action, name, step) = match positional.first().map(String::as_str) {
                Some("step") => (None, None, Some(positional[1..].join(" "))),
                Some("generate") => (Some("generate".to_string()), None, None),
                Some("verify") => (Some("verify".to_string()), None, None),
                Some(_) => (None, Some(positional.join(" ")), None),
                None => (None, None, None),
            };
            Parsed::Run(Verb::Plan(PlanArgs {
                name,
                step,
                action,
                brief: flags.get("brief").cloned(),
                enable: false,
                disable: false,
                json: flags.contains_key("json"),
            }))
        }
        "goal" => {
            let (_flags, positional) = split_flags(&args);
            if positional.is_empty() {
                Parsed::Run(Verb::Goal(GoalArgs { condition: None }))
            } else {
                Parsed::Run(Verb::Goal(GoalArgs {
                    condition: Some(positional.join(" ")),
                }))
            }
        }
        "checkpoint" => {
            let (flags, positional) = split_flags(&args);
            Parsed::Run(Verb::Checkpoint(CheckpointArgs {
                name: flags.get("name").cloned().or_else(|| {
                    (!positional.is_empty()).then(|| positional.join(" "))
                }),
            }))
        }
        "undo" => Parsed::Run(Verb::Undo),
        "redo" => Parsed::Run(Verb::Redo),
        "delegate" => {
            let (_, positional) = split_flags(&args);
            if positional.len() < 2 {
                return Parsed::Usage("usage: /delegate <name> <task>".to_string());
            }
            Parsed::Run(Verb::Delegate(DelegateArgs {
                name: positional[0].clone(),
                task: positional[1..].join(" "),
            }))
        }
        "merge" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /merge <branch>".to_string());
            }
            Parsed::Run(Verb::Merge(MergeArgs {
                branch: positional.join(" "),
            }))
        }
        "handoff" => {
            let (flags, positional) = split_flags(&args);
            let budget = match flags.get("budget") {
                Some(value) => match value.parse() {
                    Ok(budget) => budget,
                    Err(_) => {
                        return Parsed::Usage(
                            "--budget must be a whole number of tokens".to_string(),
                        );
                    }
                },
                None => 1200,
            };
            Parsed::Run(Verb::Handoff(HandoffTopArgs {
                task: positional,
                budget,
                output: flags.get("output").cloned(),
                path: flags.get("path").cloned(),
            }))
        }
        "compact" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Compact(CompactArgs {
                focus: flags.get("focus").cloned(),
            }))
        }
        "btw" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /btw <question>".to_string());
            }
            Parsed::Run(Verb::Btw(BtwArgs {
                question: positional.join(" "),
            }))
        }
        "recap" => Parsed::Run(Verb::Recap),
        "export" => {
            let (flags, positional) = split_flags(&args);
            Parsed::Run(Verb::Export(ExportArgs {
                path: flags.get("path").cloned().or_else(|| {
                    (!positional.is_empty()).then(|| positional.join(" "))
                }),
            }))
        }
        "import" => parse_import(&args),
        "rename" => {
            let (_, positional) = split_flags(&args);
            if positional.is_empty() {
                return Parsed::Usage("usage: /rename <name>".to_string());
            }
            Parsed::Run(Verb::Rename(RenameArgs {
                name: positional.join(" "),
            }))
        }
        // `/keymap`, `/keymap set alt+d=surface: review`, `/keymap unset alt+d`,
        // `/keymap reset`. The words become the same flags the CLI parses, so a
        // chord rebound in a session is a chord rebound on the command line.
        "keymap" => {
            let mut parsed = KeymapArgs::default();
            let mut words = args.iter();
            while let Some(word) = words.next() {
                match word.as_str() {
                    "set" => {
                        if let Some(spec) = words.next() {
                            parsed.set = Some(spec.clone());
                        }
                    }
                    "unset" => parsed.unset = words.next().cloned(),
                    "reset" => parsed.reset = true,
                    _ => {}
                }
            }
            Parsed::Run(Verb::Keymap(parsed))
        }
        "onboarding" => Parsed::Onboarding,
        "brief" => Parsed::Run(Verb::Brief),
        "acp" => Parsed::Info(
            "`memnoth acp` runs the ACP server until interrupted — run it in another terminal"
                .to_string(),
        ),
        "kg" => match args.first().map(String::as_str) {
            // Both run until interrupted. In a session that would freeze the
            // screen with no way back to the prompt, so name the shell command
            // instead of pretending the verb does not exist.
            Some("watch") => Parsed::Info(
                "`memnoth kg watch` runs until interrupted — run it in another terminal"
                    .to_string(),
            ),
            Some("serve") => Parsed::Info(
                "`memnoth kg serve` runs an HTTP server — run it in another terminal".to_string(),
            ),
            _ => parse_kg(&args),
        },
        // `/stats` is the machine's own observability page: vault, graph and
        // MCP activity. Billing stays at `/billing`, where invoices and limits
        // live; this is not a second money surface.
        "stats" => Parsed::StatsOverlay,
        "vault" => parse_vault(&args),
        "mcp" => parse_mcp(&args),
        // `/update` runs the same verb `mn update` parses: one implementation,
        // two doors. Progress arrives as the verb's answer rather than as
        // stdout, because this screen owns the terminal while it runs.
        "update" => {
            let (flags, words) = split_flags(&args);
            Parsed::Run(Verb::Update(crate::cli::UpdateArgs {
                check: flags.contains_key("check") || words.iter().any(|word| word == "check"),
                channel: flags.get("channel").cloned(),
                version: flags.get("version").cloned(),
                no_verify: flags.contains_key("no-verify")
                    || words.iter().any(|word| word == "no-verify"),
                rollback: flags.contains_key("rollback")
                    || words.iter().any(|word| word == "rollback"),
                list: flags.contains_key("list") || words.iter().any(|word| word == "list"),
                history: flags.contains_key("history")
                    || words.iter().any(|word| word == "history"),
            }))
        }
        "sync" => parse_sync(&args),
        "palette" => Parsed::PaletteOverlay,
        "commands" => Parsed::CommandsOverlay,
        "projects" => parse_projects(&args),
        "keys" => parse_keys(&args),
        "org" => parse_org(&args),
        "team" => parse_local_team(&args),
        "teams" => parse_teams(&args),
        "worktree" => parse_worktree(&args),
        "batch" => parse_batch(&args),
        "parallel" => parse_parallel(&args),
        "automation" => parse_automation(&args),
        "commit-msg" => {
            // Hidden CLI verb installed as the Git hook. It still resolves here
            // so every registry row remains reachable from the session parser.
            let (flags, positional) = split_flags(&args);
            let file = flags
                .get("file")
                .or_else(|| positional.first())
                .map(PathBuf::from)
                .unwrap_or_default();
            Parsed::Run(Verb::CommitMsg(crate::cli::CommitMsgArgs {
                file,
                strict: flags.contains_key("strict"),
                json: false,
            }))
        }
        "docs" => parse_docs(&args),
        "serve" => match parse_serve(&args) {
            Parsed::Run(Verb::Serve(serve)) if serve.phone => Parsed::Info(format!(
                "the phone server belongs in its own terminal — run: memnoth serve --phone --port {}{}",
                serve.port,
                if serve.allow_prompts { " --allow-prompts" } else { "" }
            )),
            Parsed::Run(Verb::Serve(serve)) => Parsed::Info(format!(
                "the editor server belongs in its own terminal — run: memnoth serve --host {} --port {}{}",
                serve.host.as_deref().unwrap_or("127.0.0.1"),
                serve.port,
                if serve.allow_prompts { " --allow-prompts" } else { "" }
            )),
            other => other,
        },
        "watch" => match parse_watch(&args) {
            // `--once` is finite, so it can run here without freezing the session.
            Parsed::Run(Verb::Watch(watch)) if watch.once => Parsed::Run(Verb::Watch(watch)),
            Parsed::Run(Verb::Watch(watch)) => Parsed::Info(format!(
                "watching runs until interrupted — run: memnoth watch --debounce {}",
                watch.debounce
            )),
            other => other,
        },
        "init" => Parsed::Init,
        "memory" => {
            if args.is_empty() {
                // Bare `/memory` browses what the vault believes now;
                // `/memory <args>` keeps the status answer it always gave.
                Parsed::MemoryOverlay
            } else {
                Parsed::Memory
            }
        }
        "theme" | "themes" | "set-theme" => {
            if args.is_empty() {
                // Bare /theme opens the live preview picker.
                Parsed::ThemePicker
            } else {
                // Join the arguments so a multi-word picker label copied from
                // the overlay (`/theme Catppuccin Mocha`) works as well as an
                // id (`/theme catppuccin-mocha`).
                let requested = args.join(" ");
                if let Some(palette) = crate::tui::theme::Palette::parse_id(&requested) {
                    // A concrete palette id applies directly, so `/theme kanagawa`
                    // is a command rather than a picker that ignores the argument.
                    Parsed::ThemePalette(palette)
                } else {
                    Parsed::Unknown(format!(
                        "unknown theme: {requested} — run /theme to pick from {}",
                        crate::tui::theme::Palette::all()
                            .iter()
                            .map(|palette| palette.id())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                }
            }
        }
        "screen-reader" | "set-screen-reader" => {
            if args.is_empty() {
                Parsed::Usage("usage: /screen-reader <off|plain>".to_string())
            } else {
                match args[0].as_str() {
                    "off" => Parsed::Run(Verb::SetScreenReader(
                        crate::tui::app::ScreenReaderMode::Off,
                    )),
                    "plain" => Parsed::Run(Verb::SetScreenReader(
                        crate::tui::app::ScreenReaderMode::Plain,
                    )),
                    other => Parsed::Unknown(format!(
                        "unknown screen reader mode: {other} — use off or plain"
                    )),
                }
            }
        }
        "mode" => {
            if args.is_empty() {
                Parsed::Mode(None)
            } else {
                match crate::mode::Mode::parse(&args[0]) {
                    Ok(mode) => Parsed::Mode(Some(mode)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "autonomy" | "approvals" => {
            if args.is_empty() {
                Parsed::Autonomy(None)
            } else {
                match crate::mode::Autonomy::parse(&args[0]) {
                    Ok(level) => Parsed::Autonomy(Some(level)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "thinking" | "reasoning" => {
            if args.is_empty() {
                // Bare `/thinking` cycles; the confirmation row names the mode
                // it landed on, so the cycle never needs a second command to
                // explain itself.
                Parsed::Thinking(None)
            } else {
                match ThinkingView::parse(&args[0]) {
                    Ok(view) => Parsed::Thinking(Some(view)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "detail" | "focus" => {
            if head == "focus" && args.is_empty() {
                Parsed::Detail(Some(DetailMode::Focus))
            } else if args.is_empty() {
                Parsed::Detail(None)
            } else {
                match DetailMode::parse(&args[0]) {
                    Ok(mode) => Parsed::Detail(Some(mode)),
                    Err(message) => Parsed::Unknown(message),
                }
            }
        }
        "dossier" => {
            if args.is_empty() {
                Parsed::Dossier(None)
            } else {
                match args[0].to_ascii_lowercase().as_str() {
                    "on" | "true" | "yes" | "1" | "show" => Parsed::Dossier(Some(true)),
                    "off" | "false" | "no" | "0" | "hide" => Parsed::Dossier(Some(false)),
                    _ => Parsed::Usage("usage: /dossier [on|off]".to_string()),
                }
            }
        }
        "skill" | "skills" => parse_skill(&args),
        "sandbox" => {
            if args.is_empty() {
                Parsed::Usage("usage: /sandbox <test <cmd>|setup>".to_string())
            } else {
                match args[0].as_str() {
                    "test" => {
                        if args.len() < 2 {
                            Parsed::Usage("usage: /sandbox test <cmd>".to_string())
                        } else {
                            Parsed::Run(Verb::Sandbox(crate::cli::SandboxArgs {
                                command: crate::cli::SandboxCommand::Test {
                                    command: args[1..].join(" "),
                                },
                            }))
                        }
                    }
                    "setup" => Parsed::Run(Verb::Sandbox(crate::cli::SandboxArgs {
                        command: crate::cli::SandboxCommand::Setup,
                    })),
                    other => Parsed::Unknown(format!(
                        "unknown sandbox subcommand: {other} — use test <cmd> or setup"
                    )),
                }
            }
        }
        "budget" => Parsed::Run(Verb::Budget(crate::cli::BudgetArgs {})),
        "trust" => match args.first().map(String::as_str) {
            Some("list") => Parsed::Run(Verb::Trust(crate::cli::TrustArgs {
                action: crate::cli::TrustCommand::List,
            })),
            Some("forget") => match split_flags(&args[1..]).1.first() {
                Some(path) => Parsed::Run(Verb::Trust(crate::cli::TrustArgs {
                    action: crate::cli::TrustCommand::Forget(crate::cli::TrustForgetArgs {
                        path: path.clone(),
                    }),
                })),
                None => Parsed::Usage("usage: /trust forget <path>".to_string()),
            },
            _ => Parsed::Usage("usage: /trust <list|forget <path>>".to_string()),
        },
        "extension" => match args.first().map(String::as_str) {
            Some("list") => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                action: crate::cli::ExtensionCommand::List(crate::cli::ExtensionListArgs {
                    json: split_flags(&args).0.contains_key("json"),
                }),
            })),
            Some("doctor") => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                action: crate::cli::ExtensionCommand::Doctor(crate::cli::ExtensionDoctorArgs {
                    json: split_flags(&args).0.contains_key("json"),
                }),
            })),
            Some("new") => match split_flags(&args[1..]).1.first() {
                Some(path) => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                    action: crate::cli::ExtensionCommand::New(crate::cli::ExtensionNewArgs {
                        path: path.clone(),
                    }),
                })),
                None => Parsed::Usage("usage: /extension new <path>".to_string()),
            },
            Some("uninstall") => match split_flags(&args[1..]).1.first() {
                Some(name) => Parsed::Run(Verb::Extension(crate::cli::ExtensionArgs {
                    action: crate::cli::ExtensionCommand::Uninstall(
                        crate::cli::ExtensionUninstallArgs { name: name.clone() },
                    ),
                })),
                None => Parsed::Usage("usage: /extension uninstall <name>".to_string()),
            },
            _ => Parsed::Usage(
                "usage: /extension <new <path>|list|uninstall <name>|doctor>".to_string(),
            ),
        },
        "ask" => parse_ask(&args),
        "auth" => parse_auth(&args),
        "config" => parse_config(&args),
        "cloud" => parse_cloud(&args),
        "billing" => parse_billing(&args),
        "privacy" => parse_privacy(&args),
        "telemetry" => parse_telemetry(&args),
        "audit" => parse_audit(&args),
        "receipt" => parse_receipt(&args),
        "bench" => parse_bench(&args),
        "agents" => parse_agents(&args),
        "completion" => parse_completion(&args),
        "version" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Version(VersionArgs {
                json: flags.contains_key("json"),
                components: flags.contains_key("components"),
            }))
        }
        "schema" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Schema(SchemaArgs {
                output: flags.get("path").map(PathBuf::from),
                check: flags.contains_key("check"),
            }))
        }
        "install" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Install(InstallArgs {
                force: flags.contains_key("force"),
            }))
        }
        "uninstall" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Uninstall(UninstallArgs {
                keep_state: flags.contains_key("keep-state"),
                yes: flags.contains_key("yes"),
                dry_run: flags.contains_key("dry-run"),
            }))
        }
        "open" => {
            let (flags, positionals) = split_flags(&args);
            match flags
                .get("page")
                .cloned()
                .or_else(|| positionals.first().cloned())
            {
                Some(page) => Parsed::Run(Verb::Open(OpenArgs {
                    page,
                    project_id: None,
                    session_id: None,
                    no_browser: false,
                    json: false,
                })),
                None => Parsed::Usage(
                    "usage: /open <page> (console, dashboard, usage, billing)".to_string(),
                ),
            }
        }
        "setup" => {
            let (flags, _) = split_flags(&args);
            Parsed::Run(Verb::Setup(SetupArgs {
                skip: flags
                    .get("skip")
                    .map(|value| value.split(',').map(str::to_string).collect())
                    .unwrap_or_default(),
                yes: flags.contains_key("yes"),
                json: flags.contains_key("json"),
                wizard: false,
                dry_run: false,
                web: false,
            }))
        }
        "demo" => Parsed::Run(Verb::Demo),
        "status" => Parsed::Run(Verb::Session(SessionArgs {
            action: SessionCommand::Status(StatusArgs {
                name: None,
                json: false,
            }),
        })),
        // A registered head with no inline arm above: build the verb
        // through the clap tree `mn` itself parses, so tranche verbs run
        // in the session through the ordinary `Parsed::Run` door (and its
        // consent intercepts in `tui::submit`). Only a line clap cannot
        // build — bare where an argument is required, or mistyped flags —
        // resolves to `TerminalVerb`, the honest pointer to a terminal.
        // `/session` stays unknown: it is excluded from the head set
        // because `/sessions` is the one surface for conversations.
        other if is_registered_verb_head(other) => {
            let remainder = line[1 + other.len()..].trim();
            match cli_fallback_verb(other, &args, remainder) {
                Some(verb) => Parsed::Run(verb),
                None => Parsed::TerminalVerb(other.to_string()),
            }
        }
        other => Parsed::Unknown(if suggest {
            unknown_command(other)
        } else {
            format!("unknown command /{other}")
        }),
    }
}
/// Bare `/sync` sends this machine's sessions, like `mn cloud sync`. With a word
/// it is the encrypted vault sync, like `mn sync <word>`.
fn parse_sync(args: &[String]) -> Parsed {
    let usage = || {
        Parsed::Usage(
            "usage: /sync [--dry-run] | /sync <status|doctor|pause|conflicts|resolve>".to_string(),
        )
    };
    match args.first().map(String::as_str) {
        // Both can replace the vault file, and a belief saved by this session
        // at that moment would be lost. Typed options are not repeated here:
        // one of them is the recovery phrase.
        Some(word @ ("now" | "restore")) => Parsed::Info(format!(
            "`memnoth sync {word}` can replace the vault this session is using — quit first, then run: memnoth sync {word}"
        )),
        Some(word) if !word.starts_with("--") => {
            cli_fallback_verb("sync", args, "").map_or_else(usage, Parsed::Run)
        }
        Some(_) if args.iter().any(|arg| arg == "--watch") => Parsed::Info(
            "`memnoth cloud sync --watch` runs until interrupted — run it in another terminal"
                .to_string(),
        ),
        Some(_) if args.iter().any(|arg| arg != "--dry-run") => usage(),
        flags => Parsed::Run(Verb::Cloud(CloudArgs {
            action: CloudCommand::Sync(SyncArgs {
                dry_run: flags.is_some(),
                watch: false,
                json: false,
            }),
        })),
    }
}
/// `/ask <prompt>` — one shot, printed in the transcript.
fn parse_ask(args: &[String]) -> Parsed {
    let (flags, positionals) = split_flags(args);
    let prompt = flags.get("prompt").cloned();
    if prompt.is_none() && positionals.iter().all(|word| word.trim().is_empty()) {
        return Parsed::Usage("usage: /ask <prompt>".to_string());
    }
    Parsed::Run(Verb::Ask(AskArgs {
        words: positionals,
        prompt,
        output_format: flags
            .get("output-format")
            .cloned()
            .unwrap_or_else(|| "text".to_string()),
        no_store: flags.contains_key("no-store"),
    }))
}
/// `/auth` and its subcommands.
fn parse_auth(args: &[String]) -> Parsed {
    let Some(action) = args.first() else {
        return Parsed::Usage("usage: /auth <login|logout|status|whoami>".to_string());
    };
    match action.as_str() {
        "login" => {
            let (flags, _) = split_flags(&args[1..]);
            Parsed::Run(Verb::Auth(AuthArgs {
                action: AuthCommand::Login(AuthLoginArgs {
                    no_browser: flags.contains_key("no-browser"),
                    with_token: flags.get("with-token").cloned(),
                    client_name: flags.get("client-name").cloned(),
                    tier: flags.get("tier").cloned(),
                }),
            }))
        }
        "logout" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Logout(AuthLogoutArgs {}),
        })),
        "status" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Status(AuthStatusArgs {}),
        })),
        "whoami" => Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Whoami(WhoamiArgs {}),
        })),
        other => Parsed::Unknown(format!(
            "unknown auth command {other:?} — use login, logout, status or whoami"
        )),
    }
}
