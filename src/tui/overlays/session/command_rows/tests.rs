use super::*;

#[test]
fn every_projected_row_can_run() {
    let mut unknown = Vec::new();
    for row in rows() {
        if offer_skip_reason(&row.command).is_some() {
            unknown.push(row.command);
        }
    }
    assert!(
        unknown.is_empty(),
        "these palette rows cannot be parsed: {unknown:?}"
    );
}

#[test]
fn every_registry_row_marked_for_the_palette_is_accounted_for() {
    // A curated palette row is either offered or recorded as skipped
    // with its reason — never silently missing. Terminal-bound curated
    // rows (the `mcp serve` form is one) are skipped on purpose: the
    // registry still marks them for the palette, and the projection
    // accounts for them in `skipped_rows` instead of offering a row
    // that can only point at a terminal.
    let projection = memnoth_command::build_p0_registry()
        .build()
        .build_command_rows();
    let projected = rows();
    let skipped = skipped_rows();
    for row in projection["commands"].as_array().into_iter().flatten() {
        let Some(line) = row["palette"].as_str() else {
            continue;
        };
        let command = format!("/{}", line.trim().trim_start_matches('/'));
        let key = command_key(&command);
        assert!(
            projected.iter().any(|row| command_key(&row.command) == key)
                || skipped.iter().any(|row| row.command == command),
            "{command} is registered for the palette but is neither offered nor accounted for as skipped"
        );
    }
}

#[test]
fn terminal_bound_heads_are_skipped_not_offered() {
    // The long-running and terminal-only heads answer a typed line
    // with a pointer at a terminal, so the dropdown does not offer
    // them. Each is recorded with the terminal-only reason.
    let projected = rows();
    let skipped = skipped_rows();
    for command in ["/serve", "/watch", "/acp", "/mcp serve"] {
        assert!(
            !projected.iter().any(|row| row.command == command),
            "{command} is offered but can only point at a terminal"
        );
        let skip = skipped
            .iter()
            .find(|row| row.command == command)
            .unwrap_or_else(|| panic!("{command} is neither offered nor skipped"));
        assert_eq!(
            skip.reason, REASON_TERMINAL_ONLY,
            "{command} is skipped for another reason: {}",
            skip.reason
        );
    }
    // No offered row is the bare `/session` alias `/sessions` supersedes.
    assert!(
        !projected
            .iter()
            .any(|row| row.command.eq_ignore_ascii_case("/session")),
        "the bare /session alias is offered beside /sessions"
    );
}

#[test]
fn skipped_rows_account_for_every_candidate() {
    // Offered plus skipped is the whole walk: every registry row with
    // a description and a command line, plus every session-only action.
    let projection = memnoth_command::build_p0_registry()
        .build()
        .build_command_rows();
    let mut registry_candidates = 0usize;
    for row in projection["commands"].as_array().into_iter().flatten() {
        if row["description"].as_str().is_none() {
            continue;
        }
        let cli = row["cli_command"].as_str().unwrap_or("");
        let line = row["palette"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| usage_line(cli, &row["params"]));
        if !line.trim().trim_start_matches('/').is_empty() {
            registry_candidates += 1;
        }
    }
    let total = registry_candidates + session_actions().len();
    assert_eq!(
        rows().len() + skipped_rows().len(),
        total,
        "offered + skipped must equal every candidate considered"
    );
    // The five evidence checkers and the superseded bare alias keep
    // their existing skips, with reasons.
    let skipped = skipped_rows();
    for id in P0_EVIDENCE_CHECKERS {
        assert!(
            skipped
                .iter()
                .any(|row| row.reason == REASON_EVIDENCE_CHECKER
                    && row
                        .command
                        .trim_start_matches('/')
                        .split_whitespace()
                        .next()
                        .is_some_and(|head| head == *id)),
            "evidence checker {id} has no recorded skip"
        );
    }
    // No `/session ...` form is offered: the bare alias is superseded
    // by `/sessions` (its guard above keeps an exact `/session` row
    // out if one appears), and the subcommand rows the registry
    // projects today parse as unknown — the head is excluded from
    // the session parser on purpose — so they are recorded skipped.
    assert!(
        !rows().iter().any(|row| row
            .command
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .is_some_and(|h| h.eq_ignore_ascii_case("session"))),
        "a /session form is offered beside /sessions"
    );
    assert!(
        skipped
            .iter()
            .filter(|row| row.command.to_lowercase().starts_with("/session "))
            .all(|row| row.reason == REASON_PARSER_UNKNOWN),
        "a /session subcommand row was skipped for an unexpected reason"
    );
    assert!(
        skipped
            .iter()
            .filter(|row| row.command.eq_ignore_ascii_case("/session"))
            .all(|row| row.reason == REASON_SESSION_SUPERSEDED),
        "an exact /session row lost the superseded reason"
    );
}

