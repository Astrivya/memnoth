//! `/context ...` slash commands parse to the unified context verb and execute
//! through the same dispatcher the CLI uses.
//!
//! Bare `/context` still opens the context-window surface; a subcommand routes
//! to `Verb::Context`, so `/context search` and `mn context search` cannot
//! drift about arguments, defaults or output.

use memnoth::cli::{ContextArgs, ContextCommand, Verb};
use memnoth::commands;
use memnoth::context::AppContext;
use memnoth::tui::app::{Parsed, parse_line};
use std::path::PathBuf;

fn context(dir: &std::path::Path) -> AppContext {
    AppContext {
        root: dir.to_path_buf(),
        previous_root: None,
        added_roots: Vec::new(),
        trust_folder: false,
        home: dir.join("home"),
        vault_path: dir.join("home").join("vault.db"),
        namespace: "default".into(),
        graph_path: dir.join(".memnoth").join("graph.db"),
        sessions_dir: dir.join("home").join("sessions"),
        config_path: dir.join("home").join("config.toml"),
        exe_path: PathBuf::from("memnoth"),
        config: memnoth::context::Config::default(),
        json: false,
        quiet: true,
        progress_tx: None,
    }
}

fn temp_workspace(tag: &str) -> (PathBuf, AppContext) {
    let dir =
        std::env::temp_dir().join(format!("memnoth-tui-context-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".memnoth")).unwrap();
    let ctx = context(&dir);
    memnoth::vault::init(&ctx).unwrap();
    (dir, ctx)
}

#[test]
fn bare_context_keeps_the_overlay_and_subcommands_route_to_the_verb() {
    assert!(matches!(parse_line("/context"), Parsed::ContextOverlay));
    assert!(matches!(parse_line("/context help"), Parsed::Usage(_)));

    let Parsed::Run(Verb::Context(ContextArgs {
        action:
            ContextCommand::Search {
                query,
                scope,
                type_filter,
                as_of,
                limit,
            },
    })) = parse_line("/context search retry backoff --scope vault --type decision --limit 5")
    else {
        panic!("`/context search ...` must build Verb::Context::Search");
    };
    assert_eq!(query, vec!["retry".to_string(), "backoff".to_string()]);
    assert_eq!(scope, "vault");
    assert_eq!(type_filter.as_deref(), Some("decision"));
    assert_eq!(as_of, None);
    assert_eq!(limit, 5);

    let Parsed::Run(Verb::Context(ContextArgs {
        action: ContextCommand::Stale { name, scope, limit },
    })) = parse_line("/context stale")
    else {
        panic!("`/context stale` must build Verb::Context::Stale");
    };
    assert_eq!(name, None);
    assert_eq!(scope, None);
    assert_eq!(limit, 100);

    assert!(matches!(parse_line("/context search"), Parsed::Usage(_)));
    assert!(matches!(
        parse_line("/context nonsense"),
        Parsed::Unknown(_)
    ));

    let Parsed::Run(Verb::Context(ContextArgs {
        action: ContextCommand::Timeline { target, limit },
    })) = parse_line("/context timeline RetryPolicy --limit 5")
    else {
        panic!("`/context timeline ...` must build Verb::Context::Timeline");
    };
    assert_eq!(target, "RetryPolicy");
    assert_eq!(limit, 5);

    let Parsed::Run(Verb::Context(ContextArgs {
        action: ContextCommand::Diff { base, since_ms },
    })) = parse_line("/context diff --base origin/main --since-ms 0")
    else {
        panic!("`/context diff` must build Verb::Context::Diff");
    };
    assert_eq!(base.as_deref(), Some("origin/main"));
    assert_eq!(since_ms, Some(0));

    let Parsed::Run(Verb::Context(ContextArgs {
        action: ContextCommand::Distill { session, apply },
    })) = parse_line("/context distill --session main --apply")
    else {
        panic!("`/context distill` must build Verb::Context::Distill");
    };
    assert_eq!(session.as_deref(), Some("main"));
    assert!(apply);

    let Parsed::Run(Verb::Handoff(handoff)) =
        parse_line("/handoff retry backoff --budget 300 --output out.md")
    else {
        panic!("`/handoff <task>` must build Verb::Handoff");
    };
    assert_eq!(
        handoff.task,
        vec!["retry".to_string(), "backoff".to_string()]
    );
    assert_eq!(handoff.budget, 300);
    assert_eq!(handoff.output.as_deref(), Some("out.md"));
    let Parsed::Run(Verb::Handoff(bare)) = parse_line("/handoff") else {
        panic!("bare `/handoff` keeps the bundle path");
    };
    assert!(bare.task.is_empty());
    assert!(matches!(
        parse_line("/handoff retry --budget nope"),
        Parsed::Usage(_)
    ));
    assert!(matches!(
        parse_line("/context diff --since-ms nope"),
        Parsed::Usage(_)
    ));
}

#[test]
fn context_slash_commands_execute_through_the_shared_dispatcher() {
    let (dir, ctx) = temp_workspace("execute");

    let Parsed::Run(remember_verb) = parse_line(
        "/context remember decision retries capped at 3 --name RetryPolicy --scope payments",
    ) else {
        panic!("remember must parse");
    };
    let remembered = commands::execute(&ctx, &remember_verb).expect("remember runs");
    assert_eq!(remembered.command, "context.remember");
    assert_eq!(remembered.data["scope"], "payments");

    let Parsed::Run(search_verb) = parse_line("/context search RetryPolicy --scope vault") else {
        panic!("search must parse");
    };
    let searched = commands::execute(&ctx, &search_verb).expect("search runs");
    assert_eq!(searched.command, "context.search");
    assert!(!searched.data["results"].as_array().unwrap().is_empty());
    assert!(searched.text.contains("context search"));
    assert!(searched.text.contains("vault://entity/"));
    assert_eq!(searched.data["results"][0]["citation"], "vault://entity/1");

    let Parsed::Run(explain_verb) = parse_line("/context explain RetryPolicy") else {
        panic!("explain must parse");
    };
    let explained = commands::execute(&ctx, &explain_verb).expect("explain runs");
    assert_eq!(explained.command, "context.explain");
    assert_eq!(explained.data["kind"], "belief");
    assert!(explained.text.contains("RetryPolicy"));

    let Parsed::Run(pack_verb) = parse_line("/context pack retries --budget 400 --scope vault")
    else {
        panic!("pack must parse");
    };
    let packed = commands::execute(&ctx, &pack_verb).expect("pack runs");
    assert_eq!(packed.command, "context.pack");
    assert_eq!(packed.data["budget_tokens"], 400);
    assert!(packed.text.contains("context pack"));

    let Parsed::Run(stale_verb) = parse_line("/context stale") else {
        panic!("stale must parse");
    };
    let stale = commands::execute(&ctx, &stale_verb).expect("stale runs");
    assert_eq!(stale.command, "context.stale");
    assert!(stale.data["stale"].is_array());
    assert!(stale.text.contains("context stale"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn context_slash_rejects_invalid_kind_and_the_shared_verb_still_validates() {
    // The parser refuses an unknown kind with a usage line...
    assert!(matches!(
        parse_line("/context remember rumor something"),
        Parsed::Usage(_)
    ));
    // ...and a verb built directly (the CLI path) is validated by the one
    // implementation in `context::unified`, never by a second list.
    let (dir, ctx) = temp_workspace("validate");
    let verb = Verb::Context(ContextArgs {
        action: ContextCommand::Remember {
            kind: "rumor".to_string(),
            text: vec!["something".to_string()],
            name: None,
            scope: "workspace".to_string(),
            confidence: None,
        },
    });
    let error = commands::execute(&ctx, &verb).expect_err("invalid kind must fail");
    assert_eq!(error.code, 2);
    assert!(error.message.contains("unknown context kind"));
    let _ = std::fs::remove_dir_all(&dir);
}
