use super::*;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn host(client: &str, registered: bool, ok: bool) -> HostRow {
    HostRow {
        client: client.into(),
        registered,
        ok,
        detail: if registered {
            "registered (local stdio)".into()
        } else {
            "no `memnoth` entry".into()
        },
        path: format!("/home/u/{client}.json"),
        transport: registered.then_some("stdio"),
        scope: Some("user"),
        enabled: None,
    }
}

fn frame_text(overlay: &mut McpsOverlay, app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| overlay.render(frame, frame.area(), app))
        .expect("draw");
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_second_memnoth_entry_is_surfaced_as_a_collision() {
    let overlay = McpsOverlay {
        servers: vec![
            DiscoveredServer {
                name: "memnoth".into(),
                host: "cursor".into(),
                enabled: Some(true),
            },
            DiscoveredServer {
                name: "memnoth-dev".into(),
                host: "cursor".into(),
                enabled: None,
            },
            DiscoveredServer {
                name: "github".into(),
                host: "cursor".into(),
                enabled: None,
            },
        ],
        ..Default::default()
    };
    assert_eq!(overlay.collisions("cursor"), ["memnoth-dev"]);
    assert!(overlay.collisions("claude").is_empty());
}

#[test]
fn a_probe_is_shown_only_after_it_ran() {
    let mut overlay = McpsOverlay::default();
    assert!(overlay.probe_field("cursor").is_none());
    overlay.probes.insert(
        "cursor".to_string(),
        HostLaunch {
            client: "cursor".to_string(),
            path: "/home/u/.cursor/mcp.json".to_string(),
            command: "memnoth mcp serve".to_string(),
            started: true,
            initialized: true,
            tool_count: 22,
            tools_list_ok: true,
            probed_at_ms: None,
            protocol: Some("2026-07-28".to_string()),
            server_version: Some("9.9.9".to_string()),
            read_only: Some(true),
            detail: "initialize answered".to_string(),
        },
    );
    let (_, value) = overlay.probe_field("cursor").expect("probe row");
    assert!(value.contains("ok"), "{value}");
    assert!(value.contains("2026-07-28"), "{value}");
    assert!(value.contains("v9.9.9"), "{value}");
    assert!(value.contains("22 tools"), "{value}");
    assert!(value.contains("read-only"), "{value}");
}

#[test]
fn tab_labels_are_truthful_about_what_memnoth_can_do() {
    // Three surfaces: connect hosts first, one server browser, live tail.
    assert_eq!(Tab::ALL, [Tab::Hosts, Tab::Servers, Tab::Live]);
    assert_eq!(Tab::Hosts.label(), "Hosts");
    assert_eq!(Tab::Servers.label(), "Servers");
    assert_eq!(Tab::Live.label(), "Live");
    assert_eq!(Tab::ALL[0], Tab::Hosts, "Hosts is the first tab");
    assert_eq!(McpsOverlay::default().tab, Tab::Hosts, "and the default");
    assert!(!Tab::ALL.iter().any(|t| t.label().contains("Installed")));
}

#[test]
fn every_catalog_entry_is_sourced_and_has_a_transport() {
    let mut names = std::collections::BTreeSet::new();
    for entry in CATALOG {
        assert!(names.insert(entry.name), "duplicate {}", entry.name);
        assert!(
            entry.docs.starts_with("https://"),
            "{} has no source URL",
            entry.name
        );
        if let Some(setup) = entry.setup {
            assert!(
                !setup.trim().is_empty(),
                "{} has an empty setup",
                entry.name
            );
        }
        assert!(
            !entry.note.trim().is_empty(),
            "{} has no caveat",
            entry.name
        );
        // Keywords are keyed by exact name with a silent `_ => &[]`
        // fallback, so a renamed row loses its search words without a
        // failure. This pin makes that loud instead.
        assert!(
            !catalog_keywords(entry.name).is_empty(),
            "{} has no search keywords",
            entry.name
        );
    }
    assert!(CATALOG.len() >= 12, "the catalog lost entries");
}

#[test]
fn catalog_detail_names_its_source_and_says_it_is_unscanned() {
    let overlay = McpsOverlay {
        tab: Tab::Servers,
        ..Default::default()
    };
    let detail = overlay.detail();
    assert!(detail.contains("Docs: https://"), "{detail}");
    assert!(detail.contains("not scanned"), "{detail}");
    assert!(detail.contains("Install: http https://"), "{detail}");
    assert!(detail.contains("installable"), "{detail}");
}

#[test]
fn wired_rows_report_registration_without_a_placebo_toggle() {
    let mut overlay = McpsOverlay {
        tab: Tab::Servers,
        server_filter: ServerFilter::InHosts,
        servers: vec![DiscoveredServer {
            name: "context7".into(),
            host: "claude".into(),
            enabled: Some(true),
        }],
        ..Default::default()
    };
    assert_eq!(overlay.rows(), vec!["context7"]);
    assert_eq!(overlay.local_state("context7", true), "on");
    let detail = overlay.detail();
    assert!(
        detail.contains("Found in claude. Memnoth did not install it."),
        "{detail}"
    );
    assert!(
        detail.contains("t switches these host configs"),
        "the agent copy and host config switches are distinct: {detail}"
    );
    // Space flips the agent's own copy; it does not pretend to be a host switch.
    overlay.space();
    assert!(
        overlay.note.is_some() || overlay.outcome.is_some(),
        "space acts on the agent copy and reports what it did"
    );
}

#[test]
fn hosts_tab_reports_linked_and_offers_only_detected_hosts() {
    let overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![host("claude", true, true)],
        detected: Some(vec!["claude".into(), "cursor".into()]),
        ..Default::default()
    };
    // Every supported host is listed now; detection greys a row instead
    // of dropping it (its snippet is the point of showing it).
    let all: Vec<&str> = ClientKind::ALL.iter().map(|kind| kind.name()).collect();
    assert_eq!(overlay.rows(), all);
    assert_eq!(overlay.host_state("claude"), "linked");
    assert_eq!(overlay.host_state("cursor"), "unknown");
    assert_eq!(overlay.host_connect_state("claude"), "connected");
    assert_eq!(overlay.host_connect_state("cursor"), "absent");
    assert_eq!(overlay.host_detected("zed"), Some(false));
    let detail = overlay.detail();
    assert!(detail.contains("State: connected"), "{detail}");
    assert!(
        detail.contains("mn mcp add --local --profile code --clients claude"),
        "{detail}"
    );
    assert!(detail.contains("Restart:"), "{detail}");
}

#[test]
fn hosts_without_detection_say_so_instead_of_none_installed() {
    let overlay = McpsOverlay {
        tab: Tab::Hosts,
        detected: None,
        query: "zzz".into(),
        ..Default::default()
    };
    assert_eq!(overlay.detail(), "No host applications match.");
    let empty = McpsOverlay {
        tab: Tab::Hosts,
        detected: None,
        ..Default::default()
    };
    assert!(empty.hosts_empty_line().contains("unavailable"));
}

