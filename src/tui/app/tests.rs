use super::*;

#[test]
fn display_path_never_shows_the_verbatim_prefix() {
    assert_eq!(
        display_path(std::path::Path::new(r"\\?\E:\memnoth-prod\CLI\temp")),
        r"E:\memnoth-prod\CLI\temp"
    );
    assert_eq!(
        display_path(std::path::Path::new(r"\\?\UNC\server\share\repo")),
        r"\\server\share\repo"
    );
    assert_eq!(
        display_path(std::path::Path::new(r"E:\plain\path")),
        r"E:\plain\path"
    );
}

#[test]
fn followups_are_derived_from_real_tool_and_write_facts() {
    let facts = TurnFacts {
        tools: vec![("cargo test".into(), true), ("read file".into(), false)],
        writes: vec!["/ws/src/main.rs".into()],
    };
    let items = derive_followups(&facts);
    assert!(!items.is_empty());
    assert!(items.len() <= 4);
    assert!(
        items
            .iter()
            .any(|item| item.label.contains("rerun cargo test")),
        "a failed test is re-offered: {items:?}"
    );
    assert!(
        items.iter().any(|item| item.label.contains("main.rs")),
        "the written path is named: {items:?}"
    );
    for item in &items {
        assert!(item.label.chars().count() <= 160);
        assert!(item.prompt.len() <= 160);
    }
}

#[test]
fn no_followups_without_a_substantive_successful_turn() {
    // An empty answer, an error and a turn with no facts all show nothing.
    assert!(derive_followups(&TurnFacts::default()).is_empty());
    let mut app = App::new("s", false);
    app.push(EntryRole::Error, "the turn failed");
    app.set_follow_ups(None, derive_followups(&TurnFacts::default()));
    assert!(app.follow_ups.is_empty());
    app.set_follow_ups(Some(0), Vec::new());
    assert!(app.follow_ups.is_empty());
}

#[test]
fn a_passing_test_is_never_reoffered() {
    let facts = TurnFacts {
        tools: vec![("cargo test".into(), false)],
        writes: Vec::new(),
    };
    let labels: Vec<String> = derive_followups(&facts)
        .into_iter()
        .map(|item| item.label)
        .collect();
    assert!(
        !labels.iter().any(|label| label.contains("rerun")),
        "re-running a suite that just passed is invented work: {labels:?}"
    );
}

#[test]
fn a_team_row_and_a_step_share_one_cursor() {
    let step = |command: &str| Step {
        command: command.into(),
        description: String::new(),
        runnable: true,
    };
    let update = |command: &str, actor: &str| TeamUpdate {
        age: "2m ago".into(),
        actor: actor.into(),
        text: "on the board".into(),
        unread: false,
        command: Some(command.into()),
        at: 0,
    };
    let mut app = App::new("s", false);
    app.home = Some(Home {
        steps: vec![step("/kg index"), step("/search")],
        team: vec![
            update("/teams inbox", "sam"),
            update("/teams tasks", "board"),
        ],
        ..Home::default()
    });

    // The brief opens on the next workspace step, not on the board.
    app.home_reset_cursor();
    assert_eq!(app.home_command().as_deref(), Some("/kg index"));

    // Numbers keep addressing `suggested`: the rows have chips, the team
    // rows do not.
    app.home_jump(1);
    assert_eq!(app.home_command().as_deref(), Some("/kg index"));
    app.home_jump(2);
    assert_eq!(app.home_command().as_deref(), Some("/search"));

    // The arrows walk into the team rows, and Enter there opens the
    // matching view: /search, /kg index, the board, the inbox.
    app.home_move(-1);
    assert_eq!(app.home_command().as_deref(), Some("/kg index"));
    app.home_move(-1);
    assert_eq!(app.home_command().as_deref(), Some("/teams tasks"));
    app.home_move(-1);
    assert_eq!(app.home_command().as_deref(), Some("/teams inbox"));
    app.home_move(1);
    assert_eq!(app.home_command().as_deref(), Some("/teams tasks"));
}

#[test]
fn followups_are_sanitized_and_deduplicated() {
    let facts = TurnFacts {
        tools: Vec::new(),
        writes: vec!["/ws/a\u{1b}[31m.rs".into(), "/ws/a.rs".into()],
    };
    let items = derive_followups(&facts);
    for item in &items {
        assert!(
            !item.label.chars().any(char::is_control),
            "{:?}",
            item.label
        );
        assert!(
            !item.prompt.chars().any(char::is_control),
            "{:?}",
            item.prompt
        );
    }
    let mut labels: Vec<String> = items.iter().map(|item| item.label.clone()).collect();
    labels.sort();
    labels.dedup();
    assert_eq!(labels.len(), items.len(), "duplicate labels: {items:?}");
}

#[test]
fn filling_a_followup_is_an_editable_draft_that_dismisses_the_buttons() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "fix it");
    app.push(EntryRole::Answer, "a substantive answer with real content");
    let items = derive_followups(&TurnFacts {
        tools: vec![("cargo test".into(), true)],
        writes: vec!["/ws/src/main.rs".into()],
    });
    let prompt = items[0].prompt.clone();
    app.set_follow_ups(Some(1), items);
    assert!(app.follow_ups_visible());
    app.fill_follow_up(prompt.clone());
    assert_eq!(app.input, prompt, "the exact prompt reaches the composer");
    assert!(app.follow_ups.is_empty(), "buttons vanish once used");
    assert!(
        !app.pending_submit,
        "filling never submits on the person's behalf"
    );
}

#[test]
fn a_clarification_question_turns_its_lettered_options_into_choices() {
    let answer = "What is the primary purpose of this hostel management system?\n\n\
                      A) Room bookings\n\
                      B) Resident records\n\
                      C) Billing\n\
                      E) Other";
    // A gap ends the menu: the contiguous prefix is still usable, and the
    // stray letter is not invented into a choice.
    let prefix: Vec<String> = clarification_choices(answer)
        .into_iter()
        .map(|item| item.label)
        .collect();
    assert_eq!(
        prefix,
        ["A) Room bookings", "B) Resident records", "C) Billing"]
    );

    // A closing sentence after the menu must not cost the person the menu.
    let answer = "What is the primary purpose of this hostel management system?\n\n\
                      A) Room bookings\n\
                      B) Resident records\n\
                      C) Other\n\n\
                      Pick the closest one.";
    let items = clarification_choices(answer);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(
        labels,
        ["A) Room bookings", "B) Resident records", "C) Other"]
    );
    assert!(items[0].submit, "a plain option is the whole answer");
    assert!(
        !items[2].submit,
        "Other must open a draft, not send the word"
    );
    assert_eq!(items[2].prompt, "Other: ");
}

#[test]
fn ordinary_prose_never_becomes_a_menu() {
    for answer in [
        "How should attendance be tracked? Is it entry/exit monitoring or something else?",
        "The build fails because A) the lockfile is stale.",
        "A) only one option",
        "0) first\n1) second",
    ] {
        assert!(
            clarification_choices(answer).is_empty(),
            "offered choices for prose: {answer:?}"
        );
    }
    // Markdown list markers and bold letters still parse: models write all
    // three shapes for the same menu.
    let bold = "Which database?\n- **A)** SQLite\n- **B)** Postgres";
    let items = clarification_choices(bold);
    assert_eq!(items.len(), 2);
    assert_eq!(items[1].prompt, "B) Postgres");
}

#[test]
fn a_numbered_menu_is_offered_like_a_lettered_one() {
    // The model picks the list style; the person should not have to. This
    // is the shape the hostel question actually came back in.
    let answer = "How should I build the hostel management system?\n\n\
                      1) Mern\n\
                      2) python\n\
                      3) html\n\
                      4) describe on your own";
    let items = clarification_choices(answer);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(
        labels,
        ["1) Mern", "2) python", "3) html", "4) describe on your own"]
    );
    assert_eq!(items[0].prompt, "1) Mern");
    assert!(items[0].submit, "a plain option is the whole answer");
    assert!(
        !items[3].submit,
        "a write-your-own option must open a draft"
    );
    assert_eq!(items[3].prompt, "Other: ");
}

#[test]
fn a_question_that_prints_its_options_in_parentheses_still_offers_them() {
    let answer = "What is the primary goal of the hostel management system \
                      (e.g., streamline room bookings, automate billing, manage \
                      resident records, or all of the above)?";
    let items = clarification_choices(answer);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "1) streamline room bookings",
            "2) automate billing",
            "3) manage resident records",
            "4) all of the above",
        ]
    );
    assert!(items.iter().all(|item| item.submit));

    // One example is prose, not a menu.
    assert!(clarification_choices("How fast should the redraw be (e.g., under 100ms)?").is_empty());
    // A menu on its own lines always beats an aside.
    let both = "Which stack (e.g., Rust, Go)?\nA) Rust\nB) Go";
    assert_eq!(clarification_choices(both)[0].label, "A) Rust");
}

#[test]
fn a_question_that_lists_its_options_in_the_sentence_still_offers_them() {
    // The shape the hostel question actually came back in: the options are
    // inside the question, wrapped over several lines, and end with "or".
    let answer = "What's the primary purpose of this hostel management system?\n\
                      Is it for managing room assignments, resident records,\n\
                      billing, maintenance, or all of the above?";
    let items = clarification_choices(answer);
    let labels: Vec<&str> = items.iter().map(|item| item.label.as_str()).collect();
    assert_eq!(
        labels,
        [
            "1) room assignments",
            "2) resident records",
            "3) billing",
            "4) maintenance",
            "5) all of the above",
        ]
    );
    assert!(items.iter().all(|item| item.submit));
    assert_eq!(items[0].prompt, "1) room assignments");

    // A custom answer stays a draft, exactly as on its own line.
    let custom = clarification_choices(
        "How should attendance be tracked? \
             Is it for room entry/exit, daily class attendance, or something else?",
    );
    assert_eq!(custom.len(), 3);
    assert_eq!(custom[2].prompt, "Other: ");
    assert!(!custom[2].submit);

    // A reason list is not a menu.
    assert!(
        clarification_choices(
            "Why does the build fail because of the lockfile, the cache, and the network?"
        )
        .is_empty()
    );
}

#[test]
fn choosing_a_clarification_option_sends_it_without_typing() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "ask me until you understand");
    app.push(
        EntryRole::Answer,
        "What is the main purpose?\n\nA) Room bookings\nB) Billing",
    );
    app.set_follow_ups(
        Some(1),
        clarification_choices("A) Room bookings\nB) Billing"),
    );
    assert!(app.follow_ups_visible());
    assert!(app.activate_follow_up(0));
    assert_eq!(app.input, "A) Room bookings");
    assert!(
        app.pending_submit,
        "picking a choice is the answer, so it is sent"
    );
    assert!(app.follow_ups.is_empty(), "the menu is not offered twice");
}

#[test]
fn typing_dismisses_followups_but_never_steals_the_character() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "a substantive answer with real content");
    app.set_follow_ups(
        Some(0),
        derive_followups(&TurnFacts {
            writes: vec!["/ws/src/main.rs".into()],
            ..TurnFacts::default()
        }),
    );
    assert!(!app.follow_ups.is_empty());
    app.insert_char('h');
    assert_eq!(app.input, "h");
    assert!(app.follow_ups.is_empty());
}

#[test]
fn a_paste_is_an_edit_and_never_a_submit() {
    let mut app = App::new("s", false);
    app.insert_paste("a copied line\r\n");
    assert_eq!(app.input, "a copied line", "the copied line, not its Enter");
    assert!(!app.pending_submit, "pasting never sends the message");

    app.input.clear();
    app.cursor = 0;
    app.insert_paste("first\nsecond\n");
    assert_eq!(app.input, "first\nsecond", "inner newlines stay");
    assert!(!app.pending_submit);
}

/// The palette is a promise: anything it lists as runnable must resolve.
/// Rows that still need an argument are skipped because the promise there
/// is the form, not the verb.
#[test]
fn every_palette_command_without_arguments_resolves() {
    for item in crate::tui::overlays::command_rows::palette_items() {
        if !item.command.starts_with('/')
            || crate::tui::overlays::command_rows::needs_arguments(&item)
        {
            continue;
        }
        assert!(
            !matches!(parse_line(&item.command), Parsed::Unknown(_)),
            "the palette lists {:?} but the session cannot run it",
            item.command
        );
    }
}

#[test]
fn a_typo_names_the_command_it_almost_typed() {
    // `/session` was removed in favour of the picker; a near miss now names
    // the one surface that exists.
    assert!(matches!(parse_line("/sesion"), Parsed::Unknown(ref message)
            if message.contains("did you mean /sessions")));
    assert!(matches!(parse_line("/session"), Parsed::Unknown(_)));
    assert!(matches!(parse_line("/palette"), Parsed::PaletteOverlay));
}

#[test]
fn the_command_browser_is_reachable_by_name() {
    // `/commands` is a slash command like any other: it opens the overlay and
    // is never reported as unknown.
    assert!(matches!(parse_line("/commands"), Parsed::CommandsOverlay));
    assert!(matches!(
        parse_line("  /commands  "),
        Parsed::CommandsOverlay
    ));
}

#[test]
fn review_hub_lines_open_the_tab_they_name() {
    use crate::tui::overlays::ReviewTab;
    let hub = |line: &str| match parse_line(line) {
        Parsed::ReviewOverlay(tab, input) => (tab, input),
        other => panic!("{line} did not open the review hub: {other:?}"),
    };
    assert_eq!(hub("/inbox"), (ReviewTab::Memories, None));
    assert_eq!(hub("/inbox dreams"), (ReviewTab::Dreams, None));
    assert_eq!(hub("/inbox drafts"), (ReviewTab::Dreams, None));
    assert_eq!(hub("/inbox consents"), (ReviewTab::Consents, None));
    assert_eq!(hub("/dreaming"), (ReviewTab::Dreams, None));
    assert_eq!(
        hub("/inbox consents {\"subject\":\"agent\"}").1.as_deref(),
        Some("{\"subject\":\"agent\"}")
    );
    assert_eq!(
        hub("/dreaming {\"drafts\":[]}").1.as_deref(),
        Some("{\"drafts\":[]}")
    );
}

#[test]
fn a_bare_vault_command_opens_the_surface_and_a_word_is_a_subject() {
    assert!(matches!(
        parse_line("/vault"),
        Parsed::VaultOpen { subject: None }
    ));
    match parse_line("/vault auth") {
        Parsed::VaultOpen {
            subject: Some(subject),
        } => assert_eq!(subject, "auth"),
        other => panic!("{other:?}"),
    }
    // A known verb is still a verb: pointing the surface at a subject must
    // not shadow history, correct, forget, or the rest.
    assert!(matches!(
        parse_line("/vault history auth"),
        Parsed::Run(Verb::Vault(_))
    ));
    assert!(matches!(
        parse_line("/vault correct auth --summary pinned"),
        Parsed::Run(Verb::Vault(_))
    ));
    assert!(matches!(parse_line("/vault help"), Parsed::Usage(_)));
}