/// The raw-JSON hidden kernels were removed from the registry entirely.
#[test]
fn no_hidden_raw_json_kernels_remain() {
    let registry = memnoth_command::build_p0_registry().build();
    let left: Vec<String> = registry
        .all()
        .filter(|spec| spec.slash.hidden)
        .filter(|spec| {
            spec.slash
                .params
                .iter()
                .any(|param| matches!(param.param_type, memnoth_command::ParamType::Json))
        })
        .map(|spec| spec.id.clone())
        .collect();
    assert!(
        left.is_empty(),
        "hidden raw-JSON kernels still in the registry: {left:?}"
    );
}

#[test]
fn the_default_shortlist_heads_stay_offered() {
    // The fixed empty-prompt shortlist (see `tui::slash`): no head on
    // it may be newly skipped by the terminal gate. If one ever is,
    // it needs a screen or a run fix, not removal from the list.
    let projected = rows();
    for head in [
        "help",
        "evidence",
        "inbox",
        "mission",
        "audit",
        "memory",
        "models",
        "context",
        "sessions",
        "new",
        "checkpoint",
        "theme",
        "keys",
        "doctor",
        "vault",
    ] {
        // A head is offered when a row's first word is the head: the
        // row may carry a placeholder tail (`/evidence <subject>`),
        // which the dropdown strips to the head on a pick.
        assert!(
            projected.iter().any(|row| row
                .command
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .is_some_and(|h| h.eq_ignore_ascii_case(head))),
            "shortlist head /{head} is no longer offered"
        );
        assert!(
            !skipped_rows().iter().any(|row| {
                row.command.eq_ignore_ascii_case(&format!("/{head}"))
                    && matches!(row.reason, REASON_TERMINAL_ONLY | REASON_NEEDS_ARGUMENTS)
            }),
            "shortlist head /{head} was skipped as terminal-bound"
        );
    }
}

/// A pick strips the usage placeholder (`/team-rules <rules>` becomes
/// `/team-rules`) before it reaches the prompt. That inserted line must be
/// answerable by the session: a placeholder line that only parsed because
/// clap accepted the literal `<rules>` is a dead dropdown entry.
#[test]
fn every_offered_row_inserts_a_runnable_line() {
    use crate::tui::app::Parsed;
    let dead: Vec<(String, String)> = rows()
        .iter()
        .filter_map(|row| {
            let picked = insertable(&row.command);
            matches!(
                crate::tui::app::parse_line_quietly(&picked),
                Parsed::TerminalVerb(_) | Parsed::Info(_) | Parsed::Unknown(_)
            )
            .then(|| (row.command.clone(), picked))
        })
        .collect();
    assert!(
        dead.is_empty(),
        "these rows would be offered but their picked line cannot run: {dead:?}"
    );
}

/// Commands whose pick opens an existing screen stay offered even when
/// their registry line carries a placeholder argument.
#[test]
fn screen_backed_rows_stay_offered() {
    let projected = rows();
    for command in [
        "/set-theme default",
        "/set-screen-reader off",
        "/context-verify <session>",
        "/exit-ramp <path>",
    ] {
        assert!(
            projected
                .iter()
                .any(|row| row.command.eq_ignore_ascii_case(command)),
            "{command} opens or applies through a session surface, so it must stay offered"
        );
    }
}

/// W2-10: every registry row resolves from its own command line with no
/// arguments. `Unknown` means a surface can name a command the parser
/// cannot; `Usage` is a typed answer and passes.
#[test]
fn every_projected_row_runs() {
    // The promise is about the list a person sees, not every verb the CLI
    // has: the session parser is still catching up with the registry, so
    // unparsable rows are dropped before they reach a surface. A row that
    // survives must resolve — and must not resolve only to a terminal
    // pointer: no offered row may parse to `TerminalVerb`, nor to the
    // `Info` answers that name long-running terminal verbs.
    use crate::tui::app::Parsed;
    let projected = rows();
    assert!(!projected.is_empty(), "the session offers no commands");
    let dead: Vec<&str> = projected
        .iter()
        .filter(|row| offer_skip_reason(&row.command).is_some())
        .map(|row| row.command.as_str())
        .collect();
    assert!(dead.is_empty(), "these rows cannot run: {dead:?}");
    let terminal: Vec<&str> = projected
        .iter()
        .filter(|row| {
            matches!(
                crate::tui::app::parse_line_quietly(&row.command),
                Parsed::TerminalVerb(_) | Parsed::Info(_)
            )
        })
        .map(|row| row.command.as_str())
        .collect();
    assert!(
        terminal.is_empty(),
        "these offered rows can only point at a terminal: {terminal:?}"
    );
}

#[test]
fn the_projection_has_no_duplicate_verb() {
    let projected = rows();
    let mut keys: Vec<String> = projected
        .iter()
        .map(|row| command_key(&row.command))
        .collect();
    let before = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(before, keys.len(), "a verb appears twice in the projection");
}