#[test]
fn a_project_config_is_labelled_project_scope() {
    let mut overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![HostRow {
            client: "opencode".into(),
            registered: true,
            ok: true,
            detail: "registered (local stdio)".into(),
            path: "/work/memnoth/opencode.json".into(),
            transport: Some("stdio"),
            scope: Some("project"),
            enabled: Some(true),
        }],
        ..Default::default()
    };
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| row == "opencode")
        .unwrap();
    let detail = overlay.detail();
    assert!(detail.contains("project scope"), "{detail}");
    assert!(detail.contains("coding agent"), "{detail}");
}

#[test]
fn hosts_tab_hides_hosts_that_are_not_on_this_machine() {
    // Changed with the per-host journey: an undetected host is kept
    // visible (greyed, snippet in flight) rather than hidden.
    let overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![host("claude", true, true), host("cursor", false, true)],
        detected: Some(vec!["cursor".into()]),
        ..Default::default()
    };
    assert_eq!(overlay.rows().len(), ClientKind::ALL.len());
    assert!(overlay.rows().iter().any(|row| row == "claude"));
    assert_eq!(overlay.host_detected("claude"), Some(false));
    assert_eq!(overlay.host_detected("cursor"), Some(true));
    assert_eq!(overlay.host_connect_state("cursor"), "absent");
}

#[test]
fn connect_state_names_a_missing_binary_broken() {
    let status = crate::mcp::clients::ClientStatus {
        client: "cursor".into(),
        path: "/home/u/.cursor/mcp.json".into(),
        present: true,
        registered: true,
        found: true,
        ok: true,
        detail: "registered (local stdio)".into(),
    };
    let stale = Registration {
        transport: ClientTransport::Stdio,
        url: None,
        authorized: false,
        command: Some("gone-binary".into()),
        command_exists: false,
        vault: None,
        vault_exists: None,
        enabled: None,
    };
    assert_eq!(connect_state_of(&status, Some(&stale)), "broken");
    let stale_vault = Registration {
        command_exists: true,
        vault_exists: Some(false),
        ..stale
    };
    assert_eq!(connect_state_of(&status, Some(&stale_vault)), "broken");
    let live = Registration {
        command_exists: true,
        vault_exists: Some(true),
        ..stale_vault
    };
    assert_eq!(connect_state_of(&status, Some(&live)), "connected");
}

#[test]
fn verify_status_text_reports_the_handshake_and_names_skew() {
    let verify = crate::mcp::HostVerify {
        client: "cursor".into(),
        ok: true,
        tool_count: 20,
        elapsed_ms: 42,
        server_version: Some("0.2.8".into()),
        detail: "initialize answered · 20 tools".into(),
    };
    assert_eq!(
        verify_status_text(&verify, "0.2.8"),
        "✓ 20 tools · 42ms · server 0.2.8"
    );
    let skewed = crate::mcp::HostVerify {
        server_version: Some("0.2.7".into()),
        ..verify.clone()
    };
    assert_eq!(
        verify_status_text(&skewed, "0.2.8"),
        "✓ 20 tools · 42ms · version skew: server 0.2.7 vs cli 0.2.8"
    );
    let failed = crate::mcp::HostVerify {
        ok: false,
        tool_count: 0,
        server_version: None,
        detail: "did not answer within 5s\nextra noise".into(),
        ..verify
    };
    assert_eq!(
        verify_status_text(&failed, "0.2.8"),
        "✗ did not answer within 5s"
    );
}

#[test]
fn scope_toggle_on_a_global_only_host_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = agent_context(dir.path());
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Hosts,
        ctx: Some(ctx),
        detected: Some(vec!["claude".into()]),
        ..Default::default()
    };
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| row == "claude")
        .unwrap();
    overlay.toggle_host_scope_selected();
    assert_eq!(overlay.note.as_deref(), Some("global only for claude"));
}

#[test]
fn scope_toggle_moves_a_vscode_registration_to_user_scope() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let ctx = agent_context(dir.path());
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Hosts,
        ctx: Some(ctx.clone()),
        detected: Some(vec!["vscode".into()]),
        ..Default::default()
    };
    // Connect at the default (project) scope first.
    overlay.register_host("vscode", &ctx, Some(home.clone()));
    let project = dir.path().join(".vscode").join("mcp.json");
    let at_project: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
    assert!(at_project["servers"]["memnoth"].is_object(), "{at_project}");
    assert_eq!(
        at_project["servers"]["memnoth"]["env"]["MEMNOTH_MCP_PROFILE"],
        "code"
    );
    overlay.toggle_host_scope("vscode", &ctx, Some(home.clone()));
    assert!(!overlay.host_project_pref("vscode"));
    let at_project: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
    assert!(
        at_project["servers"]["memnoth"].is_null(),
        "the project copy moved away: {at_project}"
    );
    let user_path = ClientKind::VSCode.config_path_for(&home, None);
    let at_user: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&user_path).unwrap()).unwrap();
    assert!(at_user["servers"]["memnoth"].is_object(), "{at_user}");
    assert_eq!(
        at_user["servers"]["memnoth"]["env"]["MEMNOTH_MCP_PROFILE"],
        "code"
    );
}

#[test]
fn opencode_connects_moves_scope_and_disconnects_through_the_connect_tab() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let ctx = agent_context(dir.path());
    let project = dir.path().join("opencode.json");
    std::fs::write(
        &project,
        serde_json::to_string_pretty(&serde_json::json!({
            "mcp": {
                "other": {"type": "local", "command": ["node", "peer.js"]}
            }
        }))
        .unwrap(),
    )
    .unwrap();
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Hosts,
        ctx: Some(ctx.clone()),
        detected: Some(vec!["opencode".into()]),
        ..Default::default()
    };

    overlay.register_host("opencode", &ctx, Some(home.clone()));
    let outcome = overlay
        .outcome
        .as_ref()
        .expect("connect reports an outcome");
    assert!(outcome.ok, "{:?}", outcome.title);
    assert_eq!(overlay.host_connect_state("opencode"), "connected");
    assert_eq!(overlay.enabled_cell("opencode", true), "on");
    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
    assert_eq!(
        root["mcp"]["servers"]["memnoth"]["environment"]["MEMNOTH_MCP_PROFILE"], "code",
        "{root}"
    );
    assert_eq!(
        root["mcp"]["other"]["command"][0], "node",
        "legacy top-level peers survive"
    );

    overlay.toggle_host_scope("opencode", &ctx, Some(home.clone()));
    assert!(!overlay.host_project_pref("opencode"));
    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&project).unwrap()).unwrap();
    assert!(
        root["mcp"]["servers"].get("memnoth").is_none(),
        "project entry moved away: {root}"
    );
    assert_eq!(
        root["mcp"]["other"]["command"][0], "node",
        "the project peer stays after the move: {root}"
    );
    let global = home.join(".config").join("opencode").join("opencode.json");
    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
    assert_eq!(
        root["mcp"]["servers"]["memnoth"]["environment"]["MEMNOTH_MCP_PROFILE"], "code",
        "{root}"
    );

    overlay.disconnect_host("opencode", &ctx, Some(home.clone()));
    let outcome = overlay
        .outcome
        .as_ref()
        .expect("disconnect reports an outcome");
    assert!(
        outcome.title.contains("disconnected"),
        "{:?}",
        outcome.title
    );
    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&global).unwrap()).unwrap();
    assert!(
        root["mcp"]["servers"].get("memnoth").is_none(),
        "user-scope entry removed: {root}"
    );
}