#[test]
fn servers_and_watchers_name_the_shell_command_instead_of_freezing() {
    assert!(matches!(parse_line("/serve"), Parsed::Info(ref message)
            if message.contains("memnoth serve") && message.contains("--port 3030")));
    assert!(matches!(parse_line("/watch"), Parsed::Info(_)));
    assert!(matches!(
        parse_line("/watch --once"),
        Parsed::Run(Verb::Watch(_))
    ));
    assert!(matches!(parse_line("/kg serve"), Parsed::Info(_)));
}

#[test]
fn verbs_parse_to_the_same_commands_the_cli_exposes() {
    assert!(matches!(
        parse_line("/kg status"),
        Parsed::Run(Verb::Kg(KgArgs {
            action: KgCommand::Status,
        }))
    ));
    assert!(matches!(
        parse_line("/vault init"),
        Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Init { local: false }
        }))
    ));
    assert!(matches!(
        parse_line("/vault init --local"),
        Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Init { local: true }
        }))
    ));
    assert!(matches!(
        parse_line("/vault sync"),
        Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Sync {
                project: None,
                team: None,
                dry_run: false
            }
        }))
    ));
    assert!(matches!(
        parse_line("/vault sync --project p1"),
        Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Sync {
                project: Some(ref id),
                team: None,
                dry_run: false
            }
        })) if id == "p1"
    ));
    assert!(matches!(
        parse_line("/vault sync --team t1"),
        Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Sync {
                project: None,
                team: Some(ref id),
                dry_run: false
            }
        })) if id == "t1"
    ));
    assert!(matches!(
        parse_line("/vault sync --dry-run"),
        Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Sync {
                project: None,
                team: None,
                dry_run: true
            }
        }))
    ));
    assert!(matches!(
        parse_line("/vault sync --project p1 --team t1"),
        Parsed::Unknown(ref message) if message.contains("cannot be combined")
    ));
    assert!(matches!(
        parse_line("/doctor"),
        Parsed::Run(Verb::Doctor(_))
    ));
    assert!(matches!(
        parse_line("/mcp doctor"),
        Parsed::Run(Verb::Mcp(_))
    ));
    assert!(matches!(
        parse_line("/mcp activity"),
        Parsed::Run(Verb::Mcp(McpArgs {
            action: McpCommand::Activity { json: false }
        }))
    ));
    assert!(matches!(
        parse_line("/mcp refresh --clients cursor,codex --project p1 --team t1"),
        Parsed::Run(Verb::Mcp(McpArgs {
            action: McpCommand::Refresh {
                ref clients,
                ref project,
                ref team,
            }
        })) if clients == &vec!["cursor".to_string(), "codex".to_string()]
            && project.as_deref() == Some("p1")
            && team.as_deref() == Some("t1")
    ));
    assert!(matches!(
        parse_line("/mcp token --project p1"),
        Parsed::Info(ref message) if message.contains("memnoth mcp token")
    ));
    assert!(matches!(parse_line(":q"), Parsed::Quit));
    assert!(matches!(parse_line("/help"), Parsed::Help));
    assert!(matches!(
        parse_line("/usage"),
        Parsed::UsageReport { json: false }
    ));
    assert!(matches!(
        parse_line("/usage --json"),
        Parsed::UsageReport { json: true }
    ));
    assert!(matches!(parse_line("/usage detail"), Parsed::Usage(_)));
}

/// Bare `/memory` opens the current-beliefs surface; with an argument it
/// keeps the vault-status answer it gave before the surface existed.
#[test]
fn bare_memory_opens_the_overlay_and_an_argument_keeps_the_status_answer() {
    assert!(matches!(parse_line("/memory"), Parsed::MemoryOverlay));
    assert!(matches!(parse_line("/memory status"), Parsed::Memory));
    assert!(matches!(parse_line("/memory anything"), Parsed::Memory));
}

/// The cloud groups are typed from the prompt far more often than from a
/// shell, so each one is checked here rather than only through the CLI parse.
#[test]
fn the_cloud_groups_parse_to_the_verbs_they_name() {
    assert!(matches!(
        parse_line("/projects"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::List(_)
        }))
    ));
    assert!(matches!(
        parse_line("/projects create payments --visibility restricted"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Create(ProjectsCreateArgs { ref name, ref visibility, .. })
        })) if name == "payments" && visibility.as_deref() == Some("restricted")
    ));
    // A delete asks a yes/no question on stdin, which the session owns: the
    // flag has to be typed, and asking without it must say so.
    assert!(matches!(
        parse_line("/projects delete pr-1"),
        Parsed::Usage(ref message) if message.contains("--yes")
    ));
    assert!(matches!(
        parse_line("/projects delete pr-1 --yes"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Delete(ProjectsDeleteArgs { yes: true, .. })
        }))
    ));

    assert!(matches!(
        parse_line("/keys"),
        Parsed::Run(Verb::Keys(KeysArgs {
            action: KeysCommand::List(_)
        }))
    ));
    assert!(matches!(
        parse_line("/keys revoke k-1"),
        Parsed::Run(Verb::Keys(KeysArgs {
            action: KeysCommand::Revoke(KeysRevokeArgs { ref id, .. })
        })) if id == "k-1"
    ));
    // The secret is shown once, so minting opens a form that is never
    // written to the session file; the typed flag seeds it.
    assert!(matches!(
        parse_line("/keys create --name laptop"),
        Parsed::KeyCreate {
            name: Some(ref name),
            ..
        } if name == "laptop"
    ));

    assert!(matches!(parse_line("/org"), Parsed::OrganizationOverlay));
    assert!(matches!(
        parse_line("/org show"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Show(_)
        }))
    ));
    assert!(matches!(
        parse_line("/org add-member dev@example.com --role admin"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::AddMember(OrgAddMemberArgs { ref email, ref role, .. })
        })) if email == "dev@example.com" && role.as_deref() == Some("admin")
    ));

    assert!(matches!(
        parse_line("/teams"),
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::List(_)
        }))
    ));
    assert!(matches!(
        parse_line("/teams members tm-1"),
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Members(TeamsMembersArgs { ref id, .. })
        })) if id == "tm-1"
    ));
    assert!(matches!(
        parse_line("/teams create platform"),
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Create(TeamsCreateArgs { ref name, .. })
        })) if name == "platform"
    ));
    // No id: the picker, because the id only exists in another answer.
    assert!(matches!(parse_line("/teams members"), Parsed::TeamsOverlay));
    assert!(matches!(
        parse_line("/teams members tm-1"),
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::Members(TeamsMembersArgs { ref id, .. })
        })) if id == "tm-1"
    ));
}

#[test]
fn remember_accepts_a_bare_kind_flag_and_keeps_the_rest_as_the_fact() {
    let Parsed::Run(Verb::Vault(VaultArgs {
        action:
            VaultCommand::Remember {
                name,
                kind,
                confidence,
                entity_kind,
                text,
                ..
            },
    })) = parse_line("/vault remember auth --decision use httpOnly cookies")
    else {
        panic!("expected a remember verb");
    };
    assert_eq!(name, "auth");
    assert_eq!(kind, "decision");
    assert_eq!(confidence, None);
    assert_eq!(entity_kind, "concept");
    assert_eq!(text, ["use", "httpOnly", "cookies"].map(str::to_string));
}

#[test]
fn vault_remember_accepts_quoted_names_and_double_dash() {
    for line in [
        "/vault remember Big Cafe -- opens at 9",
        "/vault remember \"Big Cafe\" opens at 9",
    ] {
        let Parsed::Run(Verb::Vault(VaultArgs {
            action: VaultCommand::Remember { name, text, .. },
        })) = parse_line(line)
        else {
            panic!("expected remember for {line:?}");
        };
        assert_eq!(name, "Big Cafe", "{line:?}");
        assert_eq!(text.join(" "), "opens at 9", "{line:?}");
    }
}

#[test]
fn vault_name_commands_accept_quoted_names() {
    let Parsed::Run(Verb::Vault(VaultArgs {
        action: VaultCommand::History { name },
    })) = parse_line("/vault history \"Big Cafe\"")
    else {
        panic!("expected history");
    };
    assert_eq!(name, "Big Cafe");
    let Parsed::Run(Verb::Vault(VaultArgs {
        action: VaultCommand::Forget { name, .. },
    })) = parse_line("/vault forget \"Big Cafe\" --apply")
    else {
        panic!("expected forget");
    };
    assert_eq!(name, "Big Cafe");
    let Parsed::Run(Verb::Vault(VaultArgs {
        action: VaultCommand::AsOf { name, .. },
    })) = parse_line("/vault asof --name \"Big Cafe\"")
    else {
        panic!("expected asof");
    };
    assert_eq!(name.as_deref(), Some("Big Cafe"));
}

#[test]
fn vault_write_commands_refuse_invalid_options() {
    for line in [
        "/vault gc --keep 1k --apply",
        "/vault gc --apply=false",
        "/vault gc --unknown 3",
        "/vault forget auth --apply=false",
        "/vault forget Big Cafe --apply",
        "/vault correct Port --confidence nope --summary 9090",
    ] {
        assert!(
            matches!(parse_line(line), Parsed::Usage(_)),
            "{line:?} must refuse with a usage error instead of changing memory"
        );
    }
}

#[test]
fn free_text_slash_commands_keep_multi_word_and_quoted_arguments() {
    use crate::cli::{GoalArgs, PlanArgs, VaultArgs, VaultCommand, Verb};

    let Parsed::Run(Verb::Goal(GoalArgs { condition })) = parse_line("/goal ship the docs") else {
        panic!("expected a goal verb");
    };
    assert_eq!(condition.as_deref(), Some("ship the docs"));
    let Parsed::Run(Verb::Goal(GoalArgs { condition })) =
        parse_line("/goal \"ship the docs before Friday\"")
    else {
        panic!("expected a goal verb");
    };
    assert_eq!(condition.as_deref(), Some("ship the docs before Friday"));

    let Parsed::Run(Verb::Plan(PlanArgs { name, step, .. })) = parse_line("/plan release wave 14")
    else {
        panic!("expected a plan verb");
    };
    assert_eq!(name.as_deref(), Some("release wave 14"));
    assert!(step.is_none());
    let Parsed::Run(Verb::Plan(PlanArgs { step, .. })) =
        parse_line("/plan step \"fix auth and tests\"")
    else {
        panic!("expected a plan verb");
    };
    assert_eq!(step.as_deref(), Some("fix auth and tests"));

    let Parsed::Run(Verb::Vault(VaultArgs {
        action: VaultCommand::Remember {
            name, kind, text, ..
        },
    })) = parse_line("/vault remember deploy --decision \"use blue green\"")
    else {
        panic!("expected a remember verb");
    };
    assert_eq!(name, "deploy");
    assert_eq!(kind, "decision");
    assert_eq!(text.join(" "), "use blue green");

    for line in ["/vault history", "/vault recall", "/vault forget"] {
        assert!(
            matches!(parse_line(line), Parsed::Usage(_)),
            "{line:?} must ask for its missing argument"
        );
    }
}

#[test]
fn remember_refuses_a_line_with_no_fact() {
    assert!(matches!(
        parse_line("/vault remember auth --kind decision"),
        Parsed::Usage(_)
    ));
}

#[test]
fn flags_and_positionals_are_split_without_eating_the_value() {
    let Parsed::Run(Verb::Vault(VaultArgs {
        action: VaultCommand::AsOf { at, name, .. },
    })) = parse_line("/vault asof --at 2026-09-01 --name auth")
    else {
        panic!("expected asof");
    };
    assert_eq!(at.as_deref(), Some("2026-09-01"));
    assert_eq!(name.as_deref(), Some("auth"));

    let Parsed::Run(Verb::Kg(KgArgs {
        action: KgCommand::Search { query, limit },
    })) = parse_line("/kg search --limit 5 MemoryEngine")
    else {
        panic!("expected search");
    };
    assert_eq!(query, ["MemoryEngine"].map(str::to_string));
    assert_eq!(limit, 5);
}

#[test]
fn cd_and_pwd_parse_as_user_only_session_verbs() {
    let Parsed::Run(Verb::Cd(args)) = parse_line("/cd my folder/with spaces") else {
        panic!("/cd must parse as a verb");
    };
    assert_eq!(args.path.as_deref(), Some("my folder/with spaces"));
    assert!(matches!(parse_line("/cd"), Parsed::Run(Verb::Cd(_))));
    assert!(matches!(parse_line("/pwd"), Parsed::Run(Verb::Pwd(_))));
    // A path in prose is still a question for the model, never a command.
    assert!(matches!(parse_line("cd ../other"), Parsed::Ask(_)));
}

#[test]
fn search_and_model_are_commands_rather_than_questions() {
    match parse_line("/search who calls open_vault") {
        Parsed::Search(words) => {
            assert_eq!(words, ["who", "calls", "open_vault"].map(str::to_string));
        }
        other => panic!("expected a local search, got {other:?}"),
    }
    assert!(matches!(parse_line("/search"), Parsed::SearchOverlay));
    assert!(matches!(parse_line("/model"), Parsed::ModelsOverlay));
    assert!(matches!(parse_line("/models"), Parsed::ModelsOverlay));
    assert!(matches!(parse_line("/live"), Parsed::LiveOverlay));
    assert!(matches!(parse_line("/mcps"), Parsed::McpsOverlay));
    assert!(matches!(parse_line("/login"), Parsed::Login));
    assert!(matches!(parse_line("/logout"), Parsed::Logout));
    // `/context` opens its screen: the dispatch and overlay exist, so
    // the parse arm is what stands between the typed word and them.
    assert!(matches!(parse_line("/context"), Parsed::ContextOverlay));
    // `/whoami` runs the command line's verb rather than a second copy of
    // its output, so the two cannot drift.
    assert!(matches!(
        parse_line("/whoami"),
        Parsed::Run(Verb::Auth(AuthArgs {
            action: AuthCommand::Whoami(_)
        }))
    ));
}

#[test]
fn a_plain_line_is_a_question_to_both_stores() {
    match parse_line("who calls open_vault") {
        Parsed::Ask(words) => {
            assert_eq!(words, ["who", "calls", "open_vault"].map(str::to_string));
        }
        other => panic!("expected an ask, got {other:?}"),
    }
}

#[test]
fn an_unknown_command_says_so_instead_of_doing_nothing() {
    let Parsed::Unknown(message) = parse_line("/banana") else {
        panic!("expected an unknown command");
    };
    assert!(message.contains("/banana"));
    assert!(message.contains("/help"));
}

#[test]
fn history_walks_back_to_the_draft_it_started_from() {
    let mut app = App::new("s", false);
    for line in ["one", "two", "three"] {
        app.input = line.to_string();
        app.cursor = line.chars().count();
        let taken = app.take_input();
        app.remember_history(&taken);
    }
    app.input = "draft".into();
    app.cursor = 5;

    app.history_prev();
    assert_eq!(app.input, "three");
    app.history_prev();
    assert_eq!(app.input, "two");
    app.history_prev();
    assert_eq!(app.input, "one");
    app.history_prev();
    assert_eq!(app.input, "one", "the oldest line is the stop");
    app.history_next();
    assert_eq!(app.input, "two");
    app.history_next();
    app.history_next();
    assert_eq!(
        app.input, "draft",
        "the draft comes back, not an empty line"
    );
}

