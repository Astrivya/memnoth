//! `mn help` is a real verb, not clap's builtin, because `--all` must list the
//! hidden surface from the registry. These tests pin the three forms and the
//! failure path.

use std::process::Command;

use clap::CommandFactory;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_memnoth")
}

fn run(args: &[&str]) -> std::process::Output {
    Command::new(binary())
        .args(args)
        .env(
            "MEMNOTH_HOME",
            std::env::temp_dir().join("memnoth-help-test"),
        )
        .output()
        .expect("run memnoth")
}

fn stdout(out: &std::process::Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn bare_help_renders_the_usage_and_a_verb() {
    let out = run(&["help"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout(&out);
    assert!(text.contains("Usage:"), "summary must show usage:\n{text}");
    assert!(
        text.contains("vault"),
        "summary must name a real verb:\n{text}"
    );
    assert!(
        text.contains("Features ("),
        "summary must also list the feature tranche:\n{text}"
    );
}

#[test]
fn dash_help_lists_the_features_section() {
    let out = run(&["--help"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout(&out);
    assert!(
        text.contains("Commands:"),
        "must lead with Commands:\n{text}"
    );
    assert!(
        text.contains("Features (312):"),
        "must list the tranche under Features:\n{text}"
    );
    assert!(
        text.contains("org-hierarchy"),
        "a tranche verb must be discoverable without knowing help --all:\n{text}"
    );
}

#[test]
fn help_for_one_verb_renders_that_verbs_help() {
    let out = run(&["help", "version"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout(&out);
    assert!(text.contains("version"), "must describe version:\n{text}");
    assert!(
        text.contains("--json"),
        "the verb's own flags must appear:\n{text}"
    );
}

#[test]
fn all_lists_every_verb_including_hidden_ones() {
    let out = run(&["help", "--all"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = stdout(&out);
    // A public verb, a hidden-by-decision verb, and the count line.
    for expected in [
        "memnoth vault",
        "memnoth watch",
        "Every verb this build accepts",
    ] {
        assert!(text.contains(expected), "missing {expected:?}:\n{text}");
    }
    let listed = text
        .lines()
        .filter(|line| line.trim_start().starts_with("memnoth "))
        .count();
    assert!(listed >= 30, "expected the whole surface, listed {listed}");
    // The `(hidden)` marker follows clap visibility, not the registry's
    // slash flag: a feature verb visible in `--help` carries no marker, a
    // P0 receipt kernel hidden from clap does, and a core verb does not.
    // Match the whole `memnoth <path>` line so a longer path sharing the
    // prefix cannot stand in for the exact one.
    let line_for = |verb: &str| {
        let prefix = format!("memnoth {verb}");
        text.lines()
            .map(str::trim_start)
            .find(|line| {
                line.strip_prefix(&prefix)
                    .is_some_and(|rest| rest.is_empty() || rest == "  (hidden)")
            })
            .unwrap_or_else(|| panic!("help --all must list {verb}:\n{text}"))
    };
    assert_eq!(line_for("ambient-consent"), "memnoth ambient-consent");
    assert_eq!(line_for("claim-gate"), "memnoth claim-gate  (hidden)");
    // The registry lists `vault` only through its sub-paths, so the bare
    // core line is `vault status`.
    assert_eq!(line_for("vault status"), "memnoth vault status");
}

#[test]
fn twelve_core_verbs_head_the_help_and_tranche_verbs_follow_as_features() {
    // Rendering the top-level help builds the whole clap tree; on the default
    // test-thread stack that overflows (the same reason registry_parity runs
    // on a large-stack thread).
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(twelve_core_verbs_head_the_help_and_tranche_verbs_follow_as_features_inner)
        .expect("failed to spawn large-stack test thread")
        .join()
        .expect("test thread panicked");
}

fn twelve_core_verbs_head_the_help_and_tranche_verbs_follow_as_features_inner() {
    let command = memnoth::cli::Cli::command();
    let mut core: Vec<String> = Vec::new();
    let mut features: Vec<String> = Vec::new();
    for verb in command.get_subcommands() {
        if verb.is_hide_set() {
            continue;
        }
        if verb.get_display_order() >= memnoth::cli::FEATURES_DISPLAY_ORDER {
            features.push(verb.get_name().to_string());
        } else {
            core.push(verb.get_name().to_string());
        }
    }
    core.sort();
    features.sort();
    // D7 / W2-02: the core surface is exactly twelve verbs, unchanged. They
    // head the help under `Commands:`; `budget` and `trust` are real commands
    // (they keep working and appear in `help --all`), but they are advanced,
    // not part of the twelve, and they stay hidden.
    let expected = [
        "ask",
        "auth",
        "completion",
        "config",
        "doctor",
        "kg",
        "mcp",
        "session",
        "skills",
        "update",
        "vault",
        "version",
    ];
    assert_eq!(
        core, expected,
        "the core surface is twelve verbs; they head the help"
    );
    // The wiring-wave tranche (F/HA/MC kernels from `org-hierarchy` onward)
    // is visible under `Features:` so a user can discover it by browsing
    // instead of knowing a name in advance. 312 verbs carry the features
    // display order today; the five hidden receipt kernels below are not
    // among them.
    assert_eq!(
        features.len(),
        312,
        "tranche feature count changed; update this pin deliberately"
    );
    assert!(
        features.contains(&"org-hierarchy".to_string()),
        "the first tranche verb must be listed as a feature"
    );

    // Five receipt kernels are evidence checkers over caller-supplied JSON,
    // not browsable features: they stay hidden from --help (and still parse,
    // and still appear in `help --all`).
    for kernel in [
        "claim-gate",
        "identity-denial",
        "billing-authority",
        "mcp-audience",
        "team-routing-check",
    ] {
        let verb = command
            .find_subcommand(kernel)
            .unwrap_or_else(|| panic!("{kernel} must still parse"));
        assert!(
            verb.is_hide_set(),
            "{kernel} is a receipt kernel and must stay hidden"
        );
        assert!(
            !features.contains(&kernel.to_string()),
            "{kernel} must not be listed as a feature"
        );
    }

    // The other receipt kernels are browsable features like the rest of the
    // tranche: visible in --help under Features.
    for kernel in [
        "device-approval-receipt",
        "credential-confinement-receipt",
        "scim-org-scope-receipt",
        "session-pk-receipt",
        "paid-window-receipt",
        "audit-dual-write-receipt",
        "money-leak-receipt",
        "erasure-receipt",
        "shelf-diff",
        "staged-restore",
        "corruption-fixture",
    ] {
        assert!(
            features.contains(&kernel.to_string()),
            "{kernel} must be listed as a feature"
        );
    }

    // The rendered top-level help carries both sections, core first, and
    // names every feature verb.
    let rendered = memnoth::cli::root_command().render_help().to_string();
    let commands_at = rendered
        .find("Commands:")
        .expect("help must have a Commands section");
    let features_at = rendered
        .find("Features (312):")
        .expect("help must have a Features section");
    assert!(
        commands_at < features_at,
        "Commands must precede Features:\n{rendered}"
    );
    for name in &features {
        assert!(
            rendered.contains(name),
            "rendered help must name feature verb {name}"
        );
    }

    let skills = command.find_subcommand("skills").expect("skills is public");
    assert!(
        skills.get_all_aliases().any(|alias| alias == "skill"),
        "the old spelling must keep working"
    );
}

#[test]
fn an_unknown_verb_is_not_found_and_names_help_all() {
    let out = run(&["help", "nonsense"]);
    assert_eq!(out.status.code(), Some(4), "{}", stdout(&out));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("nonsense"), "{err}");
    assert!(err.contains("help --all"), "{err}");
}