#[test]
fn disconnect_removes_only_the_memnoth_entry() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let cursor_dir = home.join(".cursor");
    std::fs::create_dir_all(&cursor_dir).unwrap();
    std::fs::write(
        cursor_dir.join("mcp.json"),
        "{\"mcpServers\":{\"other\":{\"command\":\"other-bin\",\"args\":[]}}}\n",
    )
    .unwrap();
    let ctx = agent_context(dir.path());
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Hosts,
        ctx: Some(ctx.clone()),
        detected: Some(vec!["cursor".into()]),
        ..Default::default()
    };
    overlay.register_host("cursor", &ctx, Some(home.clone()));
    overlay.disconnect_host("cursor", &ctx, Some(home));
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(cursor_dir.join("mcp.json")).unwrap())
            .unwrap();
    assert!(written["mcpServers"]["memnoth"].is_null(), "{written}");
    assert_eq!(written["mcpServers"]["other"]["command"], "other-bin");
    let outcome = overlay.outcome.expect("disconnect reports an outcome");
    assert!(outcome.title.contains("disconnected"), "{}", outcome.title);
    assert!(
        outcome
            .lines
            .iter()
            .any(|(_, line)| line.contains("restart Cursor")),
        "{:?}",
        outcome.lines
    );
}

#[test]
fn an_undetected_host_detail_shows_its_snippet() {
    let mut overlay = McpsOverlay {
        tab: Tab::Hosts,
        detected: Some(vec!["claude".into()]),
        ..Default::default()
    };
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| row == "cursor")
        .unwrap();
    let detail = overlay.detail();
    assert!(detail.contains("~/.cursor/mcp.json"), "{detail}");
    assert!(detail.contains("MEMNOTH_MCP_PROFILE"), "{detail}");
    assert!(detail.contains("Detected: no"), "{detail}");
}

#[test]
fn an_unreadable_config_is_shown_as_unreadable_not_as_missing() {
    let mut overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![HostRow {
            client: "zed".into(),
            registered: false,
            ok: false,
            detail: "cannot parse: trailing comma".into(),
            path: "/home/u/zed/settings.json".into(),
            transport: None,
            scope: Some("user"),
            enabled: None,
        }],
        ..Default::default()
    };
    overlay.selected = overlay.rows().iter().position(|row| row == "zed").unwrap();
    assert_eq!(overlay.host_state("zed"), "unreadable");
    assert_eq!(overlay.host_glyph("zed"), "!");
    assert_eq!(overlay.host_connect_state("zed"), "unreadable");
    let detail = overlay.detail();
    assert!(detail.contains("could not be read"), "{detail}");
    assert!(detail.contains("unreadable"), "{detail}");
}

#[test]
fn filter_searches_task_words_not_just_names() {
    let overlay = McpsOverlay {
        tab: Tab::Servers,
        query: "browser".into(),
        ..Default::default()
    };
    let rows = overlay.rows();
    assert!(rows.iter().any(|r| r == "Playwright"));
    assert!(!rows.iter().any(|r| r == "Context7"));
}

#[test]
fn a_generic_word_does_not_match_every_catalog_row() {
    let overlay = McpsOverlay {
        tab: Tab::Servers,
        query: "server".into(),
        ..Default::default()
    };
    let rows = overlay.rows();
    assert!(
        rows.len() < CATALOG.len(),
        "a word every row matches is not a filter"
    );
    assert!(!rows.iter().any(|r| r == "Context7"), "{rows:?}");
}

#[test]
fn question_mark_while_filtering_is_text_not_help() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        searching: true,
        ..Default::default()
    };
    let mut app = App::new("s", false);
    let action = overlay.handle_key(
        KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE),
        &mut app,
    );
    assert!(matches!(action, OverlayAction::None));
    assert_eq!(overlay.query, "?");
    assert!(!overlay.show_help);
}

#[test]
fn every_catalog_entry_has_a_verified_install_target() {
    for entry in CATALOG {
        match entry.install {
            Install::Http(url) => assert!(
                url.starts_with("https://"),
                "{} has a non-TLS endpoint",
                entry.name
            ),
            Install::Stdio { command, args } => {
                assert!(!command.trim().is_empty(), "{} has no command", entry.name);
                assert!(!args.is_empty(), "{} has no arguments", entry.name);
            }
        }
    }
    let context7 = CATALOG
        .iter()
        .find(|entry| entry.name == "Context7")
        .expect("Context7");
    let entry = context7.install.entry();
    assert_eq!(entry.url, "https://mcp.context7.com/mcp");
    assert!(!entry.is_stdio());
}

#[test]
fn install_writes_a_real_host_entry_for_a_stdio_catalog_row() {
    let dir = std::env::temp_dir().join(format!(
        "memnoth-mcps-install-{}-{}",
        std::process::id(),
        line!()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let overlay = McpsOverlay::default();
    let playwright = CATALOG
        .iter()
        .find(|entry| entry.name == "Playwright")
        .expect("Playwright");
    let (written, failed) = overlay.install_into(
        "Playwright",
        playwright.install,
        &dir,
        &dir,
        &[ClientKind::Cursor],
    );
    assert!(failed.is_empty(), "{failed:?}");
    assert_eq!(written.len(), 1, "{written:?}");
    let path = dir.join(".cursor").join("mcp.json");
    let root: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(root["mcpServers"]["Playwright"]["command"], "npx");
    assert_eq!(root["mcpServers"]["Playwright"]["args"][0], "-y");
    assert_eq!(
        root["mcpServers"]["Playwright"]["args"][1],
        "@playwright/mcp@latest"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_setup_command_remains_copyable_beside_the_install() {
    let overlay = McpsOverlay {
        tab: Tab::Servers,
        ..Default::default()
    };
    let (text, message) = overlay.copy_target().expect("a copy target");
    assert_eq!(text, "npx ctx7@latest setup");
    assert!(message.contains("Setup copied"), "{message}");
}

#[test]
fn enter_on_a_host_row_registers_instead_of_copying() {
    // Connect-host Enter runs the real registration against a temp home:
    // the cursor config must exist afterwards, with the outcome reported
    // (verification may fail in a unit-test process — the write is the
    // behaviour under test, and the outcome must survive the reload).
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let ctx = agent_context(dir.path());
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Hosts,
        ctx: Some(ctx),
        detected: Some(vec!["cursor".into()]),
        ..Default::default()
    };
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| row == "cursor")
        .expect("cursor is a detected host row");
    let register_ctx = overlay.ctx.clone().expect("overlay context");
    overlay.register_host("cursor", &register_ctx, Some(home.clone()));
    let config = home.join(".cursor").join("mcp.json");
    let root: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(&config).expect("enter must write the cursor config"),
    )
    .unwrap();
    assert!(root["mcpServers"]["memnoth"].is_object(), "{root}");
    assert_eq!(
        root["mcpServers"]["memnoth"]["env"]["MEMNOTH_MCP_PROFILE"], "code",
        "a tab connect writes the code profile: {root}"
    );
    assert!(
        overlay.outcome.is_some(),
        "the registration outcome must survive the reload"
    );
}

#[test]
fn x_on_the_agent_tab_removes_the_server_case_insensitively() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = agent_context(dir.path());
    crate::agent_mcp::add(
        &ctx,
        "Context7",
        Some("npx"),
        vec!["-y".into()],
        Default::default(),
        None,
    )
    .unwrap();
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        server_filter: ServerFilter::Agent,
        ctx: Some(ctx.clone()),
        ..Default::default()
    };
    overlay.reload();
    assert_eq!(overlay.rows().len(), 1);
    overlay.remove_agent_selected();
    assert!(crate::agent_mcp::all(&ctx).unwrap().is_empty());
    assert!(
        overlay.outcome.is_some() && overlay.outcome.as_ref().unwrap().title.contains("removed"),
        "removal must be reported after the reload: {:?}",
        overlay.outcome
    );
}