#[test]
fn streamed_pieces_coalesce_into_one_live_entry_each() {
    let mut app = App::new("s", false);
    // The raw tail is an opt-in view now; Auto draws only the compact
    // header while the turn is streaming.
    app.thinking_view = ThinkingView::Always;
    for piece in ["one ", "two ", "three"] {
        app.append_stream_delta(piece);
    }
    for piece in ["plan ", "check"] {
        app.append_reasoning_delta(piece);
    }
    let answers: Vec<&Entry> = app
        .entries
        .iter()
        .filter(|entry| entry.role == EntryRole::Answer)
        .collect();
    assert_eq!(answers.len(), 1, "one entry per turn");
    assert_eq!(answers[0].text, "one two three");
    assert!(answers[0].live);
    let thinking: Vec<&Entry> = app
        .entries
        .iter()
        .filter(|entry| entry.role == EntryRole::Thinking)
        .collect();
    assert_eq!(thinking.len(), 1);
    assert_eq!(thinking[0].text, "plan check");
    assert!(
        !thinking[0].expanded,
        "collapsed while thinking: header plus tail"
    );
    // The live collapsed form is the header plus the last three lines.
    let visual = app.visual_lines(96);
    let body: Vec<String> = visual
        .iter()
        .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert_eq!(body, vec!["plan check".to_string()]);
    app.collapse_thinking();
    assert!(
        !app.entries
            .iter()
            .find(|e| e.role == EntryRole::Thinking)
            .unwrap()
            .expanded
    );
    app.finish_stream();
    assert!(
        !app.entries
            .iter()
            .find(|e| e.role == EntryRole::Answer)
            .unwrap()
            .live
    );
    // The visual form: a collapsed block is one header line.
    let visual = app.visual_lines(72);
    let headers: Vec<_> = visual
        .iter()
        .filter(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
        .collect();
    assert_eq!(headers.len(), 1);
}

#[test]
fn finish_stream_settles_thinking_without_dropping_it() {
    let mut app = App::new("s", false);
    app.append_reasoning_delta("thinking before the cancel");
    assert!(
        app.entries
            .iter()
            .any(|entry| entry.role == EntryRole::Thinking && entry.live)
    );

    app.finish_stream();

    let thought = app
        .entries
        .iter()
        .find(|entry| entry.role == EntryRole::Thinking)
        .expect("a cancelled turn keeps its reasoning");
    assert!(!thought.live, "the thinking row must stop ticking");
    assert!(thought.duration_ms.is_some(), "a final duration is stamped");
    assert!(
        thought.text.contains("thinking before the cancel"),
        "the words stay in the entry for the detail path"
    );
    // The compact settled header is one row; the raw block is not spilled
    // into the transcript, but ctrl-r opens the same stored entry.
    let visual = app.visual_lines(96);
    let headers: Vec<String> = visual
        .iter()
        .filter(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
        .map(|(_, line, _, _)| line.to_string())
        .collect();
    assert_eq!(headers.len(), 1, "one settled header: {visual:?}");
    assert!(
        headers[0].starts_with("Thought for"),
        "a failed turn shows a settled duration, not a live tick: {:?}",
        headers[0]
    );
    assert!(
        !visual
            .iter()
            .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
        "no raw reasoning tail on a failed turn"
    );
    app.toggle_thinking();
    assert!(
        app.visual_lines(96)
            .iter()
            .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
        "ctrl-r still opens the preserved reasoning"
    );
}

#[test]
fn repeated_reasoning_headers_collapse_and_auto_shows_no_raw_tail() {
    let mut app = App::new("s", false);
    // Two phases settling at the same rounded time with the same opening
    // clause — what a tool-heavy turn used to print twice.
    for _ in 0..2 {
        app.append_reasoning_delta("We need to respond according to the guidelines.");
        app.finish_reasoning();
        // A new phase after a tool retires the old stream pointer.
        app.stream_think = None;
    }
    let now = crate::session::now_ms();
    for entry in app
        .entries
        .iter_mut()
        .filter(|e| e.role == EntryRole::Thinking)
    {
        entry.at_ms = now - 6_600;
        entry.duration_ms = Some(6_600);
    }
    // A settled phase no longer shows a raw tail under auto, even while the
    // surrounding turn is still running.
    app.busy = true;
    let visual = app.visual_lines(96);
    let headers: Vec<String> = visual
        .iter()
        .filter(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
        .map(|(_, line, _, _)| line.to_string())
        .collect();
    assert_eq!(
        headers.len(),
        1,
        "the same duration and gist are drawn once: {visual:?}"
    );
    assert!(
        headers[0].contains("Thought for 13s") && headers[0].contains("2 phases"),
        "one compact header carries the summed turn duration and phase count: {:?}",
        headers[0]
    );
    assert!(
        !visual
            .iter()
            .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
        "auto never spills raw reasoning into the transcript: {visual:?}"
    );

    // Always is unchanged: the tail is an explicit opt-in.
    app.thinking_view = ThinkingView::Always;
    assert!(
        app.visual_lines(96)
            .iter()
            .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
        "always still shows a tail"
    );
}

#[test]
fn a_live_thinking_block_shows_a_three_line_tail_until_expanded() {
    // The collapsed stream view is a fixed-height window at the end of
    // the reasoning, not the whole of it: a preview that grows and
    // shrinks with the token count makes the screen jump.
    let mut app = App::new("s", false);
    // The default (auto) shows the live tail while reasoning arrives.
    assert_eq!(app.thinking_view, ThinkingView::Auto);
    app.append_reasoning_delta("first line\nsecond line\nthird line\nfourth line\nfifth line");
    // A fresh block is collapsed and live: the tail, not the whole.
    let visual = app.visual_lines(96);
    let body: Vec<String> = visual
        .iter()
        .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert_eq!(body.len(), 3, "the tail is three lines: {body:?}");
    assert_eq!(body[2], "fifth line");

    // Expanded, the whole block shows.
    app.toggle_thinking();
    let visual = app.visual_lines(96);
    let body: Vec<String> = visual
        .iter()
        .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert_eq!(body.len(), 5);

    // Settled after a person opened it: it stays open. Collapsing is the
    // default for a block nobody touched, not something that overwrites a
    // choice made while it streamed.
    app.finish_stream();
    let visual = app.visual_lines(96);
    let body: Vec<String> = visual
        .iter()
        .filter(|(role, _, header, _)| *role == EntryRole::Thinking && !*header)
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert_eq!(body.len(), 5, "an opened block survives settling: {body:?}");
}

#[test]
fn settled_reasoning_names_its_duration_without_repeating_itself() {
    let mut app = App::new("s", false);
    app.append_reasoning_delta("inspect the transcript state machine\nmore detail");
    let index = app.stream_think.expect("a live block");
    app.entries[index].at_ms = crate::session::now_ms() - 4_200;
    app.finish_reasoning();

    let duration = app.entries[index].duration_ms.expect("a frozen duration");
    assert!((4_000..5_000).contains(&duration), "{duration}ms");
    let visual = app.visual_lines(96);
    let header = visual
        .iter()
        .find(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .expect("the settled header");
    assert!(header.contains("Thought for 4.2s"), "{header}");
    assert!(
        !header.contains("inspect the transcript"),
        "the full thought belongs in the block, not the header: {header}"
    );
    assert!(
        !visual
            .iter()
            .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
        "a settled block stays one row until asked for"
    );
}

#[test]
fn one_blank_row_separates_reasoning_from_the_answer() {
    let mut app = App::new("s", false);
    app.append_reasoning_delta("inspect the transcript state machine\nmore detail");
    let index = app.stream_think.expect("a live block");
    app.entries[index].at_ms = crate::session::now_ms() - 1_800;
    app.finish_reasoning();
    app.push(
        EntryRole::Answer,
        "Not much - just hanging out in the terminal.",
    );

    let visual = app.visual_lines(96);
    let text = |line: &ratatui::text::Line<'_>| {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>()
    };
    let thinking = visual
        .iter()
        .position(|(role, _, header, _)| *role == EntryRole::Thinking && *header)
        .expect("reasoning header");
    let answer = visual
        .iter()
        .position(|(role, _, _, _)| *role == EntryRole::Answer)
        .expect("answer row");
    assert_eq!(
        answer,
        thinking + 2,
        "reasoning and answer share no adjacent rows: {visual:?}"
    );
    assert_eq!(visual[thinking + 1].0, EntryRole::Info);
    assert!(
        text(&visual[thinking + 1].1).is_empty(),
        "the separating row is blank"
    );
}

#[test]
fn a_delegated_child_joins_the_deck_and_reports_in_chat() {
    use crate::provider::{SubagentEvent, SubagentKind};
    use crate::tui::agents::AgentStatus;

    let mut app = App::new("s", false);
    app.start_tool_call("0:call-1", "delegate");
    app.append_tool_input(
        "0:call-1",
        r#"{"name":"scout","task":"map the session endpoints"}"#,
    );
    assert!(
        app.entries[0].text.contains("Delegate scout"),
        "the tool row names the child: {}",
        app.entries[0].text
    );
    app.apply_subagent(
        SubagentEvent {
            run_id: "run-1".into(),
            name: "scout".into(),
            task: "map the session endpoints".into(),
            kind: SubagentKind::Started,
            detail: "delegated".into(),
            usage: None,
            at_ms: 1_000,
        },
        "session-1",
    );
    assert_eq!(
        app.entries.len(),
        1,
        "the delegate tool row becomes the child row; no duplicate start row"
    );
    assert_eq!(app.entries[0].role, EntryRole::Agent);
    assert!(app.entries[0].live);
    assert_eq!(app.entries[0].text, "map the session endpoints");
    assert_eq!(app.entries[0].tool_name.as_deref(), Some("scout"));
    assert_eq!(app.entries[0].agent_run_id.as_deref(), Some("run-1"));
    let live_visual = visual_texts(&app, 90).join("\n");
    assert!(live_visual.contains("Scout working"), "{live_visual}");
    assert!(
        live_visual.contains("map the session endpoints"),
        "{live_visual}"
    );
    assert_eq!(app.subagents[0].status, AgentStatus::Running);
    assert_eq!(
        crate::tui::agents::roster(&app)[0].status,
        AgentStatus::Running
    );

    app.apply_subagent(
        SubagentEvent {
            run_id: "run-1".into(),
            name: "scout".into(),
            task: "map the session endpoints".into(),
            kind: SubagentKind::Progress,
            detail: "reading src/tui/app.rs".into(),
            usage: None,
            at_ms: 2_000,
        },
        "session-1",
    );
    assert!(
        visual_texts(&app, 90)
            .join("\n")
            .contains("reading src/tui/app.rs"),
        "live progress names the step without replacing the task"
    );

    app.apply_subagent(
        SubagentEvent {
            run_id: "run-1".into(),
            name: "scout".into(),
            task: "map the session endpoints".into(),
            kind: SubagentKind::Returned,
            detail: "read 2 files · 1 proposal".into(),
            usage: Some(crate::provider::SubagentUsage {
                tokens: 2_100,
                usd: 0.0,
                turns: 2,
                tool_calls: 2,
                estimated: true,
            }),
            at_ms: 5_200,
        },
        "session-1",
    );
    assert_eq!(app.subagents[0].status, AgentStatus::Done);
    // A late ToolDone for the delegate call must not resurrect the tool row
    // or overwrite the settled child card.
    app.finish_tool_call("0:call-1", "child finished", None);
    let report = app.entries.last().expect("the report row");
    assert_eq!(report.role, EntryRole::Agent);
    assert!(!report.live);
    assert_eq!(report.text, "map the session endpoints");
    let stats = report.stats.as_deref().expect("settled stats");
    assert!(stats.contains("4.2s"), "{stats}");
    assert!(stats.contains("~2.1k tok"), "{stats}");
    assert_eq!(report.tool_name.as_deref(), Some("scout"));
    let visual = visual_texts(&app, 90).join("\n");
    assert!(
        visual.contains("Scout finished · 4.2s · ~2.1k tok"),
        "settled delegation carries the child, the outcome and two stats: {visual}"
    );
    assert!(visual.contains("map the session endpoints"), "{visual}");
    let lines: Vec<String> = app
        .visual_lines(90)
        .iter()
        .map(|(_, line, _, _)| line.to_string())
        .collect();
    let header = lines
        .iter()
        .position(|line| line.contains("Scout finished"))
        .expect("header row");
    if header > 0 {
        assert_eq!(
            lines[header - 1],
            "",
            "air before the child block: {lines:?}"
        );
    }
    assert_eq!(
        lines[header + 1],
        "map the session endpoints",
        "the task sits on its own quiet line under the child header: {lines:?}"
    );
    assert_eq!(
        app.subagents[0].usage.map(|usage| usage.tokens),
        Some(2_100)
    );

    let roster = crate::tui::agents::roster(&app);
    assert_eq!(roster.len(), 1, "the child is visible in the Deck");
    assert_eq!(roster[0].agent_id, "run-1");
    assert_eq!(roster[0].status, AgentStatus::Done);
    assert!(roster[0].remote);
    assert!(
        roster[0]
            .activity
            .iter()
            .any(|line| line.contains("read 2 files"))
    );

    // The finish shimmer is a pure function of the settle clock and is
    // what keeps the frame loop drawing for its short budget.
    let mut fresh = App::new("s", false);
    fresh.motion = crate::motion::MotionPolicy {
        enabled: true,
        ..Default::default()
    };
    let now = crate::session::now_ms();
    fresh.apply_subagent(
        SubagentEvent {
            run_id: "run-2".into(),
            name: "explore".into(),
            task: "trace the callers".into(),
            kind: SubagentKind::Started,
            detail: "delegated".into(),
            usage: None,
            at_ms: now - 1_000,
        },
        "session-1",
    );
    fresh.apply_subagent(
        SubagentEvent {
            run_id: "run-2".into(),
            name: "explore".into(),
            task: "trace the callers".into(),
            kind: SubagentKind::Returned,
            detail: "three callers".into(),
            usage: None,
            at_ms: now,
        },
        "session-1",
    );
    assert!(
        fresh.animating(),
        "a fresh finish pulse keeps frames moving"
    );
    let settled = fresh
        .entries
        .iter()
        .find(|entry| entry.role == EntryRole::Agent)
        .expect("child row");
    assert!(
        settled
            .stats
            .as_deref()
            .is_some_and(|stats| stats.contains("1.0s")),
        "{:?}",
        settled.stats
    );
    assert_eq!(
        fresh
            .motion
            .agent_finish_glyph(std::time::Duration::from_millis(100)),
        "·",
        "the arrival shimmer starts with the sparkle frame"
    );
    assert_eq!(
        fresh
            .motion
            .agent_finish_glyph(crate::motion::AGENT_FINISH_ANIMATION),
        "↳",
        "it always lands on the quiet arrow"
    );
}

#[test]
fn every_detail_can_be_opened_not_only_the_newest() {
    let mut app = App::new("s", false);
    app.append_reasoning_delta("first thought");
    app.finish_reasoning();
    app.push(EntryRole::Answer, "middle answer");
    app.append_reasoning_delta("second thought");
    app.finish_reasoning();

    app.toggle_all_details();
    assert!(
        app.entries
            .iter()
            .filter(|e| e.role == EntryRole::Thinking)
            .all(|e| e.expanded)
    );
    app.toggle_all_details();
    assert!(!app.entries.iter().any(|e| e.expanded));

    let first = app
        .entries
        .iter()
        .position(|e| e.role == EntryRole::Thinking)
        .expect("first thought");
    assert!(
        app.toggle_detail(first),
        "a historical header is addressable"
    );
    assert!(app.entries[first].expanded);
    assert!(
        app.entries
            .iter()
            .filter(|e| e.role == EntryRole::Thinking)
            .all(|e| e.expanded),
        "one turn summary opens every reasoning phase in its turn at once"
    );
}

#[test]
fn tool_rows_name_their_target_and_the_result_that_matters() {
    let mut app = App::new("s", false);
    app.start_tool_call("turn-1:a", "read_file");
    app.append_tool_input("turn-1:a", r#"{"path":"src/tui/app.rs"}"#);
    assert_eq!(app.entries.last().unwrap().text, "Read src/tui/app.rs");

    app.finish_tool_call(
        "turn-1:a",
        "test result: ok. 148 passed; 0 failed; 0 ignored",
        None,
    );
    let text = &app.entries.last().unwrap().text;
    assert_eq!(text, "Read src/tui/app.rs · 148 passed");

    app.start_tool_call("turn-1:b", "edit_file");
    app.append_tool_input("turn-1:b", r#"{"path":"src/main.rs"}"#);
    app.finish_tool_call(
        "turn-1:b",
        "diff --git a/src/main.rs b/src/main.rs\n+added\n+two\n-removed",
        None,
    );
    assert_eq!(app.entries.last().unwrap().text, "Edit src/main.rs · +2 −1");
}

#[test]
fn tool_calls_split_the_answer_into_chronological_segments() {
    let mut app = App::new("s", false);
    app.append_stream_delta("first part");
    app.push_tool("kg search x");
    app.append_stream_delta("second part");
    let answers: Vec<usize> = app
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.role == EntryRole::Answer)
        .map(|(index, _)| index)
        .collect();
    assert_eq!(answers.len(), 2, "text after the tools is its own segment");
    assert_eq!(app.stream_answer_first, Some(answers[0]));
    assert_eq!(app.stream_answer, Some(answers[1]));
    // The tool row sits between the two segments, in the order it happened.
    assert!(answers[0] < 1 && answers[1] > 1);
    assert_eq!(app.entries[1].role, EntryRole::Tool);
}

#[test]
fn reasoning_after_a_tool_gets_a_new_block_in_its_own_timeline_phase() {
    let mut app = App::new("s", false);
    app.append_reasoning_delta("reasoning before tool");
    app.append_stream_delta("answer before tool");
    app.push_tool("kg search first");
    // Some providers deliver a reasoning delta after the first answer
    // chunk of a phase. It still belongs before that phase's answer, but
    // after the tool and all earlier turn activity.
    app.append_stream_delta("answer after tool");
    app.append_reasoning_delta("reasoning after tool");

    let timeline: Vec<(EntryRole, &str)> = app
        .entries
        .iter()
        .map(|entry| (entry.role, entry.text.as_str()))
        .collect();
    assert_eq!(
        timeline,
        vec![
            (EntryRole::Thinking, "reasoning before tool"),
            (EntryRole::Answer, "answer before tool"),
            (EntryRole::Tool, "kg search first"),
            (EntryRole::Thinking, "reasoning after tool"),
            (EntryRole::Answer, "answer after tool"),
        ]
    );
}

#[test]
fn each_tool_closes_its_reasoning_phase_without_mutating_earlier_blocks() {
    let mut app = App::new("s", false);
    app.append_reasoning_delta("inspect");
    app.push_tool("read file A");
    app.append_reasoning_delta("compare");
    app.push_tool("read file B");
    app.append_reasoning_delta("synthesize");

    let timeline: Vec<(EntryRole, &str)> = app
        .entries
        .iter()
        .map(|entry| (entry.role, entry.text.as_str()))
        .collect();
    assert_eq!(
        timeline,
        vec![
            (EntryRole::Thinking, "inspect"),
            (EntryRole::Tool, "read file A"),
            (EntryRole::Thinking, "compare"),
            (EntryRole::Tool, "read file B"),
            (EntryRole::Thinking, "synthesize"),
        ]
    );
}

#[test]
fn a_stream_delta_never_yanks_the_reader_back_to_the_bottom() {
    let mut app = App::new("s", false);
    app.follow = false;
    app.scroll = 0;
    app.append_stream_delta("a token");
    app.append_stream_delta("more tokens");
    assert!(!app.follow, "scrolling up to read must survive the stream");
    assert_eq!(app.scroll, 0);
}

#[test]
fn the_turn_summary_keeps_high_roi_fields_and_hides_plain_replies() {
    assert_eq!(
        turn_stats(17_000, 3, 24_000, false).as_deref(),
        Some("17s · 3 tools · 24.0k tok · evidence ▸")
    );
    assert_eq!(
        turn_stats(17_000, 0, 24_000, false),
        None,
        "a plain reply with no tools has no footer"
    );
    assert_eq!(
        turn_stats(1_500, 1, 1_200, false).as_deref(),
        Some("1.5s · 1 tool · 1.2k tok · evidence ▸")
    );
    assert_eq!(
        turn_stats(17_000, 0, 0, true).as_deref(),
        Some("17s · cut at token limit · evidence ▸"),
        "truncation stays visible even without tools"
    );
    assert_eq!(turn_stats(0, 0, 0, false), None);
    assert_eq!(
        turn_stats(90_000, 1, 12_300, false).as_deref(),
        Some("1m 30s · 1 tool · 12.3k tok · evidence ▸")
    );
    assert_eq!(
        turn_detail(17_000, 94, 3, 24_000, 1),
        "17s · 6 tok/s · 3 tools · 24.0k tokens · +1 belief"
    );
    assert_eq!(
        turn_detail(30_000, 500, 0, 0, 0),
        "30s · 17 tok/s",
        "no tools or tokens are omitted rather than printed as zero"
    );
}

#[test]
fn composer_selection_replaces_cuts_and_undoes_like_an_editor() {
    let mut app = App::new("s", false);
    app.input = "hello brave world".into();
    app.cursor = 5;
    app.composer_anchor = Some(0);
    assert_eq!(app.selected_input().as_deref(), Some("hello"));
    app.insert_char('X');
    assert_eq!(app.input, "X brave world");
    assert_eq!(app.cursor, 1);
    assert!(app.undo_input());
    assert_eq!(app.input, "hello brave world");
    assert!(app.redo_input());
    assert_eq!(app.input, "X brave world");

    app.input = "hello brave world".into();
    app.cursor = 11;
    app.composer_anchor = Some(6);
    assert_eq!(app.cut_input_selection().as_deref(), Some("brave"));
    assert_eq!(app.input, "hello  world");
    assert_eq!(app.cursor, 6);

    app.undo_input();
    assert_eq!(app.input, "hello brave world");
}

#[test]
fn composer_word_and_line_editing_shortcuts() {
    let mut app = App::new("s", false);
    app.input = "one two three".into();
    app.cursor = app.input.chars().count();
    app.delete_word_back();
    assert_eq!(app.input, "one two ");
    app.delete_word_forward();
    assert_eq!(app.input, "one two ");
    app.cursor = 4;
    app.delete_word_forward();
    assert_eq!(app.input, "one  ");
    app.undo_input();
    assert_eq!(app.input, "one two ");

    app.input = "line one\nline two".into();
    app.cursor = 13;
    app.move_line_home();
    assert_eq!(app.cursor, 9);
    app.move_line_end();
    assert_eq!(app.cursor, 17);
    app.move_word_left();
    assert_eq!(app.cursor, 14);
    app.move_word_right();
    assert_eq!(app.cursor, 17);

    app.cursor = 13;
    app.move_line_home_extend();
    assert_eq!(app.selected_input().as_deref(), Some("line"));
    app.clear_composer_selection();
    app.cursor = 13;
    app.delete_to_line_start();
    assert_eq!(app.input, "line one\n two");
    app.cursor = 9;
    app.delete_to_line_end();
    assert_eq!(app.input, "line one\n");

    app.input = "abcdef".into();
    app.cursor = 1;
    app.move_right_extend();
    app.move_right_extend();
    assert_eq!(app.selected_input().as_deref(), Some("bc"));
    app.move_left();
    assert_eq!(app.cursor, 1);
    assert!(app.composer_anchor.is_none());
    app.select_all_input();
    assert_eq!(app.selected_input().as_deref(), Some("abcdef"));
    app.clear_composer_selection();
    app.cursor = 1;
    app.move_word_right_extend();
    assert_eq!(app.selected_input().as_deref(), Some("bcdef"));
    app.clear_composer_selection();
}

#[test]
fn composer_pointer_covers_the_whole_box_and_double_click_selects_a_word() {
    let mut app = App::new("s", false);
    app.input = "hello world".into();
    app.cursor = 11;
    app.set_composer_geometry(2, 10, 40, 0, 3);
    // The prompt gutter belongs to the box: a press there starts its row.
    assert_eq!(app.composer_char_at_pointer(0, 10), Some(0));
    // Past the row's last letter, still inside the box.
    assert_eq!(app.composer_char_at_pointer(30, 10), Some(11));
    // A blank row under the text is the end of the draft.
    assert_eq!(app.composer_char_at_pointer(5, 12), Some(11));
    // Below the box is not the composer at all.
    assert_eq!(app.composer_char_at_pointer(5, 13), None);

    // One press places the cursor exactly, with no range selected.
    assert!(app.click_composer_mouse(8, 10, 1_000));
    assert_eq!(app.cursor, 6);
    assert!(app.composer_selection_range().is_none());
    // A second press on that cell inside the double-click window selects
    // the whole word under it.
    assert!(app.click_composer_mouse(8, 10, 1_200));
    assert_eq!(app.composer_selection_range(), Some((6, 11)));
    assert_eq!(app.selected_input().as_deref(), Some("world"));
    // A press after the window is a fresh click again.
    assert!(app.click_composer_mouse(4, 10, 3_000));
    assert_eq!(app.cursor, 2);
    assert!(app.composer_selection_range().is_none());
}

#[test]
fn composer_pointer_maps_cells_to_character_indices_across_wraps_and_lines() {
    let mut app = App::new("s", false);
    app.input = "hello\nworld".into();
    app.set_composer_geometry(2, 10, 20, 0, 2);
    assert_eq!(app.composer_char_at_pointer(2, 10), Some(0));
    assert_eq!(app.composer_char_at_pointer(4, 10), Some(2));
    assert_eq!(app.composer_char_at_pointer(2, 11), Some(6));
    assert_eq!(app.composer_char_at_pointer(7, 11), Some(11));
    assert_eq!(app.composer_char_at_pointer(2, 12), None);
    assert!(app.begin_composer_mouse_selection(2, 10));
    app.extend_composer_mouse_selection(7, 11);
    assert_eq!(
        app.finish_composer_mouse_selection().as_deref(),
        Some("hello\nworld")
    );
    assert!(app.composer_anchor.is_none());
}

#[test]
fn auto_thinking_preview_hides_its_tail_once_settled() {
    let mut app = App::new("s", false);
    assert_eq!(app.thinking_view, ThinkingView::Auto);
    app.append_reasoning_delta("first line\nsecond line\nthird line\nfourth line");
    assert!(
        app.visual_lines(96)
            .iter()
            .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
        "live auto reasoning shows its tail"
    );
    app.finish_stream();
    assert!(
        !app.visual_lines(96)
            .iter()
            .any(|(role, _, header, _)| *role == EntryRole::Thinking && !*header),
        "settled auto reasoning collapses to the header"
    );
}

#[test]
fn the_pace_line_follows_its_answer() {
    let mut app = App::new("s", false);
    app.append_stream_delta("the answer");
    let index = app.stream_answer.unwrap();
    app.entries[index].stats = Some("17s · 3 tools · 6 tok/s".to_string());
    app.finish_stream();
    let visual = app.visual_lines(96);
    let texts: Vec<String> = visual
        .iter()
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    let position = texts
        .iter()
        .position(|text| text == "the answer")
        .expect("the answer renders");
    // The pace gets its own row of air, so it is the next non-blank row
    // after the answer rather than the immediate neighbour.
    let stats = texts
        .iter()
        .skip(position + 1)
        .find(|text| !text.trim().is_empty())
        .expect("the pace line renders");
    assert_eq!(stats, "17s · 3 tools · 6 tok/s");
}

#[test]
fn a_person_who_opens_the_reasoning_keeps_it_open() {
    // `finish_reasoning` used to clear `expanded`, so every answer token
    // slammed a block the person had just opened. Collapsing is a default,
    // not a recurring enforcement.
    let mut app = App::new("s", false);
    app.append_reasoning_delta("The cap moved because upstream raised the timeout");
    app.toggle_thinking();
    assert!(app.entries[0].expanded, "ctrl-r opens the newest block");
    app.collapse_thinking();
    assert!(app.entries[0].expanded, "a default must not undo a choice");
    app.collapse_thinking();
    assert!(app.entries[0].expanded, "and it stays opened");
    assert!(!app.entries[0].live, "it still stops being live");
    assert!(
        app.entries[0].duration_ms.is_some(),
        "the duration is frozen once, not re-read every frame"
    );
}

#[test]
fn a_turn_without_an_answer_keeps_its_reasoning_but_settles_the_header() {
    // A failed or stopped turn has no artifact to explain it, so the raw
    // reasoning stays in the entry for the detail path. It is no longer
    // spilled into the transcript under a still-ticking live header.
    let mut app = App::new("s", false);
    app.turn_started_ms = crate::session::now_ms();
    app.append_reasoning_delta("I should check the graph before editing");
    app.finish_stream();
    assert!(
        !app.entries[0].expanded,
        "one compact settled header, not raw reasoning on screen"
    );
    assert!(!app.entries[0].live, "the duration stops ticking");
    assert!(
        app.entries[0]
            .text
            .contains("I should check the graph before editing"),
        "the words are preserved, not deleted"
    );

    // With an answer, the default holds and the block tucks away.
    let mut answered = App::new("s", false);
    answered.turn_started_ms = crate::session::now_ms();
    answered.append_reasoning_delta("I should check the graph before editing");
    answered.append_stream_delta("The graph says two callers.");
    answered.finish_stream();
    assert!(!answered.entries[0].expanded, "the answer is the artifact");
}

#[test]
fn the_collapsed_header_quotes_what_the_reasoning_was_about() {
    // A duration says what reasoning cost; the opening clause says whether
    // opening it is worth anything. It is quoted, never summarised.
    let mut app = App::new("s", false);
    app.append_reasoning_delta(
        "# Plan\n\nThe retry cap moved because upstream raised the gateway timeout. Because \
             of that, the open version answers 5 for every window, while the closed one keeps \
             the reason and still answers 3, so asof is unaffected.",
    );
    app.finish_reasoning();
    let header = app.visual_lines(96)[0].1.to_string();
    assert!(header.starts_with("Thought for"), "{header}");
    assert!(
        header.contains("The retry cap moved because upstream raised the gateway timeout."),
        "{header}"
    );
    assert!(!header.contains('#'), "markdown is stripped: {header}");
    assert!(
        !header.contains("asof is unaffected"),
        "one clause is the budget: {header}"
    );
}

#[test]
fn a_visible_body_is_not_previewed_in_its_own_header() {
    // `always` puts the tail under the header; a gist on top of it would be
    // the same block printed twice on one screen.
    let mut app = App::new("s", false);
    app.thinking_view = ThinkingView::Always;
    app.append_reasoning_delta(
        "The retry cap moved because upstream raised the gateway timeout. The open version \
             answers 5 for every window while the closed one keeps the reason.",
    );
    app.finish_reasoning();
    let visual = app.visual_lines(96);
    let header = visual[0].1.to_string();
    assert!(header.contains("Thought for"), "{header}");
    assert!(
        !header.contains("retry cap"),
        "a visible body needs no preview: {header}"
    );
    assert!(visual.len() > 1, "the tail is under the header");
}

#[test]
fn the_thinking_view_decides_when_a_body_is_shown() {
    let mut app = App::new("s", false);
    app.append_reasoning_delta("A live thought that is long enough to wrap");
    assert_eq!(
        app.visual_lines(60).len(),
        2,
        "auto previews the live tail under the header"
    );

    app.thinking_view = ThinkingView::Never;
    assert_eq!(app.visual_lines(60).len(), 1, "never hides live reasoning");

    app.thinking_view = ThinkingView::Always;
    app.finish_reasoning();
    assert_eq!(
        app.visual_lines(60).len(),
        2,
        "always keeps the tail after the turn"
    );

    app.thinking_view = ThinkingView::Auto;
    assert_eq!(app.visual_lines(60).len(), 1, "auto tucks it once settled");
}

#[test]
fn a_search_is_counted_in_the_fold_instead_of_vanishing() {
    // The fold matched the literal text "Search ", which the label producer
    // never writes, so a burst of searches counted as plain steps. The
    // count now comes from the provider's tool name.
    let mut app = App::new("s", false);
    for (id, name) in [("c1", "kg_search"), ("c2", "kg_search")] {
        app.start_tool_call(id, name);
        app.finish_tool_call(id, "ok", None);
    }
    let text: String = app
        .visual_lines(96)
        .iter()
        .map(|(_, line, _, _)| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("2 steps · 2 searches"), "{text}");
}

#[test]
fn a_running_tool_row_reports_its_age() {
    let mut app = App::new("s", false);
    app.push_tool("kg search x");
    let visual = app.visual_lines(72);
    let text: String = visual
        .iter()
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("0s"), "{text}");
    app.resolve_tools(0);
    let visual = app.visual_lines(72);
    let text: String = visual
        .iter()
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(!text.contains("0s"), "resolved rows stop ageing: {text}");
}

#[test]
fn legacy_tool_burst_is_never_marked_success_without_results() {
    let mut app = App::new("s", false);
    app.push_tool("kg status");
    app.push_tool("read file {\"path\":\"Cargo.toml\"}");
    app.push_tool("read file {\"path\":\"README.md\"}");
    let active = app.visual_lines(96);
    let active_text = active
        .iter()
        .map(|(_, line, _, _)| line.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        active_text.contains("Reading README.md · +2 steps"),
        "{active_text}"
    );
    assert_eq!(active.len(), 1, "a running burst occupies one row");

    app.resolve_tools(0);
    let done = app.visual_lines(96);
    assert_eq!(done.len(), 1, "finished work stays one calm summary row");
    assert!(
        done[0].1.to_string().contains("3 interrupted"),
        "interrupted calls are named, never marked success: {}",
        done[0].1
    );
    assert!(
        app.entries
            .iter()
            .all(|entry| entry.role == EntryRole::ToolInterrupted)
    );
    assert!(app.toggle_detail(0), "opening the summary restores rows");
    let opened = app.visual_lines(96);
    assert_eq!(opened.len(), 4, "summary plus each unresolved call");
    assert!(
        opened
            .iter()
            .skip(1)
            .all(|(_, line, _, _)| line.to_string().contains("result not observed"))
    );
}

#[test]
fn parallel_tool_results_settle_only_their_correlated_rows() {
    let mut app = App::new("s", false);
    app.start_tool_call("turn-1:a", "read_file");
    app.start_tool_call("turn-1:b", "kg_search");
    app.finish_tool_call("turn-1:b", "secret result", None);
    app.finish_tool_call("turn-1:a", "file contents", None);

    assert_eq!(app.entries[0].role, EntryRole::ToolDone);
    assert_eq!(app.entries[1].role, EntryRole::ToolDone);
    assert!(!app.entries[0].text.contains("file contents"));
    assert!(!app.entries[1].text.contains("secret result"));
    let rendered = app.visual_lines(120);
    assert_eq!(rendered.len(), 1, "finished work folds into one row");
    assert!(
        rendered[0].1.to_string().contains("2 steps"),
        "{rendered:?}"
    );
    assert!(app.toggle_detail(0), "the summary is addressable");
    let opened = app.visual_lines(120);
    assert_eq!(opened.len(), 3, "summary header plus each call row");
}

#[test]
fn duplicate_starts_orphan_results_and_duplicate_results_are_ignored() {
    let mut app = App::new("s", false);
    app.finish_tool_call("orphan", "must not appear", None);
    app.start_tool_call("turn-1:x", "kg_status");
    app.start_tool_call("turn-1:x", "duplicate");
    app.finish_tool_call("turn-1:x", "observed", None);
    app.finish_tool_call("turn-1:x", "late duplicate", Some("late failure"));

    assert_eq!(app.entries.len(), 1);
    assert_eq!(app.entries[0].role, EntryRole::ToolDone);
    assert!(!app.entries[0].text.contains("observed"));
    assert!(!app.entries[0].text.contains("late"));
}

#[test]
fn cancellation_marks_unobserved_calls_and_late_results_cannot_upgrade_them() {
    let mut app = App::new("s", false);
    app.start_tool_call("turn-1:x", "shell");
    app.interrupt_tool_calls();
    app.finish_tool_call("turn-1:x", "late output", None);

    assert_eq!(app.entries[0].role, EntryRole::ToolInterrupted);
    assert!(app.entries[0].text.contains("result not observed"));
    assert!(!app.entries[0].text.contains("late output"));
}

#[test]
fn provider_ids_reused_in_later_turns_remain_distinct() {
    let mut app = App::new("s", false);
    app.start_tool_call("turn-1:call-1", "first");
    app.finish_tool_call("turn-1:call-1", "done", None);
    app.start_tool_call("turn-2:call-1", "second");
    // A late result scoped to turn one cannot settle turn two.
    app.finish_tool_call("turn-1:call-1", "late", None);
    assert_eq!(app.entries[0].role, EntryRole::ToolDone);
    assert_eq!(app.entries[1].role, EntryRole::Tool);
    app.finish_tool_call("turn-2:call-1", "done", None);
    assert_eq!(app.entries[1].role, EntryRole::ToolDone);
}

#[test]
fn consecutive_duplicates_do_not_fill_the_history() {
    let mut app = App::new("s", false);
    app.remember_history("same");
    app.remember_history("same");
    app.remember_history("other");
    assert_eq!(app.history, ["same", "other"].map(str::to_string));
}

#[test]
fn the_cursor_edits_by_character_not_byte() {
    let mut app = App::new("s", false);
    for ch in "héllo".chars() {
        app.insert_char(ch);
    }
    assert_eq!(app.input, "héllo");
    app.move_home();
    app.insert_char('›');
    assert_eq!(app.input, "›héllo");
    app.move_end();
    app.backspace();
    assert_eq!(app.input, "›héll");
    app.move_home();
    app.delete();
    assert_eq!(app.input, "héll");
}

#[test]
fn scrolling_clamps_to_the_last_page_and_follows_new_output() {
    let mut app = App::new("s", false);
    for index in 0..30 {
        app.push(EntryRole::Answer, format!("line {index}"));
    }
    app.set_viewport(20, 5);
    assert!(app.follow);
    app.to_bottom();
    let max = app.max_scroll();
    assert!(max > 0);

    app.page_up();
    assert!(!app.follow);
    assert_eq!(app.scroll, max.saturating_sub(5));

    app.page_down();
    assert!(app.follow, "scrolling past the end resumes following");

    app.follow = false;
    app.scroll = 0;
    app.push(EntryRole::Answer, "newest");
    assert!(!app.follow, "new agent output must not yank a reader back");
    assert_eq!(app.scroll, 0);
    app.push(EntryRole::User, "my turn");
    assert!(app.follow, "the person's own turn does snap to the bottom");
}

/// Following must leave the newest line inside the viewport: the slice the
/// screen draws starts at `scroll` and must end on the last visual line.
#[test]
fn the_newest_visual_line_is_inside_the_viewport() {
    let mut app = App::new("s", false);
    for index in 0..40 {
        app.push(EntryRole::Answer, format!("filler line {index:02}"));
    }
    app.push(
            EntryRole::Answer,
            "**Temporal vault**\n\nA belief is a claim with a date it became true, never a \
             fact that floats free of one.\n\n- Impact analysis — what breaks if you change a \
             symbol, which is exactly the question this sentence is long enough to have to \
             answer across several wrapped lines before it finally ends here (`kg_impact`)\n\
             - Read files directly with line ranges\n\n`kg_impact_status` is one name, never italics.",
        );
    app.set_viewport(83, 36);
    app.to_bottom();

    let visual = app.visual_lines(app.view_width);
    assert_eq!(
        app.scroll + app.view_height,
        visual.len(),
        "the followed slice must end on the last line"
    );
}

/// The wheel is a small step, not a page, and it leaves following off so the
/// next answer cannot yank the view back.
#[test]
fn the_wheel_moves_a_few_lines_and_stops_following() {
    let mut app = App::new("s", false);
    for index in 0..30 {
        app.push(EntryRole::Answer, format!("line {index}"));
    }
    app.set_viewport(20, 5);
    app.to_bottom();
    let max = app.max_scroll();
    assert!(max > 3);

    app.wheel(3, true);
    assert!(!app.follow, "the wheel stops following");
    assert_eq!(app.scroll, max - 3);

    app.wheel(3, false);
    assert_eq!(app.scroll, max);
    assert!(app.follow, "scrolling to the end resumes following");

    // Past the top is the top, not a negative offset.
    app.wheel(3, true);
    app.wheel(1000, true);
    assert_eq!(app.scroll, 0);
}

#[test]
fn wrapping_preserves_paragraphs_and_never_overflows() {
    let lines = wrap_text("alpha beta gamma\n\nsecond paragraph", 10);
    assert_eq!(lines[0], "alpha beta");
    assert!(lines.iter().all(|line| line.chars().count() <= 10));
    assert!(lines.iter().any(String::is_empty), "blank lines survive");

    let long = wrap_text("supercalifragilisticexpialidocious", 8);
    assert_eq!(long.concat(), "supercalifragilisticexpialidocious");
    assert!(long.iter().all(|line| line.chars().count() <= 8));

    // A zero-width pane is legal during a resize; it must not loop or panic.
    assert!(!wrap_text("anything", 0).is_empty());
}

#[test]
fn a_resumed_session_seeds_the_transcript_in_order() {
    let session = Session::from_rows(
        "payments",
        "memnoth-local",
        [
            (Role::User, "first".to_string()),
            (Role::Assistant, "second".to_string()),
        ],
    );
    let mut app = App::new("payments", true);
    app.seed(&session);
    assert_eq!(app.entries.len(), 2);
    assert_eq!(app.entries[0].role, EntryRole::User);
    assert_eq!(app.entries[1].text, "second");
}

#[test]
fn a_resumed_session_restores_the_delegated_fleet() {
    let mut session = Session::from_rows(
        "payments",
        "memnoth-local",
        [(Role::User, "audit auth".to_string())],
    );
    session.subagents.push(memnoth_session::SubagentRecord {
        record: memnoth_session::SubagentRecord::KIND.to_string(),
        agent_id: "run-1".to_string(),
        parent_id: None,
        root_id: None,
        session_id: Some("payments".to_string()),
        role: "sentinel".to_string(),
        task: "audit auth".to_string(),
        status: "running".to_string(),
        spawn_seq: 1,
        depth: 1,
        model: Some("m".to_string()),
        worktree: None,
        unread: true,
        remote: true,
        activity: vec!["tool: read_file src/auth.rs".to_string()],
        usage: Some(memnoth_session::SubagentUsageRecord {
            tokens: 1_200,
            usd: 0.0,
            turns: 1,
            tool_calls: 1,
            estimated: false,
        }),
        started_ms: Some(1_000),
        finished_ms: None,
        current: Some("reading src/auth.rs".to_string()),
    });

    let mut app = App::new("payments", true);
    app.seed(&session);

    assert_eq!(app.subagents.len(), 1);
    assert_eq!(app.subagents[0].role, "sentinel");
    // This process cannot own a run it did not start, so it is shown
    // honestly as orphaned instead of spinning forever.
    assert_eq!(
        app.subagents[0].status,
        crate::tui::agents::AgentStatus::Orphaned
    );
    assert_eq!(app.subagents[0].usage.unwrap().tokens, 1_200);

    app.subagents[0]
        .activity
        .push("returned: no findings".to_string());
    app.sync_subagents(&mut session);
    assert_eq!(session.subagents[0].activity.len(), 2);
    assert_eq!(session.subagents[0].status, "orphaned");
}

#[test]
fn a_named_theme_applies_instead_of_opening_the_picker() {
    assert!(matches!(
        parse_line("/theme kanagawa"),
        Parsed::ThemePalette(crate::tui::theme::Palette::Kanagawa)
    ));
    assert!(matches!(
        parse_line("/themes rose-pine-dawn"),
        Parsed::ThemePalette(crate::tui::theme::Palette::RosePineDawn)
    ));
    assert!(matches!(parse_line("/theme"), Parsed::ThemePicker));
}

#[test]
fn the_cloud_groups_parse_to_the_verbs_the_cli_exposes() {
    assert!(matches!(
        parse_line("/org members"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Members(_)
        }))
    ));
    // A bare group means its read: the answer people want from `/org` and
    // `/projects` is the list, not a usage line.
    assert!(matches!(
        parse_line("/teams"),
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::List(_)
        }))
    ));
    assert!(matches!(
        parse_line("/projects"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::List(_)
        }))
    ));
    assert!(matches!(
        parse_line("/keys list"),
        Parsed::Run(Verb::Keys(KeysArgs {
            action: KeysCommand::List(_)
        }))
    ));
}

