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

/// `Usage` is an honest offer only when the parser knows the subcommand and
/// wants an argument. If a made-up word gets the same answer, it does not.
#[test]
fn an_offered_subcommand_is_one_the_parser_knows() {
    use crate::tui::app::{Parsed, parse_line_quietly};
    let unknown: Vec<String> = rows()
        .into_iter()
        .map(|row| row.command)
        .filter(|command| {
            let picked = insertable(command);
            let mut words = picked.split_whitespace();
            let (Some(head), Some(subcommand)) = (words.next(), words.next()) else {
                return false;
            };
            let Parsed::Usage(answer) = parse_line_quietly(&picked) else {
                return false;
            };
            matches!(
                parse_line_quietly(&format!("{head} madeup")),
                Parsed::Usage(other) if other == answer.replace(&format!("{subcommand:?}"), "\"madeup\"")
            )
        })
        .collect();
    assert!(
        unknown.is_empty(),
        "the parser does not know these offered subcommands: {unknown:?}"
    );
}

/// `mn` commands without a session form are skipped with a reason, and typing
/// one names the terminal command, arguments included.
#[test]
fn subcommands_without_a_session_form_point_at_a_terminal() {
    use crate::tui::app::{Parsed, parse_line_quietly};
    let projected = rows();
    let skipped = skipped_rows();
    for (head, line) in [
        ("/mcp logs", "/mcp logs --tail 5"),
        ("/mcp profile", "/mcp profile show"),
        ("/worktree finish", "/worktree finish run-1"),
    ] {
        assert!(
            !projected.iter().any(|row| row.command.starts_with(head)),
            "{head} is offered but cannot run"
        );
        assert!(
            skipped
                .iter()
                .any(|row| row.command.starts_with(head) && row.reason == REASON_TERMINAL_ONLY),
            "{head} is not accounted for"
        );
        let terminal = format!("memnoth {}", &line[1..]);
        assert!(
            matches!(parse_line_quietly(line), Parsed::Info(message) if message.contains(&terminal)),
            "{line} must name `{terminal}`"
        );
    }
    // A misspelled subcommand is still a usage answer.
    assert!(matches!(parse_line_quietly("/mcp lgos"), Parsed::Usage(_)));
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
