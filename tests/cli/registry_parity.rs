//! The registry and the binary must describe the same verbs.
//!
//! `AGENTS.md` §3 says nothing may hard-code a second list, and until Phase 2
//! `src/cli.rs` is the source of truth. This test is what keeps the second list
//! (`build_p0_registry`) honest while Phase 2 lands: every verb clap parses must
//! have a row, and every row must name a verb clap parses. A row for a verb that
//! does not exist is the same defect as a verb with no row — both make `mn docs`
//! and the completions describe a product that is not there.
//!
//! `help` is not exempt any more: the builtin help subcommand is disabled and
//! `Verb::Help` is a real command, so it must have a row like every other verb.

use clap::{CommandFactory, Parser};
use memnoth::cli::Cli;

/// Top-level verb names the binary actually parses.
fn cli_verbs() -> Vec<String> {
    Cli::command()
        .get_subcommands()
        .map(|verb| verb.get_name().to_string())
        .collect()
}

/// Top-level verb names the registry would project into clap.
fn registry_verbs() -> Vec<String> {
    memnoth_command::build_p0_registry()
        .build()
        .build_clap()
        .get_subcommands()
        .map(|verb| verb.get_name().to_string())
        .collect()
}

#[test]
fn every_verb_the_binary_parses_has_a_registry_row() {
    // `build_clap()` and dropping the resulting command tree recurse deeper
    // than the default test-thread stack allows. Run the body on a large-stack
    // thread; `join().expect` still propagates any panic to fail the test.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let parsed = cli_verbs();
            let registered = registry_verbs();
            let missing: Vec<&String> = parsed
                .iter()
                .filter(|verb| !registered.contains(verb))
                .collect();
            assert!(
                missing.is_empty(),
                "these verbs parse but have no CommandSpec: {missing:?}"
            );
        })
        .expect("failed to spawn large-stack test thread")
        .join()
        .expect("test thread panicked");
}

#[test]
fn readme_command_examples_use_real_verbs() {
    use std::fs;
    use std::path::Path;

    // Commands in fenced README blocks must name a verb the binary accepts.
    // Bare `mn` / `memnoth` starts an interactive session and has no verb.
    const ALLOWED: &[(&str, &str)] = &[];
    let readme = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"))
        .expect("read repository README.md");
    let verbs = cli_verbs();
    let mut in_fence = false;
    let mut checked = 0usize;
    let mut stale = Vec::new();
    for line in readme.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            continue;
        }
        let Some(rest) = line
            .trim()
            .strip_prefix("mn ")
            .or_else(|| line.trim().strip_prefix("memnoth "))
        else {
            continue;
        };
        let verb = rest.split_whitespace().next().unwrap_or_default();
        if verb.is_empty()
            || verb.starts_with('<')
            || verb.starts_with('#')
            || ALLOWED.iter().any(|(name, _)| *name == verb)
        {
            continue;
        }
        checked += 1;
        if !verbs.iter().any(|known| known == verb) {
            stale.push(format!("{} (unknown verb {verb:?})", line.trim()));
        }
    }
    assert!(checked > 0, "no README command examples were checked");
    assert!(
        stale.is_empty(),
        "README examples with nonexistent first-level verbs: {stale:#?}"
    );
}

#[test]
fn every_registry_row_names_a_verb_the_binary_parses() {
    // See the note above: `build_clap()` needs a larger stack than the test
    // harness gives by default, and `join().expect` preserves panic behavior.
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let parsed = cli_verbs();
            let projected = registry_verbs();
            let stray: Vec<&String> = projected
                .iter()
                .filter(|verb| !parsed.contains(verb))
                .collect();
            assert!(
                stray.is_empty(),
                "these registry rows name no verb in src/cli.rs: {stray:?}"
            );
        })
        .expect("failed to spawn large-stack test thread")
        .join()
        .expect("test thread panicked");
}