#[test]
fn a_small_terminal_says_so_instead_of_rendering_nothing() {
    let mut overlay = McpsOverlay {
        visible: true,
        ..Default::default()
    };
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 40, 10);
    assert!(text.contains("too small"), "{text}");
    assert!(text.contains("60×20"), "{text}");
}

#[test]
fn the_full_screen_shows_counts_and_every_section() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ..Default::default()
    };
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("Hosts"), "{text}");
    assert!(text.contains("Servers"), "{text}");
    assert!(text.contains("Live"), "{text}");
    assert!(text.contains("source"), "{text}");
    assert!(text.contains("Context7"), "{text}");
}

#[test]
fn catalog_rows_are_a_table_not_a_dot_run() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ..Default::default()
    };
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(
        !text.contains("· ·"),
        "empty fields must not emit separators: {text}"
    );
    for heading in ["Name", "Source", "Where", "Enabled", "State"] {
        assert!(text.contains(heading), "missing {heading}: {text}");
    }
}

#[test]
fn hosts_summary_and_in_hosts_filter_are_truthful() {
    let overlay = McpsOverlay {
        tab: Tab::Servers,
        server_filter: ServerFilter::InHosts,
        servers: vec![
            DiscoveredServer {
                name: "zeta".into(),
                host: "cursor".into(),
                enabled: None,
            },
            DiscoveredServer {
                name: "alpha".into(),
                host: "cursor".into(),
                enabled: None,
            },
        ],
        hosts: vec![
            HostRow {
                client: "zed".into(),
                registered: false,
                ok: false,
                detail: "cannot parse: trailing comma".into(),
                path: "/home/u/zed/settings.json".into(),
                transport: None,
                scope: Some("user"),
                enabled: None,
            },
            host("claude", true, true),
            HostRow {
                client: "cursor".into(),
                registered: false,
                ok: true,
                detail: "unreadable: access denied".into(),
                path: "/home/u/cursor/mcp.json".into(),
                transport: None,
                scope: Some("user"),
                enabled: None,
            },
        ],
        ..Default::default()
    };
    assert_eq!(overlay.rows(), vec!["alpha", "zeta"]);
    let summary = overlay.hosts_summary();
    assert!(summary.contains("1 connected"), "{summary}");
    assert!(summary.contains("2 unreadable"), "{summary}");
}

#[test]
fn a_list_longer_than_the_viewport_draws_a_scrollbar() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ..Default::default()
    };
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 22);
    assert!(
        text.contains('█'),
        "a sixteen-row catalog in a four-row viewport needs a thumb: {text}"
    );
}

#[test]
fn the_detail_block_puts_every_value_in_one_column() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ..Default::default()
    };
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 30);
    let auth = text
        .lines()
        .find(|line| line.contains("OAuth or API key"))
        .unwrap_or_else(|| panic!("no auth detail row: {text}"));
    let install = text
        .lines()
        .find(|line| line.contains("Install") && line.contains("https://"))
        .unwrap_or_else(|| panic!("no install detail row: {text}"));
    let auth_value = auth.find("OAuth").expect("auth value");
    let install_value = install.find("http").expect("install value");
    assert_eq!(auth_value, install_value);
    assert!(
        text.lines().any(|line| line.contains("docs · http")),
        "{text}"
    );
    assert!(text.lines().any(|line| line.contains("Setup")), "{text}");
    assert!(text.lines().any(|line| line.contains("Docs")), "{text}");
}

#[test]
fn screen_reader_mode_uses_words_instead_of_glyphs() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Hosts,
        hosts: vec![host("claude", true, true)],
        detected: Some(vec!["claude".into()]),
        ..Default::default()
    };
    let mut app = App::new("s", false);
    app.screen_reader = ScreenReaderMode::Plain;
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("connected"), "{text}");
    assert!(
        !text.contains('●'),
        "glyphs must be words in plain mode: {text}"
    );
}

#[test]
fn a_host_with_no_config_has_no_scope_to_report() {
    // The Scope column now names the scope this tab will write at (the
    // toggle's answer), so a config-less row reads absent at its scope
    // instead of scope-less; the Wired tab keeps the read-scope word.
    let mut overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![HostRow {
            client: "vscode".into(),
            registered: false,
            ok: true,
            detail: "no config file".into(),
            path: String::new(),
            transport: None,
            scope: None,
            enabled: None,
        }],
        detected: Some(vec!["vscode".into()]),
        ..Default::default()
    };
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| row == "vscode")
        .unwrap();
    assert_eq!(overlay.table_cells("vscode", true)[1], "absent");
    assert_eq!(overlay.table_cells("vscode", true)[2], "project");
    let detail = overlay.detail();
    assert!(detail.contains("State: absent"), "{detail}");
    assert!(detail.contains("Scope: project"), "{detail}");
    assert!(detail.contains("Profile: code (on connect)"), "{detail}");
}

#[test]
fn a_note_does_not_outlive_the_row_it_described() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        note: Some("this sentence used to hide the detail block".into()),
        ..Default::default()
    };
    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE), &mut app);
    assert!(overlay.note.is_none());
    assert!(overlay.detail().contains("Install"));
}

#[test]
fn esc_dismisses_a_note_before_it_closes_the_screen() {
    let mut overlay = McpsOverlay {
        visible: true,
        note: Some("note".into()),
        ..Default::default()
    };
    let mut app = App::new("s", false);
    let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert!(overlay.note.is_none());
    let second = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(matches!(second, OverlayAction::Close));
}

#[test]
fn the_key_page_shows_its_last_key_instead_of_clipping_it() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ..Default::default()
    };
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('?'), KeyModifiers::NONE),
        &mut app,
    );
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("every key /mcps answers"), "{text}");
    assert!(text.contains("toggle this help"), "{text}");
    assert!(
        text.contains("back"),
        "the tenth key was cut off by the detail box: {text}"
    );
    assert!(overlay.show_help, "help must be open");
}

#[test]
fn the_header_names_the_endpoint_and_whether_a_token_exists() {
    let mut overlay = McpsOverlay {
        visible: true,
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        ..Default::default()
    };
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("https://memnoth.astrivya.ai/mcp"), "{text}");
    assert!(text.contains("no token"), "{text}");
    assert!(text.contains("[get token]"), "{text}");
    assert!(overlay.token_zone.is_some(), "the ask must be clickable");
    assert!(text.contains("g get token"), "{text}");
    let endpoint = overlay.endpoint.clone();
    overlay.token_state = TokenState::Ready {
        expires_hhmm: String::new(),
        token: String::new(),
        endpoint,
    };
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("token set"), "{text}");
    assert!(!text.contains("[get token]"), "{text}");
    assert!(overlay.token_zone.is_none());
}