#[test]
fn every_org_configuration_verb_parses_from_the_session() {
    for line in [
        "/org sso",
        "/org seats",
        "/org ip-clause",
        "/org dpa-clause",
    ] {
        assert!(
            matches!(parse_line(line), Parsed::Run(Verb::Org(_))),
            "{line} did not reach the org command"
        );
    }
    assert!(matches!(
        parse_line("/org extension-install acme/tools"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::ExtensionInstall(OrgExtensionInstallArgs { ref spec })
        })) if spec == "acme/tools"
    ));
    assert!(matches!(
        parse_line("/org extension-uninstall acme"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::ExtensionUninstall(OrgExtensionUninstallArgs { ref name })
        })) if name == "acme"
    ));
    assert!(matches!(
        parse_line("/org namespace"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Namespace(OrgNamespaceArgs {
                action: OrgNamespaceAction::Show
            })
        }))
    ));
    assert!(matches!(
        parse_line("/org namespace show"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Namespace(OrgNamespaceArgs {
                action: OrgNamespaceAction::Show
            })
        }))
    ));
    assert!(matches!(
        parse_line("/org namespace set acme"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Namespace(OrgNamespaceArgs {
                action: OrgNamespaceAction::Set { ref name }
            })
        })) if name == "acme"
    ));
    assert!(matches!(
        parse_line("/org namespace set"),
        Parsed::Usage(ref message) if message.contains("namespace set")
    ));
}