/// Every destructive verb carries `--dry-run` and `--yes` and refuses to
/// prompt when stdin is not a terminal. Audited verbs: `keys revoke`,
/// `skill remove`, `worktree clean`, `teams remove-member`,
/// `org remove-member`, `uninstall`.
#[test]
fn destructive_verbs_have_dry_run_and_yes() {
    let registry = memnoth_command::build_p0_registry().build();
    // The verb is `skills` (plural) in src/cli.rs; the registry row has
    // always used that name, so the test must too.
    let destructive = [
        ("keys", "revoke"),
        ("skills", "remove"),
        ("worktree", "clean"),
        ("teams", "remove-member"),
        ("org", "remove-member"),
    ];

    for (verb, sub) in destructive {
        let found = registry
            .all()
            .find(|spec| spec.cli_path == vec![verb.to_string(), sub.to_string()]);
        let spec = found.unwrap_or_else(|| {
            let paths: Vec<_> = registry
                .all()
                .map(|s| s.cli_path.join(" "))
                .filter(|p| p.starts_with(verb))
                .collect();
            panic!("destructive verb {verb} {sub} missing from registry; have: {paths:?}")
        });
        assert!(
            spec.slash.params.iter().any(|p| p.name == "dry_run"),
            "{verb} {sub} missing --dry-run param"
        );
        assert!(
            spec.slash.params.iter().any(|p| p.name == "yes"),
            "{verb} {sub} missing --yes param"
        );
    }

    // `uninstall` is a top-level verb
    let uninstall = registry
        .all()
        .find(|spec| spec.cli_path == vec!["uninstall".to_string()])
        .expect("uninstall missing from registry");
    assert!(
        uninstall.slash.params.iter().any(|p| p.name == "dry_run"),
        "uninstall missing --dry-run param"
    );
    assert!(
        uninstall.slash.params.iter().any(|p| p.name == "yes"),
        "uninstall missing --yes param"
    );
}

/// Every registry command resolves to a `Verb` the binary parses — walking
/// the full registry surface without arguments never reaches `Parsed::Unknown`.
#[test]
fn registry_walk_resolves_every_command() {
    let registry = memnoth_command::build_p0_registry().build();
    let mut unknown = Vec::new();
    for spec in registry.all() {
        if spec.slash.hidden {
            continue;
        }
        let path = spec.cli_path.join(" ");
        let parsed = memnoth::tui::app::parse_line(&path);
        match parsed {
            memnoth::tui::app::Parsed::Unknown(_) => unknown.push(path),
            memnoth::tui::app::Parsed::Help => {} // help is a real command
            _ => {}
        }
    }
    assert!(
        unknown.is_empty(),
        "registry commands that do not parse: {unknown:?}"
    );
}

/// Split one rendered command example into shell-like words: single and double
/// quotes group text, backslash escapes the next character outside quotes, and
/// backticks/dollar signs are ordinary characters here.
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some('\'') => word.push(ch),
            Some(_) if ch == '\\' => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            Some(_) => word.push(ch),
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch == '\\' => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
            }
            None if ch.is_whitespace() => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            None => word.push(ch),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

fn clap_at<'a>(mut cmd: &'a clap::Command, path: &[String]) -> Option<&'a clap::Command> {
    for segment in path {
        cmd = cmd
            .get_subcommands()
            .find(|sub| sub.get_name() == segment.as_str())?;
    }
    Some(cmd)
}

#[test]
fn command_reference_matches_the_program() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let root = Cli::command();
            let registry = memnoth_command::build_p0_registry().build();
            let global_long: Vec<String> = root
                .get_arguments()
                .filter_map(|arg| arg.get_long().map(str::to_string))
                .collect();
            let mut missing_paths = Vec::new();
            let mut missing_options = Vec::new();
            let mut bad_examples = Vec::new();
            for spec in registry.all() {
                if spec.cli_path.is_empty() {
                    continue;
                }
                let Some(command) = clap_at(&root, &spec.cli_path) else {
                    missing_paths.push(spec.cli_path.join(" "));
                    continue;
                };
                for param in spec.slash.params.iter().filter(|p| !p.hidden) {
                    if param.positional {
                        continue;
                    }
                    let long = param
                        .long
                        .clone()
                        .unwrap_or_else(|| param.name.replace('_', "-"));
                    let exists = command
                        .get_arguments()
                        .any(|arg| arg.get_long() == Some(long.as_str()))
                        || global_long.contains(&long);
                    if !exists {
                        missing_options.push(format!("{} --{}", spec.cli_path.join(" "), long));
                    }
                }
                for example in &spec.slash.examples {
                    let mut words = vec!["memnoth".to_string()];
                    words.extend(shell_words(example));
                    if let Err(error) = Cli::try_parse_from(&words) {
                        bad_examples.push(format!("{example}: {error}"));
                    }
                }
            }
            assert!(
                missing_paths.is_empty(),
                "reference commands not in clap: {missing_paths:?}"
            );
            assert!(
                missing_options.is_empty(),
                "reference options not in clap: {missing_options:?}"
            );
            assert!(
                bad_examples.is_empty(),
                "reference examples that fail to parse: {bad_examples:#?}"
            );
        })
        .expect("failed to spawn large-stack test thread")
        .join()
        .expect("test thread panicked");
}