fn minted_response() -> memnoth_cloud_client::McpTokenResponse {
    memnoth_cloud_client::McpTokenResponse {
        token: "test-token-value".into(),
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        expires_at: "2099-01-02T03:04:05Z".into(),
    }
}

#[test]
fn applying_a_mint_shows_token_set_with_its_expiry() {
    let mut overlay = McpsOverlay {
        visible: true,
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        token_state: TokenState::Minting,
        ..Default::default()
    };
    overlay.apply_mint_result(Ok(minted_response()));
    assert!(overlay.token_present());
    let TokenState::Ready { expires_hhmm, .. } = &overlay.token_state else {
        panic!("a mint must land Ready, got {:?}", overlay.token_state);
    };
    assert_eq!(expires_hhmm.len(), 5, "{expires_hhmm}");
    assert_ne!(expires_hhmm, "--:--");
    let line = overlay.endpoint_line();
    assert!(line.contains("token set"), "{line}");
    assert!(line.contains("expires "), "{line}");
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("token set"), "{text}");
    assert!(text.contains("expires"), "{text}");
}

#[test]
fn a_zero_balance_mint_points_at_the_credits_page() {
    let mut overlay = McpsOverlay {
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        token_state: TokenState::Minting,
        ..Default::default()
    };
    overlay.apply_mint_result(Err(memnoth_cloud_client::CloudError::CreditsExhausted(
        "zero balance".into(),
    )));
    let TokenState::Failed(message) = &overlay.token_state else {
        panic!("402 must land Failed, got {:?}", overlay.token_state);
    };
    assert!(
        message.contains("no credits — top up at https://memnoth.astrivya.ai/app/usage"),
        "{message}"
    );
    assert!(!overlay.token_present());
}

#[test]
fn another_mint_error_is_one_clipped_line_with_a_retry_key() {
    let mut overlay = McpsOverlay {
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        token_state: TokenState::Minting,
        ..Default::default()
    };
    overlay.apply_mint_result(Err(memnoth_cloud_client::CloudError::NetworkError(
        "connection refused\nsecond line that must not show".into(),
    )));
    let TokenState::Failed(message) = &overlay.token_state else {
        panic!(
            "other errors must land Failed, got {:?}",
            overlay.token_state
        );
    };
    assert!(message.contains("connection refused"), "{message}");
    assert!(!message.contains("second line"), "{message}");
    assert!(message.contains("press g to retry"), "{message}");
}

#[test]
fn g_asks_for_a_token_and_waits_for_sign_in_when_signed_out() {
    // No ctx and no account: the transition and the ask are the whole
    // observable, and neither may touch the network or the keyring.
    let mut overlay = McpsOverlay {
        visible: true,
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        ..Default::default()
    };
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::NONE),
        &mut app,
    );
    assert!(matches!(overlay.token_state, TokenState::Minting));
    assert!(app.mint_token_after_login, "login success must mint next");
}

#[test]
fn clicking_get_token_asks_exactly_like_g() {
    let mut overlay = McpsOverlay {
        visible: true,
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        ..Default::default()
    };
    let app = App::new("s", false);
    let _ = frame_text(&mut overlay, &app, 100, 30);
    let (y, start, end) = overlay.token_zone.expect("the ask has a hit area");
    assert!(end > start);
    let mut app = App::new("s", false);
    overlay.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: start,
            row: y,
            modifiers: KeyModifiers::NONE,
        },
        &mut app,
    );
    assert!(matches!(overlay.token_state, TokenState::Minting));
    assert!(app.mint_token_after_login);
}

#[test]
fn a_mint_parked_on_the_app_lands_on_the_next_open() {
    let mut overlay = McpsOverlay {
        endpoint: "https://memnoth.astrivya.ai/mcp".into(),
        ..Default::default()
    };
    let mut app = App::new("s", false);
    app.pending_mcp_token = Some(crate::tui::app::McpTokenMinted {
        result: Ok(minted_response()),
    });
    overlay.on_open(&mut app);
    assert!(overlay.token_present());
    assert!(app.pending_mcp_token.is_none());
    let line = overlay.endpoint_line();
    assert!(line.contains("token set"), "{line}");
    assert!(line.contains("expires"), "{line}");
}

#[test]
fn enter_on_an_empty_section_says_so() {
    // The Hosts list itself is never empty now (every host has a row);
    // a filter with no match is the empty section Enter must name.
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Hosts,
        detected: Some(Vec::new()),
        query: "zzz".into(),
        ..Default::default()
    };
    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    assert!(
        overlay
            .note
            .as_deref()
            .is_some_and(|note| note.contains("Nothing here to connect")),
        "{:?}",
        overlay.note
    );
}

#[test]
fn the_catalog_puts_local_servers_first_without_duplicating_a_suggestion() {
    let overlay = McpsOverlay {
        tab: Tab::Servers,
        servers: vec![
            DiscoveredServer {
                name: "context7".into(),
                host: "opencode".into(),
                enabled: Some(true),
            },
            DiscoveredServer {
                name: "zeta-local".into(),
                host: "codex".into(),
                enabled: Some(false),
            },
        ],
        ..Default::default()
    };
    let rows = overlay.rows();
    assert_eq!(&rows[..2], &["context7", "zeta-local"], "{rows:?}");
    assert_eq!(
        rows.iter().filter(|name| *name == "context7").count(),
        1,
        "a locally wired name must not appear twice: {rows:?}"
    );
    assert!(rows.len() > 2, "suggestions still follow: {rows:?}");
    assert_eq!(overlay.table_cells("context7", true)[1], "host");
    assert_eq!(overlay.table_cells("context7", true)[2], "opencode");
    // Enabled is the agent's own switch; State is what the host configs
    // say. A server the agent does not hold yet is not "off" — it is not
    // there, and the column must say so.
    assert_eq!(overlay.table_cells("context7", true)[3], "off");
    assert_eq!(overlay.table_cells("context7", true)[4], "on");
    assert!(
        overlay.detail().contains("Memnoth did not install it"),
        "local detail must not claim ownership"
    );
}

#[test]
fn local_state_reports_mixed_and_host_side_rows_honestly() {
    let overlay = McpsOverlay {
        servers: vec![
            DiscoveredServer {
                name: "mixed".into(),
                host: "opencode".into(),
                enabled: Some(true),
            },
            DiscoveredServer {
                name: "mixed".into(),
                host: "codex".into(),
                enabled: Some(false),
            },
            DiscoveredServer {
                name: "host-side".into(),
                host: "cursor".into(),
                enabled: None,
            },
        ],
        ..Default::default()
    };
    assert_eq!(overlay.local_state("mixed", true), "mixed");
    assert_eq!(overlay.local_state("host-side", true), "—");
    assert!(
        overlay
            .local_switch_hint("host-side")
            .contains("do not expose a switch")
    );
    assert!(overlay.local_switch_hint("mixed").contains("t toggles"));
}