#[test]
fn team_provenance_carries_its_limit() {
    let Parsed::Run(Verb::Teams(TeamsArgs {
        action: TeamsCommand::Provenance(args),
    })) = parse_line("/teams provenance --limit 5")
    else {
        panic!("expected provenance to reach the teams verb");
    };
    assert_eq!(args.limit, Some(5));
}

/// `use` is the verb that files this machine's sessions, so both of its
/// shapes have to reach the CLI: an id to store, and `--clear` to stop.
#[test]
fn the_project_use_verb_parses_with_and_without_an_id() {
    assert!(matches!(
        parse_line("/projects use 4f2a"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Use(ProjectsUseArgs { ref id, clear: false, .. })
        })) if id.as_deref() == Some("4f2a")
    ));
    assert!(matches!(
        parse_line("/projects use --clear"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Use(ProjectsUseArgs { clear: true, .. })
        }))
    ));
    // Bare `use` asks which project this machine is filing under.
    assert!(matches!(
        parse_line("/projects use"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Use(ProjectsUseArgs { ref id, clear: false, .. })
        })) if id.is_none()
    ));
}

#[test]
fn creating_a_project_carries_its_visibility_through() {
    let Parsed::Run(Verb::Projects(ProjectsArgs {
        action: ProjectsCommand::Create(create),
    })) = parse_line("/projects create acme --visibility restricted")
    else {
        panic!("expected a create verb");
    };
    assert_eq!(create.name, "acme");
    assert_eq!(create.visibility.as_deref(), Some("restricted"));
}

