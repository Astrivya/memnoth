use super::*;

#[test]
fn slash_setup_points_at_a_terminal_and_keeps_the_typed_options() {
    for (line, command) in [
        ("/setup", "run: memnoth setup"),
        ("/setup --yes", "run: memnoth setup --yes"),
        ("/setup --dry-run", "run: memnoth setup --dry-run"),
        (
            "/setup --skip mcp,auth",
            "run: memnoth setup --skip mcp,auth",
        ),
    ] {
        let Parsed::Info(message) = parse_line(line) else {
            panic!("`{line}` would wait for answers the session cannot give it");
        };
        assert!(message.ends_with(command), "{message}");
    }
}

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