#[test]
fn the_server_cell_keeps_wiring_and_enablement_one_word() {
    let mut linked = host("opencode", true, true);
    linked.enabled = Some(false);
    let mut no_switch = host("cursor", true, true);
    no_switch.enabled = None;
    let overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![linked, no_switch, host("zed", false, true)],
        ..Default::default()
    };
    assert_eq!(overlay.server_cell("opencode", true), "off");
    assert_eq!(overlay.server_cell("cursor", true), "no switch");
    assert_eq!(overlay.server_cell("zed", true), "not wired");
}

#[test]
fn the_enabled_column_separates_on_off_and_host_side_only() {
    let mut enabled = host("opencode", true, true);
    enabled.enabled = Some(true);
    let mut disabled = host("vscode", true, true);
    disabled.enabled = Some(false);
    let mut host_side = host("cursor", true, true);
    host_side.enabled = None;
    let mut unregistered = host("zed", false, true);
    unregistered.enabled = None;
    let overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![enabled, disabled, host_side, unregistered],
        ..Default::default()
    };

    assert_eq!(overlay.enabled_cell("opencode", true), "on");
    assert_eq!(overlay.enabled_cell("vscode", true), "off");
    assert_eq!(overlay.enabled_cell("cursor", true), "—");
    assert_eq!(overlay.enabled_cell("zed", true), "·");
    assert!(overlay.enabled_cell("opencode", false).contains("on"));
    assert!(overlay.enabled_cell("vscode", false).contains("off"));

    // The hint has to say which of the three states the row is in, or the
    // `—` reads as "off" and space looks broken.
    assert!(overlay.switch_hint("opencode").contains("turns it off"));
    assert!(overlay.switch_hint("vscode").contains("turns it on"));
    assert!(overlay.switch_hint("cursor").contains("turns it off"));
    assert!(overlay.switch_hint("zed").contains("nothing to switch"));
}

#[test]
fn the_catalog_separates_the_machine_from_the_suggestions() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        servers: vec![DiscoveredServer {
            name: "context7".into(),
            host: "opencode".into(),
            enabled: Some(true),
        }],
        ..Default::default()
    };
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 110, 32);
    assert!(text.contains("in host configs · 1"), "{text}");
    assert!(text.contains("suggested · "), "{text}");
    // A rule is not a row: the selection starts on the server under it.
    assert!(matches!(overlay.list_entries()[0], ListEntry::Group { .. }));
    assert_eq!(overlay.rows()[0], "context7");
}

#[test]
fn space_on_the_enabled_cell_connects_a_catalog_entry_to_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = agent_context(dir.path());
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ctx: Some(ctx.clone()),
        ..Default::default()
    };
    let name = "Context7".to_string();
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| *row == name)
        .expect("the catalog still lists Context7");
    assert_eq!(overlay.agent_enabled_cell(&name, true), "off");
    overlay.space();
    let servers = crate::agent_mcp::all(&ctx).unwrap();
    assert_eq!(servers.len(), 1);
    assert!(servers[0].enabled);
    assert_eq!(overlay.agent_enabled_cell(&name, true), "on");
    let outcome = overlay
        .outcome
        .as_ref()
        .expect("space reports what it wrote");
    assert!(outcome.ok, "a completed write is not a warning");
    assert!(outcome.title.contains("connected to the agent"));
    assert!(
        outcome.lines[0].1.contains("mcp_servers.json"),
        "{:?}",
        outcome.lines
    );
    // The second press turns the agent's copy off instead of dropping it.
    overlay.space();
    assert!(!crate::agent_mcp::all(&ctx).unwrap()[0].enabled);
    assert_eq!(overlay.agent_enabled_cell(&name, true), "off");
}

/// Two sealed `mn-call/1` receipts, copied from doctor's golden vectors so
/// this test drives the real verifier instead of a locally re-sealed
/// approximation of it.
const VALID_RECEIPTS: &str = r#"{"schema":"mn-call/1","origin_seq":1,"prev_hash":"sha256:0000000000000000000000000000000000000000000000000000000000000000","recorded_at_ms":1000,"tool_name":"mem_search","definition_hash":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","args_hash":"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","result_hash":"sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","principal":"alice","session_id":"session-1","client":"test-host","ok":true,"duration_ms":3,"receipt_hash":"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee"}
{"schema":"mn-call/1","origin_seq":2,"prev_hash":"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee","recorded_at_ms":2000,"tool_name":"now","definition_hash":"sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd","args_hash":"sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee","result_hash":"sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff","principal":null,"session_id":null,"client":null,"ok":true,"duration_ms":1,"receipt_hash":"sha256:2c315d037d66e5d4b99784a732bbaf1c647205877bd84ec1233a0cafa3535465"}
"#;

#[test]
fn receipt_status_formatting_shows_severity_and_first_bad_detail() {
    let cases = [
        (
            ReceiptChainStatus::Verified { count: 3 },
            "Ok · verified 3 receipts",
        ),
        (
            ReceiptChainStatus::Verified { count: 1 },
            "Ok · verified 1 receipt",
        ),
        (
            ReceiptChainStatus::Verified { count: 0 },
            "Ok · verified 0 receipts",
        ),
        (
            ReceiptChainStatus::Broken {
                detail: "chain break at origin_seq 2: expected origin_seq 1".into(),
            },
            "Fail · chain break at origin_seq 2: expected origin_seq 1",
        ),
        (ReceiptChainStatus::NoLog, "Warn · no call receipts yet"),
    ];
    for (status, expected) in cases {
        let line = format_receipt_chain_status(&status);
        assert_eq!(line, expected, "{status:?}");
        assert!(!line.contains('\n'), "{line}");
    }
    assert!(
        format_receipt_chain_status(&ReceiptChainStatus::NoContext).starts_with("Warn"),
        "no path to check is a warning, not a verified chain"
    );
    assert!(
        !format_receipt_chain_status(&ReceiptChainStatus::NoLog).contains("Failed"),
        "a missing log is not a repaired or failed chain"
    );
}

#[test]
fn verify_receipt_chain_counts_a_valid_chain_and_names_the_first_break() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("receipts").join("mcp-call-receipts.jsonl");
    std::fs::create_dir_all(path.parent().expect("receipts dir")).unwrap();
    assert_eq!(verify_receipt_chain(&path), ReceiptChainStatus::NoLog);

    std::fs::write(&path, VALID_RECEIPTS).unwrap();
    assert_eq!(
        verify_receipt_chain(&path),
        ReceiptChainStatus::Verified { count: 2 }
    );

    // Editing a stored field breaks that receipt's own hash. The verdict
    // carries the verifier's detail, which names the first bad seq.
    let tampered = VALID_RECEIPTS.replace("mem_search", "mem_search_x");
    std::fs::write(&path, tampered).unwrap();
    let status = verify_receipt_chain(&path);
    let ReceiptChainStatus::Broken { detail } = status else {
        panic!("a tampered chain must be broken: {status:?}");
    };
    assert!(detail.contains("origin_seq 1"), "{detail}");
    assert!(detail.contains("receipt_hash mismatch"), "{detail}");

    // Rewriting a predecessor link breaks the second receipt even though
    // its own body is internally consistent.
    let relinked = VALID_RECEIPTS.replacen(
            "\"origin_seq\":2,\"prev_hash\":\"sha256:54674ebe9dedd3d8b7854a24a02e3f1ba8755f1c1e9e7df9cff40c56d2e40bee\"",
            "\"origin_seq\":2,\"prev_hash\":\"sha256:0000000000000000000000000000000000000000000000000000000000000000\"",
            1,
        );
    std::fs::write(&path, relinked).unwrap();
    let status = verify_receipt_chain(&path);
    let ReceiptChainStatus::Broken { detail } = status else {
        panic!("a rewired predecessor must break the chain: {status:?}");
    };
    assert!(detail.contains("origin_seq 2"), "{detail}");
}

