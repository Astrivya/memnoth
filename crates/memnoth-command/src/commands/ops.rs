/// Build the P0 command registry.
pub fn build_p0_registry() -> RegistryBuilder {
    let mut builder = RegistryBuilder::new();

    // ── Session commands ────────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "session.start".into(),
            cli_path: vec!["session".into(), "start".into()],
            slash: SlashSpec {
                name: "start".into(),
                palette: None,
                description: "Open a new session".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt("name", "Session name", "session").short('n')],
                overlay: OverlayType::Fullscreen,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["session".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["session start --name payments".into()],
            },
            handler: "session_start".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["session".into()],
            related: vec!["session.resume".into(), "session.stop".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "session.resume".into(),
            cli_path: vec!["session".into(), "resume".into()],
            slash: SlashSpec {
                name: "resume".into(),
                palette: None,
                description: "Resume a named session".into(),
                long_description: None,
                params: vec![ParamSpec::string("name", "Session name to resume").short('n')],
                overlay: OverlayType::Fullscreen,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["session".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["session resume --name payments".into()],
            },
            handler: "session_resume".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["session".into()],
            related: vec!["session.start".into(), "session.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "session.list".into(),
            cli_path: vec!["session".into(), "list".into()],
            slash: SlashSpec {
                name: "list".into(),
                palette: None,
                description: "List all sessions".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::Picker,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["session".into()],
                aliases: vec!["ls".into()],
                hidden: false,
                deprecated: None,
                examples: vec!["session list".into()],
            },
            handler: "session_list".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["session".into()],
            related: vec!["session.start".into(), "session.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "session.status".into(),
            cli_path: vec!["session".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                palette: None,
                description: "Show current session status".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["session".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["session status".into()],
            },
            handler: "session_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["session".into()],
            related: vec!["session.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "session.stop".into(),
            cli_path: vec!["session".into(), "stop".into()],
            slash: SlashSpec {
                name: "stop".into(),
                palette: None,
                description: "Stop the current session".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt("name", "Session name to stop", "").short('n'),
                    ParamSpec::bool("force", "Force stop without confirmation").short('f'),
                ],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["session".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["session stop --force".into()],
            },
            handler: "session_stop".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["session".into()],
            related: vec!["session.start".into()],
        })
        .unwrap();

    // ── Vault commands ──────────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "vault.init".into(),
            cli_path: vec!["vault".into(), "init".into()],
            slash: SlashSpec {
                name: "init".into(),
                palette: Some("vault init".into()),
                description: "Create the vault (idempotent; safe to run once per machine)".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["vault init".into()],
            },
            handler: "vault_init".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec!["vault.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.status".into(),
            cli_path: vec!["vault".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                palette: Some("vault status".into()),
                description: "What the vault holds now: namespaces, counts, path, size".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["vault status".into()],
            },
            handler: "vault_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec!["vault.init".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.sync".into(),
            cli_path: vec!["vault".into(), "sync".into()],
            slash: SlashSpec {
                name: "sync".into(),
                palette: Some("vault sync [--project ID] [--team ID] [--dry-run]".into()),
                description: "Sync local beliefs with the console /vault or team projection"
                    .into(),
                long_description: Some(
                    "Push local vault observations into the plaintext belief projection shown at the console `/vault` page (or one team's plaintext team projection with `--team`) and pull new or edited beliefs back. This is not the encrypted whole-vault snapshot (`sync now` / `sync restore` with a recovery phrase). `--project` and `--team` are mutually exclusive: `--project` scopes to a cloud project, while `--team` tags pushed observations with that team id and pulls only that team's beliefs. With neither flag the sync is org-wide (project views in the console filter by project and may hide org-wide rows). `--dry-run` previews pushes and pulls without writing to cloud or local vault. Requires an account credential, never deletes local data, and reports the active org, resolved scope, pushed, duplicate, skipped, and retracted counts."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt(
                        "project",
                        "Cloud project id to scope the synced beliefs to (default: selected project)",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "team",
                        "Cloud team id to scope the synced beliefs to (mutually exclusive with --project)",
                        "",
                    ),
                    ParamSpec::bool(
                        "dry_run",
                        "Preview what would be pushed and pulled without writing to cloud or local vault",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "vault sync".into(),
                    "vault sync --project 4f2a9c10-0000-4000-8000-000000000001".into(),
                    "vault sync --team 7c9d1e20-0000-4000-8000-000000000002".into(),
                    "vault sync --dry-run".into(),
                ],
            },
            handler: "vault_sync".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into(), "sync".into()],
            related: vec!["vault.status".into(), "sync.now".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.remember".into(),
            cli_path: vec!["vault".into(), "remember".into()],
            slash: SlashSpec {
                name: "remember".into(),
                palette: Some("vault remember <name> [--summary ...] [--kind ...]".into()),
                description: "Record a fact, decision, lesson, gotcha, or correction".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("name", "Entity the fact is about").positional(0),
                    ParamSpec::enum_opt(
                        "kind",
                        "Observation kind",
                        vec!["fact".into(), "decision".into(), "lesson".into(), "gotcha".into(), "correction".into()],
                        "fact",
                    ).short('k'),
                    ParamSpec::string_opt("confidence", "Confidence, 0.0–1.0", "0.9").short('c'),
                    ParamSpec::string_opt("entity_kind", "Entity kind when created", "concept"),
                    ParamSpec {
                        name: "text".into(),
                        description: "The fact itself".into(),
                        param_type: ParamType::Array {
                            items: Box::new(ParamType::String { pattern: None, completions: None }),
                            min_items: Some(1),
                            max_items: None,
                        },
                        required: true,
                        default: None,
                        short: None,
                        long: None,
                        env: None,
                        positional: true,
                        position: Some(1),
                        hidden: false,
                        deprecated: None,
                    },
                ],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::Session,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["vault remember PaymentRetrier --kind decision --confidence 0.9 -- retries capped at 3".into()],
            },
            handler: "vault_remember".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec!["vault.recall".into(), "vault.asof".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.recall".into(),
            cli_path: vec!["vault".into(), "recall".into()],
            slash: SlashSpec {
                name: "recall".into(),
                palette: Some("vault recall <query>".into()),
                description: "Search the vault (FTS + graph, temporal windows understood)".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("query", "What to look for").positional(0),
                    ParamSpec::integer_opt("limit", "How many entities to return", 10).short('l'),
                    ParamSpec::string_opt("at", "Answer as of this instant instead of now", ""),
                ],
                overlay: OverlayType::Picker,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Session,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["vault recall retries --limit 20".into()],
            },
            handler: "vault_recall".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec!["vault.remember".into(), "vault.asof".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.asof".into(),
            cli_path: vec!["vault".into(), "asof".into()],
            slash: SlashSpec {
                name: "asof".into(),
                palette: Some("vault asof [--at WHEN]".into()),
                description: "What the vault believed at an instant".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt(
                        "at",
                        "The instant to reconstruct (RFC 3339, date, or epoch ms)",
                        "",
                    ),
                    ParamSpec::string_opt("name", "Restrict to one entity", ""),
                    ParamSpec::integer_opt("limit", "Maximum entities when no --name", 200)
                        .short('l'),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Session,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["vault asof --at 2026-09-01".into()],
            },
            handler: "vault_asof".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec!["vault.history".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.history".into(),
            cli_path: vec!["vault".into(), "history".into()],
            slash: SlashSpec {
                name: "history".into(),
                palette: Some("vault history <name>".into()),
                description: "Every version of one entity, with the reasons they changed".into(),
                long_description: None,
                params: vec![ParamSpec::string("name", "Entity name").positional(0)],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Session,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["vault history auth".into()],
            },
            handler: "vault_history".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec!["vault.asof".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.affected".into(),
            cli_path: vec!["vault".into(), "affected".into()],
            slash: SlashSpec {
                name: "affected".into(),
                palette: Some("vault affected <name>".into()),
                description: "Commits and chats that mention a belief while an old version stood".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("name", "Entity name").positional(0),
                    ParamSpec::string_opt("term", "Another word to search for", ""),
                    ParamSpec::integer_opt("limit", "Maximum rows to print per version", 20),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Session,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["vault affected auth --term session_ttl".into()],
            },
            handler: "vault_affected".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec!["vault.history".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "vault.contradictions".into(),
            cli_path: vec!["vault".into(), "contradictions".into()],
            slash: SlashSpec {
                name: "contradictions".into(),
                palette: Some("vault contradictions [--name NAME]".into()),
                description: "Beliefs explicitly contradicted, both sources kept".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt("name", "Restrict to one entity", "")],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Session,
                profile: None,
                categories: vec!["vault".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "vault contradictions".into(),
                    "vault contradictions --name auth".into(),
                ],
            },
            handler: "vault_contradictions".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["vault".into()],
            related: vec![],
        })
        .unwrap();

    // ── Kg commands ─────────────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "kg.index".into(),
            cli_path: vec!["kg".into(), "index".into()],
            slash: SlashSpec {
                name: "index".into(),
                palette: Some("kg index".into()),
                description: "Build or update the code graph from the workspace".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool(
                        "full",
                        "Discard the previous graph and rebuild from scratch",
                    )
                    .short('f'),
                    ParamSpec::bool("no_embed", "Structure only: skip embeddings"),
                ],
                overlay: OverlayType::Wizard,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["kg".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["kg index --full".into(), "kg index --no-embed".into()],
            },
            handler: "kg_index".into(),
            json_output: true,
            streaming: false,
            timeout_secs: Some(3600),
            min_version: None,
            tags: vec!["kg".into(), "index".into()],
            related: vec!["kg.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "kg.viz".into(),
            cli_path: vec!["kg".into(), "viz".into()],
            slash: SlashSpec {
                name: "viz".into(),
                palette: Some("kg viz".into()),
                description: "Index if needed, then open the code graph".into(),
                long_description: Some("Updates a missing or stale index locally, then opens the offline graph viewer. Browse symbols by source folder, search declarations, filter kinds, and inspect textual mention links. Available in the session as `/kg viz`.".into()),
                params: vec![ParamSpec::integer_opt(
                    "limit",
                    "Maximum symbols to draw (100–6000)",
                    1800,
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["kg".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["kg viz".into(), "kg viz --limit 3000".into()],
            },
            handler: "kg_viz".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["kg".into(), "visualization".into()],
            related: vec!["kg.index".into(), "kg.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "kg.status".into(),
            cli_path: vec!["kg".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                palette: Some("kg status".into()),
                description: "What was built, when, and how stale it is".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["kg".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["kg status".into()],
            },
            handler: "kg_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["kg".into()],
            related: vec!["kg.index".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "kg.impact".into(),
            cli_path: vec!["kg".into(), "impact".into()],
            slash: SlashSpec {
                name: "impact".into(),
                palette: Some("kg impact <symbol>".into()),
                description:
                    "What depends on a symbol: definitions, references, tests, blast radius".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("symbol", "Symbol name (e.g., PaymentRetrier, open_vault)")
                        .positional(0),
                    ParamSpec::integer_opt("depth", "How many hops of references to follow", 2)
                        .short('d'),
                ],
                overlay: OverlayType::Picker,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["kg".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["kg impact PaymentRetrier --depth 3".into()],
            },
            handler: "kg_impact".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["kg".into()],
            related: vec!["kg.search".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "kg.search".into(),
            cli_path: vec!["kg".into(), "search".into()],
            slash: SlashSpec {
                name: "search".into(),
                palette: Some("kg search <query>".into()),
                description: "Find symbols by name".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("query", "Name fragment").positional(0),
                    ParamSpec::integer_opt("limit", "Maximum symbols", 20).short('l'),
                ],
                overlay: OverlayType::Picker,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["kg".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["kg search open_vault --limit 50".into()],
            },
            handler: "kg_search".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["kg".into()],
            related: vec!["kg.impact".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "kg.semdiff".into(),
            cli_path: vec!["kg".into(), "semdiff".into()],
            slash: SlashSpec {
                name: "semdiff".into(),
                palette: Some("kg semdiff <base> <head>".into()),
                description:
                    "Structural diff between two git revisions: symbols added, removed or changed"
                        .into(),
                long_description: Some("Snapshots two git revisions (a branch, tag, or sha) by indexing each from a temporary worktree, then reports the symbols added, removed or changed between them, with how each symbol's mentions moved. Changed means the stored declaration shape differs (kind, exported, or position). Uncommitted changes are in neither snapshot.".into()),
                params: vec![
                    ParamSpec::string("base", "Base revision: a branch, tag, or sha")
                        .positional(0),
                    ParamSpec::string("head", "Head revision: a branch, tag, or sha")
                        .positional(1),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["kg".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "kg semdiff main HEAD".into(),
                    "kg semdiff v1.0 v1.1".into(),
                ],
            },
            handler: "kg_semdiff".into(),
            json_output: true,
            streaming: false,
            timeout_secs: Some(3600),
            min_version: None,
            tags: vec!["kg".into(), "semdiff".into(), "diff".into()],
            related: vec!["kg.index".into(), "kg.impact".into()],
        })
        .unwrap();

    // ── Mcp commands ────────────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "mcp.serve".into(),
            cli_path: vec!["mcp".into(), "serve".into()],
            slash: SlashSpec {
                name: "serve".into(),
                palette: Some("mcp serve".into()),
                description: "Serve the graph over MCP (stdio by default, HTTP with --http)".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool("http", "Serve over loopback HTTP instead of stdio"),
                    ParamSpec::string_opt(
                        "db",
                        "Vault to serve. Defaults to this CLI's resolved vault",
                        "",
                    ),
                    ParamSpec::enum_opt(
                        "profile",
                        "Tool profile: micro, memory, coord, code, full, agent",
                        vec![
                            "micro".into(),
                            "memory".into(),
                            "coord".into(),
                            "code".into(),
                            "full".into(),
                            "agent".into(),
                        ],
                        "full",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp serve --http --profile code".into()],
            },
            handler: "mcp_serve".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.doctor".into(), "mcp.selftest".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.doctor".into(),
            cli_path: vec!["mcp".into(), "doctor".into()],
            slash: SlashSpec {
                name: "doctor".into(),
                palette: Some("mcp doctor".into()),
                description: "What is registered, and where — profile, tool counts, client configs"
                    .into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp doctor".into()],
            },
            handler: "mcp_doctor".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.serve".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.add".into(),
            cli_path: vec!["mcp".into(), "add".into()],
            slash: SlashSpec {
                name: "add".into(),
                palette: Some("mcp add".into()),
                description: "Write a client's MCP config for this server".into(),
                long_description: None,
                params: vec![
                    ParamSpec::array(
                        "clients",
                        "Clients to write: claude, cursor, codex, zed, opencode. Comma-separated.",
                        ParamType::Enum { choices: vec!["claude".into(), "cursor".into(), "codex".into(), "zed".into(), "opencode".into()] },
                    ).short('c'),
                    ParamSpec::enum_opt("profile", "Tool profile to register. Defaults to memory for --local, full otherwise.", vec!["micro".into(), "memory".into(), "coord".into(), "code".into(), "full".into(), "agent".into()], ""),
                    ParamSpec::string_opt("url", "Server endpoint. Defaults to the configured URL", ""),
                    ParamSpec::string_opt("token", "Bearer token for the client's header. Defaults to $MEMNOTH_MCP_TOKEN. Never written to memnoth's own config.", ""),
                    ParamSpec::string_opt("token_env", "Name of an env var the host should read the token from, for hosts with documented indirection (Codex); avoids writing the token into the client config", ""),
                    ParamSpec::bool("local", "Register a local stdio server against this vault instead of the cloud endpoint"),
                    ParamSpec::string_opt("team", "Team vault to register a shared team vault path instead of the personal vault; requires --local", ""),
                    ParamSpec::string_opt("db", "Vault path for local registration. Defaults to the configured vault", ""),
                    ParamSpec::bool("allow_writes", "Allow a local server to write beliefs; read-only otherwise"),
                    ParamSpec::bool("dry_run", "Show what would be written without touching a file"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "mcp add --local --clients claude,cursor,codex".into(),
                    "mcp add --clients claude,cursor,codex --profile code".into(),
                ],
            },
            handler: "mcp_add".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.doctor".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.call".into(),
            cli_path: vec!["mcp".into(), "call".into()],
            slash: SlashSpec {
                name: "call".into(),
                palette: None,
                description: "Call one MCP tool without a transport in front of it".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("tool", "Tool name (e.g., kg_status, vault_asof)")
                        .positional(0),
                    ParamSpec::json_opt("args", "Arguments as a JSON object. Defaults to {{}}"),
                    ParamSpec::string_opt("profile", "Profile that gates the call", ""),
                    ParamSpec::bool(
                        "allow_writes",
                        "Allow a mutating tool against a read-only registration",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Session,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp call kg_status --args '{}'".into()],
            },
            handler: "mcp_call".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.serve".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.selftest".into(),
            cli_path: vec!["mcp".into(), "selftest".into()],
            slash: SlashSpec {
                name: "selftest".into(),
                palette: None,
                description: "Run the server's own initialize/tools/list/resources/list probe"
                    .into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp selftest".into()],
            },
            handler: "mcp_selftest".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.doctor".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.manifest".into(),
            cli_path: vec!["mcp".into(), "manifest".into()],
            slash: SlashSpec {
                name: "manifest".into(),
                palette: None,
                description:
                    "Print the machine-readable host manifest (one row per supported agent)".into(),
                long_description: None,
                params: vec![ParamSpec::bool(
                    "compact",
                    "Emit compact JSON (default is pretty)",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp manifest --compact".into()],
            },
            handler: "mcp_manifest".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.doctor".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.remove".into(),
            cli_path: vec!["mcp".into(), "remove".into()],
            slash: SlashSpec {
                name: "remove".into(),
                palette: None,
                description: "Remove a client's MCP registration".into(),
                long_description: None,
                params: vec![
                    ParamSpec::array(
                        "clients",
                        "Clients to remove: claude, cursor, codex, zed, opencode, vscode. Comma-separated, or repeat the flag. Omit to remove from every detected client.",
                        ParamType::Enum { choices: vec!["claude".into(), "cursor".into(), "codex".into(), "zed".into(), "opencode".into(), "vscode".into()] },
                    ),
                    ParamSpec::bool("token", "Also remove the token from the client's config"),
                    ParamSpec::bool("dry_run", "Show what would be removed without touching a file"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp remove --clients cursor --token".into()],
            },
            handler: "mcp_remove".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.add".into(), "mcp.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.list".into(),
            cli_path: vec!["mcp".into(), "list".into()],
            slash: SlashSpec {
                name: "list".into(),
                palette: None,
                description: "List all registered MCP clients".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec!["clients".into()],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp list".into()],
            },
            handler: "mcp_list".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.doctor".into(), "mcp.add".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.activity".into(),
            cli_path: vec!["mcp".into(), "activity".into()],
            slash: SlashSpec {
                name: "activity".into(),
                palette: None,
                description: "Show local MCP tool calls recorded by this machine's servers".into(),
                long_description: None,
                params: vec![ParamSpec::bool("json", "Output as JSON")],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp activity".into()],
            },
            handler: "mcp_activity".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.sync".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.sync".into(),
            cli_path: vec!["mcp".into(), "sync".into()],
            slash: SlashSpec {
                name: "sync".into(),
                palette: None,
                description: "Sync local MCP daily call counts to the cloud".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp sync".into()],
            },
            handler: "mcp_sync".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.activity".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.apply".into(),
            cli_path: vec!["mcp".into(), "apply".into()],
            slash: SlashSpec {
                name: "apply".into(),
                palette: None,
                description: "Apply MCP changes queued from the web MCP page to this device".into(),
                long_description: None,
                params: vec![ParamSpec::bool("json", "Output as JSON")],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp apply".into()],
            },
            handler: "mcp_apply".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.watch".into(), "mcp.connect".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.connect".into(),
            cli_path: vec!["mcp".into(), "connect".into()],
            slash: SlashSpec {
                name: "connect".into(),
                palette: None,
                description: "Pair this computer with your account and keep it in sync in the background"
                    .into(),
                long_description: Some(
                    "Accepts a pairing code or memnoth://connect?code=... link, signs in when needed, registers this computer, uploads its first context snapshot, and starts the background companion that applies web-queued changes and refreshes presence and usage."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt("code", "Pairing code or memnoth://connect?code=... link from the web", "").positional(0),
                    ParamSpec::string_opt("name", "Friendly name shown on the web (defaults to this computer's OS)", ""),
                    ParamSpec::string_opt("project", "Project this computer reports to (defaults to this workspace's project)", ""),
                    ParamSpec::bool("foreground", "Run the companion watcher in this process instead of in the background (does not write a background PID)"),
                    ParamSpec::integer_opt("interval", "Seconds between polls for web-queued changes", 2),
                    ParamSpec::bool("json", "Output as JSON"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "mcp connect ABC123".into(),
                    "mcp connect 'memnoth://connect?code=ABC123'".into(),
                ],
            },
            handler: "mcp_connect".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into(), "pairing".into()],
            related: vec!["mcp.disconnect".into(), "mcp.watch".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.disconnect".into(),
            cli_path: vec!["mcp".into(), "disconnect".into()],
            slash: SlashSpec {
                name: "disconnect".into(),
                palette: None,
                description: "Stop the background companion and unpair this computer".into(),
                long_description: None,
                params: vec![ParamSpec::bool("json", "Output as JSON")],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp disconnect".into()],
            },
            handler: "mcp_disconnect".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into(), "pairing".into()],
            related: vec!["mcp.connect".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.watch".into(),
            cli_path: vec!["mcp".into(), "watch".into()],
            slash: SlashSpec {
                name: "watch".into(),
                palette: None,
                description: "Keep applying web-queued MCP changes and refresh expiring hosted host tokens (Ctrl+C stops)"
                    .into(),
                long_description: None,
                params: vec![
                    ParamSpec::integer_opt("interval", "Seconds between polls", 2),
                    ParamSpec::integer_opt(
                        "snapshot_every",
                        "Seconds between automatic context snapshot uploads",
                        60,
                    ),
                    ParamSpec::bool(
                        "quiet",
                        "Suppress stdout and log errors to mcp/companion.log (background mode)",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp watch --interval 5".into()],
            },
            handler: "mcp_watch".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into(), "pairing".into()],
            related: vec!["mcp.connect".into(), "mcp.apply".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.test".into(),
            cli_path: vec!["mcp".into(), "test".into()],
            slash: SlashSpec {
                name: "test".into(),
                palette: None,
                description: "Run tools/list and a real call to verify the server works".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt("tool", "Tool to call for the real test (default: a no-argument read-only status tool the profile advertises)", ""),
                    ParamSpec::bool("allow_writes", "Allow a mutating probe tool against a read-only registration"),
                    ParamSpec::string_opt("profile", "Profile to use for the test", ""),
                    ParamSpec::array(
                        "clients",
                        "Verify the registered local config of these host clients instead of the CLI self-check: claude, cursor, codex, zed, opencode, vscode, gemini. Cannot be combined with --profile or --allow-writes.",
                        ParamType::Enum { choices: vec!["claude".into(), "cursor".into(), "codex".into(), "zed".into(), "opencode".into(), "vscode".into(), "gemini".into()] },
                    ),
                    ParamSpec::bool("upload", "Upload the result as a connection receipt after the local probe (requires sign-in)"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp test".into(), "mcp test --clients cursor --upload".into()],
            },
            handler: "mcp_test".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.doctor".into(), "mcp.selftest".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.token".into(),
            cli_path: vec!["mcp".into(), "token".into()],
            slash: SlashSpec {
                name: "token".into(),
                palette: None,
                description: "Mint an MCP bearer token from the cloud for this account".into(),
                long_description: Some(
                    "Mints a hosted MCP bearer for the signed-in account. Optional `--project` and `--team` context is carried into the token claims and omitted from the request body when absent."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt(
                        "project",
                        "Cloud project id to bind into the token claims",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "team",
                        "Cloud team id to bind into the token claims",
                        "",
                    ),
                    ParamSpec::bool("json", "Output as JSON"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "mcp token".into(),
                    "mcp token --project 4f2a9c10-0000-4000-8000-000000000001".into(),
                    "mcp token --team 7c9d1e20-0000-4000-8000-000000000002".into(),
                ],
            },
            handler: "mcp_token".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into(), "auth".into()],
            related: vec!["mcp.add".into(), "mcp.connect".into(), "mcp.refresh".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.refresh".into(),
            cli_path: vec!["mcp".into(), "refresh".into()],
            slash: SlashSpec {
                name: "refresh".into(),
                palette: None,
                description: "Refresh stored hosted-MCP bearer tokens in host configs".into(),
                long_description: Some(
                    "Mints one fresh hosted MCP token (with optional `--project`/`--team` context) and rewrites only the stored Authorization bearer for host entries already pointing at the hosted endpoint. Local stdio entries, non-hosted URLs and environment-variable token indirection are reported skipped and left untouched; the token is never printed. `mcp refresh` is the explicit refresh path for opaque tokens and hosts whose stored JWT is not near expiry; OAuth-capable hosts can instead use rotating refresh tokens. The `mcp watch` companion refreshes stored hosted JWTs shortly before expiry."
                        .into(),
                ),
                params: vec![
                    ParamSpec::array(
                        "clients",
                        "Hosts to inspect: claude, cursor, codex, zed, opencode, vscode, gemini. Comma-separated, or repeat the flag. Omit to inspect every detected host.",
                        ParamType::Enum {
                            choices: vec![
                                "claude".into(),
                                "cursor".into(),
                                "codex".into(),
                                "zed".into(),
                                "opencode".into(),
                                "vscode".into(),
                                "gemini".into(),
                            ],
                        },
                    ),
                    ParamSpec::string_opt(
                        "project",
                        "Cloud project id to bind into the refreshed token claims",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "team",
                        "Cloud team id to bind into the refreshed token claims",
                        "",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "mcp refresh".into(),
                    "mcp refresh --clients cursor,codex".into(),
                    "mcp refresh --project 4f2a9c10-0000-4000-8000-000000000001".into(),
                ],
            },
            handler: "mcp_refresh".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into(), "auth".into()],
            related: vec!["mcp.token".into(), "mcp.watch".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.logs".into(),
            cli_path: vec!["mcp".into(), "logs".into()],
            slash: SlashSpec {
                name: "logs".into(),
                palette: None,
                description: "Show MCP server logs (agent events, lifecycle)".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt(
                        "session",
                        "Session to show logs for (default: all sessions)",
                        "",
                    ),
                    ParamSpec::integer_opt("tail", "Number of events to show from the end", 50),
                    ParamSpec::bool("json", "Output as JSON"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp logs --tail 50".into()],
            },
            handler: "mcp_logs".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.doctor".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.profile.show".into(),
            cli_path: vec!["mcp".into(), "profile".into(), "show".into()],
            slash: SlashSpec {
                name: "show".into(),
                palette: None,
                description: "Show the current active MCP profile".into(),
                long_description: None,
                params: vec![ParamSpec::bool("json", "Output as JSON")],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp profile show".into()],
            },
            handler: "mcp_profile_show".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.profile.set".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.profile.set".into(),
            cli_path: vec!["mcp".into(), "profile".into(), "set".into()],
            slash: SlashSpec {
                name: "set".into(),
                palette: None,
                description: "Set the active MCP profile".into(),
                long_description: None,
                params: vec![
                    ParamSpec::enum_param(
                        "profile",
                        "Profile name",
                        vec![
                            "micro".into(),
                            "memory".into(),
                            "coord".into(),
                            "code".into(),
                            "full".into(),
                            "agent".into(),
                        ],
                    )
                    .positional(0),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp profile set code".into()],
            },
            handler: "mcp_profile_set".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.profile.show".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.exposes".into(),
            cli_path: vec!["mcp".into(), "exposes".into()],
            slash: SlashSpec {
                name: "exposes".into(),
                palette: None,
                description: "Show what tools each profile advertises".into(),
                long_description: None,
                params: vec![ParamSpec::bool("json", "Output as JSON")],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp exposes".into()],
            },
            handler: "mcp_exposes".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.profile.show".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "mcp.restart".into(),
            cli_path: vec!["mcp".into(), "restart".into()],
            slash: SlashSpec {
                name: "restart".into(),
                palette: None,
                description: "Restart the MCP server".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt("server", "Server name (for HTTP servers)", ""),
                    ParamSpec::bool("force", "Force restart even if not running"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["mcp".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["mcp restart".into()],
            },
            handler: "mcp_restart".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["mcp".into()],
            related: vec!["mcp.serve".into()],
        })
        .unwrap();

    // ── Diagnostics commands ────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "doctor".into(),
            cli_path: vec!["doctor".into()],
            slash: SlashSpec {
                name: "doctor".into(),
                palette: Some("doctor".into()),
                description: "Report what is wired: paths, versions, profiles, clients".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["diagnostics".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["doctor".into()],
            },
            handler: "doctor".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["diagnostics".into()],
            related: vec![],
        })
        .unwrap();
    builder = builder
        .command(CommandSpec {
            id: "drift".into(),
            cli_path: vec!["drift".into()],
            slash: SlashSpec {
                name: "drift".into(),
                palette: Some("drift [--since WHEN]".into()),
                description: "Beliefs contradicted by current code/config/tests".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt(
                    "since",
                    "Only show contradictions since WHEN",
                    "",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["diagnostics".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["drift".into(), "drift --since 2026-01-01".into()],
            },
            handler: "drift".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["drift".into(), "diagnostics".into()],
            related: vec!["vault.contradictions".into(), "kg.search".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "simulate".into(),
            cli_path: vec!["simulate".into()],
            slash: SlashSpec {
                name: "simulate".into(),
                palette: Some("simulate <change>".into()),
                description: "Dry-run plan with zero writes".into(),
                long_description: None,
                params: vec![ParamSpec::string(
                    "change",
                    "Change to simulate: file path, symbol, or description",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["diagnostics".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "simulate rename foo to bar".into(),
                    "simulate modify src/main.rs".into(),
                ],
            },
            handler: "simulate".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["simulate".into(), "diagnostics".into()],
            related: vec!["kg.impact".into(), "sandbox.check".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "lineage".into(),
            cli_path: vec!["lineage".into()],
            slash: SlashSpec {
                name: "lineage".into(),
                palette: Some("lineage <entity> [--depth N]".into()),
                description: "Trace source to belief to decision to code, every edge dated".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("entity", "Entity whose provenance to trace"),
                    ParamSpec::string_opt("depth", "How many relation hops to follow", "3"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["memory".into()],
                aliases: vec!["vault.explain".into()],
                hidden: true,
                deprecated: None,
                examples: vec!["lineage rate_limit".into()],
            },
            handler: "lineage".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["lineage".into(), "memory".into()],
            related: vec!["vault.history".into(), "report.receipt".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "why".into(),
            cli_path: vec!["why".into()],
            slash: SlashSpec {
                name: "why".into(),
                palette: Some("why <symbol> [--at WHEN]".into()),
                description: "Why this code is like this: belief, code, and supersession chain"
                    .into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("symbol", "Symbol to explain"),
                    ParamSpec::string_opt("at", "Read the vault as it stood at WHEN", ""),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["memory".into(), "code".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "why rate_limit".into(),
                    "why rate_limit --at 2026-09-01".into(),
                ],
            },
            handler: "why".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["why".into(), "memory".into(), "code".into()],
            related: vec![
                "lineage".into(),
                "vault.asof".into(),
                "vault.history".into(),
            ],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "impact".into(),
            cli_path: vec!["impact".into()],
            slash: SlashSpec {
                name: "impact".into(),
                palette: Some("impact <symbol> [--depth N] [--diff]".into()),
                description: "What breaks if this changes: exact and likely callers, tests".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("symbol", "Symbol or file whose blast radius to measure"),
                    ParamSpec::string_opt("depth", "How many reference hops to follow", "2"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["code".into()],
                aliases: vec!["kg.impact".into()],
                hidden: true,
                deprecated: None,
                examples: vec!["impact rate_limit".into(), "impact --diff".into()],
            },
            handler: "impact".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["impact".into(), "code".into()],
            related: vec!["kg.impact".into(), "kg.tests-for".into()],
        })
        .unwrap();

    // The evidence chain is one read-only composition over the four backends
    // above, projected onto the memory surface. It stays hidden from `--help`
    // (apply_public_surface also hides it) but remains a real, typeable verb.
    builder = builder
        .command(CommandSpec {
            id: "evidence".into(),
            cli_path: vec!["evidence".into()],
            slash: SlashSpec {
                name: "evidence".into(),
                palette: Some("evidence <subject>".into()),
                description: "Compose belief, author, approval, commit and impact for one subject"
                    .into(),
                long_description: Some(
                    "Five read-only pages over the existing why, lineage, receipt and impact \
                     backends. Every link states whether it was measured, partial, \
                     not_recorded or stale. Nothing is upgraded to a receipt on the strength \
                     of a session-only approval."
                        .into(),
                ),
                params: vec![ParamSpec::string(
                    "subject",
                    "Symbol or entity whose evidence chain to compose",
                )],
                overlay: OverlayType::Fullscreen,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["memory".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["evidence rate_limit".into()],
            },
            handler: "evidence".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["evidence".into(), "memory".into()],
            related: vec![
                "why".into(),
                "lineage".into(),
                "report.receipt".into(),
                "impact".into(),
            ],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "team-pack".into(),
            cli_path: vec!["team-pack".into()],
            slash: SlashSpec {
                name: "team-pack".into(),
                palette: None,
                description: "Build, preview or apply a team context pack".into(),
                long_description: Some(
                    "Build validates a pack manifest and returns its canonical hash. \
                     Preview trims for one viewer and returns counts by reason only. \
                     Apply plans first and is a dry run unless --apply is given."
                        .into(),
                ),
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["team-pack".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "team-pack build --name cohort --owner owner-1".into(),
                    "team-pack preview --pack <JSON>".into(),
                    "team-pack apply --pack <JSON> --vault <PATH>".into(),
                ],
            },
            handler: "team_pack".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["team-pack".into(), "team".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "counterfactual".into(),
            cli_path: vec!["counterfactual".into()],
            slash: SlashSpec {
                name: "counterfactual".into(),
                palette: None,
                description: "Replay a named branch over a named trunk state".into(),
                long_description: Some(
                    "Reads a named scenario document, replays the branch overlay over \
                     the trunk declarations, and returns a receipt whose hash is a \
                     deterministic function of the recorded fields alone. Writes nothing."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string(
                        "scenario",
                        "Path to a mn-counterfactual/1 scenario document",
                    ),
                    ParamSpec::string("trunk", "Name of the trunk state to fork from"),
                    ParamSpec::string("branch", "Name of the branch overlay to replay"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["counterfactual".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "counterfactual --scenario scenario.json --trunk main@7 --branch port-fix"
                        .into(),
                ],
            },
            handler: "counterfactual".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["counterfactual".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "prefetch".into(),
            cli_path: vec!["prefetch".into()],
            slash: SlashSpec {
                name: "prefetch".into(),
                palette: None,
                description: "Shadow-mode predictive prefetch receipt from observed turn signals"
                    .into(),
                long_description: Some(
                    "Reads turn signals as a JSON array plus used, wasted and missed \
                     counters, plans candidates in shadow mode, and returns the receipt. \
                     Nothing is served or injected."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt(
                        "signals",
                        "Turn signals as a JSON array of {piece_ref,kind,used,at_ms} objects",
                        "",
                    ),
                    ParamSpec::integer_opt(
                        "used",
                        "Offered pieces the next prompt actually used",
                        0,
                    ),
                    ParamSpec::integer_opt(
                        "wasted",
                        "Offered pieces that were given room but never used",
                        0,
                    ),
                    ParamSpec::integer_opt(
                        "missed",
                        "Needed pieces that were not predicted at all",
                        0,
                    ),
                    ParamSpec {
                        name: "threshold".into(),
                        description: "Selection threshold in 0.0..=1.0".into(),
                        param_type: ParamType::Float {
                            min: Some(0.0),
                            max: Some(1.0),
                        },
                        required: false,
                        default: Some(serde_json::json!(0.5)),
                        short: None,
                        long: None,
                        env: None,
                        positional: false,
                        position: None,
                        hidden: false,
                        deprecated: None,
                    },
                    ParamSpec::integer_opt(
                        "min_support",
                        "Minimum per-reference support before a candidate is emitted",
                        1,
                    ),
                    ParamSpec::integer_opt(
                        "graph_generation",
                        "Graph generation the candidates are compiled against",
                        0,
                    ),
                    ParamSpec::string_opt(
                        "git_head",
                        "Git HEAD the candidates are compiled against",
                        "",
                    ),
                    ParamSpec::integer_opt(
                        "vault_as_of",
                        "Vault as-of time in Unix seconds the candidates are compiled against",
                        0,
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["prefetch".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "prefetch --signals '[{\"piece_ref\":\"a\",\"kind\":\"fact\",\"used\":true,\"at_ms\":1}]' --used 1"
                        .into(),
                ],
            },
            handler: "prefetch".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["prefetch".into()],
            related: vec!["watchdog".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "watchdog".into(),
            cli_path: vec!["watchdog".into()],
            slash: SlashSpec {
                name: "watchdog".into(),
                palette: None,
                description: "Propose-only watchdog evaluation of watch signals".into(),
                long_description: Some(
                    "Reads signals (and any existing proposal pool) from a JSON file, \
                     runs one evaluate-only sweep at the given precision floor, and \
                     returns the receipt. No proposal is accepted, dismissed or executed."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt(
                        "id",
                        "Identity of the watchdog contract being evaluated",
                        "watchdog",
                    ),
                    ParamSpec::enum_opt(
                        "precision_floor",
                        "Precision bar for admitting a new proposal",
                        vec!["low".into(), "medium".into(), "high".into()],
                        "medium",
                    ),
                    ParamSpec {
                        required: false,
                        ..ParamSpec::string_opt(
                            "input",
                            "JSON file with a signals array, or signals plus existing proposals",
                            "",
                        )
                    },
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["watchdog".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "watchdog --id vault-rot --precision-floor medium --input signals.json".into(),
                ],
            },
            handler: "watchdog".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["watchdog".into()],
            related: vec!["prefetch".into()],
        })
        .unwrap();

    // Bounded, I/O-free receipt cores for approval tiers, OAuth grants,
    // hooks and profile caps. Hidden because they are proof surfaces, not
    // daily verbs.

    builder = builder
        .command(CommandSpec {
            id: "context-compile".into(),
            cli_path: vec!["context-compile".into()],
            slash: SlashSpec {
                name: "context-compile".into(),
                palette: None,
                description: "Compile a task-context manifest into shown and trimmed pieces".into(),
                long_description: Some(
                    "Reads a task-context manifest JSON, lowers its candidates against \
                     the named target under the requested token budget, and returns one \
                     receipt per candidate: shown with its token charge and provenance, \
                     or skipped with the core's trim reason. Exact facts are preserved."
                        .into(),
                ),
                params: vec![ParamSpec::string(
                    "manifest",
                    "Path to the task-context manifest JSON",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["context".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["context-compile --manifest manifest.json".into()],
            },
            handler: "context_compile".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["context".into(), "context-compile".into()],
            related: vec!["context-verify".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "context-verify".into(),
            cli_path: vec!["context-verify".into()],
            slash: SlashSpec {
                name: "context-verify".into(),
                palette: None,
                description: "Re-derive a settled turn's context receipt from its session file"
                    .into(),
                long_description: Some(
                    "Reads one settled turn from a session tape, re-hashes its recorded \
                     layer pieces, and reports whether the recorded prefix hash \
                     re-derives exactly. The report carries hashes, counts and reason \
                     labels only. Exits non-zero when the verdict is not rederived."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string(
                        "session",
                        "Path to the .jsonl session file holding the settled turn",
                    )
                    .positional(0),
                    ParamSpec {
                        required: false,
                        ..ParamSpec::integer(
                            "turn",
                            "Zero-based receipt index; omitted selects the most recent settled turn",
                        )
                    },
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["context".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "context-verify session.jsonl".into(),
                    "context-verify session.jsonl --turn 0".into(),
                ],
            },
            handler: "context_verify".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["context".into(), "context-verify".into()],
            related: vec!["context-compile".into()],
        })
        .unwrap();

    // ── Cloud commands ──────────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "cloud.login".into(),
            cli_path: vec!["cloud".into(), "login".into()],
            slash: SlashSpec {
                name: "login".into(),
                palette: Some("login".into()),
                description: "Authenticate with memnoth cloud".into(),
                long_description: None,
                params: vec![ParamSpec::enum_opt(
                    "provider",
                    "Auth provider: github, zitadel, oidc",
                    vec!["github".into(), "zitadel".into(), "oidc".into()],
                    "github",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["cloud".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["cloud login --provider github".into()],
            },
            handler: "cloud_login".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["cloud".into(), "auth".into()],
            related: vec!["cloud.logout".into(), "cloud.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "cloud.logout".into(),
            cli_path: vec!["cloud".into(), "logout".into()],
            slash: SlashSpec {
                name: "logout".into(),
                palette: Some("logout".into()),
                description: "Revoke cloud credentials and sign out".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["cloud".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["cloud logout".into()],
            },
            handler: "cloud_logout".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["cloud".into(), "auth".into()],
            related: vec!["cloud.login".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "cloud.status".into(),
            cli_path: vec!["cloud".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                palette: None,
                description: "Show cloud authentication and sync status".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["cloud".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["cloud status".into()],
            },
            handler: "cloud_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["cloud".into()],
            related: vec!["cloud.sync".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "cloud.sync".into(),
            cli_path: vec!["cloud".into(), "sync".into()],
            slash: SlashSpec {
                name: "sync".into(),
                palette: Some("sync".into()),
                description: "Sync local vault and graph to cloud".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool("full", "Full sync including history"),
                    ParamSpec::enum_opt(
                        "direction",
                        "Sync direction: up, down, both",
                        vec!["up".into(), "down".into(), "both".into()],
                        "both",
                    ),
                ],
                overlay: OverlayType::Wizard,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["cloud".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["cloud sync --direction up".into()],
            },
            handler: "cloud_sync".into(),
            json_output: true,
            streaming: false,
            timeout_secs: Some(300),
            min_version: None,
            tags: vec!["cloud".into()],
            related: vec!["cloud.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "cloud.profile".into(),
            cli_path: vec!["cloud".into(), "profile".into()],
            slash: SlashSpec {
                name: "profile".into(),
                palette: None,
                description: "Manage cloud profile settings".into(),
                long_description: None,
                params: vec![ParamSpec::string("name", "Profile name").positional(0)],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["cloud".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["cloud profile default".into()],
            },
            handler: "cloud_profile".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["cloud".into()],
            related: vec!["cloud.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "cloud.billing".into(),
            cli_path: vec!["cloud".into(), "billing".into()],
            slash: SlashSpec {
                name: "billing".into(),
                // The card lives in the console, not in the session: `/credits`
                // was a CLI-only alias for a cloud balance and is retired with
                // the rest of the local credit surface (W2-11). `mn cloud
                // billing` still answers.
                palette: None,
                description: "Manage cloud billing and payment methods".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["cloud".into(), "billing".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["cloud billing".into()],
            },
            handler: "cloud_billing".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["cloud".into(), "billing".into()],
            related: vec![],
        })
        .unwrap();

    // ── Encrypted vault sync (beta) ─────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "sync.status".into(),
            cli_path: vec!["sync".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                palette: None,
                description: "Show the encrypted-sync cursor (org, project, or team scope)"
                    .into(),
                long_description: Some(
                    "Reads the local encrypted-snapshot cursor. With no scope flag it is the legacy org-wide snapshot; `--project ID` or `--team ID` selects one encrypted project/team namespace and its separate local state directory. This does not read the plaintext `/vault` belief projection (`mn vault sync --project/--team`)."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt(
                        "project",
                        "Cloud project id: encrypted snapshot namespace for that project",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "team",
                        "Cloud team id: encrypted snapshot namespace for that team (mutually exclusive with --project)",
                        "",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["sync".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "sync status".into(),
                    "sync status --project 4f2a9c10-0000-4000-8000-000000000001".into(),
                    "sync status --team 7c9a1e20-0000-4000-8000-000000000002".into(),
                ],
            },
            handler: "sync_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["sync".into()],
            related: vec!["sync.now".into(), "sync.pause".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "sync.now".into(),
            cli_path: vec!["sync".into(), "now".into()],
            slash: SlashSpec {
                name: "now".into(),
                palette: None,
                description: "Pull the newest encrypted manifest, then push this vault".into(),
                long_description: Some(
                    "Encrypted whole-vault snapshot sync (`sync restore` decrypts it). With no scope flag it uses the legacy org-wide snapshot; `--project ID` or `--team ID` selects one project/team encrypted namespace, derives a domain-separated key from the recovery phrase, and keeps separate local state under `~/.memnoth/sync/scopes/{project,team}/<id>` while pushing/pulling through the scoped cloud endpoints. This is not the plaintext `/vault` belief projection (`mn vault sync`). The recovery phrase and ciphertext are never logged."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt(
                        "phrase",
                        "Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "project",
                        "Cloud project id: encrypted snapshot namespace for that project",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "team",
                        "Cloud team id: encrypted snapshot namespace for that team (mutually exclusive with --project)",
                        "",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["sync".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "sync now --phrase '…'".into(),
                    "sync now --project 4f2a9c10-0000-4000-8000-000000000001 --phrase '…'".into(),
                    "sync now --team 7c9a1e20-0000-4000-8000-000000000002 --phrase '…'".into(),
                ],
            },
            handler: "sync_now".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["sync".into()],
            related: vec!["sync.status".into(), "sync.restore".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "sync.pause".into(),
            cli_path: vec!["sync".into(), "pause".into()],
            slash: SlashSpec {
                name: "pause".into(),
                palette: None,
                description: "Stop automatic sync; explicit now still works".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["sync".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["sync pause".into()],
            },
            handler: "sync_pause".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["sync".into()],
            related: vec!["sync.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "sync.restore".into(),
            cli_path: vec!["sync".into(), "restore".into()],
            slash: SlashSpec {
                name: "restore".into(),
                palette: None,
                description: "Restore this vault from the newest encrypted manifest".into(),
                long_description: Some(
                    "Decrypts and installs the newest encrypted whole-vault snapshot for the org (default) or one `--project`/`--team` scope. The scope uses the same domain-separated key and separate local cursor as `sync now`; the plaintext `/vault` belief projection is a different command (`mn vault sync`)."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string_opt(
                        "phrase",
                        "Recovery phrase; falls back to MEMNOTH_SYNC_PHRASE",
                        "",
                    ),
                    ParamSpec::bool("force", "Replace a vault that exists locally"),
                    ParamSpec::string_opt(
                        "project",
                        "Cloud project id: encrypted snapshot namespace for that project",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "team",
                        "Cloud team id: encrypted snapshot namespace for that team (mutually exclusive with --project)",
                        "",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["sync".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "sync restore --phrase '…' --force".into(),
                    "sync restore --project 4f2a9c10-0000-4000-8000-000000000001 --phrase '…'".into(),
                    "sync restore --team 7c9a1e20-0000-4000-8000-000000000002 --phrase '…'".into(),
                ],
            },
            handler: "sync_restore".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["sync".into()],
            related: vec!["sync.status".into(), "sync.now".into()],
        })
        .unwrap();

    // ── Config commands ─────────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "config.get".into(),
            cli_path: vec!["config".into(), "get".into()],
            slash: SlashSpec {
                name: "get".into(),
                palette: None,
                description: "Get a configuration value".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("key", "Configuration key (dot-notation)").positional(0),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["config get provider.model".into()],
            },
            handler: "config_get".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["config".into()],
            related: vec!["config.set".into(), "config.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "config.set".into(),
            cli_path: vec!["config".into(), "set".into()],
            slash: SlashSpec {
                name: "set".into(),
                palette: None,
                description: "Set a configuration value".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("key", "Configuration key (dot-notation)").positional(0),
                    ParamSpec::string("value", "Configuration value").positional(1),
                ],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["config set provider.model claude-sonnet-4-5".into()],
            },
            handler: "config_set".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["config".into()],
            related: vec!["config.get".into(), "config.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "config.list".into(),
            cli_path: vec!["config".into(), "list".into()],
            slash: SlashSpec {
                name: "list".into(),
                palette: None,
                description: "List all configuration values".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["config list".into()],
            },
            handler: "config_list".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["config".into()],
            related: vec!["config.get".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "config.explain".into(),
            cli_path: vec!["config".into(), "explain".into()],
            slash: SlashSpec {
                name: "explain".into(),
                palette: None,
                description: "Explain where a configuration value comes from".into(),
                long_description: Some(
                    "Names the layer that supplies a key's effective value (config file, environment, or default), whether another layer overrides the file, and the command that would change it.".into(),
                ),
                params: vec![
                    ParamSpec::string("key", "Configuration key (dot-notation)").positional(0),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["config explain provider.model".into()],
            },
            handler: "config_explain".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["config".into()],
            related: vec![
                "config.get".into(),
                "config.set".into(),
                "config.list".into(),
            ],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "ask".into(),
            cli_path: vec!["ask".into()],
            slash: SlashSpec {
                name: "ask".into(),
                palette: None,
                description: "Ask one question and print the answer".into(),
                long_description: Some(
                    "One provider turn without the screen: the prompt comes from the argument, `-p`, or stdin; output is text, one JSON envelope, or one event per line.".into(),
                ),
                params: vec![
                    ParamSpec::string_opt("prompt", "Prompt; stdin when omitted", "").short('p'),
                    ParamSpec::enum_opt(
                        "output-format",
                        "Output shape: text, json, jsonl",
                        vec!["text".into(), "json".into(), "jsonl".into()],
                        "text",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["session".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "ask \"what changed in this repo?\"".into(),
                    "printf 'hello\\n' | ask --output-format json".into(),
                ],
            },
            handler: "ask".into(),
            json_output: true,
            streaming: true,
            timeout_secs: None,
            min_version: None,
            tags: vec!["session".into()],
            related: vec!["session.start".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "version".into(),
            cli_path: vec!["version".into()],
            slash: SlashSpec {
                name: "version".into(),
                palette: None,
                description: "Print the version, build target and commit".into(),
                long_description: Some(
                    "The same version `--version` prints, with the build target and commit in `--json` so a bug report can name the exact artifact.".into(),
                ),
                params: vec![ParamSpec::bool("json", "Output as JSON")],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["version".into(), "version --json".into()],
            },
            handler: "version".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["config".into()],
            related: vec!["doctor".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "bench".into(),
            cli_path: vec!["bench".into()],
            slash: SlashSpec {
                name: "bench".into(),
                palette: None,
                description: "Run proof benchmarks (MTS-60, TRS, KG)".into(),
                long_description: Some(
                    "Run a pinned model against a committed task suite N times and report a 95% bootstrap confidence interval. Outputs a scoreboard JSON and an ablation matrix.".into(),
                ),
                params: vec![
                    ParamSpec::string_opt("suite", "Benchmark suite: mts, trs, kg", "mts"),
                    ParamSpec::bool("json", "Output as JSON"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["bench run --suite mts --json".into()],
            },
            handler: "bench".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["proof".into()],
            related: vec!["version".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "help".into(),
            cli_path: vec!["help".into()],
            slash: SlashSpec {
                name: "help".into(),
                palette: None,
                description: "Print help, including hidden verbs with --all".into(),
                long_description: Some(
                    "`help` renders the visible surface, `help <verb>` renders one verb, and `help --all` lists every verb the build accepts, marking the hidden ones.".into(),
                ),
                params: vec![
                    ParamSpec::string_opt("verb", "Verb to describe", ""),
                    ParamSpec::bool("all", "Include hidden verbs"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "help".into(),
                    "help vault".into(),
                    "help --all".into(),
                ],
            },
            handler: "help".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["config".into()],
            related: vec!["version".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "schema".into(),
            cli_path: vec!["schema".into()],
            slash: SlashSpec {
                name: "schema".into(),
                palette: None,
                description: "Print the command registry as JSON".into(),
                long_description: Some(
                    "The machine-readable form of every command specification, for generated clients and drift checks. `--check --output <file>` fails when the committed file disagrees with the registry.".into(),
                ),
                params: vec![
                    ParamSpec::string_opt("output", "Write to this file instead of stdout", ""),
                    ParamSpec::bool("check", "Compare --output against the registry"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["config".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec![
                    "schema".into(),
                    "schema --check --output docs/cli/schema.json".into(),
                ],
            },
            handler: "schema".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["config".into()],
            related: vec!["docs".into(), "help".into()],
        })
        .unwrap();

    // ── Completion commands ─────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "completion.install".into(),
            cli_path: vec!["completion".into(), "install".into()],
            slash: SlashSpec {
                name: "install".into(),
                palette: None,
                description: "Install shell completions for memnoth".into(),
                long_description: None,
                params: vec![
                    ParamSpec::enum_opt(
                        "shell",
                        "Shell: bash, zsh, fish, powershell",
                        vec![
                            "bash".into(),
                            "zsh".into(),
                            "fish".into(),
                            "powershell".into(),
                        ],
                        "bash",
                    )
                    .short('s'),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["completion".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["completion install --shell zsh".into()],
            },
            handler: "completion_install".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["completion".into()],
            related: vec!["completion.show".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "completion.show".into(),
            cli_path: vec!["completion".into(), "show".into()],
            slash: SlashSpec {
                name: "show".into(),
                palette: None,
                description: "Print shell completions for memnoth".into(),
                long_description: None,
                params: vec![
                    ParamSpec::enum_opt(
                        "shell",
                        "Shell: bash, zsh, fish, powershell",
                        vec![
                            "bash".into(),
                            "zsh".into(),
                            "fish".into(),
                            "powershell".into(),
                        ],
                        "bash",
                    )
                    .short('s'),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["completion".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["completion show --shell bash".into()],
            },
            handler: "completion_show".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["completion".into()],
            related: vec!["completion.install".into()],
        })
        .unwrap();
    builder = builder
        .command(CommandSpec {
            id: "docs".into(),
            cli_path: vec!["docs".into()],
            slash: SlashSpec {
                name: "docs".into(),
                palette: Some("docs".into()),
                description: "Generate Markdown documentation from command registry".into(),
                long_description: Some("Outputs all command specifications as Markdown. Use --output to write to a file, otherwise prints to stdout. `--check` compares the file against the registry and exits non-zero when they disagree.".into()),
                params: vec![
                    ParamSpec::string_opt("output", "Output file path (default: stdout)", "").short('o'),
                    ParamSpec::bool(
                        "check",
                        "Compare --output against the registry; exit non-zero when stale",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["docs".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "docs --output docs/cli/command-surface.md".into(),
                    "docs --check --output docs/cli/command-surface.md".into(),
                    "docs".into(),
                ],
            },
            handler: "docs".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["docs".into()],
            related: vec![],
        })
        .unwrap();

    // ── Product verbs with no subcommand ───────────────────────────
    //
    // Transcribed from `src/cli.rs`: one spec per leaf verb, with the flags
    // clap actually accepts. A verb missing here is a verb `mn docs` and the
    // completions cannot describe, which is why the gaps were visible as
    // silence rather than as errors.

    // `usage` and `stats` are retired (W2-11): the credit ledger is a cloud
    // surface, not a CLI verb. `mn cloud usage` and `mn cloud billing` still
    // answer, and `POST /api/v1/credits/purchase` is untouched; what is gone is
    // the local verb that made a second, credit-shaped command line out of it.

    builder = builder
        .command(CommandSpec {
            id: "update".into(),
            cli_path: vec!["update".into()],
            slash: SlashSpec {
                name: "update".into(),
                palette: None,
                description: "Check for and apply updates".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool("check", "Only check for updates, don't apply"),
                    ParamSpec::string_opt("channel", "Release channel to check/use", ""),
                    ParamSpec::string_opt(
                        "version",
                        "Specific version to install (e.g. 0.3.1)",
                        "",
                    ),
                    ParamSpec::bool(
                        "no-verify",
                        "Install without verifying the release signature",
                    ),
                    ParamSpec::bool(
                        "list",
                        "List the versions this release host advertises, without installing",
                    ),
                    ParamSpec::bool(
                        "history",
                        "Show the updates recorded on this machine, without installing",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["update --check".into()],
            },
            handler: "update".into(),
            json_output: false,
            streaming: false,
            timeout_secs: Some(600),
            min_version: None,
            tags: vec!["product".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "install".into(),
            cli_path: vec!["install".into()],
            slash: SlashSpec {
                name: "install".into(),
                palette: None,
                description: "Install this memnoth build into the install directory".into(),
                long_description: None,
                params: vec![ParamSpec::bool(
                    "force",
                    "Force reinstall even if already installed",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["install".into()],
            },
            handler: "install".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into()],
            related: vec!["uninstall".into(), "update".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "uninstall".into(),
            cli_path: vec!["uninstall".into()],
            slash: SlashSpec {
                name: "uninstall".into(),
                palette: None,
                description: "Uninstall memnoth".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool("keep_state", "Keep configuration and state files"),
                    ParamSpec::bool("yes", "Answer yes without asking"),
                    ParamSpec::bool(
                        "dry_run",
                        "Show what would be uninstalled without uninstalling",
                    ),
                ],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::Destructive,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["uninstall --keep-state".into()],
            },
            handler: "uninstall".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into()],
            related: vec!["install".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "setup".into(),
            cli_path: vec!["setup".into()],
            slash: SlashSpec {
                name: "setup".into(),
                palette: None,
                description: "First-run setup: vault, code graph, auth, MCP, provider, config"
                    .into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt(
                        "skip",
                        "Skip steps (comma-separated: vault,graph,auth,mcp,completions,provider,config,sandbox)",
                        "",
                    ),
                    ParamSpec::bool("yes", "Accept defaults, don't prompt"),
                ],
                overlay: OverlayType::Wizard,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["setup --yes".into()],
            },
            handler: "setup".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into()],
            related: vec!["doctor".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "open".into(),
            cli_path: vec!["open".into()],
            slash: SlashSpec {
                name: "open".into(),
                palette: None,
                description: "Open a deep-link to the memnoth cloud console".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt(
                        "page",
                        "Console page: dashboard, projects, sessions, settings, usage, org, teams, api-keys, workspaces",
                        "dashboard",
                    )
                    .positional(0),
                    ParamSpec::string_opt("project-id", "Project ID (for projects page)", ""),
                    ParamSpec::string_opt("session-id", "Session ID (for sessions page)", ""),
                    ParamSpec::bool("no-browser", "Don't open the browser automatically"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["open usage".into()],
            },
            handler: "open".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into()],
            related: vec![],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "serve".into(),
            cli_path: vec!["serve".into()],
            slash: SlashSpec {
                name: "serve".into(),
                palette: None,
                description: "Serve the graph and vault over a local HTTP API".into(),
                long_description: None,
                params: vec![
                    ParamSpec::integer_opt("port", "Port to listen on", 3030).short('p'),
                    ParamSpec::string_opt("host", "Host to bind to", "127.0.0.1"),
                    ParamSpec::bool(
                        "phone",
                        "Bind to the LAN address with a fresh token and show a phone URL and QR code",
                    ),
                    ParamSpec::bool(
                        "allow-prompts",
                        "Let token holders send prompts to the model, with read-only vault and graph tools",
                    ),
                    ParamSpec::bool("cors", "Enable CORS for all origins"),
                    ParamSpec::string_opt("token", "Bearer token every request must present", ""),
                    ParamSpec::string_opt("graph-path", "Path to serve the kg index from", ""),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["serve --port 3030".into()],
            },
            handler: "serve".into(),
            json_output: true,
            streaming: true,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into()],
            related: vec!["watch".into(), "mcp.serve".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "batch".into(),
            cli_path: vec!["batch".into()],
            slash: SlashSpec {
                name: "batch".into(),
                palette: None,
                description: "Fan a task out across isolated worktrees".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("task", "Task description").positional(0),
                    ParamSpec::integer_opt("workers", "Number of workers to spawn", 4).short('w'),
                    ParamSpec::string_opt(
                        "command",
                        "Command to run in each worker (e.g. cargo test)",
                        "",
                    ),
                    ParamSpec::string_opt("claim-glob", "Path glob for claims", ""),
                    ParamSpec::integer_opt("claim-ttl", "Claim TTL in seconds", 1800),
                    ParamSpec::string_opt(
                        "workdir",
                        "Working directory relative to worktree root",
                        "",
                    ),
                    ParamSpec::enum_opt(
                        "format",
                        "Output format",
                        vec!["text".into(), "json".into()],
                        "text",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["batch \"split the migration\" --workers 4".into()],
            },
            handler: "batch".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into(), "worktree".into()],
            related: vec!["parallel".into(), "worktree".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "parallel".into(),
            cli_path: vec!["parallel".into()],
            slash: SlashSpec {
                name: "parallel".into(),
                palette: None,
                description: "Run one command in parallel across worktrees".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("command", "Command to execute").positional(0),
                    ParamSpec::string_opt(
                        "targets",
                        "Target worktree names or branches (empty = all non-main worktrees)",
                        "",
                    ),
                    ParamSpec::string_opt("args", "Arguments to pass to the command", ""),
                    ParamSpec::integer_opt("max-concurrent", "Maximum concurrent executions", 4)
                        .short('j'),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["parallel cargo test".into()],
            },
            handler: "parallel".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into(), "worktree".into()],
            related: vec!["batch".into(), "worktree".into()],
        })
        .unwrap();
    // ── Headless agents ─────────────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "agents.list".into(),
            cli_path: vec!["agents".into(), "list".into()],
            slash: SlashSpec {
                name: "agents list".into(),
                palette: None,
                description: "List headless agents in the coordination room".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["agents".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["agents list".into()],
            },
            handler: "agents_list".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["agents".into()],
            related: vec!["agents.run".into(), "agents.result".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "agents.run".into(),
            cli_path: vec!["agents".into(), "run".into()],
            slash: SlashSpec {
                name: "agents run".into(),
                palette: None,
                description: "Run a headless agent task (not implemented in this build)".into(),
                long_description: None,
                params: vec![ParamSpec::string("task", "Task description").positional(0)],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["agents".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["agents run index the workspace".into()],
            },
            handler: "agents_run".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["agents".into()],
            related: vec!["agents.result".into(), "agents.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "agents.result".into(),
            cli_path: vec!["agents".into(), "result".into()],
            slash: SlashSpec {
                name: "agents result".into(),
                palette: None,
                description: "Show the result of an agent run".into(),
                long_description: None,
                params: vec![ParamSpec::string("id", "Worker id").positional(0)],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["agents".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["agents result w-abc123".into()],
            },
            handler: "agents_result".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["agents".into()],
            related: vec!["agents.run".into(), "agents.unpack".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "agents.unpack".into(),
            cli_path: vec!["agents".into(), "unpack".into()],
            slash: SlashSpec {
                name: "agents unpack".into(),
                palette: None,
                description: "Unpack an agent's result artifacts".into(),
                long_description: None,
                params: vec![ParamSpec::string("id", "Worker id").positional(0)],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["agents".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["agents unpack w-abc123".into()],
            },
            handler: "agents_unpack".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["agents".into()],
            related: vec!["agents.result".into(), "agents.list".into()],
        })
        .unwrap();

    // ── Auth, privacy, audit, receipt, UI prefs ───────────────────

    builder = builder
        .command(CommandSpec {
            id: "auth.login".into(),
            cli_path: vec!["auth".into(), "login".into()],
            slash: SlashSpec {
                name: "login".into(),
                palette: None,
                description: "Start device authorization flow (RFC 8628)".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool(
                        "no-browser",
                        "Never offer to open a browser: print the link and wait for approval",
                    ),
                    ParamSpec::string_opt(
                        "with-token",
                        "Use a pre-existing API token (CI/paste path), skipping device flow",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "client-name",
                        "Client name to register (default: hostname-based)",
                        "",
                    ),
                    ParamSpec::string_opt("tier", "Requested tier (optional)", ""),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["auth".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["auth login".into(), "auth login --no-browser".into()],
            },
            handler: "auth_login".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["auth".into()],
            related: vec!["auth.logout".into(), "auth.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "auth.logout".into(),
            cli_path: vec!["auth".into(), "logout".into()],
            slash: SlashSpec {
                name: "logout".into(),
                palette: None,
                description: "Revoke current token and clear local credentials".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["auth".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["auth logout".into()],
            },
            handler: "auth_logout".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["auth".into()],
            related: vec!["auth.login".into(), "auth.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "auth.status".into(),
            cli_path: vec!["auth".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                // No palette entry: the TUI cannot run `/auth status`, and the
                // palette test refuses an entry the session cannot resolve.
                palette: None,
                description: "Show authentication status: who, org, scopes, expiry".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["auth".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["auth status".into()],
            },
            handler: "auth_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["auth".into()],
            related: vec!["auth.whoami".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "auth.whoami".into(),
            cli_path: vec!["auth".into(), "whoami".into()],
            slash: SlashSpec {
                name: "whoami".into(),
                // The session parser accepts `/whoami`, not `/auth whoami`.
                // Without this line the registry row is skipped from the slash
                // dropdown even though the command works when typed.
                palette: Some("whoami".into()),
                description: "Print identity one-liner".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["auth".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["auth whoami".into()],
            },
            handler: "auth_whoami".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["auth".into()],
            related: vec!["auth.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "telemetry.status".into(),
            cli_path: vec!["telemetry".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                palette: None,
                description: "Show telemetry status (what's collected, current state)".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["telemetry status".into()],
            },
            handler: "telemetry_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["telemetry.on".into(), "telemetry.off".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "telemetry.on".into(),
            cli_path: vec!["telemetry".into(), "on".into()],
            slash: SlashSpec {
                name: "on".into(),
                palette: None,
                description: "Enable telemetry collection".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["telemetry on".into()],
            },
            handler: "telemetry_on".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["telemetry.off".into(), "telemetry.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "telemetry.off".into(),
            cli_path: vec!["telemetry".into(), "off".into()],
            slash: SlashSpec {
                name: "off".into(),
                palette: None,
                description: "Disable telemetry collection".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["telemetry off".into()],
            },
            handler: "telemetry_off".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["telemetry.on".into(), "telemetry.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "privacy.status".into(),
            cli_path: vec!["privacy".into(), "status".into()],
            slash: SlashSpec {
                name: "status".into(),
                palette: None,
                description: "Show privacy status and what data leaves the machine".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["privacy status".into()],
            },
            handler: "privacy_status".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["privacy.mode".into(), "privacy.show-data".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "privacy.on".into(),
            cli_path: vec!["privacy".into(), "on".into()],
            slash: SlashSpec {
                name: "on".into(),
                palette: None,
                description: "Enable telemetry collection (default: on while telemetry is in beta)"
                    .into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["privacy on".into()],
            },
            handler: "privacy_on".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["privacy.off".into(), "telemetry.on".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "privacy.off".into(),
            cli_path: vec!["privacy".into(), "off".into()],
            slash: SlashSpec {
                name: "off".into(),
                palette: None,
                description: "Disable telemetry collection (no telemetry data leaves machine)"
                    .into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["privacy off".into()],
            },
            handler: "privacy_off".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["privacy.on".into(), "telemetry.off".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "privacy.mode".into(),
            cli_path: vec!["privacy".into(), "mode".into()],
            slash: SlashSpec {
                name: "mode".into(),
                palette: None,
                description: "Set privacy mode: metadata-only, balanced, open".into(),
                long_description: None,
                params: vec![
                    ParamSpec::enum_param(
                        "mode",
                        "Privacy mode: metadata-only, balanced, open",
                        vec!["metadata-only".into(), "balanced".into(), "open".into()],
                    )
                    .positional(0),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["privacy mode metadata-only".into()],
            },
            handler: "privacy_mode".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["privacy.status".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "privacy.show-data".into(),
            cli_path: vec!["privacy".into(), "show-data".into()],
            slash: SlashSpec {
                name: "show-data".into(),
                palette: None,
                description: "Show what data would be sent in a sync".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["privacy".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["privacy show-data".into()],
            },
            handler: "privacy_show_data".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["privacy".into()],
            related: vec!["privacy.status".into(), "cloud.sync".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "audit.show".into(),
            cli_path: vec!["audit".into(), "show".into()],
            slash: SlashSpec {
                name: "show".into(),
                palette: None,
                description: "List the most recent events".into(),
                long_description: None,
                params: vec![ParamSpec::integer_opt(
                    "limit",
                    "Maximum events to print; 0 prints all",
                    50,
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["audit".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["audit show --limit 20".into()],
            },
            handler: "audit_show".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["audit".into()],
            related: vec!["audit.verify".into(), "audit.export".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "audit.verify".into(),
            cli_path: vec!["audit".into(), "verify".into()],
            slash: SlashSpec {
                name: "verify".into(),
                palette: None,
                description: "Verify the hash chain and exit non-zero on the first break".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["audit".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["audit verify".into()],
            },
            handler: "audit_verify".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["audit".into()],
            related: vec!["audit.show".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "audit.export".into(),
            cli_path: vec!["audit".into(), "export".into()],
            slash: SlashSpec {
                name: "export".into(),
                palette: None,
                description: "Write the trail unchanged as JSONL".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt(
                    "out",
                    "Destination file; without it the JSONL goes to stdout",
                    "",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["audit".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["audit export --out audit.jsonl".into()],
            },
            handler: "audit_export".into(),
            json_output: true,
            streaming: true,
            timeout_secs: None,
            min_version: None,
            tags: vec!["audit".into()],
            related: vec!["audit.show".into()],
        })
        .unwrap();

    for (id, description, example) in [
        (
            "receipt.write",
            "Measure `HEAD` (or --commit) and write its receipt",
            "receipt write",
        ),
        (
            "receipt.show",
            "Print the receipt for a commit",
            "receipt show --commit HEAD~1",
        ),
        (
            "receipt.verify",
            "Verify a receipt against the commit it describes",
            "receipt verify",
        ),
    ] {
        builder = builder
            .command(CommandSpec {
                id: id.into(),
                cli_path: vec!["receipt".into(), id.rsplit('.').next().unwrap().into()],
                slash: SlashSpec {
                    name: id.rsplit('.').next().unwrap().into(),
                    palette: None,
                    description: description.into(),
                    long_description: None,
                    params: vec![ParamSpec::string_opt(
                        "commit",
                        "Revision to measure, show or verify; defaults to HEAD",
                        "",
                    )],
                    overlay: OverlayType::None,
                    danger: if id.ends_with("write") {
                        DangerLevel::LocalWrite
                    } else {
                        DangerLevel::Safe
                    },
                    auth: AuthLevel::None,
                    profile: None,
                    categories: vec!["receipt".into()],
                    aliases: vec![],
                    hidden: false,
                    deprecated: None,
                    examples: vec![example.into()],
                },
                handler: id.replace('.', "_"),
                json_output: true,
                streaming: false,
                timeout_secs: None,
                min_version: None,
                tags: vec!["receipt".into()],
                related: vec!["receipt.write".into(), "receipt.verify".into()],
            })
            .unwrap();
    }

    builder = builder
        .command(CommandSpec {
            id: "set-theme".into(),
            cli_path: vec!["set-theme".into()],
            slash: SlashSpec {
                name: "set-theme".into(),
                palette: Some("set-theme default".into()),
                description: "Set UI theme".into(),
                long_description: None,
                params: vec![
                    ParamSpec::enum_param(
                        "theme",
                        "Palette id or label (see /theme); aliases: default, high-contrast, no-color",
                        vec![
                            "cream".into(),
                            "dark".into(),
                            "catppuccin-mocha".into(),
                            "catppuccin-latte".into(),
                            "nord".into(),
                            "everforest".into(),
                            "tokyo-night".into(),
                            "gruvbox".into(),
                            "rose-pine-dawn".into(),
                            "rose-pine-moon".into(),
                            "solarized-light".into(),
                            "solarized-dark".into(),
                            "kanagawa".into(),
                            "ayu-mirage".into(),
                            "flexoki-light".into(),
                            "flexoki-dark".into(),
                            "github-dark-dimmed".into(),
                            "high-contrast".into(),
                            "no-color".into(),
                            "default".into(),
                        ],
                    )
                    .positional(0),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["ui".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec![
                    "set-theme catppuccin-mocha".into(),
                    "set-theme high-contrast".into(),
                ],
            },
            handler: "set_theme".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["ui".into()],
            related: vec!["set-screen-reader".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "set-screen-reader".into(),
            cli_path: vec!["set-screen-reader".into()],
            slash: SlashSpec {
                name: "set-screen-reader".into(),
                palette: Some("set-screen-reader off".into()),
                description: "Set screen reader mode".into(),
                long_description: None,
                params: vec![
                    ParamSpec::enum_param(
                        "mode",
                        "Mode: off or plain",
                        vec!["off".into(), "plain".into()],
                    )
                    .positional(0),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["ui".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["set-screen-reader plain".into()],
            },
            handler: "set_screen_reader".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["ui".into()],
            related: vec!["set-theme".into()],
        })
        .unwrap();

    // ── Worktrees and skills ─────────────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "worktree.create".into(),
            cli_path: vec!["worktree".into(), "create".into()],
            slash: SlashSpec {
                name: "create".into(),
                palette: None,
                description: "Create a new worktree".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string(
                        "name",
                        "Worktree name (directory name under .memnoth/worktrees/)",
                    )
                    .positional(0),
                    ParamSpec::string_opt(
                        "branch",
                        "Branch to create/check out in the worktree",
                        "",
                    )
                    .short('b'),
                    ParamSpec::string_opt("base", "Base branch/commit to create from", "HEAD"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["worktree".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["worktree create spike --branch spike".into()],
            },
            handler: "worktree_create".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["worktree".into()],
            related: vec!["worktree.list".into(), "worktree.clean".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "worktree.list".into(),
            cli_path: vec!["worktree".into(), "list".into()],
            slash: SlashSpec {
                name: "list".into(),
                palette: None,
                description: "List all worktrees".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["worktree".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["worktree list".into()],
            },
            handler: "worktree_list".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["worktree".into()],
            related: vec!["worktree.create".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "worktree.clean".into(),
            cli_path: vec!["worktree".into(), "clean".into()],
            slash: SlashSpec {
                name: "clean".into(),
                palette: None,
                description: "Remove a worktree".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("name", "Worktree name to remove").positional(0),
                    ParamSpec::bool("force", "Force removal even with uncommitted changes")
                        .short('f'),
                    ParamSpec::bool("yes", "Answer yes without asking"),
                    ParamSpec::bool(
                        "dry_run",
                        "Show what would be removed without removing anything",
                    ),
                ],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::Destructive,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["worktree".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["worktree clean spike".into()],
            },
            handler: "worktree_clean".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["worktree".into()],
            related: vec!["worktree.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "worktree.finish".into(),
            cli_path: vec!["worktree".into(), "finish".into()],
            slash: SlashSpec {
                name: "finish".into(),
                palette: None,
                description: "End a run: clean its worktree on success, keep it on failure".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("run_id", "Run id (the worktree directory name)")
                        .positional(0),
                    ParamSpec::string_opt("outcome", "success or failed", "success"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["worktree".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["worktree finish run-42 --outcome failed".into()],
            },
            handler: "worktree_finish".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["worktree".into()],
            related: vec!["worktree.prune".into(), "worktree.clean".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "worktree.diff".into(),
            cli_path: vec!["worktree".into(), "diff".into()],
            slash: SlashSpec {
                name: "diff".into(),
                palette: None,
                description: "Diff between worktrees".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("from", "Source worktree/branch name").positional(0),
                    ParamSpec::string_opt("to", "Target worktree/branch name", "").positional(1),
                    ParamSpec::string_opt("paths", "Paths to limit the diff to", "").positional(2),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["worktree".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["worktree diff main spike".into()],
            },
            handler: "worktree_diff".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["worktree".into()],
            related: vec!["worktree.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "skill.add".into(),
            cli_path: vec!["skill".into(), "add".into()],
            slash: SlashSpec {
                name: "add".into(),
                palette: None,
                description: "Add a new skill from a SKILL.md file".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("path", "Path to the SKILL.md file to add").positional(0),
                    ParamSpec::string_opt(
                        "name",
                        "Override the skill name (uses frontmatter name by default)",
                        "",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["skill".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["skill add ./SKILL.md".into()],
            },
            handler: "skill_add".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["skill".into()],
            related: vec!["skill.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "skill.list".into(),
            cli_path: vec!["skill".into(), "list".into()],
            slash: SlashSpec {
                name: "list".into(),
                palette: None,
                description: "List all installed skills".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool("detail", "Show detailed information for each skill")
                        .short('d'),
                    ParamSpec::string_opt("tag", "Filter by tag", ""),
                ],
                overlay: OverlayType::Picker,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["skill".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["skill list".into()],
            },
            handler: "skill_list".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["skill".into()],
            related: vec!["skill.add".into(), "skill.run".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "skill.remove".into(),
            cli_path: vec!["skill".into(), "remove".into()],
            slash: SlashSpec {
                name: "remove".into(),
                palette: None,
                description: "Remove a skill by name".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("name", "Name of the skill to remove").positional(0),
                    ParamSpec::bool("force", "Force removal without confirmation").short('f'),
                    ParamSpec::bool("yes", "Answer yes without asking"),
                    ParamSpec::bool(
                        "dry_run",
                        "Show what would be removed without removing anything",
                    ),
                ],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::Destructive,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["skill".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["skill remove deploy-check".into()],
            },
            handler: "skill_remove".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["skill".into()],
            related: vec!["skill.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "skill.run".into(),
            cli_path: vec!["skill".into(), "run".into()],
            slash: SlashSpec {
                name: "run".into(),
                palette: None,
                description: "Run a skill with arguments".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("name", "Name of the skill to run").positional(0),
                    ParamSpec::string_opt("args", "KEY=VALUE arguments for the skill", "")
                        .positional(1),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["skill".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["skill run deploy-check ENV=staging".into()],
            },
            handler: "skill_run".into(),
            json_output: true,
            streaming: true,
            timeout_secs: None,
            min_version: None,
            tags: vec!["skill".into()],
            related: vec!["skill.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "skill.edit".into(),
            cli_path: vec!["skill".into(), "edit".into()],
            slash: SlashSpec {
                name: "edit".into(),
                palette: None,
                description: "Edit a skill's SKILL.md file".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("name", "Name of the skill to edit").positional(0),
                    ParamSpec::string_opt(
                        "editor",
                        "Editor to use (defaults to $EDITOR or vi)",
                        "",
                    )
                    .short('e'),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["skill".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["skill edit deploy-check".into()],
            },
            handler: "skill_edit".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["skill".into()],
            related: vec!["skill.add".into()],
        })
        .unwrap();

    // ── Billing, provider config, feedback ────────────────────────

    for (id, description, example) in [
        (
            "billing.invoices",
            "Show billing history / invoices link",
            "billing invoices",
        ),
        (
            "billing.plan",
            "Show current plan and quotas",
            "billing plan",
        ),
        (
            "billing.limits",
            "Show rate limits and quotas",
            "billing limits",
        ),
    ] {
        builder = builder
            .command(CommandSpec {
                id: id.into(),
                cli_path: vec!["billing".into(), id.rsplit('.').next().unwrap().into()],
                slash: SlashSpec {
                    name: id.rsplit('.').next().unwrap().into(),
                    palette: None,
                    description: description.into(),
                    long_description: None,
                    params: vec![],
                    overlay: OverlayType::None,
                    danger: DangerLevel::Safe,
                    auth: AuthLevel::Cloud,
                    profile: None,
                    categories: vec!["billing".into()],
                    aliases: vec![],
                    hidden: false,
                    deprecated: None,
                    examples: vec![example.into()],
                },
                handler: id.replace('.', "_"),
                json_output: true,
                streaming: false,
                timeout_secs: None,
                min_version: None,
                tags: vec!["billing".into()],
                related: vec!["billing.plan".into(), "billing.limits".into()],
            })
            .unwrap();
    }

    builder = builder
        .command(CommandSpec {
            id: "connect.add".into(),
            cli_path: vec!["connect".into(), "add".into()],
            slash: SlashSpec {
                name: "add".into(),
                palette: None,
                description: "Add or update a provider configuration".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt(
                        "provider",
                        "Provider name (e.g. anthropic, openai, openrouter)",
                        "",
                    ),
                    ParamSpec::string_opt("api-key", "API key for the provider", ""),
                    ParamSpec::string_opt(
                        "base-url",
                        "Base URL for the provider (custom endpoints/gateways)",
                        "",
                    ),
                    ParamSpec::string_opt("model", "Model ID to use with this provider", ""),
                    ParamSpec::bool(
                        "non-interactive",
                        "Run in non-interactive mode (requires --provider and --api-key)",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["provider".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["connect add --provider anthropic --model claude-sonnet-4-5".into()],
            },
            handler: "connect_add".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["provider".into()],
            related: vec!["connect.list".into(), "connect.test".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "connect.list".into(),
            cli_path: vec!["connect".into(), "list".into()],
            slash: SlashSpec {
                name: "list".into(),
                palette: None,
                description: "List configured providers".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["provider".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["connect list".into()],
            },
            handler: "connect_list".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["provider".into()],
            related: vec!["connect.add".into(), "connect.remove".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "connect.remove".into(),
            cli_path: vec!["connect".into(), "remove".into()],
            slash: SlashSpec {
                name: "remove".into(),
                palette: None,
                description: "Remove a provider configuration".into(),
                long_description: None,
                params: vec![ParamSpec::string("name", "Provider name to remove").positional(0)],
                overlay: OverlayType::Confirm,
                danger: DangerLevel::Destructive,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["provider".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["connect remove openrouter".into()],
            },
            handler: "connect_remove".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["provider".into()],
            related: vec!["connect.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "connect.test".into(),
            cli_path: vec!["connect".into(), "test".into()],
            slash: SlashSpec {
                name: "test".into(),
                palette: None,
                description: "Test connection to a provider".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt(
                    "provider",
                    "Provider name to test (defaults to the configured provider)",
                    "",
                )],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["provider".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["connect test".into()],
            },
            handler: "connect_test".into(),
            json_output: true,
            streaming: false,
            timeout_secs: Some(120),
            min_version: None,
            tags: vec!["provider".into()],
            related: vec!["connect.list".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "feedback.send".into(),
            cli_path: vec!["feedback".into(), "send".into()],
            slash: SlashSpec {
                name: "send".into(),
                palette: None,
                description: "Send feedback to the memnoth team".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("message", "Feedback message").positional(0),
                    ParamSpec::string_opt("category", "Feedback category", "general"),
                    ParamSpec::bool(
                        "include-context",
                        "Include session/vault context with feedback",
                    ),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::CloudWrite,
                auth: AuthLevel::Cloud,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["feedback send \"the palette is hard to reach\"".into()],
            },
            handler: "feedback_send".into(),
            json_output: true,
            streaming: false,
            timeout_secs: Some(60),
            min_version: None,
            tags: vec!["product".into()],
            related: vec![],
        })
        .unwrap();

    // ── Automation (three levels deep) ────────────────────────────

    builder = builder
        .command(CommandSpec {
            id: "automation.hooks.install".into(),
            cli_path: vec!["automation".into(), "hooks".into(), "install".into()],
            slash: SlashSpec {
                name: "install".into(),
                palette: None,
                description: "Install pre-commit hook for kg index".into(),
                long_description: None,
                params: vec![ParamSpec::bool("force", "Overwrite existing hook")],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["automation".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["automation hooks install".into()],
            },
            handler: "automation_hooks_install".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["automation".into()],
            related: vec!["automation.action.init".into()],
        })
        .unwrap();

    // The entry point the installed `commit-msg` hook calls. Hidden because it
    // is a Git boundary, not something a person types; it is documented so the
    // hook's behaviour is discoverable instead of folklore.
    builder = builder
        .command(CommandSpec {
            id: "commit-msg".into(),
            cli_path: vec!["commit-msg".into()],
            slash: SlashSpec {
                name: "commit-msg".into(),
                palette: None,
                description: "Remove AI attribution from one commit message file".into(),
                long_description: Some(
                    "Installed as the Git `commit-msg` hook by `mn automation hooks install`. Removes AI \
                     co-author trailers and generated-with signatures, keeps human co-authors, \
                     DCO sign-offs and other trailers, and prints an advisory Conventional \
                     Commits note. Author and committer identity are never touched."
                        .into(),
                ),
                params: vec![
                    ParamSpec::string("file", "Commit message file Git passed to the hook"),
                    ParamSpec::bool("strict", "Refuse the commit instead of rewriting the file"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["automation".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["commit-msg --file .git/COMMIT_EDITMSG".into()],
            },
            handler: "commit_msg".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["automation".into(), "git".into()],
            related: vec!["automation.hooks.install".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "automation.action.init".into(),
            cli_path: vec!["automation".into(), "action".into(), "init".into()],
            slash: SlashSpec {
                name: "init".into(),
                palette: None,
                description: "Generate GitHub Actions workflow for CI".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string_opt("name", "Project name (defaults to directory name)", ""),
                    ParamSpec::bool("kg-index", "Include kg index step in workflow"),
                    ParamSpec::bool("sync", "Include cloud sync step in workflow"),
                    ParamSpec::bool("force", "Overwrite existing workflow"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["automation".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["automation action init --kg-index".into()],
            },
            handler: "automation_action_init".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["automation".into()],
            related: vec!["automation.ci.index".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "automation.ci.detect".into(),
            cli_path: vec!["automation".into(), "ci".into(), "detect".into()],
            slash: SlashSpec {
                name: "detect".into(),
                palette: None,
                description: "Detect CI environment".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["automation".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["automation ci detect".into()],
            },
            handler: "automation_ci_detect".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["automation".into()],
            related: vec!["automation.ci.index".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "automation.ci.index".into(),
            cli_path: vec!["automation".into(), "ci".into(), "index".into()],
            slash: SlashSpec {
                name: "index".into(),
                palette: None,
                description: "Index code graph in CI".into(),
                long_description: None,
                params: vec![
                    ParamSpec::bool("full", "Full re-index (ignore incremental)"),
                    ParamSpec::bool("no-embed", "Skip embedding generation"),
                    ParamSpec::bool("sync", "Also sync to cloud after indexing"),
                    ParamSpec::bool("force", "Force run even outside CI"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["automation".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["automation ci index --full".into()],
            },
            handler: "automation_ci_index".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["automation".into()],
            related: vec!["automation.ci.detect".into(), "kg.index".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "watch".into(),
            cli_path: vec!["watch".into()],
            slash: SlashSpec {
                name: "watch".into(),
                palette: None,
                description: "Watch files and reindex incrementally".into(),
                long_description: None,
                params: vec![
                    // `--port` is an `Option<u16>`: absent means "no event
                    // server", which is not the same as 0. A default would
                    // have to invent a port, so this spec carries none.
                    ParamSpec {
                        name: "port".into(),
                        description:
                            "Port to serve file watch events (optional, for editor integration)"
                                .into(),
                        param_type: ParamType::Integer {
                            min: Some(1),
                            max: Some(65535),
                        },
                        required: false,
                        default: None,
                        short: None,
                        long: None,
                        env: None,
                        positional: false,
                        position: None,
                        hidden: false,
                        deprecated: None,
                    },
                    ParamSpec::integer_opt("debounce", "Debounce interval in milliseconds", 500),
                    ParamSpec::bool("vault-changes", "Also watch vault files for changes"),
                    ParamSpec::bool("once", "Run once and exit (no continuous watch)"),
                ],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["watch --once".into()],
            },
            handler: "watch".into(),
            json_output: true,
            streaming: true,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into()],
            related: vec!["serve".into(), "kg.index".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "demo".into(),
            cli_path: vec!["demo".into()],
            slash: SlashSpec {
                name: "demo".into(),
                palette: None,
                description:
                    "Offline vault demo: decision, believed-at, superseded-by, source/commit, both contradiction sides"
                        .into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::None,
                danger: DangerLevel::LocalWrite,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["product".into()],
                aliases: vec![],
                hidden: true,
                deprecated: None,
                examples: vec!["demo".into()],
            },
            handler: "demo".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["product".into()],
            related: vec!["vault.remember".into(), "vault.correct".into()],
        })
        .unwrap();
    // ── Cloud admin surface: models, keys, projects, org, teams ───
    //
    // These are one row per subcommand and share every field except the four
    // that differ, so they go through `cloud_spec`. Names, flags and defaults
    // come from the verbs' own `-h` output; a spec here that accepted a flag
    // the binary does not would be worse than no spec.
    let cloud = vec![
        cloud_spec(
            "keys.list",
            &["keys", "list"],
            "List keys in this org, including revoked ones",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "keys list",
            &["keys.create", "keys.revoke"],
        ),
        cloud_spec(
            "keys.create",
            &["keys", "create"],
            "Mint a key. The secret is printed once and never stored",
            vec![
                ParamSpec::string_opt("name", "A label so the key can be recognised later", ""),
                ParamSpec::enum_opt(
                    "scope",
                    "The key's authority; the server decides the default",
                    vec!["read".into(), "write".into(), "admin".into()],
                    "read",
                ),
                ParamSpec::string_opt(
                    "project",
                    "Bind the key to one project id instead of the whole org",
                    "",
                ),
                integer_flag(
                    "expires-in-days",
                    "Stop working after this many days (server default: 90)",
                ),
                ParamSpec::bool(
                    "never_expires",
                    "Explicitly create a key with no deadline instead of the 90-day default",
                ),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "keys create --name ci --scope write",
            &["keys.list", "keys.revoke"],
        ),
        cloud_spec(
            "keys.revoke",
            &["keys", "revoke"],
            "Revoke one key by id",
            vec![
                ParamSpec::string("id", "Key id, as `mn keys list` reports it").positional(0),
                ParamSpec::bool("yes", "Answer yes without asking"),
                ParamSpec::bool(
                    "dry_run",
                    "Show what would be revoked without revoking anything",
                ),
            ],
            DangerLevel::Destructive,
            AuthLevel::Cloud,
            "keys revoke key_123",
            &["keys.list"],
        ),
        cloud_spec(
            "keys.revoke-all",
            &["keys", "revoke-all"],
            "Revoke every live key in the org (owner or admin)",
            vec![
                ParamSpec::bool("yes", "Revoke every key without asking for confirmation"),
                ParamSpec::bool("dry_run", "Count the live keys; revoke nothing"),
            ],
            DangerLevel::Destructive,
            AuthLevel::Cloud,
            "keys revoke-all --yes",
            &["keys.list"],
        ),
        cloud_spec(
            "projects.list",
            &["projects", "list"],
            "List the projects this credential can see",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "projects list",
            &["projects.create"],
        ),
        cloud_spec(
            "projects.create",
            &["projects", "create"],
            "Create a project",
            vec![
                ParamSpec::string("name", "Project name").positional(0),
                ParamSpec::enum_opt(
                    "visibility",
                    "Who can see it without a grant: org or restricted",
                    vec!["org".into(), "restricted".into()],
                    "org",
                ),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "projects create payments",
            &["projects.list", "projects.rename"],
        ),
        cloud_spec(
            "projects.rename",
            &["projects", "rename"],
            "Rename a project",
            vec![
                ParamSpec::string("id", "Project id").positional(0),
                ParamSpec::string("name", "The new name").positional(1),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "projects rename prj_123 payments-api",
            &["projects.list"],
        ),
        cloud_spec(
            "projects.delete",
            &["projects", "delete"],
            "Delete a project. Its sessions are kept, unassigned",
            vec![
                ParamSpec::string("id", "Project id").positional(0),
                ParamSpec::bool("yes", "Delete without asking for confirmation"),
            ],
            DangerLevel::Destructive,
            AuthLevel::Cloud,
            "projects delete prj_123 --yes",
            &["projects.list"],
        ),
        cloud_spec(
            "projects.use",
            &["projects", "use"],
            "File every session from this machine under a project",
            vec![
                ParamSpec::string_opt("id", "Project id to file sessions under", "").positional(0),
                ParamSpec::bool(
                    "clear",
                    "Stop filing sessions under a project; they report as unassigned again",
                ),
            ],
            DangerLevel::LocalWrite,
            AuthLevel::Cloud,
            "projects use prj_123",
            &["projects.unassigned"],
        ),
        cloud_spec(
            "projects.unassigned",
            &["projects", "unassigned"],
            "List the sessions no project has claimed yet",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "projects unassigned",
            &["projects.file"],
        ),
        cloud_spec(
            "projects.file",
            &["projects", "file"],
            "File one already-recorded session under the current project",
            vec![
                ParamSpec::string(
                    "session",
                    "Session id, as `mn projects unassigned` prints it",
                )
                .positional(0),
                ParamSpec::string_opt(
                    "project",
                    "File into this project instead of the one `mn projects use` stored",
                    "",
                ),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "projects file sess_123",
            &["projects.unassigned"],
        ),
        cloud_spec(
            "projects.access-list",
            &["projects", "access", "list"],
            "List a project's grants and each member's effective level",
            vec![
                ParamSpec::string("id", "Project id, as `mn projects list` reports it")
                    .positional(0),
            ],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "projects access list prj_123",
            &["projects.access-grant", "projects.set-visibility"],
        ),
        cloud_spec(
            "projects.access-grant",
            &["projects", "access", "grant"],
            "Grant a person or a team one level on a project (exactly one of --user/--team)",
            vec![
                ParamSpec::string("id", "Project id, as `mn projects list` reports it")
                    .positional(0),
                ParamSpec::string_opt(
                    "user",
                    "User id to grant (exactly one of --user/--team)",
                    "",
                ),
                ParamSpec::string_opt(
                    "team",
                    "Team id to grant (exactly one of --user/--team)",
                    "",
                ),
                ParamSpec::string("level", "Level to grant: viewer, developer or admin"),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "projects access grant prj_123 --user user_1 --level developer",
            &["projects.access-list"],
        ),
        cloud_spec(
            "projects.access-revoke",
            &["projects", "access", "revoke"],
            "Revoke a person's or a team's grant on a project (exactly one of --user/--team)",
            vec![
                ParamSpec::string("id", "Project id, as `mn projects list` reports it")
                    .positional(0),
                ParamSpec::string_opt(
                    "user",
                    "User id to revoke (exactly one of --user/--team)",
                    "",
                ),
                ParamSpec::string_opt(
                    "team",
                    "Team id to revoke (exactly one of --user/--team)",
                    "",
                ),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "projects access revoke prj_123 --team team_1",
            &["projects.access-list"],
        ),
        cloud_spec(
            "projects.set-visibility",
            &["projects", "set-visibility"],
            "Change who can see a project without a grant: org or restricted",
            vec![
                ParamSpec::string("id", "Project id, as `mn projects list` reports it")
                    .positional(0),
                ParamSpec::string("visibility", "New visibility: org or restricted").positional(1),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "projects set-visibility prj_123 restricted",
            &["projects.access-list"],
        ),
        cloud_spec(
            "org.show",
            &["org", "show"],
            "Show the org: name, plan, your role, and its counts",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "org show",
            &["org.members"],
        ),
        cloud_spec(
            "org.rename",
            &["org", "rename"],
            "Rename the org (owner or admin)",
            vec![ParamSpec::string("name", "The new display name").positional(0)],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "org rename Astrivya",
            &["org.show"],
        ),
        cloud_spec(
            "org.members",
            &["org", "members"],
            "List the org's members",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "org members",
            &["org.add-member"],
        ),
        cloud_spec(
            "org.add-member",
            &["org", "add-member"],
            "Add an existing account to the org by email",
            vec![
                ParamSpec::string("email", "The address of an account that already exists")
                    .positional(0),
                ParamSpec::enum_opt(
                    "role",
                    "Role to grant: owner, admin or member",
                    vec!["owner".into(), "admin".into(), "member".into()],
                    "member",
                ),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "org add-member dev@example.com --role admin",
            &["org.members"],
        ),
        cloud_spec(
            "org.set-role",
            &["org", "set-role"],
            "Change a member's role: owner, admin or member",
            vec![
                ParamSpec::string(
                    "user-id",
                    "The member's user id, as `mn org members` reports it",
                )
                .positional(0),
                ParamSpec::enum_param(
                    "role",
                    "The new role: owner, admin or member",
                    vec!["owner".into(), "admin".into(), "member".into()],
                )
                .positional(1),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "org set-role usr_1 admin",
            &["org.members"],
        ),
        cloud_spec(
            "org.remove-member",
            &["org", "remove-member"],
            "Remove a member, their project grants and their keys",
            vec![
                ParamSpec::string("user-id", "The member's user id").positional(0),
                ParamSpec::bool("yes", "Remove without asking for confirmation"),
                ParamSpec::bool("dry_run", "Report who would be removed; write nothing"),
            ],
            DangerLevel::Destructive,
            AuthLevel::Cloud,
            "org remove-member usr_1 --yes",
            &["org.members"],
        ),
        cloud_spec(
            "org.invites",
            &["org", "invites"],
            "List pending invites",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "org invites",
            &["org.invite"],
        ),
        cloud_spec(
            "org.invite",
            &["org", "invite"],
            "Invite someone by email; the link and code are shown once",
            vec![
                ParamSpec::string("email", "The invitee's email address").positional(0),
                ParamSpec::enum_opt(
                    "role",
                    "Role the invite carries: admin or member",
                    vec!["admin".into(), "member".into()],
                    "member",
                ),
                ParamSpec::string_opt(
                    "project",
                    "Guest invite only: the one project it reaches (requires --access-level)",
                    "",
                ),
                ParamSpec::string_opt(
                    "access_level",
                    "Guest invite only: level on that project (viewer, developer or admin)",
                    "",
                ),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "org invite new@example.com",
            &["org.invites"],
        ),
        cloud_spec(
            "org.withdraw",
            &["org", "withdraw"],
            "Withdraw a pending invite",
            vec![
                ParamSpec::string("id", "Invite id, as `mn org invites` reports it").positional(0),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "org withdraw inv_1",
            &["org.invites"],
        ),
        cloud_spec(
            "org.audit",
            &["org", "audit"],
            "Show the org audit log (owner or admin)",
            vec![
                ParamSpec::string_opt(
                    "limit",
                    "Maximum entries to return (server clamps to 1-500)",
                    "",
                ),
                ParamSpec::string_opt(
                    "action",
                    "Only entries whose action matches exactly, e.g. project.created",
                    "",
                ),
            ],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "org audit --limit 50",
            &["org.members"],
        ),
        cloud_spec(
            "org.orgs",
            &["org", "orgs"],
            "List the organizations this credential belongs to",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "org orgs",
            &["org.switch-org"],
        ),
        cloud_spec(
            "org.switch-org",
            &["org", "switch-org"],
            "Switch the active organization for this credential, by slug as `mn org orgs` reports it",
            vec![
                ParamSpec::string("slug", "Organization slug, as `mn org orgs` reports it")
                    .positional(0),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "org switch-org astrivya",
            &["org.orgs"],
        ),
        cloud_spec(
            "teams.join",
            &["teams", "join"],
            "Accept an invite code and join an organization",
            vec![
                ParamSpec::string(
                    "code",
                    "The invite code (XXXX-XXXX format, hyphen optional)",
                )
                .positional(0),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams join ABCD-EFGH",
            &["teams.list"],
        ),
        cloud_spec(
            "teams.list",
            &["teams", "list"],
            "List the org's teams",
            vec![],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "teams list",
            &["teams.create"],
        ),
        cloud_spec(
            "teams.create",
            &["teams", "create"],
            "Create a team inside the org",
            vec![ParamSpec::string("name", "Team name").positional(0)],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams create platform",
            &["teams.list"],
        ),
        cloud_spec(
            "teams.members",
            &["teams", "members"],
            "Show one team: its people and the projects it reaches",
            vec![ParamSpec::string("id", "Team id, as `mn teams list` reports it").positional(0)],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "teams members team_1",
            &["teams.list"],
        ),
        cloud_spec(
            "teams.rename",
            &["teams", "rename"],
            "Rename a team you manage",
            vec![
                ParamSpec::string("id", "Team id, as `mn teams list` reports it").positional(0),
                ParamSpec::string("name", "The new name").positional(1),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams rename team_1 platform-infra",
            &["teams.members"],
        ),
        cloud_spec(
            "teams.delete",
            &["teams", "delete"],
            "Delete a team you manage; its projects are untouched",
            vec![
                ParamSpec::string("id", "Team id, as `mn teams list` reports it").positional(0),
                ParamSpec::bool("yes", "Delete without asking for confirmation"),
                ParamSpec::bool("dry_run", "Report what would be deleted; write nothing"),
            ],
            DangerLevel::Destructive,
            AuthLevel::Cloud,
            "teams delete team_1 --yes",
            &["teams.list"],
        ),
        cloud_spec(
            "teams.add-member",
            &["teams", "add-member"],
            "Add an existing org account to a team by email",
            vec![
                ParamSpec::string("id", "Team id, as `mn teams list` reports it").positional(0),
                ParamSpec::string(
                    "email",
                    "Email of an account that is already a member of the org",
                )
                .positional(1),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams add-member team_1 new@example.com",
            &["teams.members"],
        ),
        cloud_spec(
            "teams.remove-member",
            &["teams", "remove-member"],
            "Remove a member from a team by user id",
            vec![
                ParamSpec::string("id", "Team id, as `mn teams list` reports it").positional(0),
                ParamSpec::string(
                    "user-id",
                    "User id of the member to remove, as `mn teams members` reports it",
                )
                .positional(1),
                ParamSpec::bool("yes", "Remove without asking for confirmation"),
                ParamSpec::bool("dry_run", "Report who would be removed; write nothing"),
            ],
            DangerLevel::Destructive,
            AuthLevel::Cloud,
            "teams remove-member team_1 user_1 --yes",
            &["teams.members"],
        ),
        cloud_spec(
            "teams.claim",
            &["teams", "claim"],
            "Claim a task from the shared board",
            vec![ParamSpec::string("task-id", "The task ID to claim").positional(0)],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams claim task_1",
            &["teams.release", "teams.tasks"],
        ),
        cloud_spec(
            "teams.release",
            &["teams", "release"],
            "Release a claimed task",
            vec![ParamSpec::string("task-id", "The task ID to release").positional(0)],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams release task_1",
            &["teams.claim"],
        ),
        cloud_spec(
            "teams.tasks",
            &["teams", "tasks"],
            "List tasks on the shared board",
            vec![
                ParamSpec::bool("pending", "Show only pending tasks"),
                ParamSpec::bool("in-progress", "Show only in-progress tasks"),
                ParamSpec::bool("done", "Show only done tasks"),
            ],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "teams tasks --pending",
            &["teams.claim"],
        ),
        cloud_spec(
            "teams.inbox",
            &["teams", "inbox"],
            "Show messages in your inbox",
            vec![
                ParamSpec::bool("broadcast", "Include broadcast messages"),
                ParamSpec::bool("ack", "Acknowledge all messages after reading"),
            ],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "teams inbox",
            &["teams.handoff"],
        ),
        cloud_spec(
            "teams.presence",
            &["teams", "presence"],
            "Show team presence (active sessions)",
            vec![
                ParamSpec::bool("stale", "Show stale sessions only"),
                ParamSpec::bool(
                    "sync",
                    "Check cloud identity reachability; presence stays local",
                ),
            ],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "teams presence",
            &["teams.members"],
        ),
        cloud_spec(
            "teams.lock",
            &["teams", "lock"],
            "Lock a file path for exclusive editing",
            vec![
                ParamSpec::string("path", "The file path glob to lock").positional(0),
                ParamSpec::integer_opt("ttl", "TTL in seconds (default: 1800 = 30 min)", 1800),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams lock src/pay/**",
            &["teams.presence"],
        ),
        cloud_spec(
            "teams.handoff",
            &["teams", "handoff"],
            "Hand off a task to another team member",
            vec![
                ParamSpec::string("task-id", "The task ID to hand off").positional(0),
                ParamSpec::string("target", "The target session/user to hand off to").positional(1),
                ParamSpec::string_opt("message", "Message to include with handoff", ""),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams handoff task_1 sam",
            &["teams.inbox"],
        ),
        cloud_spec(
            "teams.review",
            &["teams", "review"],
            "Request a review for a task",
            vec![
                ParamSpec::string("task-id", "The task ID to request review for").positional(0),
                ParamSpec::string("reviewer", "The reviewer session/user").positional(1),
                ParamSpec::string_opt("message", "Review message", ""),
            ],
            DangerLevel::CloudWrite,
            AuthLevel::Cloud,
            "teams review task_1 sam",
            &["teams.tasks"],
        ),
        cloud_spec(
            "teams.audit",
            &["teams", "audit"],
            "Run an audit of team activity",
            vec![
                ParamSpec::string_opt("range", "Time range for audit (e.g. 24h, 7d, 30d)", "24h"),
                ParamSpec::string_opt("session", "Filter by session ID", ""),
            ],
            DangerLevel::Safe,
            AuthLevel::Cloud,
            "teams audit --range 7d",
            &["audit.show"],
        ),
    ];
    // ── Signature TUI commands ──────────────────────────────────────
    // W13: one registry row per signature verb, projected into palette,
    // slash dropdown, help, and footer.

    builder = builder
        .command(CommandSpec {
            id: "checkpoint".into(),
            cli_path: vec!["checkpoint".into()],
            slash: SlashSpec {
                name: "checkpoint".into(),
                palette: None,
                description: "Snapshot code, conversation, and vault metadata".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt(
                    "name",
                    "Checkpoint name",
                    "ckpt-auto",
                )],
                overlay: OverlayType::Fullscreen,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["signature".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["checkpoint --name pre-change".into()],
            },
            handler: "checkpoint".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["signature".into(), "checkpoint".into()],
            related: vec!["undo".into(), "redo".into(), "receipt".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "delegate".into(),
            cli_path: vec!["delegate".into()],
            slash: SlashSpec {
                name: "delegate".into(),
                palette: None,
                description:
                    "Delegate a task to a scoped subagent (requires a configured provider)".into(),
                long_description: None,
                params: vec![
                    ParamSpec::string("name", "Agent name").short('n'),
                    ParamSpec::string("task", "Task description"),
                ],
                overlay: OverlayType::Fullscreen,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["signature".into(), "delegation".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["delegate scout map auth entry points".into()],
            },
            handler: "delegate".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["signature".into(), "delegate".into()],
            related: vec!["merge".into(), "handoff".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "receipt".into(),
            cli_path: vec!["receipt".into()],
            slash: SlashSpec {
                name: "receipt".into(),
                palette: None,
                description: "Show and verify a turn receipt".into(),
                long_description: None,
                params: vec![ParamSpec::string_opt("turn", "Turn number", "last")],
                overlay: OverlayType::Fullscreen,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["signature".into(), "receipts".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["receipt --verify".into()],
            },
            handler: "receipt".into(),
            json_output: true,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["signature".into(), "receipt".into()],
            related: vec!["lineage".into(), "audit".into()],
        })
        .unwrap();

    builder = builder
        .command(CommandSpec {
            id: "brief".into(),
            cli_path: vec!["brief".into()],
            slash: SlashSpec {
                name: "brief".into(),
                palette: None,
                description: "Session brief: primary action, pulse facts, quickstart".into(),
                long_description: None,
                params: vec![],
                overlay: OverlayType::Fullscreen,
                danger: DangerLevel::Safe,
                auth: AuthLevel::None,
                profile: None,
                categories: vec!["signature".into(), "home".into()],
                aliases: vec![],
                hidden: false,
                deprecated: None,
                examples: vec!["brief".into()],
            },
            handler: "brief".into(),
            json_output: false,
            streaming: false,
            timeout_secs: None,
            min_version: None,
            tags: vec!["signature".into(), "brief".into()],
            related: vec!["status".into()],
        })
        .unwrap();

    builder = builder.commands(cloud).unwrap();
    // The hidden single-word session verbs: every Verb variant clap parses
    // needs a row, even the ones that stay out of the public surface.
    let hidden_verbs = vec![
        // D28 — local-only team surface. Hidden from public help; these rows
        // exist so the registry and the binary describe the same verbs. Every
        // description says "on this machine" and no row claims an account, an
        // organization, seats, or shared team memory.
        cloud_spec(
            "team",
            &["team"],
            "Local-only team surface on this machine",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "team",
            &["team.namespace"],
        ),
        cloud_spec(
            "team.namespace",
            &["team", "namespace"],
            "Vault namespaces that exist on this machine",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "team namespace",
            &["team.inbox"],
        ),
        cloud_spec(
            "team.inbox",
            &["team", "inbox"],
            "Local proposal review inbox on this machine",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "team inbox",
            &["team.attribution"],
        ),
        cloud_spec(
            "team.attribution",
            &["team", "attribution"],
            "Attribution recorded on this machine",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "team attribution",
            &["team.memory"],
        ),
        cloud_spec(
            "team.memory",
            &["team", "memory"],
            "Team memory status on this machine: not available",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "team memory",
            &["team"],
        ),
        cloud_spec(
            "undo",
            &["undo"],
            "Undo the last turn (conversation only)",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "undo",
            &["redo"],
        ),
        cloud_spec(
            "redo",
            &["redo"],
            "Redo the last undone turn",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "redo",
            &["undo"],
        ),
        cloud_spec(
            "merge",
            &["merge"],
            "Merge a child branch, surfacing belief conflicts",
            vec![ParamSpec::string("branch", "The branch to merge in")],
            DangerLevel::Safe,
            AuthLevel::None,
            "merge <branch>",
            &["handoff"],
        ),
        cloud_spec(
            "handoff",
            &["handoff"],
            "Build a portable task handoff packet, or bundle a session when no task is given",
            vec![
                ParamSpec {
                    required: false,
                    positional: true,
                    ..ParamSpec::string("task", "Task to build a handoff packet for")
                },
                ParamSpec::integer_opt("budget", "Token budget for the handoff packet", 1200),
                ParamSpec::string_opt("output", "Write the Markdown packet to this path", ""),
                ParamSpec::string_opt(
                    "path",
                    "Where to write the session bundle (no task)",
                    "",
                ),
            ],
            DangerLevel::Safe,
            AuthLevel::None,
            "handoff retry backoff --budget 1200 --output handoff.md",
            &["merge", "context.pack"],
        ),
        cloud_spec(
            "compact",
            &["compact"],
            "Compact context, keeping exact facts",
            vec![ParamSpec {
                required: false,
                ..ParamSpec::string("focus", "What to focus the compaction on")
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "compact",
            &["recap"],
        ),
        cloud_spec(
            "btw",
            &["btw"],
            "Side question; not persisted in the transcript",
            vec![ParamSpec::string("question", "The side question")],
            DangerLevel::Safe,
            AuthLevel::None,
            "btw <question>",
            &["ask"],
        ),
        cloud_spec(
            "recap",
            &["recap"],
            "One-line session summary",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "recap",
            &["compact"],
        ),
        cloud_spec(
            "export",
            &["export"],
            "Export session transcript with tool calls and receipts",
            vec![ParamSpec {
                required: false,
                ..ParamSpec::string("path", "Where to write the export")
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "export",
            &["handoff"],
        ),
        cloud_spec(
            "rename",
            &["rename"],
            "Rename the current session, keeping its id and path",
            vec![ParamSpec::string("name", "The new session name")],
            DangerLevel::Safe,
            AuthLevel::None,
            "rename <name>",
            &["session"],
        ),
        cloud_spec(
            "keymap",
            &["keymap"],
            "View and remap key bindings",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "keymap",
            &["brief"],
        ),
        cloud_spec(
            "onboarding",
            &["onboarding"],
            "Replayable first-run onboarding card",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "onboarding",
            &["brief"],
        ),
        cloud_spec(
            "acp",
            &["acp"],
            "Agent Communication Protocol server mode",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "acp",
            &["mcp"],
        ),
        cloud_spec(
            "extension",
            &["extension"],
            "Extension management: new, list, uninstall, doctor",
            vec![ParamSpec {
                required: false,
                ..ParamSpec::string("action", "Subcommand: new, list, uninstall, doctor")
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "extension list",
            &["skills"],
        ),
        cloud_spec(
            "plan",
            &["plan"],
            "Set or show the session plan",
            vec![
                ParamSpec {
                    required: false,
                    ..ParamSpec::string("name", "Session name")
                },
                ParamSpec::bool("enable", "Enable plan mode"),
                ParamSpec::bool("disable", "Disable plan mode"),
                ParamSpec::bool("json", "Output as JSON"),
            ],
            DangerLevel::Safe,
            AuthLevel::None,
            "plan",
            &["goal"],
        ),
        cloud_spec(
            "goal",
            &["goal"],
            "Set or show the session goal condition",
            vec![ParamSpec {
                required: false,
                ..ParamSpec::string("condition", "The completion condition to set")
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "goal",
            &["plan"],
        ),
        {
            let mut spec = cloud_spec(
                "sandbox",
                &["sandbox"],
                "Run a command in the sandbox, or set the sandbox up",
                vec![ParamSpec::string(
                    "command",
                    "Subcommand: test <cmd> or setup",
                )],
                DangerLevel::Safe,
                AuthLevel::None,
                "sandbox setup",
                &["trust"],
            );
            spec.slash.palette = Some("sandbox test <command>".into());
            spec
        },
        cloud_spec(
            "budget",
            &["budget"],
            "Show token budget usage",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "budget",
            &["usage"],
        ),
        cloud_spec(
            "trust",
            &["trust"],
            "Trust: list trusted folders, or forget one",
            vec![ParamSpec {
                required: false,
                ..ParamSpec::string("action", "Subcommand: list or forget <path>")
            }],
            DangerLevel::Safe,
            AuthLevel::None,
            "trust list",
            &["sandbox"],
        ),
        // `/cd` is user-only: it is never exposed as a provider or MCP tool,
        // so a file in the workspace cannot steer the session into another
        // root. In a session, bare `/cd` lists the current root's folders;
        // the headless command reports the root and usage. It never means home.
        {
            let mut spec = cloud_spec(
                "cd",
                &["cd"],
                "Change this session's working directory",
                vec![ParamSpec {
                    required: false,
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::string(
                        "directory",
                        "Absolute path, path relative to the session root, ~, leading %VAR%/$VAR, or - for previous",
                    )
                }],
                DangerLevel::LocalWrite,
                AuthLevel::None,
                "cd ../other",
                &["pwd", "trust"],
            );
            spec.slash.palette = Some("cd [directory]".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "pwd",
                &["pwd"],
                "Print this session's working directory, its trust state, and the previous directory",
                vec![],
                DangerLevel::Safe,
                AuthLevel::None,
                "pwd",
                &["cd"],
            );
            spec.slash.palette = Some("pwd".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "harness-compat-matrix",
                &["harness-compat-matrix"],
                "Report host compatibility against the bundled protocol manifest",
                vec![
                    ParamSpec::string_opt(
                        "protocol_version",
                        "Protocol revision to evaluate host handshakes against",
                        "",
                    ),
                    ParamSpec::bool(
                        "required_only",
                        "Restrict the matrix to the required first-wave hosts only",
                    ),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "harness-compat-matrix --required-only",
                &[],
            );
            spec.slash.palette = Some("harness-compat-matrix".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "sync-conflicts",
                &["sync-conflicts"],
                "Merge offline and incoming sync logs into a conflict receipt",
                vec![
                    ParamSpec::string_opt(
                        "offline",
                        "JSON file with the offline log; empty when omitted",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "incoming",
                        "JSON file with the incoming log; empty when omitted",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "key",
                        "Report only this belief key; repeat for more than one",
                        "",
                    ),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "sync-conflicts --offline offline.json --incoming incoming.json",
                &[],
            );
            spec.slash.palette = Some("sync-conflicts".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "team_context_search",
                &["team-context-search"],
                "Search team context across supplied rows, with a per-repo receipt for every row",
                vec![
                    ParamSpec {
                        name: "query".into(),
                        description: "The org-wide question".into(),
                        param_type: ParamType::Array {
                            items: Box::new(ParamType::String {
                                pattern: None,
                                completions: None,
                            }),
                            min_items: Some(1),
                            max_items: None,
                        },
                        required: true,
                        default: None,
                        short: None,
                        long: None,
                        env: None,
                        positional: true,
                        position: Some(0),
                        hidden: false,
                        deprecated: None,
                    },
                    ParamSpec {
                        name: "row".into(),
                        description:
                            "One index row as SOURCE=CONTENT; repeat per repository in scope".into(),
                        param_type: ParamType::Array {
                            items: Box::new(ParamType::String {
                                pattern: None,
                                completions: None,
                            }),
                            min_items: None,
                            max_items: None,
                        },
                        required: false,
                        default: None,
                        short: None,
                        long: Some("row".into()),
                        env: None,
                        positional: false,
                        position: None,
                        hidden: false,
                        deprecated: None,
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "team-context-search exponential backoff --row repo-api=retry policy uses exponential backoff",
                &["glossary"],
            );
            spec.slash.palette = Some("team-context-search <query>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "glossary",
                &["glossary"],
                "Sync glossary terms from the local vault, or accept or decline one proposal",
                vec![
                    ParamSpec::enum_opt(
                        "action",
                        "sync, accept or decline",
                        vec!["sync".into(), "accept".into(), "decline".into()],
                        "sync",
                    )
                    .positional(0),
                    ParamSpec::string_opt("term", "Normalized term (accept/decline)", ""),
                    ParamSpec::string_opt(
                        "scope",
                        "Team scope id; organization scope when omitted",
                        "",
                    ),
                    ParamSpec::string_opt("by", "Who attests (accept) or decides (decline)", ""),
                ],
                DangerLevel::LocalWrite,
                AuthLevel::None,
                "glossary sync",
                &["team-context-search"],
            );
            spec.slash.palette = Some("glossary".into());
            spec
        },
        cloud_spec(
            "incognito",
            &["incognito"],
            "Run a named session whose passing leaves no trace",
            vec![
                ParamSpec {
                    required: false,
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::string("name", "Name of the in-memory session")
                },
                ParamSpec::bool("strict", "Use the strict incognito preset"),
                ParamSpec::string_opt("namespace", "Vault namespace to probe", "default"),
            ],
            DangerLevel::Safe,
            AuthLevel::None,
            "incognito",
            &["btw"],
        ),
        cloud_spec(
            "context-access-audit",
            &["context-access-audit"],
            "Show the context access audit ledger, recording the read itself",
            vec![],
            DangerLevel::Safe,
            AuthLevel::None,
            "context-access-audit",
            &["incognito"],
        ),
        {
            // The middle path word is the external service's own name, kept
            // only as the parsed verb argument; the row ids stay generic.
            let external_params = || {
                vec![
                    ParamSpec::string_opt("from_file", "External export JSON file to read", ""),
                    ParamSpec::string_opt(
                        "api_base",
                        "Base URL of the external API (probe only)",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "external_namespace",
                        "External namespace to read over the API (not the vault namespace)",
                        "",
                    ),
                ]
            };
            let mut spec = cloud_spec(
                "import.external.probe",
                &["import", "supermemory", "probe"],
                "Probe an external memory export: shapes and counts, nothing written",
                external_params(),
                DangerLevel::Safe,
                AuthLevel::None,
                "import supermemory probe --from-file export.json",
                &["import.external.dry_run", "import.external.apply"],
            );
            spec.slash.palette = Some("import supermemory probe".into());
            spec
        },
        {
            let external_params = || {
                vec![
                    ParamSpec::string_opt("from_file", "External export JSON file to read", ""),
                    ParamSpec::string_opt(
                        "api_base",
                        "Base URL of the external API (probe only)",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "external_namespace",
                        "External namespace to read over the API (not the vault namespace)",
                        "",
                    ),
                ]
            };
            let mut spec = cloud_spec(
                "import.external.dry_run",
                &["import", "supermemory", "dry-run"],
                "Preview an external memory import with a reconciled receipt; nothing written",
                external_params(),
                DangerLevel::Safe,
                AuthLevel::None,
                "import supermemory dry-run --from-file export.json",
                &["import.external.probe", "import.external.apply"],
            );
            spec.slash.palette = Some("import supermemory dry-run".into());
            spec
        },
        {
            let external_params = || {
                vec![
                    ParamSpec::string_opt("from_file", "External export JSON file to read", ""),
                    ParamSpec::string_opt(
                        "api_base",
                        "Base URL of the external API (probe only)",
                        "",
                    ),
                    ParamSpec::string_opt(
                        "external_namespace",
                        "External namespace to read over the API (not the vault namespace)",
                        "",
                    ),
                ]
            };
            let mut spec = cloud_spec(
                "import.external.apply",
                &["import", "supermemory", "apply"],
                "Import an external memory export as review proposals in the vault",
                external_params(),
                DangerLevel::LocalWrite,
                AuthLevel::None,
                "import supermemory apply --from-file export.json",
                &[
                    "import.external.probe",
                    "import.external.dry_run",
                    "vault.proposals",
                ],
            );
            spec.slash.palette = Some("import supermemory apply".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "exit-ramp",
                &["exit-ramp"],
                "Import a code-index export as a reconciled receipt; secret-shaped records are quarantined by field name only",
                vec![ParamSpec {
                    positional: true,
                    position: Some(0),
                    ..ParamSpec::string("path", "Code-index export file to read and receipt")
                }],
                DangerLevel::Safe,
                AuthLevel::None,
                "exit-ramp export.json",
                &["receipt"],
            );
            spec.slash.palette = Some("exit-ramp <path>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "expert-routing",
                &["expert-routing"],
                "Consent-aware routing of a question to candidate experts; declines are blameless and no ranking is emitted",
                vec![
                    ParamSpec::string("question", "The question being routed"),
                    ParamSpec::string(
                        "subject",
                        "The subject the question is about; scopes every pair",
                    ),
                    ParamSpec {
                        required: false,
                        ..ParamSpec::array(
                            "candidates",
                            "Consented candidate names (comma-separated)",
                            ParamType::String {
                                pattern: None,
                                completions: None,
                            },
                        )
                    },
                    ParamSpec {
                        required: false,
                        ..ParamSpec::array(
                            "declined",
                            "Candidate names who declined disclosure (comma-separated)",
                            ParamType::String {
                                pattern: None,
                                completions: None,
                            },
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "expert-routing --question 'How should we retry?' --subject retry-backoff --candidates a.okafor --declined m.rivera",
                &["calibration"],
            );
            spec.slash.palette = Some("expert-routing <question> <subject>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "forget-proof",
                &["forget-proof"],
                "Forget verification: probe every named surface for a forgotten subject \
                 and name any surface still retaining it",
                vec![
                    ParamSpec::string(
                        "forgotten",
                        "The forgotten subject to look for on every surface",
                    ),
                    ParamSpec {
                        required: false,
                        ..ParamSpec::array(
                            "surface",
                            "A named surface as name:content; repeat for each surface to probe",
                            ParamType::String {
                                pattern: None,
                                completions: None,
                            },
                        )
                    },
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "forget-proof --forgotten alice --surface vault:closed-row --surface kg:edge",
                &[],
            );
            spec.slash.palette = Some("forget-proof <forgotten>".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "env.explain",
                &["env"],
                "Explain environment keys: names and provenance only, values never shown",
                vec![
                    ParamSpec::bool(
                        "names_only",
                        "Render only key names, without provenance rows or precedence prose",
                    ),
                    ParamSpec::string_opt("dir", "Directory to look for a .env file in", ""),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "env --names-only",
                &[],
            );
            spec.slash.palette = Some("env".into());
            spec
        },
        {
            let mut spec = cloud_spec(
                "retrieval_experiments",
                &["retrieval-experiments"],
                "Replay the offline retrieval experiments and print the receipt",
                vec![
                    ParamSpec::string_opt("arm", "Arm to replay, or all", "all"),
                    ParamSpec::string_opt(
                        "fixture",
                        "Fixture to replay: committed, no-held-out or empty",
                        "committed",
                    ),
                ],
                DangerLevel::Safe,
                AuthLevel::None,
                "retrieval-experiments --arm all",
                &["env.explain"],
            );
            spec.slash.palette = Some("retrieval-experiments".into());
            spec
        },
        {
            let params = vec![
                ParamSpec::string("query", "What to look for").positional(0),
                ParamSpec::string_opt("scope", "Source scope: all, vault or code", "all"),
                ParamSpec::string_opt("type", "Restrict to one belief or symbol type", ""),
                ParamSpec::string_opt("as_of", "Answer as of this instant (RFC 3339, date, epoch ms)", ""),
                ParamSpec::integer_opt("limit", "Maximum results to return", 10),
            ];
            let mut spec = cloud_spec(
                "context.search",
                &["context", "search"],
                "Unified cited search over vault beliefs and code graph symbols",
                params,
                DangerLevel::Safe,
                AuthLevel::Session,
                "context search retry --scope all --type decision",
                &["context.explain", "context.pack", "context.remember"],
            );
            spec.slash.palette = Some("context search <query>".into());
            spec
        },
        {
            let params = vec![
                ParamSpec {
                    required: true,
                    ..ParamSpec::enum_param(
                        "kind",
                        "Belief kind",
                        vec![
                            "belief".into(),
                            "fact".into(),
                            "decision".into(),
                            "lesson".into(),
                            "gotcha".into(),
                            "correction".into(),
                        ],
                    )
                }
                .positional(0),
                ParamSpec {
                    required: true,
                    ..ParamSpec::array(
                        "text",
                        "The belief itself",
                        ParamType::String {
                            pattern: None,
                            completions: None,
                        },
                    )
                }
                .positional(1),
                ParamSpec::string_opt("name", "Entity name; derived from the text when omitted", ""),
                ParamSpec::string_opt("scope", "Scope the belief applies to", "workspace"),
                ParamSpec::string_opt("confidence", "Confidence, 0.0-1.0", "0.9"),
            ];
            let mut spec = cloud_spec(
                "context.remember",
                &["context", "remember"],
                "Record a belief with scope, provenance and confidence",
                params,
                DangerLevel::LocalWrite,
                AuthLevel::Session,
                "context remember decision retries capped at 3 --name RetryPolicy --scope payments",
                &["context.search", "context.explain", "vault.remember"],
            );
            spec.slash.palette = Some("context remember <kind> <text>".into());
            spec
        },
        {
            let params = vec![
                ParamSpec::string("target", "Vault entity id, citation, name or code symbol")
                    .positional(0),
                ParamSpec::string_opt("symbol", "Explain this code symbol directly", ""),
                ParamSpec::string_opt("id", "Explain this vault entity id directly", ""),
                ParamSpec::string_opt("as_of", "Answer as of this instant (RFC 3339, date, epoch ms)", ""),
            ];
            let mut spec = cloud_spec(
                "context.explain",
                &["context", "explain"],
                "Explain provenance and source chain for a belief or code symbol",
                params,
                DangerLevel::Safe,
                AuthLevel::Session,
                "context explain RetryPolicy",
                &["context.search", "vault.explain", "kg.explore"],
            );
            spec.slash.palette = Some("context explain <id-or-query>".into());
            spec
        },
        {
            let params = vec![
                ParamSpec::string("task", "The task to assemble context for").positional(0),
                ParamSpec::integer_opt("budget", "Token budget for the pack", 1200),
                ParamSpec::string_opt("scope", "Source scope: all, vault or code", "all"),
                ParamSpec::string_opt("type", "Restrict to one belief or symbol type", ""),
                ParamSpec::string_opt("as_of", "Answer as of this instant (RFC 3339, date, epoch ms)", ""),
                ParamSpec::integer_opt("limit", "Maximum candidates to consider", 20),
            ];
            let mut spec = cloud_spec(
                "context.pack",
                &["context", "pack"],
                "Token-budgeted, cited context bundle across vault and code graph",
                params,
                DangerLevel::Safe,
                AuthLevel::Session,
                "context pack retry backoff --budget 1200",
                &["context.search", "context.explain"],
            );
            spec.slash.palette = Some("context pack <task>".into());
            spec
        },
        {
            let params = vec![
                ParamSpec::string_opt("name", "Restrict to entities whose name contains this", ""),
                ParamSpec::string_opt("scope", "Restrict to one belief scope", ""),
                ParamSpec::integer_opt("limit", "Maximum stale rows to return", 100),
            ];
            let mut spec = cloud_spec(
                "context.stale",
                &["context", "stale"],
                "List beliefs whose linked files or symbols are missing from workspace/graph",
                params,
                DangerLevel::Safe,
                AuthLevel::Session,
                "context stale",
                &["context.search", "kg.status"],
            );
            spec.slash.palette = Some("context stale".into());
            spec
        },
        {
            let params = vec![
                ParamSpec::string("target", "Vault entity id, citation or name").positional(0),
                ParamSpec::integer_opt("limit", "Maximum history entries to show", 50),
            ];
            let mut spec = cloud_spec(
                "context.timeline",
                &["context", "timeline"],
                "Show bi-temporal revisions, supersessions, corrections and forget state for one entity",
                params,
                DangerLevel::Safe,
                AuthLevel::Session,
                "context timeline RetryPolicy --limit 20",
                &["context.search", "context.explain", "vault.history"],
            );
            spec.slash.palette = Some("context timeline <entity-or-id>".into());
            spec
        },
        {
            let params = vec![
                ParamSpec::string_opt("base", "Git ref to diff against (defaults to HEAD)", ""),
                ParamSpec::string_opt(
                    "since-ms",
                    "Epoch milliseconds to compare against instead of git",
                    "",
                ),
            ];
            let mut spec = cloud_spec(
                "context.diff",
                &["context", "diff"],
                "Summarize changed files/symbols/call edges and vault belief changes since a git base or watermark",
                params,
                DangerLevel::Safe,
                AuthLevel::Session,
                "context diff --base origin/main",
                &["context.timeline", "context.stale", "kg.review"],
            );
            spec.slash.palette = Some("context diff".into());
            spec
        },
        {
            let params = vec![
                ParamSpec::string_opt("session", "Session name (defaults to most recent)", ""),
                ParamSpec::bool("apply", "Store the proposed items in the vault (default dry run)"),
            ];
            let mut spec = cloud_spec(
                "context.distill",
                &["context", "distill"],
                "Propose 1-5 candidate beliefs from a session transcript and workspace changes; dry run unless --apply",
                params,
                DangerLevel::LocalWrite,
                AuthLevel::Session,
                "context distill --session main",
                &["context.remember", "context.timeline", "session.status"],
            );
            spec.slash.palette = Some("context distill".into());
            spec
        },
    ];
    builder = builder.commands(hidden_verbs).unwrap();
    builder.apply_public_surface()
}