/// The page prompts accept spaces. Taking only the first token silently
/// created or renamed things to the first word, so every name-shaped
/// argument joins the rest of the line.
#[test]
fn multi_word_names_survive_the_slash_parser() {
    let Parsed::Run(Verb::Projects(ProjectsArgs {
        action: ProjectsCommand::Create(create),
    })) = parse_line("/projects create Amruth Jakku's project")
    else {
        panic!("expected a create verb");
    };
    assert_eq!(create.name, "Amruth Jakku's project");

    let Parsed::Run(Verb::Projects(ProjectsArgs {
        action: ProjectsCommand::Rename(rename),
    })) = parse_line("/projects rename pr-1 Payments API")
    else {
        panic!("expected a rename verb");
    };
    assert_eq!(rename.id, "pr-1");
    assert_eq!(rename.name, "Payments API");

    let Parsed::Run(Verb::Teams(TeamsArgs {
        action: TeamsCommand::Create(team),
    })) = parse_line("/teams create Platform Team")
    else {
        panic!("expected a team create verb");
    };
    assert_eq!(team.name, "Platform Team");

    let Parsed::Run(Verb::Org(OrgArgs {
        action: OrgCommand::Rename(org),
    })) = parse_line("/org rename Memnoth Labs")
    else {
        panic!("expected an org rename verb");
    };
    assert_eq!(org.name, "Memnoth Labs");
}

#[test]
fn destructive_cloud_commands_need_the_flag_the_session_can_read() {
    // The confirmation prompt reads stdin, which the session owns; the flag is
    // how a person answers it here.
    assert!(matches!(
        parse_line("/projects delete abc"),
        Parsed::Usage(ref message) if message.contains("--yes")
    ));
    assert!(matches!(
        parse_line("/projects delete abc --yes"),
        Parsed::Run(Verb::Projects(ProjectsArgs {
            action: ProjectsCommand::Delete(_)
        }))
    ));
    assert!(matches!(
        parse_line("/keys revoke-all"),
        Parsed::Usage(ref message) if message.contains("--yes")
    ));
    assert!(matches!(
        parse_line("/keys revoke-all --yes"),
        Parsed::Run(Verb::Keys(KeysArgs {
            action: KeysCommand::RevokeAll(_)
        }))
    ));
    // Removing a person is destructive too, in both org and team scope.
    assert!(matches!(
        parse_line("/org remove-member usr_1"),
        Parsed::Usage(ref message) if message.contains("--yes")
    ));
    assert!(matches!(
        parse_line("/org remove-member usr_1 --yes"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::RemoveMember(OrgRemoveMemberArgs { ref user_id, yes: true, dry_run: false, .. })
        })) if user_id == "usr_1"
    ));
    assert!(matches!(
        parse_line("/teams remove-member team_1 usr_1"),
        Parsed::Usage(ref message) if message.contains("--yes")
    ));
    assert!(matches!(
        parse_line("/teams remove-member team_1 usr_1 --dry-run"),
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::RemoveMember(TeamsRemoveMemberArgs { ref id, ref user_id, yes: false, dry_run: true, .. })
        })) if id == "team_1" && user_id == "usr_1"
    ));
    assert!(matches!(
        parse_line("/teams remove-member team_1 usr_1 --yes"),
        Parsed::Run(Verb::Teams(TeamsArgs {
            action: TeamsCommand::RemoveMember(TeamsRemoveMemberArgs { ref id, ref user_id, yes: true, dry_run: false, .. })
        })) if id == "team_1" && user_id == "usr_1"
    ));
}

#[test]
fn commands_that_print_a_secret_once_open_a_form_rather_than_a_transcript_line() {
    // The session persists every answer into its transcript, so these two
    // are the only cloud commands that do not answer in it: they open a
    // screen whose result is shown once and never written down.
    assert!(matches!(
        parse_line("/keys create --name laptop"),
        Parsed::KeyCreate {
            name: Some(ref name),
            scope: None,
            project: None,
            expires_in_days: None,
            never_expires: false,
        } if name == "laptop"
    ));
    assert!(matches!(
        parse_line("/org invite bob@example.com"),
        Parsed::Invite {
            email: Some(ref email),
            role: None,
        } if email == "bob@example.com"
    ));
    // A bare command opens the same form, empty.
    assert!(matches!(
        parse_line("/keys create"),
        Parsed::KeyCreate { name: None, .. }
    ));
    assert!(matches!(
        parse_line("/org invite"),
        Parsed::Invite { email: None, .. }
    ));
    // An expiry that is not a number is refused before a form opens, not
    // silently dropped inside it.
    assert!(matches!(
        parse_line("/keys create --expires-in-days soon"),
        Parsed::Unknown(ref message) if message.contains("--expires-in-days")
    ));
    assert!(matches!(
        parse_line("/keys create --never-expires"),
        Parsed::KeyCreate {
            never_expires: true,
            expires_in_days: None,
            ..
        }
    ));
    assert!(matches!(
        parse_line("/keys create --never-expires --expires-in-days 30"),
        Parsed::Unknown(ref message) if message.contains("cannot be combined")
    ));
    // The read-only siblings stay reachable.
    assert!(matches!(
        parse_line("/org invites"),
        Parsed::Run(Verb::Org(OrgArgs {
            action: OrgCommand::Invites(_)
        }))
    ));
}

#[test]
fn an_empty_combined_search_says_what_to_do_next() {
    let answer = combined_search_answer(
        &Ok(serde_json::json!({"count": 0})),
        &Ok(serde_json::json!({"count": 0})),
        false,
    );
    assert!(answer.contains("kg index"));
    assert!(answer.contains("vault remember"));

    let built = combined_search_answer(
        &Ok(serde_json::json!({"count": 0})),
        &Ok(serde_json::json!({"count": 0})),
        true,
    );
    assert!(!built.contains("kg index"), "{built}");
    assert!(built.contains("vault remember"), "{built}");
}

fn mention_workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp workspace");
    for path in ["src/lib.rs", "src/tui/app.rs", "docs/readme.md"] {
        let full = dir.path().join(path);
        std::fs::create_dir_all(full.parent().expect("parent")).expect("mkdir");
        std::fs::write(&full, "fn main() {}").expect("write fixture");
    }
    dir
}

fn open_at(app: &mut App, text: &str, root: &Path) {
    // The composer calls `sync_slash` after every character: that is the
    // real "typing @" opens the picker" path, not a test-only entry point.
    app.completion.workspace_root = root.to_path_buf();
    app.input = text.to_string();
    app.cursor = text.chars().count();
    app.sync_slash();
}

#[test]
fn at_opens_all_three_groups_with_real_or_empty_rows() {
    let dir = mention_workspace();
    let mut app = App::new("s", false);
    open_at(&mut app, "@", dir.path());

    assert!(app.mentions.is_open(), "a bare @ opens the picker");
    for kind in [MentionKind::Skill, MentionKind::Agent, MentionKind::File] {
        assert!(
            app.mentions.rows.iter().any(|row| row.kind == kind),
            "{kind:?} must have a row or a truthful empty line: {:?}",
            app.mentions.rows
        );
    }
    assert!(
        app.mentions
            .rows
            .iter()
            .any(|row| row.kind == MentionKind::File && row.enabled),
        "the fixture workspace has files"
    );
    // Skills and agents are never invented: every real row must name a
    // skill from the registry or a compiled-in agent role.
    let skill_names = memnoth_skills::commands::skill_names();
    for row in app
        .mentions
        .rows
        .iter()
        .filter(|row| row.kind == MentionKind::Skill && row.enabled)
    {
        let name = row.name.strip_prefix("@skill:").expect("skill token");
        assert!(
            skill_names.iter().any(|real| real == name),
            "invented skill {name}"
        );
    }
    let roles: Vec<String> = memnoth_agent::builtin::builtin_specs()
        .into_iter()
        .map(|spec| spec.name)
        .collect();
    for row in app
        .mentions
        .rows
        .iter()
        .filter(|row| row.kind == MentionKind::Agent && row.enabled)
    {
        let name = row.name.strip_prefix("@agent:").expect("agent token");
        assert!(
            roles.iter().any(|real| real == name),
            "invented agent {name}"
        );
    }
    // A category with nothing to offer says so instead of shipping a fake.
    if skill_names.is_empty() {
        assert!(
            app.mentions
                .rows
                .iter()
                .any(|row| !row.enabled && row.name.contains("no skills"))
        );
    }
}

#[test]
fn a_query_filters_across_all_groups() {
    let dir = mention_workspace();
    let mut app = App::new("s", false);
    open_at(&mut app, "@lib", dir.path());

    assert!(app.mentions.is_open());
    for row in app.mentions.rows.iter().filter(|row| row.enabled) {
        assert!(
            fuzzy_hits("lib", row.name.strip_prefix('@').unwrap_or(&row.name)).is_some(),
            "{:?} does not match the query",
            row.name
        );
    }
    assert!(
        app.mentions
            .rows
            .iter()
            .any(|row| row.kind == MentionKind::File && row.enabled),
        "src/lib.rs matches"
    );
}

#[test]
fn an_empty_category_says_so_instead_of_inventing_an_entry() {
    let dir = mention_workspace();
    let mut app = App::new("s", false);
    open_at(&mut app, "@zzqz", dir.path());

    for kind in [MentionKind::Skill, MentionKind::Agent, MentionKind::File] {
        let rows: Vec<&MentionRow> = app
            .mentions
            .rows
            .iter()
            .filter(|row| row.kind == kind)
            .collect();
        assert!(!rows.is_empty(), "{kind:?} has a row");
        assert!(
            rows.iter().all(|row| !row.enabled),
            "{kind:?} has no invented match: {rows:?}"
        );
        assert!(
            rows.iter().any(|row| row.name.starts_with("no ")),
            "{kind:?} explains the miss: {rows:?}"
        );
    }
    assert!(app.mentions.selectable_rows().is_empty());
}

#[test]
fn a_path_like_query_puts_files_first() {
    let dir = mention_workspace();
    let mut app = App::new("s", false);
    open_at(&mut app, "@src/", dir.path());

    let first = app
        .mentions
        .rows
        .iter()
        .find(|row| row.enabled)
        .expect("a selectable row");
    assert_eq!(
        first.kind,
        MentionKind::File,
        "files win for path-like queries"
    );
    assert!(
        first.name.replace('\\', "/").starts_with("@src/"),
        "unexpected file row: {:?}",
        first.name
    );
    assert_eq!(app.mentions.selected_index(), 0);
}

#[test]
fn tab_cycles_without_editing_the_line() {
    let dir = mention_workspace();
    let mut app = App::new("s", false);
    open_at(&mut app, "@", dir.path());
    let before = app.input.clone();
    let first = app.mentions.selected_index();
    let count = app.mentions.selectable_rows().len();

    app.complete_path(dir.path());
    assert_ne!(app.mentions.selected_index(), first);
    assert_eq!(app.input, before, "a completion key never edits the prompt");
    for _ in 1..count {
        app.complete_path(dir.path());
    }
    assert_eq!(app.mentions.selected_index(), first, "cycling wraps");
}

#[test]
fn enter_inserts_the_token_and_keeps_both_sides_of_the_line() {
    let dir = mention_workspace();
    let mut app = App::new("s", false);
    app.completion.workspace_root = dir.path().to_path_buf();
    app.input = "tell @rev about it".to_string();
    app.cursor = "tell @rev".chars().count(); // just past the mention
    app.sync_slash();
    assert!(app.mentions.is_open(), "the mention ends at the cursor");
    let agent = app
        .mentions
        .rows
        .iter()
        .position(|row| row.enabled && row.kind == MentionKind::Agent)
        .expect("a built-in agent role");
    app.mentions.selected = agent;
    let token = app.mentions.rows[agent].token.clone();

    // The composer sets `pending_submit` on Enter; the run loop then takes
    // the line, which is where an open picker redirects the key.
    assert!(
        app.take_input().is_empty(),
        "a mention is not sent as a turn"
    );
    assert_eq!(app.input, format!("tell {token} about it"));
    assert_eq!(app.cursor, "tell ".chars().count() + token.chars().count());
    assert_eq!(app.input.matches('@').count(), 1, "no duplicate @");
    assert!(!app.mentions.is_open(), "the picker closes after insertion");
}