/// A palette row must not land on a handler that answers "not wired": scan
/// the command handlers for `not_wired(` and require every offered row with
/// that name to be intercepted by the session loop before dispatch.
#[test]
fn palette_never_offers_a_not_wired_handler() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let commands_dir = root.join("src/tui/commands");
    let turn_2 = std::fs::read_to_string(root.join("src/tui/turn_2.rs")).unwrap();
    let mut checked = 0usize;
    for entry in std::fs::read_dir(&commands_dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let module = path.file_stem().and_then(|stem| stem.to_str()).unwrap();
        if module == "mod" {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        if !text.contains("not_wired(") {
            continue;
        }
        checked += 1;
        let pascal: String = module
            .split('_')
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect();
        for row in rows() {
            let head = row
                .command
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            if head.eq_ignore_ascii_case(module) {
                assert!(
                    turn_2.contains(&format!("Parsed::Run(Verb::{pascal}(")),
                    "palette row {} routes to a not_wired handler and is not intercepted",
                    row.command
                );
            }
        }
    }
    assert!(
        checked > 0,
        "the scan found no not_wired handlers; update the guard if they moved"
    );
}

#[test]
fn building_the_projection_does_not_re_enter_it() {
    // The shortest path a fresh app takes: the slash menu asks for every
    // command, and each row is checked against the parser. Before the
    // builder used the suggestion-free parser this deadlocked on the
    // projection's own cache, freezing every `App::new` in a test.
    let built = rows();
    let menu = crate::tui::slash::SlashMenu::new();
    assert!(!built.is_empty(), "the session must offer commands");
    assert!(!menu.is_open(), "a fresh dropdown is closed");
}

/// Rows that do not run what they name yet, found by the audit in #347. Do not
/// add a row to get a test to pass. Remove one when it is fixed.
const KNOWN_MISMATCHES: &[&str] = &[
    // Run a session sync whatever the second word is.
    "/sync status",
    "/sync now",
    "/sync pause",
    "/sync restore",
    // Follows two hops here and one in the terminal.
    "/kg impact",
    // Only answer with a usage line for other commands.
    "/mcp manifest",
    "/mcp remove",
    "/mcp sync",
    "/mcp apply",
    "/mcp connect",
    "/mcp disconnect",
    "/mcp watch",
    "/mcp logs",
    "/mcp profile show",
    "/mcp exposes",
    "/mcp restart",
    "/worktree finish",
];

/// A row must run the command it names, with the same defaults as `mn` in a
/// terminal. Every row is read by both parsers and the results are compared, so
/// a new command is covered without being listed here.
#[test]
fn every_row_runs_the_same_command_as_the_terminal() {
    use crate::tui::app::{Parsed, parse_line_quietly};
    use clap::Parser as _;

    let compare = || {
        let mut compared = 0;
        let mut different = Vec::new();
        for row in rows() {
            let picked = insertable(&row.command);
            if KNOWN_MISMATCHES.contains(&picked.as_str()) {
                continue;
            }
            // Fill each `<name>`; some of them only take a number.
            let blanks = row.command.matches('<').count();
            let Some((line, terminal)) = ["sample", "1"].iter().find_map(|value| {
                let line = format!("{picked}{}", format!(" {value}").repeat(blanks));
                let words = line.trim_start_matches('/').split_whitespace();
                let cli = crate::cli::Cli::try_parse_from(std::iter::once("mn").chain(words));
                Some((line.clone(), cli.ok()?.verb?))
            }) else {
                continue; // a command that exists only in the session
            };
            if let Parsed::Run(session) = parse_line_quietly(&line) {
                compared += 1;
                let (session, terminal) = (format!("{session:?}"), format!("{terminal:?}"));
                if session != terminal {
                    different.push(format!(
                        "{line}\n  here:     {session}\n  terminal: {terminal}"
                    ));
                }
            }
        }
        (compared, different)
    };
    // The command line's parser needs more stack than a test thread has.
    let (compared, different) = std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(compare)
        .unwrap()
        .join()
        .unwrap();
    assert!(compared > 100, "only {compared} rows were compared");
    assert!(different.is_empty(), "{}", different.join("\n"));
}

/// A usage line is a fair answer only when it explains the row that was picked.
#[test]
fn a_usage_answer_is_about_the_row_that_was_picked() {
    use crate::tui::app::{Parsed, parse_line_quietly};

    let unhelpful: Vec<String> = rows()
        .iter()
        .map(|row| insertable(&row.command))
        .filter(|picked| !KNOWN_MISMATCHES.contains(&picked.as_str()))
        .filter(|picked| match parse_line_quietly(picked) {
            Parsed::Usage(usage) => {
                usage.starts_with("unknown")
                    || picked
                        .split_whitespace()
                        .skip(1)
                        .any(|word| !usage.contains(word))
            }
            _ => false,
        })
        .collect();
    assert!(
        unhelpful.is_empty(),
        "these rows only print help for other commands: {unhelpful:?}"
    );
}

#[test]
fn no_two_rows_describe_the_same_thing() {
    let mut seen = std::collections::HashMap::new();
    for row in rows() {
        if let Some(other) = seen.insert(row.description.clone(), row.command.clone()) {
            panic!("{other} and {} both say: {}", row.command, row.description);
        }
    }
}