#[test]
fn v_key_verifies_the_chain_beside_the_vault_and_shows_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = agent_context(dir.path());
    let path = dir
        .path()
        .join("state")
        .join("receipts")
        .join("mcp-call-receipts.jsonl");
    std::fs::create_dir_all(path.parent().expect("receipts dir")).unwrap();
    std::fs::write(&path, VALID_RECEIPTS).unwrap();

    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ctx: Some(ctx),
        ..Default::default()
    };
    assert!(
        overlay.help_text().iter().any(|(key, _)| *key == "v"),
        "the key page must document v"
    );
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(
        overlay.receipt_status,
        Some(ReceiptChainStatus::Verified { count: 2 })
    );
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("Ok · verified 2 receipts"), "{text}");

    // A break renders as Fail with the verifier's first-bad detail, not a
    // bare sequence number and not a repair command.
    std::fs::write(&path, VALID_RECEIPTS.replace("mem_search", "mem_search_x")).unwrap();
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &mut app,
    );
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 100, 30);
    assert!(text.contains("Fail"), "{text}");
    assert!(text.contains("origin_seq 1"), "{text}");
    assert!(text.contains("receipt_hash mismatch"), "{text}");
    assert!(
        !text.contains("retry"),
        "verify must not invent a repair: {text}"
    );

    // No chain file beside this vault yet: the screen says so instead
    // of reporting an empty chain as verified.
    let missing = tempfile::tempdir().unwrap();
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ctx: Some(agent_context(missing.path())),
        ..Default::default()
    };
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(overlay.receipt_status, Some(ReceiptChainStatus::NoLog));
    assert!(
        overlay.detail().contains("Warn · no call receipts yet"),
        "{}",
        overlay.detail()
    );

    // Without a vault context there is no path to check.
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ..Default::default()
    };
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &mut app,
    );
    assert_eq!(overlay.receipt_status, Some(ReceiptChainStatus::NoContext));
}

fn agent_context(dir: &std::path::Path) -> AppContext {
    AppContext {
        root: dir.to_path_buf(),
        previous_root: None,
        added_roots: Vec::new(),
        trust_folder: false,
        home: dir.join("state"),
        vault_path: dir.join("state").join("vault.db"),
        namespace: "default".into(),
        graph_path: dir.join(".memnoth").join("graph.db"),
        sessions_dir: dir.join("state").join("sessions"),
        config_path: dir.join("state").join("config.toml"),
        config: Default::default(),
        json: false,
        quiet: false,
        progress_tx: None,
        exe_path: std::path::PathBuf::from("memnoth"),
    }
}

#[test]
fn the_agent_tab_lists_its_servers_and_a_click_on_enabled_toggles_one() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = agent_context(dir.path());
    crate::agent_mcp::add(
        &ctx,
        "context7",
        Some("npx"),
        vec!["-y".into(), "@upstash/context7-mcp".into()],
        Default::default(),
        None,
    )
    .unwrap();
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        server_filter: ServerFilter::Agent,
        ctx: Some(ctx.clone()),
        ..Default::default()
    };
    overlay.reload();
    assert_eq!(overlay.rows(), vec!["context7"]);
    assert_eq!(overlay.table_cells("context7", true)[1], "agent");
    assert_eq!(overlay.table_cells("context7", true)[2], "stdio");
    assert_eq!(overlay.table_cells("context7", true)[3], "on");

    let app = App::new("s", false);
    let _ = frame_text(&mut overlay, &app, 100, 30);
    let (start, _) = overlay
        .toggle_zone
        .expect("the Enabled cell has a hit area");
    let mut app = App::new("s", false);
    overlay.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: start,
            row: overlay.rows_area.y,
            modifiers: KeyModifiers::NONE,
        },
        &mut app,
    );
    assert!(
        !crate::agent_mcp::all(&ctx).unwrap()[0].enabled,
        "a click on Enabled must write the agent's own list"
    );
    assert_eq!(overlay.agent_enabled_cell("context7", true), "off");
}

#[test]
fn host_state_fingerprint_changes_when_a_host_is_enabled_or_disabled() {
    let report = |enabled| crate::mcp::ListReport {
        url: "https://memnoth.example/mcp".into(),
        token_present: false,
        clients: vec![crate::mcp::clients::ClientStatus {
            client: "gemini".into(),
            path: "config.json".into(),
            present: true,
            registered: true,
            found: true,
            ok: true,
            detail: "registered".into(),
        }],
        registrations: std::collections::BTreeMap::from([(
            "gemini".into(),
            crate::mcp::clients::Registration {
                transport: crate::mcp::clients::Transport::Stdio,
                url: None,
                authorized: false,
                command: Some("memnoth".into()),
                command_exists: true,
                enabled: Some(enabled),
                vault: None,
                vault_exists: None,
            },
        )]),
    };

    assert_ne!(
        host_state_fingerprint(&report(true)).unwrap(),
        host_state_fingerprint(&report(false)).unwrap(),
        "a host enabled-state change must trigger the open overlay refresh"
    );
}

#[test]
fn a_click_selects_its_row_and_a_tab_click_switches_section() {
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ..Default::default()
    };
    let app = App::new("s", false);
    let _ = frame_text(&mut overlay, &app, 100, 30);
    let rows_area = overlay.rows_area;
    let tabs_area = overlay.tabs_area;
    let mut app = App::new("s", false);
    overlay.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rows_area.x + 2,
            row: rows_area.y + 2,
            modifiers: KeyModifiers::NONE,
        },
        &mut app,
    );
    // The first line is the "suggested" rule, so the second selectable
    // row sits one line lower than its index.
    assert_eq!(overlay.selected, 1);
    let (start, _, tab) = overlay.tab_zones[0];
    assert_eq!(tab, Tab::Hosts);
    overlay.handle_mouse(
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: start + 1,
            row: tabs_area.y,
            modifiers: KeyModifiers::NONE,
        },
        &mut app,
    );
    assert_eq!(overlay.tab, Tab::Hosts);
}

fn journal_event(
    client: Option<&str>,
    tool: &str,
    status: live::LiveStatus,
    latency_ms: u64,
    ago_ms: i64,
    preview: Option<&str>,
) -> live::LiveEvent {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or(0);
    live::LiveEvent {
        ts_ms: now_ms - ago_ms,
        pid: 7,
        client: client.map(str::to_string),
        client_version: Some("1.0".to_string()),
        tool: tool.to_string(),
        args_keys: vec!["q".to_string()],
        args_bytes: 9,
        args_preview: preview.map(str::to_string),
        status,
        latency_ms,
        receipt: Some("rc_test".to_string()),
        error: (status == live::LiveStatus::Error).then(|| "boom".to_string()),
    }
}

fn live_overlay(events: Vec<live::LiveEvent>) -> McpsOverlay {
    McpsOverlay {
        visible: true,
        tab: Tab::Live,
        live: live::LiveState::from_events(events),
        ..Default::default()
    }
}