#[test]
fn esc_closes_the_picker_without_leaving_a_stale_token() {
    let dir = mention_workspace();
    let mut app = App::new("s", false);
    open_at(&mut app, "@src", dir.path());
    assert!(app.mentions.is_open());
    // This is the composer's Esc sequence: cancel, then the cleared line
    // is re-synced. `cancel_completion` alone must not eat the highlight,
    // because the same call precedes Up/Down.
    app.cancel_completion();
    assert!(
        app.mentions.is_open(),
        "the arrow keys still own the picker"
    );
    app.input.clear();
    app.cursor = 0;
    app.sync_slash();
    assert!(!app.mentions.is_open());
}

/// A long transcript makes the off-by-one visible: following must end on
/// the last visual row, and work that arrives while someone is reading
/// history must leave their offset alone.
#[test]
fn following_pins_exactly_and_new_work_never_yanks_a_reader() {
    let mut app = App::new("s", false);
    for index in 0..40 {
        app.push(EntryRole::Answer, format!("answer line {index:02}"));
    }
    app.set_viewport(50, 6);
    app.to_bottom();
    app.clamp_scroll();
    let max = app.max_scroll();
    assert_eq!(app.scroll, max, "follow must sit on the exact last page");
    assert_eq!(
        app.scroll + app.view_height,
        app.visual_rows_cached(app.view_width).len(),
        "the newest visual line must be inside the viewport"
    );

    // New work while following keeps the pin, at the new exact max.
    app.push_tool("read something".to_string());
    app.append_stream_delta("a new answer");
    app.clamp_scroll();
    assert_eq!(app.scroll, app.max_scroll());

    // A reader who scrolled up keeps their absolute line through the same
    // work. Only their own next turn is an explicit request to look down.
    app.page_up();
    let held = app.scroll;
    assert!(!app.follow);
    app.push_tool("another read".to_string());
    app.append_stream_delta("more words");
    app.set_follow_ups(None, vec![]);
    app.clamp_scroll();
    assert!(!app.follow, "agent work must not re-enable following");
    assert_eq!(app.scroll, held, "the reader's position did not move");
    app.push(EntryRole::User, "my next question");
    assert!(app.follow, "the person's own turn snaps to the newest line");
}

#[test]
fn page_and_home_end_move_by_the_viewport_with_no_off_by_one() {
    let mut app = App::new("s", false);
    for index in 0..30 {
        app.push(EntryRole::Answer, format!("line {index:02}"));
    }
    app.set_viewport(40, 5);
    app.clamp_scroll();
    let max = app.max_scroll();
    assert!(max >= 10, "the fixture must actually overflow");

    app.page_up();
    assert_eq!(app.scroll, max.saturating_sub(5));
    app.page_up();
    app.page_up();
    app.page_up();
    app.page_up();
    assert_eq!(app.scroll, 0, "PgUp clamps at the top, not below it");
    assert!(!app.follow);

    app.page_down();
    assert_eq!(app.scroll, 5, "PgDn moves exactly one viewport");
    app.page_down();
    app.page_down();
    app.page_down();
    app.page_down();
    app.page_down();
    assert_eq!(app.scroll, max, "PgDn lands on the exact last page");
    assert!(app.follow, "reaching the end resumes following");

    app.to_top();
    assert_eq!(app.scroll, 0);
    assert!(!app.follow);
    app.to_bottom();
    assert_eq!(app.scroll, app.max_scroll());
    assert!(app.follow);

    // A transcript shorter than the viewport has a single valid offset.
    let mut short = App::new("s", false);
    short.push(EntryRole::Answer, "one line");
    short.set_viewport(80, 20);
    short.page_down();
    short.clamp_scroll();
    assert_eq!(short.max_scroll(), 0);
    assert_eq!(short.scroll, 0);
}

#[test]
fn a_resize_clamps_the_offset_without_losing_the_reading_position() {
    let mut app = App::new("s", false);
    for index in 0..60 {
        app.push(EntryRole::Answer, format!("a long answer line {index:02}"));
    }
    app.set_viewport(40, 5);
    app.clamp_scroll();
    app.page_up();
    let held = app.scroll;
    assert!(!app.follow);

    // A shorter viewport grows the max: the same line stays on screen.
    app.set_viewport(40, 3);
    app.clamp_scroll();
    assert_eq!(app.scroll, held.min(app.max_scroll()));
    assert!(!app.follow);

    // A taller viewport can swallow the whole transcript. The offset is
    // clamped to zero and the reader is not silently flipped to following.
    app.set_viewport(40, 500);
    app.clamp_scroll();
    assert_eq!(app.max_scroll(), 0);
    assert_eq!(app.scroll, 0);
    assert!(!app.follow);
}

#[test]
fn padding_rows_are_real_visual_lines_in_the_scroll_math() {
    let mut app = App::new("s", false);
    app.push(
        EntryRole::Answer,
        "a first turn so the card is not row zero",
    );
    app.push(EntryRole::User, "a question with an answer");
    app.push(EntryRole::Answer, "an answer");
    app.entries[2].stats = Some("17s · 3 tools · 6 tok/s".to_string());
    app.touch_visual();
    app.set_viewport(40, 4);

    let rows = app.visual_rows_cached(40);
    let padding = rows
        .iter()
        .filter(|(_, _, _, _, entry, _)| entry.is_none())
        .count();
    // Ending air + both card pads + the gap after the card + the answer's
    // air row and pace row. All six are drawn and all six count towards
    // `max_scroll`.
    assert_eq!(padding, 6, "every added row is a visual line: {rows:?}");
    assert_eq!(app.max_scroll(), rows.len().saturating_sub(4));
}

#[test]
fn wrapped_rows_are_cached_and_invalidated_on_every_content_change() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "a line long enough to wrap when narrow");
    let first = app.visual_rows_cached(80);
    let same = app.visual_rows_cached(80);
    assert!(
        std::rc::Rc::ptr_eq(&first, &same),
        "an idle frame reuses the wrapped rows"
    );

    // A width change is part of the key.
    let narrow = app.visual_rows_cached(20);
    assert!(!std::rc::Rc::ptr_eq(&same, &narrow));
    assert!(
        narrow.len() > same.len(),
        "narrower text wraps to more rows"
    );
    assert!(
        std::rc::Rc::ptr_eq(&narrow, &app.visual_rows_cached(20)),
        "the new width is cached too"
    );

    // An explicit invalidation, a new turn and a format change all rebuild.
    app.touch_visual();
    assert!(!std::rc::Rc::ptr_eq(&narrow, &app.visual_rows_cached(20)));
    app.push(EntryRole::Answer, "another line");
    let grown = app.visual_rows_cached(80);
    assert!(!std::rc::Rc::ptr_eq(&first, &grown));
    app.set_thinking(ThinkingView::Always);
    assert!(!std::rc::Rc::ptr_eq(&grown, &app.visual_rows_cached(80)));
    assert!(
        app.visual_rows_cached(80)
            .last()
            .is_some_and(|row| row.1.width() > 0),
        "the rebuilt rows still render the transcript"
    );
}

#[test]
fn tool_cards_setting_persists_like_the_other_ui_preferences() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new("s", false);
    app.config_path = dir.path().join("config.toml");
    assert!(
        app.tool_cards,
        "cards are on until the config says otherwise"
    );
    assert!(app.set_tool_cards(false), "an ordinary config saves");
    assert!(!app.tool_cards);
    let saved = crate::Config::load(&app.config_path).expect("tool_cards must be saved");
    assert_eq!(
        saved.ui.and_then(|ui| ui.tool_cards),
        Some(false),
        "the next launch reads [ui] tool_cards"
    );
}

#[test]
fn a_finished_edit_call_carries_its_card_from_the_arguments() {
    let mut app = App::new("s", false);
    app.start_tool_call("c1", "edit_file");
    app.append_tool_input(
        "c1",
        r#"{"path":"src/a.rs","old":"let x = 1;","new":"let x = 2;"}"#,
    );
    app.finish_tool_call("c1", "edited src/a.rs (1 lines → 1)", None);
    let entry = &app.entries[0];
    assert_eq!(entry.role, EntryRole::ToolDone);
    assert_eq!(
        entry.card,
        Some(ToolCard::Edit {
            path: "src/a.rs".to_string(),
            old: "let x = 1;".to_string(),
            new: "let x = 2;".to_string(),
            at_ms: entry.at_ms,
        })
    );
    assert!(
        app.expanded_tools.contains(&0),
        "an edit opens its full diff by default; o folds it"
    );
    assert!(
        app.entries[0].group_expanded,
        "the Work group holding an edit opens by default"
    );
}

#[test]
fn an_edit_with_empty_old_is_a_creation_card_not_a_claim() {
    let mut app = App::new("s", false);
    app.start_tool_call("c1", "edit_file");
    app.append_tool_input(
        "c1",
        r#"{"path":"src/new.rs","old":"","new":"fn main() {}"}"#,
    );
    app.finish_tool_call("c1", "created src/new.rs (1 lines)", None);
    assert!(matches!(app.entries[0].card, Some(ToolCard::Write { .. })));
}

