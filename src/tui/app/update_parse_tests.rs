use super::*;

#[test]
fn slash_update_parses_check_channel_version_and_no_verify() {
    let Parsed::Run(Verb::Update(args)) = parse_line("/update check") else {
        panic!("`/update check` must parse to an update verb");
    };
    assert!(args.check);

    let Parsed::Run(Verb::Update(args)) = parse_line("/update --version 0.2.0 --no-verify") else {
        panic!("`/update --version …` must parse to an update verb");
    };
    assert_eq!(args.version.as_deref(), Some("0.2.0"));
    assert!(args.no_verify);

    let Parsed::Run(Verb::Update(args)) = parse_line("/update --channel beta") else {
        panic!("`/update --channel beta` must parse to an update verb");
    };
    assert_eq!(args.channel.as_deref(), Some("beta"));
    assert!(!args.check);
}

#[test]
fn slash_sync_runs_the_word_that_was_typed() {
    use crate::cli::SyncTopCommand;

    let encrypted = |line: &str| match parse_line(line) {
        Parsed::Run(Verb::Sync(args)) => args.action,
        other => panic!("`{line}` must run `mn sync`, not {other:?}"),
    };
    assert!(matches!(encrypted("/sync pause"), SyncTopCommand::Pause(_)));
    assert!(matches!(
        encrypted("/sync status --deep"),
        SyncTopCommand::Status(args) if args.deep
    ));
    assert!(matches!(
        encrypted("/sync conflicts"),
        SyncTopCommand::Conflicts(_)
    ));

    // The bare command still sends sessions.
    for (line, dry) in [("/sync", false), ("/sync --dry-run", true)] {
        let Parsed::Run(Verb::Cloud(args)) = parse_line(line) else {
            panic!("`{line}` must run `mn cloud sync`");
        };
        assert!(matches!(args.action, CloudCommand::Sync(sync) if sync.dry_run == dry));
    }

    // A typo is refused. It used to start a sync.
    for line in ["/sync puase", "/sync pause please", "/sync --dry-rnu"] {
        assert!(matches!(parse_line(line), Parsed::Usage(_)), "{line}");
    }
}

#[test]
fn slash_sync_sends_vault_replacing_commands_to_a_terminal_without_the_phrase() {
    for line in [
        "/sync now --phrase secret-words",
        "/sync restore --phrase=secret-words",
    ] {
        let Parsed::Info(message) = parse_line(line) else {
            panic!("`{line}` must not replace the vault under an open session");
        };
        assert!(message.contains("quit first"), "{message}");
        assert!(!message.contains("secret"), "{message}");
    }
}