#[test]
fn the_live_tab_renders_statistics_chips_and_the_stream() {
    let mut overlay = live_overlay(vec![
        journal_event(
            Some("cursor"),
            "mem_now",
            live::LiveStatus::Error,
            3,
            2_000,
            None,
        ),
        journal_event(
            Some("claude"),
            "mem_search",
            live::LiveStatus::Ok,
            12,
            1_000,
            None,
        ),
    ]);
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 110, 30);
    assert!(text.contains("req/min 2"), "{text}");
    assert!(text.contains("hosts 2"), "{text}");
    assert!(text.contains("errors 1"), "{text}");
    assert!(text.contains("avg 8ms"), "{text}");
    assert!(text.contains("[All 2]"), "{text}");
    assert!(text.contains("mem_search"), "{text}");
    assert!(text.contains("mem_now"), "{text}");
    assert!(text.contains("end follow"), "{text}");
    assert!(text.contains("enter detail"), "{text}");
    // Newest at the bottom: the cursor call is older, so it sits above.
    let claude_row = text.find("mem_search").expect("claude row");
    let cursor_row = text.find("mem_now").expect("cursor row");
    assert!(cursor_row < claude_row, "oldest first, newest last: {text}");
}

#[test]
fn enter_opens_detail_and_v_reveals_recorded_values() {
    let mut overlay = live_overlay(vec![journal_event(
        Some("claude"),
        "mem_search",
        live::LiveStatus::Ok,
        5,
        1_000,
        Some("preview-token"),
    )]);
    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    assert!(overlay.live.detail_open());
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 110, 30);
    assert!(text.contains("rc_test"), "{text}");
    assert!(
        !text.contains("preview-token"),
        "values stay hidden until v: {text}"
    );
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &mut app,
    );
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 110, 30);
    assert!(text.contains("preview-token"), "{text}");
    // Esc folds the detail block instead of closing the screen.
    let mut app = App::new("s", false);
    let action = overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(matches!(action, OverlayAction::None));
    assert!(!overlay.live.detail_open());
}

#[test]
fn v_names_the_server_when_no_values_were_recorded() {
    let mut overlay = live_overlay(vec![journal_event(
        Some("claude"),
        "mem_search",
        live::LiveStatus::Ok,
        5,
        1_000,
        None,
    )]);
    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char('v'), KeyModifiers::NONE),
        &mut app,
    );
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 110, 30);
    assert!(text.contains("values hidden by server"), "{text}");
}

#[test]
fn space_pauses_following_and_end_resumes_it() {
    let mut overlay = live_overlay(vec![
        journal_event(Some("claude"), "a", live::LiveStatus::Ok, 1, 3_000, None),
        journal_event(Some("claude"), "b", live::LiveStatus::Ok, 1, 2_000, None),
        journal_event(Some("claude"), "c", live::LiveStatus::Ok, 1, 1_000, None),
    ]);
    let mut app = App::new("s", false);
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &mut app,
    );
    assert!(!overlay.live.is_following(), "space pauses");
    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE), &mut app);
    assert_eq!(overlay.live.selected(), 1);
    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE), &mut app);
    assert!(overlay.live.is_following(), "end resumes following");
    assert_eq!(overlay.live.selected(), 2);
    let app = App::new("s", false);
    let text = frame_text(&mut overlay, &app, 110, 30);
    assert!(
        !text.contains("paused"),
        "following shows no pause mark: {text}"
    );
}

#[test]
fn the_live_empty_states_name_the_journal_and_the_filter() {
    let mut absent = live_overlay(Vec::new());
    let app = App::new("s", false);
    let text = frame_text(&mut absent, &app, 110, 30);
    assert!(
        text.contains("No MCP traffic yet") && text.contains("Hosts tab"),
        "{text}"
    );

    let mut filtered = live_overlay(vec![journal_event(
        Some("claude"),
        "mem_search",
        live::LiveStatus::Ok,
        5,
        1_000,
        None,
    )]);
    filtered.live.set_filter(Some("cursor".to_string()));
    let app = App::new("s", false);
    let text = frame_text(&mut filtered, &app, 110, 30);
    assert!(text.contains("No traffic from cursor yet."), "{text}");
}

#[test]
fn c_cycles_the_client_filter_on_live() {
    let mut overlay = live_overlay(vec![
        journal_event(Some("cursor"), "a", live::LiveStatus::Ok, 1, 2_000, None),
        journal_event(Some("claude"), "b", live::LiveStatus::Ok, 1, 1_000, None),
    ]);
    assert_eq!(overlay.live.filter(), None);
    for expected in [Some("claude"), Some("cursor"), None] {
        let mut app = App::new("s", false);
        overlay.handle_key(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
            &mut app,
        );
        assert_eq!(overlay.live.filter(), expected);
    }
}

#[test]
fn suggested_install_opens_a_target_picker_and_cancel_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = agent_context(dir.path());
    let mut overlay = McpsOverlay {
        visible: true,
        tab: Tab::Servers,
        ctx: Some(ctx),
        detected: Some(vec!["cursor".into()]),
        ..Default::default()
    };
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| row == "Context7")
        .expect("suggested row");
    let mut app = App::new("s", false);
    overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    assert_eq!(overlay.install_name.as_deref(), Some("Context7"));
    assert_eq!(overlay.rows(), vec!["cursor"]);
    assert!(overlay.install_targets.contains(&ClientKind::Cursor));
    // Space unchecks the only target; Enter refuses to write zero hosts.
    overlay.handle_key(
        KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE),
        &mut app,
    );
    assert!(overlay.install_targets.is_empty());
    overlay.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE), &mut app);
    assert!(overlay.install_name.is_some());
    assert!(
        overlay
            .note
            .as_deref()
            .is_some_and(|note| note.contains("No target host")),
        "{:?}",
        overlay.note
    );
    overlay.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE), &mut app);
    assert!(overlay.install_name.is_none());
    assert!(
        !dir.path().join(".cursor").join("mcp.json").exists(),
        "cancelling the picker must not write a config"
    );
}

#[test]
fn a_parked_disabled_host_is_named_and_offered_for_enable() {
    let mut overlay = McpsOverlay {
        tab: Tab::Hosts,
        hosts: vec![HostRow {
            client: "cursor".into(),
            registered: false,
            ok: true,
            detail: "disabled (parked) — enable to restore `memnoth`".into(),
            path: "/home/u/.cursor/mcp.json".into(),
            transport: None,
            scope: Some("user"),
            enabled: Some(false),
        }],
        connect_states: BTreeMap::from([("cursor".to_string(), "disabled")]),
        ..Default::default()
    };
    overlay.selected = overlay
        .rows()
        .iter()
        .position(|row| row == "cursor")
        .unwrap();
    assert_eq!(overlay.host_connect_state("cursor"), "disabled");
    assert_eq!(overlay.enabled_cell("cursor", true), "off");
    assert!(
        overlay.hosts_summary().contains("1 disabled"),
        "{}",
        overlay.hosts_summary()
    );
    let detail = overlay.detail();
    assert!(detail.contains("State: disabled"), "{detail}");
    assert!(detail.contains("switched off here"), "{detail}");
}