#[test]
fn write_file_becomes_a_code_card_with_create_or_replace_wording() {
    let mut app = App::new("s", false);
    app.start_tool_call("c1", "write_file");
    app.append_tool_input(
        "c1",
        r#"{"path":"car2.html","content":"<!DOCTYPE html>\n<html></html>\n"}"#,
    );
    assert_eq!(app.entries[0].text, "Write car2.html");
    app.finish_tool_call(
        "c1",
        "created car2.html (2 lines). The code graph is stale",
        None,
    );
    match &app.entries[0].card {
        Some(ToolCard::Write {
            path,
            new,
            replaced,
        }) => {
            assert_eq!(path, "car2.html");
            assert!(new.contains("<!DOCTYPE html>"));
            assert!(!replaced, "created is not a replacement");
        }
        other => panic!("expected a write card, got {other:?}"),
    }
    app.toggle_detail(0);
    let rendered = visual_texts(&app, 90).join("\n");
    assert!(rendered.contains("create car2.html"), "{rendered}");
    assert!(rendered.contains("1 + <!DOCTYPE html>"), "{rendered}");

    app.start_tool_call("c2", "write_file");
    app.append_tool_input("c2", r#"{"path":"car2.html","content":"<html></html>"}"#);
    app.finish_tool_call("c2", "edited car2.html (1 lines)", None);
    match &app.entries[1].card {
        Some(ToolCard::Write { replaced, .. }) => assert!(replaced),
        other => panic!("expected a replaced write card, got {other:?}"),
    }
}

#[test]
fn a_shell_card_learns_its_tail_outcome_and_pace_at_finish() {
    let mut app = App::new("s", false);
    app.start_tool_call("c1", "run_command");
    app.append_tool_input("c1", r#"{"command":"cargo test"}"#);
    let output: String = (0..12).map(|i| format!("line {i}\n")).collect::<String>();
    app.finish_tool_call("c1", &output, None);
    match &app.entries[0].card {
        Some(ToolCard::Shell {
            cmd,
            tail,
            ok,
            secs,
        }) => {
            assert_eq!(cmd, "cargo test");
            assert_eq!(tail.lines().count(), 8);
            assert!(tail.contains("line 11") && !tail.contains("line 0\n"));
            assert!(*ok);
            assert!(secs.is_some_and(|secs| secs >= 0.0));
        }
        other => panic!("expected a shell card, got {other:?}"),
    }
    assert!(
        !app.expanded_tools.contains(&0),
        "a passing run starts folded"
    );

    app.start_tool_call("c2", "run_command");
    app.append_tool_input("c2", r#"{"command":"cargo test"}"#);
    app.finish_tool_call("c2", "", Some("exit 101"));
    assert!(
        app.expanded_tools.contains(&1),
        "a failed run starts opened so its tail is on screen"
    );
}

#[test]
fn the_newest_card_toggle_and_edit_fold_scrub_only_answer_once() {
    let mut app = App::new("s", false);
    assert!(!app.toggle_latest_tool_card());
    assert!(!app.adjust_latest_edit_fold(-0.1));

    app.start_tool_call("c1", "edit_file");
    app.append_tool_input("c1", r#"{"path":"a.rs","old":"x","new":"y"}"#);
    app.finish_tool_call("c1", "edited a.rs", None);
    assert!(app.expanded_tools.contains(&0), "an edit starts expanded");
    assert!(app.toggle_latest_tool_card());
    assert!(!app.expanded_tools.contains(&0), "o folds it back");
    assert!(app.toggle_latest_tool_card());
    assert!(app.expanded_tools.contains(&0), "o opens it again");
    assert!(app.adjust_latest_edit_fold(-0.25));
    assert_eq!(app.fold_pos.get(&0), Some(&0.75));
    assert!(app.adjust_latest_edit_fold(-5.0));
    assert_eq!(app.fold_pos.get(&0), Some(&0.0), "the fold clamps");
}

#[test]
fn finished_cards_render_in_place_of_the_run_fold_and_group_reads() {
    let mut app = App::new("s", false);
    app.start_tool_call("r1", "read_file");
    app.append_tool_input("r1", r#"{"path":"a.rs","start":1,"end":9}"#);
    app.finish_tool_call("r1", "raw", None);
    app.start_tool_call("r2", "read_file");
    app.append_tool_input("r2", r#"{"path":"b.rs"}"#);
    app.finish_tool_call("r2", "raw", None);
    app.start_tool_call("e1", "edit_file");
    app.append_tool_input("e1", r#"{"path":"a.rs","old":"x","new":"y"}"#);
    app.finish_tool_call("e1", "edited a.rs", None);

    let body: Vec<String> = app
        .visual_lines(80)
        .iter()
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    let joined = body.join("\n");
    assert!(
        joined.contains("Work · 3 steps · 2 reads · 1 edit"),
        "a turn carries one Work summary: {joined}"
    );
    assert!(
        joined.contains("Exhibit A — a.rs:1-9"),
        "an edit opens the Work group by default: {joined}"
    );
    assert!(
        joined.contains("Exhibit B — b.rs") && joined.contains("edit a.rs"),
        "the edit is visible without a click: {joined}"
    );
    assert!(
        joined.contains("1 - x") && joined.contains("1 + y"),
        "the edit card renders expanded by default: {joined}"
    );

    app.toggle_work_group(0);
    assert!(
        !app.entries[0].group_expanded,
        "the open Work summary toggles the group"
    );
    let folded: Vec<String> = app
        .visual_lines(80)
        .iter()
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    let folded = folded.join("\n");
    assert!(
        folded.contains("Work · 3 steps"),
        "the Work summary still stands: {folded}"
    );
    assert!(
        !folded.contains("Exhibit A") && !folded.contains("edit a.rs"),
        "the group folds as one: {folded}"
    );

    // A second edit in the same turn must not override the manual fold.
    app.start_tool_call("e2", "edit_file");
    app.append_tool_input("e2", r#"{"path":"a.rs","old":"z","new":"w"}"#);
    app.finish_tool_call("e2", "edited a.rs", None);
    assert!(
        !app.entries[0].group_expanded,
        "the explicit collapse still wins over the edit-open default"
    );

    // With cards off, the opened group falls back to plain text rows.
    app.toggle_work_group(0);
    app.set_tool_cards(false);
    let text_only: Vec<String> = app
        .visual_lines(80)
        .iter()
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert!(
        text_only.join("\n").contains("steps"),
        "the Work summary still stands"
    );
}

fn visual_texts(app: &App, width: usize) -> Vec<String> {
    app.visual_lines(width)
        .iter()
        .map(|(_, line, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect()
}

#[test]
fn interleaved_reasoning_and_tools_fold_by_turn_phase() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "whats the codebase about?");
    app.append_reasoning_delta("First thought about the workspace layout and files.");
    app.finish_reasoning();
    app.start_tool_call("c1", "read_file");
    app.append_tool_input("c1", r#"{"path":"package.json"}"#);
    app.finish_tool_call("c1", "ok", None);
    app.append_reasoning_delta("Second thought after the read.");
    app.finish_reasoning();
    app.start_tool_call("c2", "run_command");
    app.append_tool_input("c2", r#"{"command":"dir"}"#);
    app.finish_tool_call("c2", "files", None);
    app.push(EntryRole::Answer, "This is the workspace.");

    let rows = visual_texts(&app, 96);
    let joined = rows.join("\n");
    let thinking: Vec<&String> = rows
        .iter()
        .filter(|row| row.contains("Thought for"))
        .collect();
    assert_eq!(
        thinking.len(),
        1,
        "one reasoning summary per turn: {joined}"
    );
    assert!(thinking[0].contains("2 phases"), "{}", thinking[0]);
    let work: Vec<&String> = rows.iter().filter(|row| row.contains("Work ·")).collect();
    assert_eq!(work.len(), 1, "one work summary per turn: {joined}");
    assert!(work[0].contains("2 steps"), "{}", work[0]);
    assert!(
        !joined.contains("First thought") && !joined.contains("Exhibit A"),
        "collapsed summaries hide bodies and cards: {joined}"
    );
    let answer = rows
        .iter()
        .position(|row| row.contains("This is the workspace."))
        .expect("answer row");
    assert!(
        rows[answer - 1].trim().is_empty(),
        "one blank row separates the activity stack from the answer: {joined}"
    );

    app.toggle_thinking();
    let opened = visual_texts(&app, 96).join("\n");
    assert!(opened.contains("First thought"), "{opened}");
    assert!(opened.contains("Second thought"), "{opened}");
    app.toggle_thinking();
    assert!(app.toggle_detail(2), "the Work summary opens the group");
    let opened = visual_texts(&app, 96).join("\n");
    assert!(opened.contains("Exhibit A — package.json"), "{opened}");
    assert!(opened.contains("ran dir"), "{opened}");
}

#[test]
fn focus_combines_activity_and_verbose_opens_groups() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "what is here?");
    app.append_reasoning_delta("Looking around the workspace first.");
    app.finish_reasoning();
    app.start_tool_call("c1", "read_file");
    app.append_tool_input("c1", r#"{"path":"README.md"}"#);
    app.finish_tool_call("c1", "ok", None);
    app.push(EntryRole::Answer, "A README.");

    app.detail_mode = DetailMode::Focus;
    let focus = visual_texts(&app, 96).join("\n");
    assert!(focus.contains("Work · 1 step"), "{focus}");
    assert!(focus.contains("1 thought"), "{focus}");
    assert!(!focus.contains("Thought for"), "{focus}");
    assert!(!focus.contains("Exhibit A"), "{focus}");

    app.detail_mode = DetailMode::Verbose;
    let verbose = visual_texts(&app, 96).join("\n");
    assert!(verbose.contains("Thought for"), "{verbose}");
    assert!(verbose.contains("Exhibit A — README.md"), "{verbose}");
    assert!(verbose.contains("Looking around"), "{verbose}");
}

#[test]
fn dossier_lines_name_only_real_turn_facts() {
    let mut app = App::new("s", false);
    assert_eq!(app.dossier_lines(40), vec!["no turn yet".to_string()]);
    app.push(EntryRole::User, "fix it");
    app.append_reasoning_delta("Inspecting the file and running a check.");
    app.finish_reasoning();
    app.start_tool_call("c1", "read_file");
    app.append_tool_input("c1", r#"{"path":"src/lib.rs","start":1,"end":3}"#);
    app.finish_tool_call("c1", "ok", None);
    app.start_tool_call("c2", "edit_file");
    app.append_tool_input(
        "c2",
        r#"{"path":"src/lib.rs","old":"one","new":"two\nthree"}"#,
    );
    app.finish_tool_call("c2", "edited src/lib.rs", None);
    app.start_tool_call("c3", "run_command");
    app.append_tool_input("c3", r#"{"command":"cargo test"}"#);
    app.finish_tool_call("c3", "ok", None);
    app.push(EntryRole::Answer, "Done.");
    app.context_window_used = Some(40_000);
    app.context_window_size = Some(100_000);

    let joined = app.dossier_lines(80).join("\n");
    assert!(joined.contains("Turn · settled"), "{joined}");
    assert!(joined.contains("Work · 3 steps"), "{joined}");
    assert!(joined.contains("Files · 1 changed"), "{joined}");
    assert!(joined.contains("src/lib.rs +2 -1"), "{joined}");
    assert!(joined.contains("Checks · 1 passed"), "{joined}");
    assert!(joined.contains("Context · 40% · 40.0k/100.0k"), "{joined}");
    assert!(
        !joined.contains("Beliefs · 0"),
        "an absent section is omitted, not rendered as a zero: {joined}"
    );
}

#[test]
fn detail_and_dossier_preferences_persist_and_parse() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::new("s", false);
    app.config_path = dir.path().join("config.toml");
    assert!(app.set_detail_mode(DetailMode::Focus));
    assert!(app.set_dossier(true));
    let saved = crate::Config::load(&app.config_path).expect("preferences saved");
    let ui = saved.ui.expect("[ui] table");
    assert_eq!(ui.detail.as_deref(), Some("focus"));
    assert_eq!(ui.dossier, Some(true));

    assert!(matches!(
        parse_line("/focus"),
        Parsed::Detail(Some(DetailMode::Focus))
    ));
    assert!(matches!(
        parse_line("/detail calm"),
        Parsed::Detail(Some(DetailMode::Calm))
    ));
    assert!(matches!(parse_line("/dossier"), Parsed::Dossier(None)));
    assert!(matches!(
        parse_line("/dossier off"),
        Parsed::Dossier(Some(false))
    ));
}

#[test]
fn transcript_pager_includes_folded_bodies_and_details() {
    let mut app = App::new("s", false);
    app.push(EntryRole::User, "inspect");
    app.append_reasoning_delta("A private reasoning body.");
    app.finish_reasoning();
    app.start_tool_call("c1", "read_file");
    app.append_tool_input("c1", r#"{"path":"src/lib.rs"}"#);
    app.finish_tool_call("c1", "file contents here", None);
    app.push(EntryRole::Answer, "The answer.");
    let joined = app.transcript_pager_lines().join("\n");
    assert!(joined.contains("› inspect"), "{joined}");
    assert!(joined.contains("A private reasoning body."), "{joined}");
    assert!(joined.contains("file contents here"), "{joined}");
    assert!(joined.contains("◆ The answer."), "{joined}");
}

#[test]
fn a_drag_holds_its_passage_through_a_repeat() {
    let mut app = App::new("s", false);
    app.push(EntryRole::Answer, "alpha on the first long line of text");
    app.push(EntryRole::Answer, "omega on the second long line of text");
    app.set_viewport(20, 6);
    app.clamp_scroll();
    let rows = app.visual_rows_cached(20);
    let first = rows
        .iter()
        .position(|(_, line, _, _, _, _)| {
            line.spans.iter().any(|span| span.content.contains("alpha"))
        })
        .expect("alpha is drawn");
    let last = rows
        .iter()
        .position(|(_, line, _, _, _, _)| {
            line.spans.iter().any(|span| span.content.contains("omega"))
        })
        .expect("omega is drawn");
    app.begin_selection(first);
    app.extend_selection(last);
    let key = app.selection_key;

    // Re-wrapping at a different width changes the visual indices, but the
    // selection is keyed to the same content.
    app.set_viewport(45, 6);
    let rows = app.visual_rows_cached(45);
    app.sync_selection(&rows);
    assert_eq!(app.selection_key, key, "the anchor is content, not a row");
    let (start, end) = app.selection.expect("the drag is still active");
    let selected: String = rows[start..=end]
        .iter()
        .map(|(_, line, _, _, _, _)| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert!(selected.contains("alpha") && selected.contains("omega"));
}

#[test]
fn pointer_rows_map_through_the_transcript_origin() {
    let mut app = App::new("s", false);
    for index in 0..20 {
        app.push(EntryRole::Answer, format!("line {index:02}"));
    }
    app.set_viewport(40, 5);
    app.set_transcript_origin(1);
    app.scroll = 3;
    assert_eq!(app.visual_line_at_pointer(0), None, "above the transcript");
    assert_eq!(app.visual_line_at_pointer(1), Some(3));
    assert_eq!(app.visual_line_at_pointer(5), Some(7));
    assert_eq!(
        app.visual_line_at_pointer(6),
        None,
        "below the visible viewport"
    );
}

#[test]
fn compaction_card_shows_live_state_then_stats_summary_and_reveal_hint() {
    let mut app = App::new("s", false);
    let now = crate::session::now_ms();
    app.entries.push(Entry {
        role: EntryRole::Compaction,
        text: String::new(),
        at_ms: now,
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
        tool_detail: Some("summarizing 42 messages · keeping the last 2 exact".into()),
        tool_name: None,
        card: None,
        follow_ups: Vec::new(),
    });
    let live = visual_texts(&app, 96).join("\n");
    assert!(live.contains("Compacting ·"), "{live}");
    assert!(
        live.contains("summarizing 42 messages · keeping the last 2 exact"),
        "{live}"
    );
    assert!(app.animating() || !app.motion.enabled);

    let summary = "## Summary\n\n- fixed the redirect in `src/login.rs`\n- tests pass\n- line 4\n- line 5\n- line 6\n- line 7\n- line 8\n- line 9\n- line 10\n- line 11\n- line 12\n- line 13";
    let entry = app.entries.last_mut().unwrap();
    entry.live = false;
    entry.text = summary.to_string();
    entry.tool_detail = None;
    entry.stats = Some(compaction_stats(790_300, 3_100, false, false));
    entry.duration_ms = Some(1_200);
    entry.at_ms = now.saturating_sub(1_200);
    app.touch_visual();
    assert!(
        app.animating(),
        "fresh settle keeps the arrival pulse alive"
    );

    let visual = visual_texts(&app, 96).join("\n");
    assert!(
        visual.contains("Compaction · 790.3k in · 3.1k out"),
        "compaction header carries the two totals: {visual}"
    );
    assert!(visual.contains("fixed the redirect"), "{visual}");
    assert!(
        visual.contains("more lines · click or o to expand"),
        "{visual}"
    );
    let header = app
        .visual_lines(96)
        .iter()
        .find(|(role, _, header, _)| *role == EntryRole::Compaction && *header)
        .map(|(_, line, _, _)| line.to_string())
        .expect("compaction header");
    assert!(header.starts_with("Compaction ·"), "{header}");

    // `o` opens the newest compaction card when it is the newest card.
    assert!(app.toggle_latest_tool_card(), "o opens the compaction card");
    let opened = visual_texts(&app, 96).join("\n");
    assert!(
        !opened.contains("more lines · click or o to expand"),
        "{opened}"
    );
    assert!(
        opened.contains("line 13"),
        "the whole summary is visible: {opened}"
    );
    assert!(app.toggle_latest_tool_card());
    assert!(visual_texts(&app, 96).join("\n").contains("more lines"));
}

#[test]
fn a_resumed_compacted_session_opens_as_a_compaction_card() {
    let mut app = App::new("s", false);
    let mut session = Session::new("m");
    session.push(
        Role::System,
        "Compacted summary of 12 messages:\n\n## Decisions\n\n- keep `src/a.rs` untouched"
            .to_string(),
    );
    session.push(Role::User, "what next?");
    session.push(Role::Assistant, "next is the test");
    app.seed(&session);
    let card = app
        .entries
        .iter()
        .find(|entry| entry.role == EntryRole::Compaction)
        .expect("summary row becomes a compaction card");
    assert_eq!(card.stats.as_deref(), Some("12 messages summarised"));
    assert!(card.text.starts_with("## Decisions"), "{}", card.text);
    assert!(!card.live);
    let visual = visual_texts(&app, 96).join("\n");
    assert!(
        visual.contains("Compaction · 12 messages summarised"),
        "{visual}"
    );
    assert!(
        visual.contains("keep `src/a.rs` untouched") || visual.contains("keep src/a.rs untouched"),
        "{visual}"
    );
}

#[test]
fn compaction_stats_mark_estimates_with_a_tilde_and_agent_names_read_cleanly() {
    assert_eq!(
        compaction_stats(790_300, 3_100, false, false),
        "790.3k in · 3.1k out"
    );
    assert_eq!(
        compaction_stats(1_000, 400, true, false),
        "~1.0k in · 400 out"
    );
    assert_eq!(agent_display_name("general-purpose"), "General-purpose");
    assert_eq!(agent_display_name("explore"), "Explore");
    assert_eq!(agent_display_name(""), "Agent");
    assert_eq!(format_agent_duration(0), "0.1s");
    assert_eq!(format_agent_duration(4_200), "4.2s");
    assert_eq!(format_agent_duration(125_000), "2m 05s");
}

#[test]
fn export_checkpoint_and_vault_correct_do_not_drop_extra_words() {
    match parse_line("/export notes.md") {
        Parsed::Run(Verb::Export(args)) => assert_eq!(args.path.as_deref(), Some("notes.md")),
        other => panic!("{other:?}"),
    }
    match parse_line("/checkpoint before refactor") {
        Parsed::Run(Verb::Checkpoint(args)) => {
            assert_eq!(args.name.as_deref(), Some("before refactor"))
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        parse_line("/vault correct Port is now 9090"),
        Parsed::Usage(ref message) if message.contains("--summary") || message.contains("nothing to change")
    ));
    match parse_line("/vault correct Port --summary 9090") {
        Parsed::Run(Verb::Vault(args)) => match args.action {
            VaultCommand::Correct { name, summary, .. } => {
                assert_eq!(name, "Port");
                assert_eq!(summary.as_deref(), Some("9090"));
            }
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    }
}
